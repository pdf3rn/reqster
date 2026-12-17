//! Bulk editing of key/value lists: one `key: value` line per pair, and
//! `// key: value` for disabled ones.

use crate::model::KeyValue;

/// What is shown instead of the value of a secret variable.
pub const HIDDEN: &str = "••••••";

/// Turns the list into text, one line per pair. Line breaks inside a value
/// are written as `\n`. Secret variables are shown as [`HIDDEN`]; they keep
/// their value when the text is read back.
pub fn to_text(kvs: &[KeyValue]) -> String {
    kvs.iter()
        .filter(|k| !(k.key.is_empty() && k.value.is_empty()))
        .map(|k| {
            let value = if k.secret && !k.value.is_empty() { HIDDEN.to_string() } else { k.value.replace('\n', "\\n") };
            let line = if value.is_empty() { format!("{}:", k.key) } else { format!("{}: {}", k.key, value) };
            if k.enabled { line } else { format!("// {line}") }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reads the text back. From `previous`, the description and whether the
/// variable is secret are kept, matched by name.
pub fn from_text(text: &str, previous: &[KeyValue]) -> Vec<KeyValue> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let mut line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let mut enabled = true;
        if let Some(rest) = line.strip_prefix("//") {
            enabled = false;
            line = rest.trim_start();
        }
        let (key, value) = match line.split_once(':') {
            Some((k, v)) => (k.trim(), v.trim_start()),
            None => (line, ""),
        };
        if key.is_empty() && value.is_empty() {
            continue;
        }
        let prev = previous.iter().find(|p| p.key == key);
        let value = match prev {
            Some(p) if p.secret && value == HIDDEN => p.value.clone(),
            _ => value.replace("\\n", "\n"),
        };
        out.push(KeyValue {
            enabled,
            key: key.to_string(),
            value,
            description: prev.map(|p| p.description.clone()).unwrap_or_default(),
            secret: prev.map(|p| p.secret).unwrap_or(false),
            sealed: prev.map(|p| p.sealed.clone()).unwrap_or_default(),
        });
    }
    out
}

/// Warnings about variable names that will not work as expected.
pub fn variable_warnings(kvs: &[KeyValue]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: Vec<(&str, usize)> = Vec::new();
    for k in kvs.iter().filter(|k| k.enabled) {
        if k.key.trim().is_empty() {
            if !k.value.is_empty() {
                out.push(crate::t!("A value has no variable name.").to_string());
            }
            continue;
        }
        if k.key.contains("{{") || k.key.contains("}}") {
            out.push(crate::t!("\"{key}\": write only the name, without braces.", key = k.key));
        } else if k.key != k.key.trim() {
            out.push(crate::t!("\"{key}\" has spaces at the start or the end.", key = k.key));
        }
        match seen.iter_mut().find(|(n, _)| *n == k.key) {
            Some((_, n)) => *n += 1,
            None => seen.push((&k.key, 1)),
        }
    }
    for (name, n) in seen.into_iter().filter(|(_, n)| *n > 1) {
        out.push(crate::t!("\"{name}\" appears {n} times; the last one is used.", name = name, n = n));
    }
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_keeps_secret_and_disabled() {
        let mut token = KeyValue::new("token", "abc");
        token.secret = true;
        let mut off = KeyValue::new("debug", "1");
        off.enabled = false;
        let list = vec![KeyValue::new("base_url", "https://x.com:8443/api"), token, off, KeyValue::new("multi", "a\nb")];
        let text = to_text(&list);
        assert_eq!(text, "base_url: https://x.com:8443/api\ntoken: ••••••\n// debug: 1\nmulti: a\\nb");
        let back = from_text(&format!("{text}\n\n  new  :  value\nalone"), &list);
        assert_eq!(&back[..4], &list[..]);
        assert_eq!((back[4].key.as_str(), back[4].value.as_str()), ("new", "value"));
        assert_eq!((back[5].key.as_str(), back[5].value.as_str()), ("alone", ""));
    }

    #[test]
    fn warns_about_names() {
        let w = variable_warnings(&[
            KeyValue::new("a", "1"),
            KeyValue::new("a", "2"),
            KeyValue::new("{{b}}", "x"),
            KeyValue::new(" c", "x"),
            KeyValue::new("", "orphan"),
        ]);
        assert_eq!(w.len(), 4, "{w:?}");
        assert!(w.iter().any(|m| m.contains("\"a\" appears 2 times")));
    }
}
