//! Finding text: literal or regular-expression search, search by the look
//! of the text (font, bold, italic, size, colour), and spell checking with
//! Hunspell dictionaries.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::anyhow;

use super::objects::{run_char_map, PObj, Src};
use super::{Analysis, FindOptions, Match};

/// What found text has to look like (`None`: anything).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleFilter {
    /// Part of the font's name (case ignored), e.g. "Times" or "Bold".
    pub font: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    /// Font size range in points, as shown.
    pub min_size: Option<f32>,
    pub max_size: Option<f32>,
    /// Colour (each channel within 24 of it).
    pub color: Option<[u8; 3]>,
}

impl StyleFilter {
    pub fn is_empty(&self) -> bool {
        *self == StyleFilter::default()
    }

    pub(crate) fn accepts(&self, o: &PObj) -> bool {
        if let Some(f) = &self.font {
            let name = super::fonts::strip_subset(&o.font).to_lowercase();
            let family = crate::fonts::analyse_font_name(&o.font).family.to_lowercase();
            let f = f.to_lowercase();
            if !name.contains(&f) && !family.contains(&f) {
                return false;
            }
        }
        if self.bold.is_some_and(|b| b != (o.bold_flag || o.fill_stroke)) {
            return false;
        }
        if self.italic.is_some_and(|i| i != (o.italic_flag || o.skewed())) {
            return false;
        }
        if self.min_size.is_some_and(|m| o.size < m - 0.05) || self.max_size.is_some_and(|m| o.size > m + 0.05) {
            return false;
        }
        if let Some(c) = self.color {
            if c.iter().zip(o.color).any(|(a, b)| (*a as i32 - b as i32).abs() > 24) {
                return false;
            }
        }
        true
    }
}

/// A compiled query.
pub(crate) enum Finder {
    Literal(String, FindOptions),
    Regex(regex::Regex),
    /// No text: any text of the looked-for style.
    Style,
}

impl Finder {
    pub fn new(query: &str, opts: FindOptions) -> anyhow::Result<Finder> {
        if query.is_empty() {
            return Ok(Finder::Style);
        }
        if !opts.regex {
            return Ok(Finder::Literal(query.to_string(), opts));
        }
        let pattern = if opts.whole_word { format!(r"\b(?:{query})\b") } else { query.to_string() };
        let re = regex::RegexBuilder::new(&pattern).case_insensitive(!opts.match_case).build().map_err(|e| anyhow!("invalid regular expression: {e}"))?;
        Ok(Finder::Regex(re))
    }

    /// Matches in `text`: char offsets and, for regular expressions, the
    /// text of each group (group 0 is the whole match).
    pub fn find(&self, text: &str) -> Vec<(usize, usize, Vec<String>)> {
        match self {
            Finder::Literal(q, opts) => super::find_in(text, q, *opts).into_iter().map(|(s, e)| (s, e, Vec::new())).collect(),
            Finder::Regex(re) => {
                // Byte offset → char offset.
                let mut char_at = vec![0usize; text.len() + 1];
                let mut n = 0;
                for (b, _) in text.char_indices() {
                    char_at[b] = n;
                    n += 1;
                }
                char_at[text.len()] = n;
                re.captures_iter(text)
                    .filter_map(|c| {
                        let m = c.get(0)?;
                        if m.is_empty() {
                            return None;
                        }
                        let groups = c.iter().map(|g| g.map(|g| g.as_str().to_string()).unwrap_or_default()).collect();
                        Some((char_at[m.start()], char_at[m.end()], groups))
                    })
                    .collect()
            }
            Finder::Style => Vec::new(),
        }
    }
}

