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

/// The letters and digits of `text`, case folded as [`super::find_in`]
/// folds them.
fn skeleton(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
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

    /// Whether a page whose plain text (as PDFium reads it) is `page_text`
    /// can hold a match, so that pages that cannot are not analysed. Only
    /// letters and digits are compared, case folded, so text the analysis
    /// joins differently (lines, hyphens, spaces) is still found; queries
    /// in Arabic script, whose letters the analysis may reorder, and
    /// regular expressions always say yes.
    pub fn may_match(&self, page_text: &str) -> bool {
        let Finder::Literal(q, _) = self else { return true };
        let key = skeleton(q);
        if key.is_empty() || key.chars().any(|c| matches!(c as u32, 0x600..=0x6ff | 0x750..=0x77f | 0x8a0..=0x8ff | 0xfb50..=0xfdff | 0xfe70..=0xfeff)) {
            return true;
        }
        skeleton(page_text).contains(&key)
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

/// The user's own words, one per line, added with "Add to dictionary":
/// `$XDG_CONFIG_HOME/pdf2word/words.txt` (Linux), `%APPDATA%\pdf2word\words.txt`
/// (Windows), `~/Library/Application Support/pdf2word/words.txt` (macOS), or
/// `PDF2WORD_PERSONAL_WORDS`.
pub fn personal_words_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("PDF2WORD_PERSONAL_WORDS") {
        return Some(PathBuf::from(p));
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }?;
    Some(base.join("pdf2word").join("words.txt"))
}

fn personal_words() -> Vec<String> {
    personal_words_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// A spell checker for text being typed: dictionaries are loaded once per
/// language and kept, with the user's own words and the words ignored in
/// this session.
pub struct Speller {
    installed: Vec<(String, PathBuf)>,
    dicts: HashMap<String, Option<spellbook::Dictionary>>,
    ignored: std::collections::HashSet<String>,
    personal: Vec<String>,
}

impl Default for Speller {
    fn default() -> Self {
        Self::new()
    }
}

impl Speller {
    pub fn new() -> Speller {
        Speller { installed: dictionaries(), dicts: HashMap::new(), ignored: Default::default(), personal: personal_words() }
    }

    /// The language to check a text in: detected when it is long enough to
    /// tell, else `fallback` (or English).
    pub fn language_of(text: &str, fallback: Option<&str>) -> String {
        (text.chars().count() >= 40)
            .then(|| super::typeset::iso_language_of(text).map(|c| String::from_utf8_lossy(c).into_owned()))
            .flatten()
            .or_else(|| fallback.map(str::to_string))
            .unwrap_or_else(|| "en".into())
    }

    fn dict(&mut self, lang: &str) -> Option<&spellbook::Dictionary> {
        let installed = &self.installed;
        let personal = &self.personal;
        self.dicts
            .entry(lang.to_string())
            .or_insert_with(|| {
                let dic = dictionary_for(lang, installed)?;
                let aff = std::fs::read_to_string(dic.with_extension("aff")).ok()?;
                let dic = std::fs::read_to_string(&dic).ok()?;
                let mut d = spellbook::Dictionary::new(&aff, &dic).ok()?;
                for w in personal {
                    let _ = d.add(w);
                }
                Some(d)
            })
            .as_ref()
    }

    /// Whether a dictionary is installed for the language.
    pub fn has_dictionary(&mut self, lang: &str) -> bool {
        self.dict(lang).is_some()
    }

    fn known(&mut self, lang: &str, w: &str) -> bool {
        let lower = w.to_lowercase();
        if self.ignored.contains(&lower) {
            return true;
        }
        let plain = w.replace('’', "'");
        self.dict(lang).is_none_or(|d| d.check(&plain))
    }

    /// The words of `text` the dictionary does not know, as char ranges.
    /// `skip(start, end)` can exempt more words (parts of formulas).
    pub fn unknown_words_with(&mut self, text: &str, lang: &str, mut skip: impl FnMut(usize, usize) -> bool) -> Vec<(usize, usize)> {
        let chars: Vec<char> = text.chars().collect();
        let mut out = Vec::new();
        for (s, e, w) in words(text) {
            if skip_word(&w, &chars, s, e) || skip(s, e) {
                continue;
            }
            if !self.known(lang, &w) {
                out.push((s, e));
            }
        }
        out
    }

    /// The words of `text` the dictionary does not know, as char ranges.
    pub fn unknown_words(&mut self, text: &str, lang: &str) -> Vec<(usize, usize)> {
        self.unknown_words_with(text, lang, |_, _| false)
    }

    /// Up to eight words the dictionary suggests instead of `word`.
    pub fn suggest(&mut self, word: &str, lang: &str) -> Vec<String> {
        let word = word.replace('’', "'");
        let Some(d) = self.dict(lang) else { return Vec::new() };
        // Two letters typed the wrong way round ("teh", "reveiw") is the
        // commonest slip: those words come first.
        let chars: Vec<char> = word.chars().collect();
        let mut out: Vec<String> = Vec::new();
        // The first letter is usually right: swaps after it come first.
        for i in (1..chars.len().saturating_sub(1)).chain(0..1.min(chars.len().saturating_sub(1))) {
            if chars[i] == chars[i + 1] {
                continue;
            }
            let mut c = chars.clone();
            c.swap(i, i + 1);
            // Keep a capital first letter at the front.
            if i == 0 && c[1].is_uppercase() && c[0].is_lowercase() {
                c[0] = c[0].to_uppercase().next().unwrap_or(c[0]);
                c[1] = c[1].to_lowercase().next().unwrap_or(c[1]);
            }
            let w: String = c.into_iter().collect();
            if !out.contains(&w) && d.check(&w) {
                out.push(w);
            }
        }
        let mut more = Vec::new();
        d.suggest(&word, &mut more);
        for w in more {
            if !out.contains(&w) {
                out.push(w);
            }
        }
        out.truncate(8);
        out
    }

    /// Stops flagging `word` in this session.
    pub fn ignore(&mut self, word: &str) {
        self.ignored.insert(word.to_lowercase());
    }

    /// Adds `word` to the user's word list (kept for later sessions) and to
    /// the loaded dictionaries.
    pub fn add_to_dictionary(&mut self, word: &str) -> anyhow::Result<()> {
        let word = word.trim();
        if word.is_empty() || word.contains(char::is_whitespace) {
            anyhow::bail!("not a single word: {word:?}");
        }
        if let Some(path) = personal_words_path() {
            if !self.personal.iter().any(|w| w == word) {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                use std::io::Write;
                let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
                writeln!(f, "{word}")?;
            }
        }
        self.personal.push(word.to_string());
        for d in self.dicts.values_mut().flatten() {
            let _ = d.add(word);
        }
        Ok(())
    }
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
    // Chinese, Japanese and Korean are written without spaces between
    // words: a run of them is not a word a dictionary could check.
    if w.chars().any(super::objects::is_cjk) {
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
    let mut speller = Speller::new();
    for w in ignore {
        speller.ignore(w);
    }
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
    let doc_lang = Speller::language_of(&sample, None);
    let mut cache: HashMap<(String, String), Vec<String>> = HashMap::new();
    for (page, a) in &pages {
        for (pi, para) in a.paras.iter().enumerate() {
            let lang = Speller::language_of(&para.text, Some(&doc_lang));
            if !speller.has_dictionary(&lang) {
                if !out.missing_dictionaries.contains(&lang) {
                    out.missing_dictionaries.push(lang.clone());
                }
                continue;
            }
            let chars: Vec<char> = para.text.chars().collect();
            for (s, e) in speller.unknown_words_with(&para.text, &lang, |s, e| touches_script(a, &para.src, s, e)) {
                let w: String = chars[s..e].iter().collect();
                let suggestions = cache.entry((lang.clone(), w.clone())).or_insert_with(|| speller.suggest(&w, &lang)).clone();
                let b = s.saturating_sub(30);
                let ee = (e + 30).min(chars.len());
                out.misspellings.push(Misspelling {
                    found: Match {
                        page: *page,
                        paragraph: pi,
                        start: s,
                        end: e,
                        before: chars[b..s].iter().collect(),
                        found: w,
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
    fn pages_are_skipped_only_when_they_cannot_match() {
        let f = Finder::new("Geo-metrie", FindOptions::default()).unwrap();
        assert!(f.may_match("Die GEOME-\ntrie und Topologie"));
        assert!(!f.may_match("Die Topologie"));
        // Regular expressions and Arabic are always looked at.
        assert!(Finder::new("G.o", FindOptions { regex: true, ..Default::default() }).unwrap().may_match("xyz"));
        assert!(Finder::new("للانتقال", FindOptions::default()).unwrap().may_match("abc"));
        assert!(Finder::new("", FindOptions::default()).unwrap().may_match("abc"));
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
        // A run of Japanese is not checked as a word.
        let text = "春になると桜が咲く";
        let chars: Vec<char> = text.chars().collect();
        assert!(words(text).iter().all(|(s, e, w)| skip_word(w, &chars, *s, *e)));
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
