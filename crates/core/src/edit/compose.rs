//! Laying out a rewritten paragraph: styles of its characters (kept,
//! inherited or changed by styled spans), words split where they may be
//! hyphenated, lines broken over the whole paragraph, and justified lines
//! spread over spaces, letter spacing and glyph width.

use super::typeset::{self, Atom, Params};
use super::*;

/// The look of characters in a rewritten paragraph.
#[derive(Clone, Debug)]
pub(super) struct PStyle {
    /// Font resource of the run the style comes from.
    pub font: Vec<u8>,
    /// An installed font that replaces it (other family, bold or italic face).
    pub forced: Option<usize>,
    /// Font size (the anchor's text space).
    pub size: f64,
    /// Size in points as displayed (for size changes).
    pub display_size: f64,
    pub color: [u8; 3],
    /// Synthetic bold and slant.
    pub stroke: bool,
    pub skew: bool,
    pub underline: bool,
    pub strike: bool,
    /// Baseline shift (text space).
    pub rise: f64,
    /// Letter spacing (em) and horizontal scale.
    pub spacing: f64,
    pub scale: f64,
    /// The text object it comes from, and its operator.
    pub obj: std::rc::Rc<PObj>,
    pub show: usize,
    /// Family, and bold/italic of the font itself.
    pub family: String,
    pub font_bold: bool,
    pub font_italic: bool,
    /// OpenType features for an installed font ("" for none).
    pub features: String,
}

/// A shaped part of a word in one style.
struct WPart {
    style: usize,
    fb: Option<usize>,
    pieces: Vec<Piece>,
    /// Natural width at the style's size.
    width: f64,
    glyphs: usize,
}

struct Shaped {
    fb: Option<usize>,
    pieces: Vec<Piece>,
    width: f64,
    glyphs: usize,
}

/// A word of the new text.
struct WordTok {
    chars: Vec<char>,
    styles: Vec<usize>,
    space: f64,
    brk: usize,
}

/// A word (or the part of it) on a line, ready to be placed.
struct LWord {
    parts: Vec<WPart>,
    space: f64,
    word: usize,
}

impl Session<'_, '_> {
    /// Shapes `text` in style `st` (its own font, or the installed font that replaces it).
    fn shape_styled(&mut self, plan: &PagePlan, c: usize, styles: &[PStyle], st: usize, text: &str, cache: &mut HashMap<(usize, String), Shaped>) -> anyhow::Result<()> {
        if cache.contains_key(&(st, text.to_string())) {
            return Ok(());
        }
        let s = &styles[st];
        let (fb, pieces) = match s.forced {
            Some(fb) => (Some(fb), self.featured_pieces(fb, text, &s.features.clone())),
            None => {
                let sh = plan.containers[c].scan.shows[s.show].clone();
                let pobj = s.obj.clone();
                self.pieces_for(plan.page, plan, c, &sh, &pobj, text)?
            }
        };
        let width = pieces_advance(&pieces, s.size, 0.0, 0.0, 1.0);
        let glyphs = pieces.iter().filter(|p| matches!(p, Piece::Glyph { .. })).count();
        cache.insert((st, text.to_string()), Shaped { fb, pieces, width, glyphs });
        Ok(())
    }