/// Expands `$1`, `${1}` and `$$` in a replacement with a match's groups.
pub(crate) fn expand(replacement: &str, groups: &[String]) -> String {
    if groups.is_empty() || !replacement.contains('$') {
        return replacement.to_string();
    }
    let chars: Vec<char> = replacement.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            if chars[i + 1] == '$' {
                out.push('$');
                i += 2;
                continue;
            }
            let (digits, skip) = if chars[i + 1] == '{' {
                let close = chars[i + 2..].iter().position(|c| *c == '}').map(|p| p + i + 2);
                match close {
                    Some(c) => (chars[i + 2..c].iter().collect::<String>(), c + 1 - i),
                    None => (String::new(), 0),
                }
            } else {
                let d: String = chars[i + 1..].iter().take_while(|c| c.is_ascii_digit()).collect();
                let len = d.chars().count();
                (d, len + 1)
            };
            if let Ok(k) = digits.parse::<usize>() {
                out.push_str(groups.get(k).map(String::as_str).unwrap_or(""));
                i += skip;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Whether each character of a paragraph is of the filter's style
/// (`None` for spaces joining lines and runs).
pub(crate) fn char_styles(a: &Analysis, src: &[Src], filter: &StyleFilter) -> Vec<Option<bool>> {
    let mut maps: HashMap<usize, Vec<Option<(usize, usize)>>> = HashMap::new();
    src.iter()
        .map(|s| match s {
            Src::Run(r, i) => {
                let map = maps.entry(*r).or_insert_with(|| run_char_map(&a.po.objs, &a.runs[*r]));
                let k = map.get(*i).copied().flatten().map(|(k, _)| k).unwrap_or(a.runs[*r][0]);
                Some(filter.accepts(&a.po.objs[k]))
            }
            Src::Join => None,
        })
        .collect()
}

/// Stretches of text of the filter's style: (start, end) char offsets.
pub(crate) fn style_spans(text: &str, styles: &[Option<bool>]) -> Vec<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let n = chars.len().min(styles.len());
    for i in 0..=n {
        let inside = i < n && styles[i] != Some(false);
        match (inside, start) {
            (true, None) if styles[i] == Some(true) => start = Some(i),
            (false, Some(s)) => {
                // Without the spaces at either end.
                let mut b = s;
                let mut e = i;
                while b < e && chars[b].is_whitespace() {
                    b += 1;
                }
                while e > b && chars[e - 1].is_whitespace() {
                    e -= 1;
                }
                if b < e {
                    out.push((b, e));
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// A word the dictionary does not know.
#[derive(Clone, Debug)]
pub struct Misspelling {
    /// Where it is (replace it with [`super::replace_matches`]).
    pub found: Match,
    /// Words the dictionary suggests instead, best first.
    pub suggestions: Vec<String>,
}

/// The result of a spell check.
#[derive(Clone, Debug, Default)]
pub struct SpellCheck {
    pub misspellings: Vec<Misspelling>,
    /// Languages of text that was not checked: no dictionary is installed.
    pub missing_dictionaries: Vec<String>,
}

/// Folders searched for Hunspell dictionaries (`xx_YY.aff` + `xx_YY.dic`).
fn dictionary_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PDF2WORD_DICTIONARIES").map(|v| std::env::split_paths(&v).collect()).unwrap_or_default();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            dirs.push(d.join("dictionaries"));
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/share/hunspell"));
        dirs.push(home.join("Library/Spelling"));
    }
    for d in ["/usr/share/hunspell", "/usr/local/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts", "/Library/Spelling", "/opt/homebrew/share/hunspell"] {
        dirs.push(PathBuf::from(d));
    }
    dirs
}

/// Installed dictionaries: (name such as "en_US", .dic file).
pub fn dictionaries() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for d in dictionary_dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut found: Vec<(String, PathBuf)> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "dic") && p.with_extension("aff").exists())
            .filter_map(|p| Some((p.file_stem()?.to_string_lossy().into_owned(), p)))
            .filter(|(n, _)| !n.starts_with("hyph"))
            .collect();
        found.sort();
        for f in found {
            if !out.iter().any(|(n, _)| *n == f.0) {
                out.push(f);
            }
        }
    }
    out
}

/// The dictionary for a language (ISO 639-1), preferring the usual region.
fn dictionary_for(lang: &str, installed: &[(String, PathBuf)]) -> Option<PathBuf> {
    let preferred = match lang {
        "en" => "en_US",
        "pt" => "pt_BR",
        "de" => "de_DE",
        "fr" => "fr_FR",
        "es" => "es_ES",
        _ => "",
    };
    installed
        .iter()
        .find(|(n, _)| n == preferred)
        .or_else(|| installed.iter().find(|(n, _)| n == lang))
        .or_else(|| installed.iter().find(|(n, _)| n.split(['_', '-']).next() == Some(lang)))
        .map(|(_, p)| p.clone())
}

/// Words of a text: (char start, char end, word). Letters, with apostrophes
/// inside words; hyphenated words are checked part by part.
fn words(text: &str) -> Vec<(usize, usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_alphabetic() {
            i += 1;
            continue;
        }
        let s = i;
        while i < chars.len() && (chars[i].is_alphanumeric() || (matches!(chars[i], '\'' | '’') && i + 1 < chars.len() && chars[i + 1].is_alphabetic() && i > s)) {
            i += 1;
        }
        out.push((s, i, chars[s..i].iter().collect()));
    }
    out
}

