//! Typesetting of rewritten paragraphs: hyphenation, line breaking over the
//! whole paragraph (total fit, as in TeX and InDesign's paragraph composer),
//! and how a line's free space is spread when it is justified.

/// A piece of a paragraph between two places where a line may break: a word,
/// or a part of a word when the word may be hyphenated.
#[derive(Clone, Debug, Default)]
pub(crate) struct Atom {
    /// Natural width.
    pub width: f64,
    /// Width of the space before it (0 inside a word).
    pub space: f64,
    /// A line break may follow inside the word, adding a hyphen this wide (0
    /// after an explicit hyphen or dash).
    pub hyphen: Option<f64>,
    /// Lines forced to start here (`\n` in the text).
    pub forced: usize,
}

/// How lines are judged.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Params {
    /// Justified: spaces stretch and shrink; else the right edge is ragged.
    pub justify: bool,
    /// Width of the first line, and of the others.
    pub first: f64,
    pub rest: f64,
    /// Demerits for a hyphenated line, and for two in a row.
    pub hyphen_penalty: f64,
    pub double_hyphen: f64,
}

impl Params {
    pub fn new(justify: bool, first: f64, rest: f64) -> Self {
        Params { justify, first, rest, hyphen_penalty: 50.0, double_hyphen: 3000.0 }
    }
}

/// A line: atoms `start..end`, ending with a hyphen or not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LineBreak {
    pub start: usize,
    pub end: usize,
    pub hyphenated: bool,
}

/// Natural width of atoms `i..j` on one line (hyphen included when it ends inside a word).
fn natural(atoms: &[Atom], i: usize, j: usize, hyphenated: bool) -> (f64, f64) {
    let mut w = 0.0;
    let mut spaces = 0.0;
    for (k, a) in atoms[i..j].iter().enumerate() {
        if k > 0 {
            w += a.space;
            spaces += a.space;
        }
        w += a.width;
    }
    if hyphenated {
        w += atoms[j - 1].hyphen.unwrap_or(0.0);
    }
    (w, spaces)
}

/// May a line end before atom `j` (or at the end)?
fn breakable(atoms: &[Atom], j: usize) -> bool {
    j == atoms.len() || atoms[j].space > 0.0 || atoms[j].forced > 0 || atoms[j - 1].hyphen.is_some()
}

/// Breaks `atoms` into lines with the least total demerits: every line is
/// judged by how far its spaces have to stretch or shrink (justified text) or
/// how much room it leaves (ragged text), hyphens cost extra, and the last
/// line of the paragraph may be short. Words wider than a line stay whole.
pub(crate) fn break_lines(atoms: &[Atom], p: &Params) -> Vec<LineBreak> {
    let n = atoms.len();
    if n == 0 {
        return Vec::new();
    }
    // best[j]: (demerits, previous break, line ends hyphenated) for a break before atom j.
    let mut best: Vec<Option<(f64, usize, bool)>> = vec![None; n + 1];
    best[0] = Some((0.0, 0, false));
    for j in 1..=n {
        if !breakable(atoms, j) {
            continue;
        }
        // A forced break before j means the line ends here; also the last line.
        let last = j == n || atoms[j].forced > 0;
        let hyph = j < n && atoms[j].space == 0.0 && atoms[j].forced == 0 && atoms[j - 1].hyphen.is_some();
        let mut i = j;
        while i > 0 {
            i -= 1;
            // A line cannot cross a forced break.
            if i + 1 < j && atoms[i + 1].forced > 0 {
                break;
            }
            let Some((d0, _, prev_hyph)) = best[i] else { continue };
            if i > 0 && !breakable(atoms, i) {
                continue;
            }
            let avail = if i == 0 { p.first } else { p.rest };
            let (w, spaces) = natural(atoms, i, j, hyph);
            let words = j - i;
            let d = line_demerits(w, spaces, avail, last, words == 1, p)
                + if hyph { p.hyphen_penalty * p.hyphen_penalty } else { 0.0 }
                + if hyph && prev_hyph { p.double_hyphen } else { 0.0 }
                // A word hyphenated just before the last line (TeX's \finalhyphendemerits).
                + if last && prev_hyph { 5000.0 } else { 0.0 };
            let total = d0 + d;
            if best[j].is_none_or(|b| total < b.0) {
                best[j] = Some((total, i, hyph));
            }
            // Lines this long overflow already; longer ones only more.
            if w > avail * 1.5 + 1.0 && words > 1 {
                break;
            }
        }
    }
    let mut out = Vec::new();
    let mut j = n;
    while j > 0 {
        let Some((_, i, hyph)) = best[j] else { break };
        out.push(LineBreak { start: i, end: j, hyphenated: hyph });
        j = i;
    }
    out.reverse();
    out
}