    /// The style `base` changed by `change`, for characters `text`.
    pub(super) fn derive_style(&mut self, plan: &PagePlan, base: &PStyle, change: &StyleChange, text: &str) -> PStyle {
        let mut s = base.clone();
        let cur_bold = base.font_bold || base.stroke;
        let cur_italic = base.font_italic || base.skew;
        let want_bold = change.bold.unwrap_or(cur_bold);
        let want_italic = change.italic.unwrap_or(cur_italic);
        let family = change
            .family
            .clone()
            .filter(|f| !f.trim().is_empty())
            .map(|f| if f.eq_ignore_ascii_case(&base.family) { f } else { super::fonts::installed_family_name(&f).unwrap_or(f) })
            .unwrap_or_else(|| base.family.clone());
        let other_family = !family.eq_ignore_ascii_case(&base.family);
        if other_family || want_bold != cur_bold || want_italic != cur_italic {
            s.stroke = false;
            s.skew = false;
            let plain = text.trim();
            if let Some(f) = installed_variant(&family, want_bold, want_italic, plain) {
                s.forced = Some(self.ctx.fallback(&family, f));
                s.font_bold = want_bold;
                s.font_italic = want_italic;
            } else if !other_family && want_bold == base.font_bold && want_italic == base.font_italic {
                // Back to the font's own style.
                s.forced = base.forced;
            } else {
                // The nearest face, made bold or slanted where needed.
                let (fb_bold, fb_italic) = if other_family { (false, false) } else { (base.font_bold, base.font_italic) };
                let face = if other_family {
                    [(want_bold, want_italic), (want_bold, false), (false, want_italic), (false, false)].into_iter().find_map(|(b, i)| installed_variant(&family, b, i, plain).map(|f| (f, b, i)))
                } else {
                    None
                };
                match face {
                    Some((f, b, i)) => {
                        s.forced = Some(self.ctx.fallback(&family, f));
                        s.font_bold = b;
                        s.font_italic = i;
                    }
                    None => {
                        if other_family {
                            self.ctx.note(format!("Page {}: {family} is not installed; the text keeps its font.", plan.page + 1));
                        }
                        s.font_bold = fb_bold;
                        s.font_italic = fb_italic;
                    }
                }
                if (!want_bold && s.font_bold) || (!want_italic && s.font_italic) {
                    self.ctx.note(format!("Page {}: no {} style of {family} is installed.", plan.page + 1, if !want_bold && s.font_bold { "regular" } else { "upright" }));
                }
                s.stroke = want_bold && !s.font_bold;
                s.skew = want_italic && !s.font_italic;
            }
            s.family = family;
        }
        if let Some(size) = change.size {
            let k = size as f64 / base.display_size.max(0.1);
            s.size *= k;
            s.display_size = size as f64;
        }
        if let Some(k) = change.size_scale {
            let k = (k as f64).clamp(0.1, 10.0);
            s.size *= k;
            s.display_size *= k;
        }
        if let Some(f) = &change.features {
            s.features = f.trim().to_string();
            if !s.features.is_empty() && s.forced.is_none() {
                // Features come from the installed font of the family.
                match installed_variant(&s.family, s.font_bold, s.font_italic, text.trim()) {
                    Some(f) => {
                        let family = s.family.clone();
                        s.forced = Some(self.ctx.fallback(&family, f));
                    }
                    None => self.ctx.note(format!("Page {}: {} is not installed, so its OpenType features cannot be used.", plan.page + 1, s.family)),
                }
            }
        }
        match change.script {
            Some(Script::Super) => {
                s.rise = 0.33 * s.size;
                s.size *= 0.65;
            }
            Some(Script::Sub) => {
                s.rise = -0.14 * s.size;
                s.size *= 0.65;
            }
            Some(Script::Normal) => s.rise = 0.0,
            None => {}
        }
        if let Some(c) = change.color {
            s.color = c;
        }
        if let Some(u) = change.underline {
            s.underline = u;
        }
        if let Some(t) = change.strike {
            s.strike = t;
        }
        if let Some(l) = change.letter_spacing {
            s.spacing = l as f64;
        }
        if let Some(k) = change.scale {
            s.scale = (k as f64).clamp(0.25, 4.0);
        }
        s
    }