/// Words not worth checking: with digits, abbreviations in capitals,
/// mixed case (names of things), single letters, parts of addresses.
fn skip_word(w: &str, text: &[char], s: usize, e: usize) -> bool {
    let letters = w.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 2 || w.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    if w.chars().skip(1).any(|c| c.is_uppercase()) {
        return true;
    }
    // E-mail and web addresses, paths and file names: the whole chunk
    // between spaces gives them away.
    let mut b = s;
    while b > 0 && !text[b - 1].is_whitespace() {
        b -= 1;
    }
    let mut f = e;
    while f < text.len() && !text[f].is_whitespace() {
        f += 1;
    }
    let chunk: String = text[b..f].iter().collect();
    let inner_dot = chunk.char_indices().any(|(i, c)| c == '.' && chunk[i + 1..].chars().next().is_some_and(char::is_alphanumeric) && i > 0);
    chunk.contains(['@', '/', '\\', '_']) || inner_dot
}

/// Whether the word at `s..e` of a paragraph ends (or starts) its run right
/// against a raised or lowered run on the page, like "mc" in E = mc² or
/// "H" in H₂O: part of a formula, not a word.
fn touches_script(a: &super::Analysis, src: &[super::objects::Src], s: usize, e: usize) -> bool {
    use super::objects::Src;
    let script = |r: usize, other: usize, after: bool| {
        let (g, o) = (&a.geoms[r], &a.geoms[other]);
        if other == r || !g.horizontal || !o.horizontal || a.texts[other].trim().is_empty() {
            return false;
        }
        let gap = if after {
            o.left - g.right
        } else {
            g.left - o.right
        };
        let size = g.size.max(1.0);
        let near = gap > -0.15 * size && gap < 0.35 * size;
        let overlaps = o.top < g.bottom && o.bottom > g.top;
        let shifted = o.size < 0.85 * g.size || (o.baseline - g.baseline).abs() > 0.15 * size;
        near && overlaps && shifted
    };
    let end_of_run = match src.get(e.wrapping_sub(1)) {
        Some(Src::Run(r, i)) if *i + 1 == a.texts[*r].chars().count() => Some(*r),
        _ => None,
    };
    let start_of_run = match src.get(s) {
        Some(Src::Run(r, 0)) => Some(*r),
        _ => None,
    };
    (0..a.geoms.len()).any(|o| {
        end_of_run.is_some_and(|r| script(r, o, true))
            || start_of_run.is_some_and(|r| script(r, o, false))
    })
}