/// Demerits of one line (TeX's formula: (1 + badness)²), with overfull lines
/// made very expensive in proportion to the overflow.
fn line_demerits(w: f64, spaces: f64, avail: f64, last: bool, single: bool, p: &Params) -> f64 {
    let slack = avail - w;
    if slack < -1e-6 {
        let shrink = if p.justify { 0.2 * spaces } else { 0.0 };
        if -slack <= shrink + 1e-6 {
            let r = -slack / shrink.max(1e-9);
            let b = 100.0 * r.powi(3);
            return (1.0 + b).powi(2);
        }
        // Overfull: only acceptable when nothing else fits (one long word).
        let over = -slack - shrink;
        return if single { 1e7 + 1e5 * over } else { 1e10 + 1e8 * over };
    }
    if last {
        return 1.0;
    }
    let stretch = if p.justify { (0.5 * spaces).max(1e-9) } else { (0.3 * avail).max(1e-9) };
    let r = slack / stretch;
    let b = (100.0 * r.powi(3)).min(10000.0);
    (1.0 + b).powi(2)
}

/// How a justified line takes up its free space.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Spread {
    /// Added to each space.
    pub word: f64,
    /// Letter spacing (em) added after every glyph.
    pub letter: f64,
    /// Horizontal glyph scale (1 = unchanged).
    pub scale: f64,
}

/// Spreads `free` (positive: room to fill; negative: too long) over a line
/// with `gaps` spaces of total width `spaces`, `glyphs` glyphs (weighted by
/// their size: Σ size per glyph) and natural width `natural`. Spaces first
/// stretch to 133 % (or shrink to 80 %), then letters move apart by up to
/// 3 % of an em and glyphs widen by up to 2 %; whatever is left goes back
/// into the spaces.
pub(crate) fn spread(free: f64, gaps: usize, spaces: f64, glyph_units: f64, natural: f64) -> Spread {
    let mut s = Spread { word: 0.0, letter: 0.0, scale: 1.0 };
    if gaps == 0 && glyph_units <= 0.0 {
        return s;
    }
    if free < 0.0 {
        if gaps > 0 {
            s.word = (free / gaps as f64).max(-0.2 * spaces / gaps as f64);
        }
        return s;
    }
    let mut rest = free;
    if gaps > 0 {
        let w = rest.min(0.33 * spaces);
        s.word = w / gaps as f64;
        rest -= w;
    }
    if rest > 1e-9 && glyph_units > 0.0 {
        let l = rest.min(0.03 * glyph_units);
        s.letter = l / glyph_units;
        rest -= l;
    }
    if rest > 1e-9 && natural > 0.0 {
        let grow = rest.min(0.02 * natural);
        s.scale = 1.0 + grow / natural;
        rest -= grow;
    }
    if rest > 1e-9 && gaps > 0 {
        s.word += rest / gaps as f64;
    }
    s
}

/// Hyphenation language for a text (ISO 639-1 code from the detected language).
pub(crate) fn language_of(text: &str) -> Option<hypher::Lang> {
    let code = iso_language_of(text)?;
    hypher::Lang::from_iso(*code)
}

/// The language of a text as an ISO 639-1 code (b"en").
pub(crate) fn iso_language_of(text: &str) -> Option<&'static [u8; 2]> {
    let info = whatlang::detect(text)?;
    Some(match info.lang().code() {
        "eng" => b"en",
        "deu" => b"de",
        "fra" => b"fr",
        "spa" => b"es",
        "ita" => b"it",
        "por" => b"pt",
        "nld" => b"nl",
        "swe" => b"sv",
        "dan" => b"da",
        "nob" => b"no",
        "fin" => b"fi",
        "pol" => b"pl",
        "ces" => b"cs",
        "slk" => b"sk",
        "slv" => b"sl",
        "hrv" => b"hr",
        "hun" => b"hu",
        "ron" => b"ro",
        "tur" => b"tr",
        "rus" => b"ru",
        "ukr" => b"uk",
        "bul" => b"bg",
        "ell" => b"el",
        "est" => b"et",
        "lit" => b"lt",
        "lav" => b"lv",
        "cat" => b"ca",
        "afr" => b"af",
        "hin" => b"hi",
        _ => return None,
    })
}