    /// Lays a paragraph out again with new text. `tab` holds the lines that
    /// `para.lines` refers to. A `\n` in `text` starts a new line.
    pub(super) fn layout_paragraph(&mut self, plan: &mut PagePlan, a: &Analysis, tab: &[Line], para: &Para, text: &str, opt: &Wrap) -> anyhow::Result<Wrapped> {
        let lead = text.chars().take_while(|c| *c == '\n').count();
        let text = text.trim_matches('\n');
        let fmt_ = &opt.format;
        let runs: Vec<usize> = para.lines.iter().flat_map(|l| tab[*l].runs.iter().copied()).collect();
        let paths: Vec<ObjPath> = runs.iter().flat_map(|r| a.run_paths(*r)).collect();
        let (c, shows) = self.shows_of(plan, a, &paths)?;
        let anchor = plan.containers[c].scan.shows[shows[0]].clone();
        let ma = mul(&anchor.tm(), &anchor.ctm);
        let ia = invert(&ma).ok_or_else(|| anyhow!("degenerate text matrix"))?;
        let scale_a = x_scale(&ma).max(1e-9);
        let to_page = a.po.container(&plan.containers[c].path).map(|i| i.to_page).unwrap_or(IDENTITY);
        let inv_page = invert(&to_page).ok_or_else(|| anyhow!("degenerate form matrix"))?;
        // Displayed page → the anchor's text space.
        let to_text = |x: f64, y: f64| {
            let p = a.tf.to_user(x as f32, y as f32);
            let q = apply(&inv_page, p.0 as f64, p.1 as f64);
            apply(&ia, q.0, q.1)
        };
        let (dw, dh) = (a.tf.width() as f64, a.tf.height() as f64);
        // Text-space length of one displayed point.
        let d2t = {
            let (p, q) = (to_text(para.left, para.top), to_text(para.left + 1.0, para.top));
            (q.0 - p.0).hypot(q.1 - p.1).max(1e-9)
        };

        // Geometry of the original lines in the anchor's text space.
        struct L {
            left: f64,
            right: f64,
            base: f64,
        }
        let mut lines: Vec<L> = Vec::new();
        for l in &para.lines {
            let (mut left, mut right) = (f64::MAX, f64::MIN);
            let mut base = None;
            for r in &tab[*l].runs {
                for k in &a.runs[*r] {
                    let o = &a.po.objs[*k];
                    for cn in o.corners() {
                        let p = apply(&ia, cn.0, cn.1);
                        left = left.min(p.0);
                        right = right.max(p.0);
                    }
                    if base.is_none() {
                        base = Some(apply(&ia, o.origin.0, o.origin.1).1);
                    }
                }
            }
            lines.push(L { left, right, base: base.unwrap_or(0.0) });
        }
        let mut left = lines.iter().map(|l| l.left).fold(f64::MAX, f64::min);
        let mut right = lines.iter().map(|l| l.right).fold(f64::MIN, f64::max);
        let rtl_para = objects::first_strong_rtl(if text.is_empty() { &para.text } else { text });
        let align = fmt_.align.unwrap_or(para.align);
        let mut indent = match (para.align, rtl_para) {
            (Align::Left | Align::Justify, false) => lines[0].left - left,
            (Align::Right | Align::Justify, true) => right - lines[0].right,
            _ => 0.0,
        };
        // A frame (a table cell) sets the width and the lowest baseline.
        let mut floor = None;
        if let Some([fl, ft, fr, fb]) = opt.frame {
            let y = (ft + fb) / 2.0;
            let (p, q) = (to_text(fl, y), to_text(fr, y));
            left = p.0.min(q.0);
            right = p.0.max(q.0);
            indent = 0.0;
            floor = Some(to_text(fl, fb).1);
        }
        // A new box: other edges, or moved.
        if let Some(l) = fmt_.left {
            left = to_text(l as f64 * dw, para.top).0;
        }
        if let Some(r) = fmt_.right {
            right = to_text(r as f64 * dw, para.top).0;
        }
        if right < left {
            std::mem::swap(&mut left, &mut right);
        }
        if let Some(fi) = fmt_.first_indent {
            indent = fi as f64 * d2t;
        }
        let mut base0 = lines[0].base;
        let mut moved = 0.0;
        if let Some(t) = fmt_.top {
            let d = to_text(para.left, t as f64 * dh).1 - to_text(para.left, para.top).1;
            base0 += d;
        }
        if let Some(sb) = fmt_.space_before {
            moved += sb as f64 * d2t;
            base0 -= sb as f64 * d2t;
        }
        let mut pitches: Vec<f64> = lines.windows(2).map(|w| w[0].base - w[1].base).filter(|d| *d > 0.0).collect();
        pitches.sort_by(|x, y| x.total_cmp(y));

        // Styles: one per run.
        let mut styles: Vec<PStyle> = Vec::new();
        let mut style_of_run: HashMap<usize, usize> = HashMap::new();
        for r in &runs {
            let o = &a.po.objs[a.runs[*r][0]];
            let k = plan.containers[c].show_of(o.index()).ok_or_else(|| anyhow!("text object not in content"))?;
            let sh = &plan.containers[c].scan.shows[k];
            let size_c = o.size as f64 / x_len(&o.to_page).max(1e-9);
            let meta = plan.containers[c].fonts.get(&content::decode_name(&sh.font));
            let (family, font_bold, font_italic) = meta.map(|m| (m.family.clone(), m.bold, m.italic)).unwrap_or_else(|| ("Arial".into(), o.bold_flag, o.italic_flag));
            // Runs that look the same share a style.
            let size = size_c / scale_a;
            if let Some(i) = styles.iter().position(|s| s.font == sh.font && (s.size - size).abs() < 1e-6 * size.max(1.0) && s.color == o.color && s.stroke == o.fill_stroke && s.skew == o.skewed()) {
                style_of_run.insert(*r, i);
                continue;
            }
            style_of_run.insert(*r, styles.len());
            styles.push(PStyle {
                font: sh.font.clone(),
                forced: None,
                size: size_c / scale_a,
                display_size: o.size as f64,
                color: o.color,
                stroke: o.fill_stroke,
                skew: o.skewed(),
                underline: false,
                strike: false,
                rise: 0.0,
                spacing: 0.0,
                scale: 1.0,
                obj: std::rc::Rc::new(o.clone()),
                show: k,
                family,
                font_bold,
                font_italic,
                features: String::new(),
            });
        }
        let max_size = styles.iter().map(|s| s.size).fold(0.0f64, f64::max).max(0.1);
        // The lower median: lines joined from paragraphs keep their line spacing, not the gap.
        let mut pitch = pitches.get(pitches.len().saturating_sub(1) / 2).copied().unwrap_or(1.2 * max_size);

        // Styles of the new characters: unchanged ones keep theirs, new ones
        // take the style of the character before them.
        let mut old_styles: Vec<usize> = Vec::new();
        for s in &para.src {
            let st = match s {
                Src::Run(r, _) => style_of_run.get(r).copied().unwrap_or(0),
                Src::Join => old_styles.last().copied().unwrap_or(0),
            };
            old_styles.push(st);
        }
        let old: Vec<char> = para.text.chars().collect();
        let mut new: Vec<char> = text.chars().collect();
        let mut p = 0;
        while p < old.len() && p < new.len() && old[p] == new[p] {
            p += 1;
        }
        let mut sfx = 0;
        while sfx < old.len() - p && sfx < new.len() - p && old[old.len() - 1 - sfx] == new[new.len() - 1 - sfx] {
            sfx += 1;
        }
        let mut new_styles = Vec::with_capacity(new.len());
        for i in 0..new.len() {
            let st = if i < p {
                old_styles[i]
            } else if i >= new.len() - sfx {
                old_styles[old.len() - (new.len() - i)]
            } else if p > 0 {
                old_styles[p - 1]
            } else {
                old_styles.get(old.len() - sfx).copied().unwrap_or(0)
            };
            new_styles.push(st.min(styles.len().saturating_sub(1)));
        }

        // Styled spans change the style of their characters.
        if !opt.spans.is_empty() {
            let mut changes: Vec<StyleChange> = vec![StyleChange::default(); new.len()];
            for sp in &opt.spans {
                let (s, e) = (sp.start.saturating_sub(lead), sp.end.saturating_sub(lead).min(new.len()));
                for ch in changes.iter_mut().take(e).skip(s) {
                    *ch = ch.merged(&sp.change);
                }
            }
            super::small_caps(&mut new, &mut changes);
            let mut groups: BTreeMap<(usize, String), (StyleChange, String)> = BTreeMap::new();
            for i in 0..new.len() {
                if changes[i].is_empty() {
                    continue;
                }
                let key = (new_styles[i], format!("{:?}", changes[i]));
                groups.entry(key).or_insert_with(|| (changes[i].clone(), String::new())).1.push(new[i]);
            }
            let mut derived: HashMap<(usize, String), usize> = HashMap::new();
            for ((base, k), (change, chars)) in groups {
                let s = self.derive_style(plan, &styles[base].clone(), &change, &chars);
                derived.insert((base, k), styles.len());
                styles.push(s);
            }
            for i in 0..new.len() {
                if !changes[i].is_empty() {
                    new_styles[i] = derived[&(new_styles[i], format!("{:?}", changes[i]))];
                }
            }
        }
        let used_max = new_styles.iter().map(|s| styles[*s].size).fold(0.0f64, f64::max);
        if let Some(ls) = fmt_.line_spacing {
            pitch = ls as f64 * used_max.max(0.1);
        } else if used_max > max_size * 1.01 {
            pitch = pitch.max(pitch * used_max / max_size);
        }

        // Words: their characters and styles, the space before them, and line breaks before them.
        let mut toks: Vec<WordTok> = Vec::new();
        let mut i = 0;
        let mut space = 0.0;
        let mut brk = 0;
        let mut space_cache: HashMap<usize, f64> = HashMap::new();
        while i < new.len() {
            if new[i] == '\n' {
                brk += 1;
                i += 1;
                continue;
            }
            if new[i].is_whitespace() {
                let st = new_styles[i];
                let em = match space_cache.get(&st) {
                    Some(v) => *v,
                    None => {
                        let v = match (styles[st].forced, plan.containers[c].fonts.get(&content::decode_name(&styles[st].font))) {
                            (Some(fb), _) => pieces_advance(&fallback_pieces(&mut self.ctx, fb, " "), 1.0, 0.0, 0.0, 1.0),
                            (None, Some(meta)) => fonts::space_em(&mut self.ctx, &self.doc, meta),
                            _ => 0.28,
                        };
                        let v = if v > 0.05 { v } else { 0.28 };
                        space_cache.insert(st, v);
                        v
                    }
                };
                space += (em * styles[st].size + styles[st].spacing * styles[st].size) * styles[st].scale;
                i += 1;
                continue;
            }
            let mut j = i;
            while j < new.len() && !new[j].is_whitespace() {
                j += 1;
            }
            toks.push(WordTok { chars: new[i..j].to_vec(), styles: new_styles[i..j].to_vec(), space: if toks.is_empty() && brk == 0 { 0.0 } else { space }, brk });
            space = 0.0;
            brk = 0;
            i = j;
        }

        // Shaping, cached per style and text.
        let mut cache: HashMap<(usize, String), Shaped> = HashMap::new();
        let parts_of = |chars: &[char], sts: &[usize]| -> Vec<(usize, String)> {
            let mut out: Vec<(usize, String)> = Vec::new();
            for (ch, st) in chars.iter().zip(sts) {
                match out.last_mut() {
                    Some((s, t)) if s == st => t.push(*ch),
                    _ => out.push((*st, ch.to_string())),
                }
            }
            out
        };
        // Width and glyph units (Σ size per glyph) of styled characters, as they will be set.
        let measure = |this: &mut Self, chars: &[char], sts: &[usize], cache: &mut HashMap<(usize, String), Shaped>| -> anyhow::Result<(f64, f64)> {
            let mut w = 0.0;
            let mut units = 0.0;
            for (st, t) in parts_of(chars, sts) {
                this.shape_styled(plan, c, &styles, st, &t, cache)?;
                let sh = &cache[&(st, t)];
                let s = &styles[st];
                w += (sh.width + sh.glyphs as f64 * s.spacing * s.size) * s.scale;
                units += sh.glyphs as f64 * s.size;
            }
            Ok((w, units))
        };

        // Atoms: words, split where they may be hyphenated.
        let hyphenate = fmt_.hyphenate.unwrap_or(align == Align::Justify) && !rtl_para;
        let lang = if hyphenate { typeset::language_of(text) } else { None };
        struct AtomSrc {
            word: usize,
            from: usize,
            to: usize,
            units: f64,
        }
        let mut atoms: Vec<Atom> = Vec::new();
        let mut srcs: Vec<AtomSrc> = Vec::new();
        for (wi, t) in toks.iter().enumerate() {
            let word: String = t.chars.iter().collect();
            let mut points: Vec<(usize, bool)> = if hyphenate { typeset::hyphen_points(&word, lang) } else { typeset::hyphen_points(&word, None) };
            points.retain(|(p, _)| *p > 0 && *p < t.chars.len());
            let mut cuts: Vec<(usize, bool)> = vec![(0, false)];
            cuts.extend(points);
            cuts.push((t.chars.len(), false));
            for k in 0..cuts.len() - 1 {
                let (from, to) = (cuts[k].0, cuts[k + 1].0);
                let (width, units) = measure(self, &t.chars[from..to], &t.styles[from..to], &mut cache)?;
                let hyphen = if k + 1 < cuts.len() - 1 {
                    if cuts[k + 1].1 {
                        let st = t.styles[to - 1];
                        Some(measure(self, &['-'], &[st], &mut cache)?.0)
                    } else {
                        Some(0.0)
                    }
                } else {
                    None
                };
                atoms.push(Atom { width, space: if k == 0 { t.space } else { 0.0 }, hyphen, forced: if k == 0 { t.brk } else { 0 } });
                srcs.push(AtomSrc { word: wi, from, to, units });
            }
        }

        // A list marker hangs before the text.
        let marker = fmt_.list.as_ref().map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
        let marker_style = new_styles.first().copied().unwrap_or(0);
        let mut marker_width = 0.0;
        if let Some(m) = &marker {
            let chars: Vec<char> = m.chars().collect();
            marker_width = measure(self, &chars, &vec![marker_style; chars.len()], &mut cache)?.0;
        }
        let (first_off, rest_off, marker_at) = match &marker {
            Some(_) => {
                let size = styles[marker_style].size;
                let hang = (marker_width + 0.5 * size).max(1.5 * size);
                let start = fmt_.first_indent.map(|f| f as f64 * d2t).unwrap_or(0.0).max(0.0);
                (start + hang, start + hang, start)
            }
            None => (indent, 0.0, 0.0),
        };

        // Break into lines over the whole paragraph; to fit, letters move
        // closer and narrow a little before the text gets smaller.
        let avail = |line: usize| right - left - if line == 0 { first_off } else { rest_off };
        let justify = align == Align::Justify;
        let fit_steps: Vec<(f64, f64, f64)> = if opt.fit {
            let mut v = vec![(1.0, 0.0, 1.0), (1.0, -0.01, 1.0), (1.0, -0.02, 0.97), (1.0, -0.03, 0.94)];
            let min_k = if floor.is_some() { 0.6 } else { 0.7 };
            let mut k = 0.95;
            while k > min_k - 1e-9 {
                v.push((k, -0.02, 0.97));
                k -= 0.05;
            }
            v
        } else {
            vec![(1.0, 0.0, 1.0)]
        };
        let max_lines = |k: f64| match floor {
            Some(f) => ((base0 - f - 0.25 * max_size * k) / (pitch * k)).floor().max(0.0) as usize + 1,
            None => lines.len(),
        };
        let mut chosen = None;
        for &(k, t, h) in &fit_steps {
            let eff: Vec<Atom> = atoms
                .iter()
                .zip(&srcs)
                .map(|(at, s)| Atom { width: (at.width + t * s.units) * k * h, space: at.space * k, hyphen: at.hyphen.map(|x| x * k * h), forced: at.forced })
                .collect();
            let broken = typeset::break_lines(&eff, &Params::new(justify, avail(0), avail(1)));
            let ok = broken.len() <= max_lines(k);
            chosen = Some((k, t, h, broken));
            if ok {
                break;
            }
        }
        let (k, track, hscale, broken) = chosen.unwrap_or((1.0, 0.0, 1.0, Vec::new()));
        let overfull = floor.is_some() && broken.len() > max_lines(k);

        // The words of each line: atoms of one word joined again, a hyphen added at a break inside a word.
        let mut line_words: Vec<Vec<LWord>> = Vec::new();
        for lb in &broken {
            let mut ws: Vec<LWord> = Vec::new();
            let mut ai = lb.start;
            while ai < lb.end {
                let w = srcs[ai].word;
                let from = srcs[ai].from;
                let mut to = srcs[ai].to;
                let space = if ai == lb.start { 0.0 } else { atoms[ai].space };
                ai += 1;
                while ai < lb.end && srcs[ai].word == w {
                    to = srcs[ai].to;
                    ai += 1;
                }
                let t = &toks[w];
                let mut chars = t.chars[from..to].to_vec();
                let mut sts = t.styles[from..to].to_vec();
                if ai == lb.end && lb.hyphenated && atoms[ai - 1].hyphen.is_some_and(|h| h > 0.0) {
                    chars.push('-');
                    sts.push(*sts.last().unwrap_or(&0));
                }
                let mut parts = Vec::new();
                for (st, text) in parts_of(&chars, &sts) {
                    self.shape_styled(plan, c, &styles, st, &text, &mut cache)?;
                    let sh = &cache[&(st, text)];
                    parts.push(WPart { style: st, fb: sh.fb, pieces: sh.pieces.clone(), width: sh.width, glyphs: sh.glyphs });
                }
                ws.push(LWord { parts, space, word: w });
            }
            line_words.push(ws);
        }
        if line_words.is_empty() {
            line_words.push(Vec::new());
        }

        // Place the words, in display order.
        let word_dir: Vec<Option<bool>> = toks.iter().map(|t| t.chars.iter().find(|c| c.is_alphabetic()).map(|c| is_rtl(*c))).collect();
        let part_width = |p: &WPart, extra_letter: f64, extra_scale: f64| -> f64 {
            let s = &styles[p.style];
            let size = s.size * k;
            (p.width * k + p.glyphs as f64 * (s.spacing + track + extra_letter) * size) * s.scale * hscale * extra_scale
        };
        let mut out_lines = Vec::new();
        for (li, ws) in line_words.iter().enumerate() {
            let y = base0 - li as f64 * pitch * k;
            let off = if li == 0 { first_off } else { rest_off };
            let (lo, ro) = if rtl_para { (0.0, off) } else { (off, 0.0) };
            let width = avail(li);
            let gaps = ws.len().saturating_sub(1);
            let spaces: f64 = ws.iter().skip(1).map(|w| w.space * k).sum();
            let glyph_natural: f64 = ws.iter().flat_map(|w| &w.parts).map(|p| part_width(p, 0.0, 1.0)).sum();
            let units: f64 = ws.iter().flat_map(|w| &w.parts).map(|p| p.glyphs as f64 * styles[p.style].size * k).sum();
            let natural = glyph_natural + spaces;
            // The last line of the paragraph, or before a line break, is not justified.
            let last = li + 1 == broken.len() || broken.get(li + 1).is_some_and(|n| atoms[n.start].forced > 0);
            let sp = if justify && !last && !ws.is_empty() {
                typeset::spread(width - natural, gaps, spaces, units, glyph_natural)
            } else {
                typeset::Spread { word: 0.0, letter: 0.0, scale: 1.0 }
            };
            let shown: f64 = ws.iter().flat_map(|w| &w.parts).map(|p| part_width(p, sp.letter, sp.scale)).sum::<f64>() + spaces + sp.word * gaps as f64;
            let spread_used = sp != typeset::Spread { word: 0.0, letter: 0.0, scale: 1.0 };
            let mut x = match align {
                Align::Center => (left + lo + right - ro) / 2.0 - shown / 2.0,
                _ if spread_used => left + lo,
                Align::Right => right - ro - shown,
                Align::Justify if rtl_para => right - ro - shown,
                _ => left + lo,
            };
            let mut seg_runs: Vec<SegRun> = Vec::new();
            // Underline and strike-through of the part placed before.
            let mut prev_deco = (false, false);
            if li == 0 {
                if let Some(m) = &marker {
                    let st = &styles[marker_style];
                    let size = st.size * k;
                    let mx = if rtl_para { right - marker_at - marker_width * k } else { left + marker_at };
                    let sh = &cache[&(marker_style, m.clone())];
                    seg_runs.push(SegRun {
                        font: Some(sh.fb.map(RunFont::Fallback).unwrap_or_else(|| RunFont::Res(st.font.clone()))),
                        size,
                        color: Some(st.color),
                        render: Some(0),
                        tm: Some(mul(&translate(mx, y), &anchor.tm())),
                        items: sh.pieces.iter().cloned().map(Item::Piece).collect(),
                        ..Default::default()
                    });
                }
            }
            let order = visual_order_of(&ws.iter().map(|w| word_dir[w.word]).collect::<Vec<_>>(), rtl_para);
            for (n, &vi) in order.iter().enumerate() {
                let w = &ws[vi];
                let mut gap = 0.0;
                if n > 0 {
                    let prev = &ws[order[n - 1]];
                    gap = w.space.max(prev.space) * k + sp.word;
                    x += gap;
                }
                let rtl_word = word_dir[w.word] == Some(true);
                let parts: Vec<&WPart> = if rtl_word { w.parts.iter().rev().collect() } else { w.parts.iter().collect() };
                for (pi, part) in parts.into_iter().enumerate() {
                    let st = &styles[part.style];
                    let mut tm = mul(&translate(x, y + st.rise * k), &anchor.tm());
                    if st.skew {
                        tm = mul(&[1.0, 0.0, 0.2126, 1.0, 0.0, 0.0], &tm);
                    }
                    let size = st.size * k;
                    let tc = (st.spacing + track + sp.letter) * size;
                    let tz = st.scale * hscale * sp.scale;
                    let pw = part_width(part, sp.letter, sp.scale);
                    // Underlines run on under the space before an underlined word.
                    let lead_gap = if pi == 0 { gap } else { 0.0 };
                    let mut deco = Vec::new();
                    if st.underline {
                        let x0 = if pi == 0 && n > 0 && prev_deco.0 { -lead_gap } else { 0.0 };
                        deco.push(Deco { x0, x1: pw, y: -0.12 * size, thick: 0.055 * size, color: st.color });
                    }
                    if st.strike {
                        let x0 = if pi == 0 && n > 0 && prev_deco.1 { -lead_gap } else { 0.0 };
                        deco.push(Deco { x0, x1: pw, y: 0.28 * size, thick: 0.05 * size, color: st.color });
                    }
                    prev_deco = (st.underline, st.strike);
                    seg_runs.push(SegRun {
                        font: Some(part.fb.map(RunFont::Fallback).unwrap_or_else(|| RunFont::Res(st.font.clone()))),
                        size,
                        color: Some(st.color),
                        stroke: st.stroke.then(|| 0.03 * size * x_scale(&tm)),
                        render: if st.stroke { None } else { Some(0) },
                        tz: ((tz - 1.0).abs() > 1e-6).then_some(tz),
                        tc: (tc.abs() > 1e-9).then_some(tc),
                        tm: Some(tm),
                        items: part.pieces.iter().cloned().map(Item::Piece).collect(),
                        deco,
                        ..Default::default()
                    });
                    x += pw;
                }
            }
            out_lines.push(seg_runs);
        }
        // How much taller (text space, downwards) the paragraph is now.
        let new_pitch = pitch * k;
        let old_height = match (lines.first(), lines.last()) {
            (Some(a), Some(b)) => (a.base - b.base).max(0.0),
            _ => 0.0,
        };
        let grown = (out_lines.len() as f64 - 1.0) * new_pitch - old_height
            + if fmt_.top.is_none() { moved } else { 0.0 }
            + fmt_.space_after.map(|s| s as f64 * d2t).unwrap_or(0.0);
        Ok(Wrapped { c, shows, anchor, ma, to_page, lines: out_lines, pitch: new_pitch, old_lines: lines.len(), runs, overfull, grown })
    }
}