/// Checks the spelling of the document (or one page, 0-based) against the
/// installed Hunspell dictionaries for the language of each paragraph.
/// Words in `ignore` (case ignored) are accepted.
pub fn spell_check(input: &Path, password: Option<&str>, page: Option<usize>, ignore: &[String], pdfium_path: Option<&Path>) -> anyhow::Result<SpellCheck> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let document = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let installed = dictionaries();
    let ignore: std::collections::HashSet<String> = ignore.iter().map(|w| w.to_lowercase()).collect();
    let mut dicts: HashMap<String, Option<spellbook::Dictionary>> = HashMap::new();
    let mut out = SpellCheck::default();
    let mut pages: Vec<(usize, super::Analysis)> = Vec::new();
    for (i, p) in document.pages().iter().enumerate() {
        if page.is_some_and(|q| q != i) {
            continue;
        }
        pages.push((i, super::analyse(&p)?));
    }
    // The document's language, for paragraphs too short to tell.
    let sample: String = pages.iter().flat_map(|(_, a)| a.paras.iter().map(|p| p.text.as_str())).take(200).collect::<Vec<_>>().join(" ");
    let doc_lang = super::typeset::iso_language_of(&sample).map(|c| String::from_utf8_lossy(c).into_owned()).unwrap_or_else(|| "en".into());
    let mut cache: HashMap<(String, String), Option<Vec<String>>> = HashMap::new();
    for (page, a) in &pages {
        for (pi, para) in a.paras.iter().enumerate() {
            let lang = if para.text.chars().count() >= 40 { super::typeset::iso_language_of(&para.text).map(|c| String::from_utf8_lossy(c).into_owned()) } else { None }.unwrap_or_else(|| doc_lang.clone());
            let dict = dicts.entry(lang.clone()).or_insert_with(|| {
                let dic = dictionary_for(&lang, &installed)?;
                let aff = std::fs::read_to_string(dic.with_extension("aff")).ok()?;
                let dic = std::fs::read_to_string(&dic).ok()?;
                spellbook::Dictionary::new(&aff, &dic).ok()
            });
            let Some(dict) = dict.as_ref() else {
                if !out.missing_dictionaries.contains(&lang) {
                    out.missing_dictionaries.push(lang.clone());
                }
                continue;
            };
            let chars: Vec<char> = para.text.chars().collect();
            for (s, e, w) in words(&para.text) {
                if skip_word(&w, &chars, s, e)
                    || ignore.contains(&w.to_lowercase())
                    || touches_script(a, &para.src, s, e)
                {
                    continue;
                }
                let w_plain = w.replace('’', "'");
                let verdict = cache.entry((lang.clone(), w_plain.clone())).or_insert_with(|| {
                    if dict.check(&w_plain) {
                        return None;
                    }
                    let mut sugg = Vec::new();
                    dict.suggest(&w_plain, &mut sugg);
                    sugg.truncate(8);
                    Some(sugg)
                });
                let Some(suggestions) = verdict.clone() else { continue };
                let b = s.saturating_sub(30);
                let ee = (e + 30).min(chars.len());
                out.misspellings.push(Misspelling {
                    found: Match {
                        page: *page,
                        paragraph: pi,
                        start: s,
                        end: e,
                        before: chars[b..s].iter().collect(),
                        found: w.clone(),
                        after: chars[e..ee].iter().collect(),
                        captures: Vec::new(),
                    },
                    suggestions,
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacements_use_groups() {
        let g = vec!["2024-05".to_string(), "2024".into(), "05".into()];
        assert_eq!(expand("$2/$1", &g), "05/2024");
        assert_eq!(expand("${2}x$$", &g), "05x$");
        assert_eq!(expand("$9", &g), "");
        assert_eq!(expand("$1", &[]), "$1");
    }

    #[test]
    fn regex_offsets_are_chars() {
        let f = Finder::new(r"(\d+) €", FindOptions { regex: true, ..Default::default() }).unwrap();
        let m = f.find("Prix: 12 € et 7 €");
        assert_eq!(m.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), vec![(6, 10), (14, 17)]);
        assert_eq!(m[0].2[1], "12");
        assert!(Finder::new("(", FindOptions { regex: true, ..Default::default() }).is_err());
        let w = Finder::new("cat", FindOptions { regex: true, whole_word: true, ..Default::default() }).unwrap();
        assert_eq!(w.find("Cat concat cat").len(), 2);
    }

    #[test]
    fn spans_of_a_style() {
        let text = "ab cd ef";
        let st = [Some(false), Some(false), None, Some(true), Some(true), None, Some(true), Some(false)];
        assert_eq!(style_spans(text, &st), vec![(3, 7)]);
    }

    #[test]
    fn words_and_skips() {
        let text = "Don’t e-mail x@y.com about iPhone 3G or NASA, recieve";
        let w: Vec<String> = words(text).into_iter().map(|w| w.2).collect();
        assert!(w.contains(&"Don’t".to_string()) && w.contains(&"recieve".to_string()));
        let chars: Vec<char> = text.chars().collect();
        let skipped: Vec<String> = words(text).into_iter().filter(|(s, e, w)| skip_word(w, &chars, *s, *e)).map(|w| w.2).collect();
        for s in ["iPhone", "NASA", "y", "com"] {
            assert!(skipped.iter().any(|x| x == s), "{s} not skipped: {skipped:?}");
        }
        assert!(!skipped.iter().any(|x| x == "recieve"));
    }

    #[test]
    fn english_dictionary() {
        let installed = dictionaries();
        let Some(dic) = dictionary_for("en", &installed) else { return };
        let aff = std::fs::read_to_string(dic.with_extension("aff")).unwrap();
        let d = spellbook::Dictionary::new(&aff, &std::fs::read_to_string(&dic).unwrap()).unwrap();
        assert!(d.check("receive") && !d.check("recieve"));
        let mut s = Vec::new();
        d.suggest("recieve", &mut s);
        assert!(s.iter().any(|x| x == "receive"), "{s:?}");
    }
}