/// Places (char offsets inside `word`) where `word` may be hyphenated:
/// syllable boundaries of its letters (at least two letters before and three
/// after), and after an explicit hyphen or dash between letters.
pub(crate) fn hyphen_points(word: &str, lang: Option<hypher::Lang>) -> Vec<(usize, bool)> {
    let chars: Vec<char> = word.chars().collect();
    let mut out = Vec::new();
    // Explicit hyphens: a break after them adds nothing.
    for i in 1..chars.len().saturating_sub(1) {
        if matches!(chars[i], '-' | '\u{2010}' | '\u{2013}' | '\u{2014}' | '/') && chars[i - 1].is_alphanumeric() && chars[i + 1].is_alphanumeric() {
            out.push((i + 1, false));
        }
    }
    let Some(lang) = lang else { return out };
    // Letters of the word between leading and trailing punctuation.
    let start = chars.iter().position(|c| c.is_alphabetic()).unwrap_or(chars.len());
    let end = chars.iter().rposition(|c| c.is_alphabetic()).map(|e| e + 1).unwrap_or(0);
    if end <= start || end - start < 6 {
        return out;
    }
    let core = &chars[start..end];
    if core.iter().any(|c| !c.is_alphabetic()) {
        // Compound words are broken at their hyphens only.
        return out;
    }
    let lower: String = core.iter().flat_map(|c| c.to_lowercase()).collect();
    if lower.chars().count() != core.len() {
        return out;
    }
    // Words in capitals (acronyms) are not hyphenated.
    if core.iter().all(|c| c.is_uppercase()) {
        return out;
    }
    let mut pos = start;
    let syllables: Vec<&str> = hypher::hyphenate_bounded(&lower, lang, 2, 3).collect();
    for s in &syllables[..syllables.len().saturating_sub(1)] {
        pos += s.chars().count();
        out.push((pos, true));
    }
    out.sort_unstable();
    out.dedup_by_key(|p| p.0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(ws: &[f64]) -> Vec<Atom> {
        ws.iter().enumerate().map(|(i, w)| Atom { width: *w, space: if i == 0 { 0.0 } else { 3.0 }, ..Default::default() }).collect()
    }

    #[test]
    fn total_fit_beats_greedy() {
        // Greedy fills the first line and leaves the second almost empty
        // (bad for justified text); total fit evens them out.
        let atoms = words(&[30.0, 30.0, 30.0, 10.0, 40.0, 40.0]);
        let p = Params::new(true, 100.0, 100.0);
        let lines = break_lines(&atoms, &p);
        let widths: Vec<f64> = lines.iter().map(|l| natural(&atoms, l.start, l.end, false).0).collect();
        assert!(lines.len() == 2, "{lines:?}");
        assert!(widths.iter().all(|w| *w <= 100.0 + 1e-9));
        assert_eq!(lines[0].end, 3);
    }

    #[test]
    fn forced_breaks_and_long_words() {
        let mut atoms = words(&[20.0, 200.0, 20.0, 20.0]);
        atoms[3].forced = 1;
        let lines = break_lines(&atoms, &Params::new(false, 100.0, 100.0));
        assert!(lines.iter().any(|l| l.start == 1 && l.end == 2), "the long word is a line of its own: {lines:?}");
        assert!(lines.iter().any(|l| l.start == 3), "a new line starts at the forced break: {lines:?}");
    }

    #[test]
    fn hyphenates_when_it_helps() {
        // "aaaa bbbbbb" where the second word can be split.
        let atoms = vec![
            Atom { width: 50.0, space: 0.0, ..Default::default() },
            Atom { width: 40.0, space: 5.0, hyphen: Some(3.0), ..Default::default() },
            Atom { width: 40.0, space: 0.0, ..Default::default() },
            Atom { width: 50.0, space: 5.0, ..Default::default() },
        ];
        let lines = break_lines(&atoms, &Params::new(true, 100.0, 100.0));
        assert_eq!(lines[0], LineBreak { start: 0, end: 2, hyphenated: true });
    }

    #[test]
    fn spreading() {
        let s = spread(3.0, 2, 10.0, 100.0, 90.0);
        assert!((s.word - 1.5).abs() < 1e-9 && s.letter == 0.0);
        // A very loose line also spaces its letters.
        let s = spread(10.0, 2, 10.0, 100.0, 90.0);
        assert!(s.word > 1.6 && s.letter > 0.0);
        let s = spread(-1.0, 2, 10.0, 100.0, 90.0);
        assert!((s.word + 0.5).abs() < 1e-9);
    }

    #[test]
    fn hyphen_points_of_words() {
        let en = hypher::Lang::from_iso(*b"en");
        let p = hyphen_points("hyphenation,", en);
        assert!(p.iter().all(|(i, h)| *h && *i >= 2 && *i <= 8), "{p:?}");
        assert!(!p.is_empty());
        assert!(hyphen_points("NASA", en).is_empty());
        assert_eq!(hyphen_points("well-known", en), vec![(5, false)]);
        assert_eq!(format!("{:?}", language_of("This paragraph is written in English, and the language of the text decides how its words are hyphenated.")), format!("{en:?}"));
    }
}
