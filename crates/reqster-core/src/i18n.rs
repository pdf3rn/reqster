//! Interface language.
//!
//! The source text of every user-facing message is English. Wrap it in
//! [`t!`](crate::t) and add the Spanish translation to `locales/es.txt`.
//! When no translation exists, the English text is shown.
//!
//! `locales/es.txt` holds pairs: an English line, the Spanish line, then a
//! blank line. A line break inside a message is written as `\n`.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Spanish,
}

impl Language {
    /// Code stored in the settings.
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Spanish => "es",
        }
    }

    /// Name of the language, written in that language.
    pub fn native_name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Spanish => "Español",
        }
    }

    pub fn from_code(code: &str) -> Option<Language> {
        let c = code.trim().to_ascii_lowercase();
        if c.starts_with("es") {
            Some(Language::Spanish)
        } else if c.starts_with("en") {
            Some(Language::English)
        } else {
            None
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_language(lang: Language) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn language() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::Spanish,
        _ => Language::English,
    }
}

/// Language of the operating system: Spanish when it says so, English otherwise.
pub fn system_language() -> Language {
    sys_locale::get_locale()
        .as_deref()
        .and_then(Language::from_code)
        .unwrap_or(Language::English)
}

/// Turns the setting ("" for automatic, "en" or "es") into a language.
pub fn resolve(setting: &str) -> Language {
    Language::from_code(setting).unwrap_or_else(system_language)
}

const ES_SOURCE: &str = include_str!("../locales/es.txt");

fn unescape(s: &str) -> String {
    s.replace("\\n", "\n")
}

/// Reads the pairs of `es.txt`. Returns the table and the problems found.
fn parse(src: &str) -> (HashMap<String, String>, Vec<String>) {
    let mut map = HashMap::new();
    let mut problems = Vec::new();
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim().is_empty() || lines[i].starts_with("#") {
            i += 1;
            continue;
        }
        let en = lines[i];
        match lines.get(i + 1) {
            Some(es) if !es.trim().is_empty() => {
                if map.insert(unescape(en), unescape(es)).is_some() {
                    problems.push(format!("repeated entry: {en}"));
                }
            }
            _ => problems.push(format!("missing translation for: {en}")),
        }
        i += 2;
    }
    (map, problems)
}

static SPANISH: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    parse(ES_SOURCE)
        .0
        .into_iter()
        .map(|(k, v)| (&*Box::leak(k.into_boxed_str()), &*Box::leak(v.into_boxed_str())))
        .collect()
});

/// Translates an English source text to the current language.
pub fn tr(en: &'static str) -> &'static str {
    match language() {
        Language::English => en,
        Language::Spanish => SPANISH.get(en).copied().unwrap_or(en),
    }
}

/// Like [`tr`] for text that is not a literal, such as a value from a table
/// that was built at compile time.
pub fn tr_str(en: &str) -> String {
    match language() {
        Language::English => en.to_string(),
        Language::Spanish => SPANISH.get(en).map(|s| s.to_string()).unwrap_or_else(|| en.to_string()),
    }
}

/// Replaces `{name}` with the given values. `{{` and `}}` stand for braces.
pub fn fill(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(pos) = rest.find(['{', '}']) {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        if tail.starts_with("{{") {
            out.push('{');
            rest = &tail[2..];
        } else if tail.starts_with("}}") {
            out.push('}');
            rest = &tail[2..];
        } else if tail.starts_with('{') {
            match tail.find('}') {
                Some(end) => {
                    let key = &tail[1..end];
                    match args.iter().find(|(k, _)| *k == key) {
                        Some((_, v)) => out.push_str(&v.to_string()),
                        None => out.push_str(&tail[..=end]),
                    }
                    rest = &tail[end + 1..];
                }
                None => {
                    out.push_str(tail);
                    rest = "";
                }
            }
        } else {
            out.push('}');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Translated text. With only a literal it gives a `&'static str`; with
/// named values after the literal (`n = count`) it fills in `{n}` and gives
/// a `String`.
#[macro_export]
macro_rules! t {
    ($s:literal) => {
        $crate::i18n::tr($s)
    };
    ($s:literal, $($k:ident = $v:expr),+ $(,)?) => {
        $crate::i18n::fill(
            $crate::i18n::tr($s),
            &[$((stringify!($k), &$v as &dyn ::std::fmt::Display)),+],
        )
    };
}

/// Marks a literal as translatable text without translating it yet, for
/// tables built at compile time. Translate it with [`tr`] when it is shown.
#[macro_export]
macro_rules! tk {
    ($s:literal) => {
        $s
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_values_and_braces() {
        let n = 3;
        assert_eq!(fill("{n} of {{x}}", &[("n", &n)]), "3 of {x}");
        assert_eq!(fill("no {k}", &[]), "no {k}");
    }

    #[test]
    fn spanish_table_is_well_formed() {
        let (_, problems) = parse(ES_SOURCE);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// Every text passed to `t!` in the source has a Spanish translation.
    #[test]
    fn every_text_has_a_spanish_translation() {
        let (map, _) = parse(ES_SOURCE);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut missing = Vec::new();
        for krate in ["reqster-core", "reqster-gpui", "reqster-cli"] {
            let mut stack = vec![root.join(krate).join("src")];
            while let Some(dir) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        let src = std::fs::read_to_string(&p).unwrap();
                        for key in literal_keys(&src) {
                            if !map.contains_key(&key) {
                                missing.push(format!("{}: {key}", p.file_name().unwrap().to_string_lossy()));
                            }
                        }
                    }
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "{} texts without translation:\n{}", missing.len(), missing.join("\n"));
    }

    /// The literal of every `t!`, `tk!` and `tr(` call, with Rust escapes resolved.
    fn literal_keys(src: &str) -> Vec<String> {
        let mut out = Vec::new();
        for marker in ["t!(\"", "tr(\"", "tk!(\""] {
            let mut rest = src;
            while let Some(pos) = rest.find(marker) {
                let before = &rest[..pos];
                rest = &rest[pos + marker.len()..];
                // `format!(` and `assert!(` end in `t!(`; `fn tr(` and similar do not count either.
                if before.ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let mut s = String::new();
                let mut chars = rest.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some('"') => s.push('"'),
                            Some('\\') => s.push('\\'),
                            Some('\'') => s.push('\''),
                            Some('\n') => {
                                // Line continuation: skip leading spaces.
                                let r = chars.as_str().trim_start();
                                chars = r.chars();
                            }
                            Some(o) => {
                                s.push('\\');
                                s.push(o);
                            }
                            None => break,
                        },
                        c => s.push(c),
                    }
                }
                out.push(s);
            }
        }
        out
    }
}
