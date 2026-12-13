//! Replaces `{{name}}` variables with this priority order:
//! environment > collection > globals. Also dynamic variables like
//! `{{$guid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}` and `{{$randomInt}}`.

use std::collections::HashMap;

use crate::model::{KeyValue, Workspace};

#[derive(Clone, Debug, Default)]
pub struct VarScope {
    vars: HashMap<String, String>,
}

impl VarScope {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a layer. Later layers override earlier ones, so they have to be
    /// added from lowest to highest priority.
    pub fn layer(mut self, kvs: &[KeyValue]) -> Self {
        for kv in kvs.iter().filter(|k| k.enabled && !k.key.is_empty()) {
            self.vars.insert(kv.key.clone(), kv.value.clone());
        }
        self
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.vars.insert(key.into(), value.into());
    }

    /// Defined variables, sorted by name.
    pub fn iter(&self) -> Vec<(&str, &str)> {
        let mut v: Vec<(&str, &str)> = self.vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        v.sort();
        v
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(|s| s.as_str())
    }

    /// Adds the local vault's secrets as `vault:name`.
    pub fn with_vault(mut self) -> Self {
        for (k, v) in crate::vault::variables() {
            self.vars.insert(k, v);
        }
        self
    }

    /// Scope for a request: vault, globals < collection < active environment.
    pub fn for_request(ws: &Workspace, collection: Option<uuid::Uuid>) -> Self {
        let mut s = VarScope::new().with_vault().layer(&ws.globals);
        if let Some(c) = collection.and_then(|id| ws.collection(id)) {
            s = s.layer(&c.variables);
        }
        if let Some(env) = ws.active_env() {
            s = s.layer(&env.variables);
        }
        s
    }

    /// Replaces `{{var}}`. Undefined variables are left as they are.
    /// Resolves variables that themselves contain variables (up to 10 levels).
    pub fn resolve(&self, input: &str) -> String {
        let mut cur = input.to_string();
        for _ in 0..10 {
            let next = self.resolve_once(&cur);
            if next == cur {
                break;
            }
            cur = next;
        }
        cur
    }

    fn resolve_once(&self, input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut rest = input;
        while let Some(start) = rest.find("{{") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            match after.find("}}") {
                Some(end) => {
                    let name = after[..end].trim();
                    match self.lookup(name) {
                        Some(v) => out.push_str(&v),
                        None => {
                            out.push_str("{{");
                            out.push_str(&after[..end]);
                            out.push_str("}}");
                        }
                    }
                    rest = &after[end + 2..];
                }
                None => {
                    out.push_str(&rest[start..]);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }

    /// Whether `name` has a value that is not empty (dynamic ones count).
    pub fn has_value(&self, name: &str) -> bool {
        self.lookup(name).is_some_and(|v| !v.is_empty())
    }

    fn lookup(&self, name: &str) -> Option<String> {
        if let Some(v) = self.vars.get(name) {
            return Some(v.clone());
        }
        dynamic(name)
    }

    /// `{{...}}` names that are still unresolved in a text.
    pub fn unresolved(&self, input: &str) -> Vec<String> {
        let resolved = self.resolve(input);
        let mut out = Vec::new();
        let mut rest = resolved.as_str();
        while let Some(start) = rest.find("{{") {
            let after = &rest[start + 2..];
            match after.find("}}") {
                Some(end) => {
                    let n = after[..end].trim().to_string();
                    if !out.contains(&n) {
                        out.push(n);
                    }
                    rest = &after[end + 2..];
                }
                None => break,
            }
        }
        out
    }
}

/// `{{...}}` names that appear in a text, without resolving anything.
pub fn names_in(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let n = after[..end].trim().to_string();
                if !n.is_empty() && !out.contains(&n) {
                    out.push(n);
                }
                rest = &after[end + 2..];
            }
            None => break,
        }
    }
    out
}

/// Where a suggested variable comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarOrigin {
    Environment,
    Collection,
    Global,
    Vault,
    Dynamic,
}

impl VarOrigin {
    pub fn label(self) -> &'static str {
        match self {
            VarOrigin::Environment => crate::t!("environment"),
            VarOrigin::Collection => crate::t!("collection"),
            VarOrigin::Global => crate::t!("global"),
            VarOrigin::Vault => crate::t!("vault"),
            VarOrigin::Dynamic => crate::t!("dynamic"),
        }
    }
}

/// One entry of the `{{` autocomplete list.
#[derive(Clone, Debug)]
pub struct VarSuggestion {
    pub name: String,
    /// Value to show. Secret values come already masked.
    pub preview: String,
    pub origin: VarOrigin,
}

/// Dynamic variables with a short description.
pub const DYNAMIC_VARS: &[(&str, &str)] = &[
    ("$guid", crate::tk!("random UUID")),
    ("$randomUUID", crate::tk!("random UUID")),
    ("$timestamp", crate::tk!("Unix time in seconds")),
    ("$isoTimestamp", crate::tk!("current date and time, ISO 8601")),
    ("$randomInt", crate::tk!("random number from 0 to 1000")),
    ("$randomBoolean", crate::tk!("true or false at random")),
];

/// Every variable a request can use, the one that wins first when a name
/// is defined in several places. Sorted by name, dynamic ones last.
pub fn suggestions(ws: &Workspace, collection: Option<uuid::Uuid>) -> Vec<VarSuggestion> {
    let mut out: Vec<VarSuggestion> = Vec::new();
    let mut push = |kvs: &[KeyValue], origin: VarOrigin| {
        for kv in kvs.iter().filter(|k| k.enabled && !k.key.is_empty()) {
            if out.iter().any(|s| s.name == kv.key) {
                continue;
            }
            let preview = if kv.secret {
                "\u{2022}".repeat(8)
            } else {
                kv.value.clone()
            };
            out.push(VarSuggestion { name: kv.key.clone(), preview, origin });
        }
    };
    if let Some(env) = ws.active_env() {
        push(&env.variables, VarOrigin::Environment);
    }
    if let Some(c) = collection.and_then(|id| ws.collection(id)) {
        push(&c.variables, VarOrigin::Collection);
    }
    push(&ws.globals, VarOrigin::Global);
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    for (name, _) in crate::vault::variables() {
        out.push(VarSuggestion { name, preview: "\u{2022}".repeat(8), origin: VarOrigin::Vault });
    }
    for (name, desc) in DYNAMIC_VARS {
        out.push(VarSuggestion {
            name: name.to_string(),
            preview: crate::i18n::tr(desc).to_string(),
            origin: VarOrigin::Dynamic,
        });
    }
    out
}

/// If the text before `cursor` ends inside an unclosed `{{`, returns the
/// byte offset where `{{` starts and the partial name typed after it.
pub fn open_var_at(text: &str, cursor: usize) -> Option<(usize, &str)> {
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let before = &text[..cursor];
    let start = before.rfind("{{")?;
    let partial = &before[start + 2..];
    if partial.contains("}}") || partial.contains('{') || partial.contains('}') {
        return None;
    }
    if partial.chars().any(|c| c.is_whitespace() || c == '"' || c == '/' || c == '?' || c == '&') {
        return None;
    }
    Some((start, partial))
}

/// Filters suggestions by a partial name: prefix matches first, then
/// names that contain it, both ignoring case.
pub fn filter_suggestions<'a>(all: &'a [VarSuggestion], partial: &str) -> Vec<&'a VarSuggestion> {
    let p = partial.to_lowercase();
    let mut first: Vec<&VarSuggestion> = Vec::new();
    let mut rest: Vec<&VarSuggestion> = Vec::new();
    for s in all {
        let n = s.name.to_lowercase();
        if n.starts_with(&p) {
            first.push(s);
        } else if n.contains(&p) {
            rest.push(s);
        }
    }
    first.extend(rest);
    first
}

fn dynamic(name: &str) -> Option<String> {
    let now = chrono::Utc::now();
    Some(match name {
        "$guid" | "$randomUUID" => uuid::Uuid::new_v4().to_string(),
        "$timestamp" => now.timestamp().to_string(),
        "$isoTimestamp" => now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "$randomInt" => (uuid::Uuid::new_v4().as_u128() % 1001).to_string(),
        "$randomBoolean" => (uuid::Uuid::new_v4().as_u128() % 2 == 0).to_string(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_var_detection() {
        assert_eq!(open_var_at("https://{{ba", 12), Some((8, "ba")));
        assert_eq!(open_var_at("{{", 2), Some((0, "")));
        assert_eq!(open_var_at("{{a}}/x", 7), None);
        assert_eq!(open_var_at("{{a}}/{{b", 9), Some((6, "b")));
        assert_eq!(open_var_at("{{a b", 5), None);
    }

    #[test]
    fn suggestions_mask_secrets_and_keep_priority() {
        let mut ws = Workspace::default();
        ws.globals.push(KeyValue { enabled: true, key: "host".into(), value: "g".into(), description: String::new(), secret: false });
        ws.globals.push(KeyValue { enabled: true, key: "token".into(), value: "abc".into(), description: String::new(), secret: true });
        let all = suggestions(&ws, None);
        let host = all.iter().find(|s| s.name == "host").unwrap();
        assert_eq!(host.origin, VarOrigin::Global);
        let tok = all.iter().find(|s| s.name == "token").unwrap();
        assert!(!tok.preview.contains("abc"));
        let f = filter_suggestions(&all, "TO");
        assert_eq!(f[0].name, "token");
        assert!(all.iter().any(|s| s.name == "$guid"));
    }

    #[test]
    fn priority_and_nesting() {
        let s = VarScope::new()
            .layer(&[KeyValue::new("host", "global.io"), KeyValue::new("v", "1")])
            .layer(&[KeyValue::new("host", "env.io"), KeyValue::new("base", "https://{{host}}/v{{v}}")]);
        assert_eq!(s.resolve("{{base}}/users"), "https://env.io/v1/users");
        assert_eq!(s.resolve("{{nope}}"), "{{nope}}");
        assert_eq!(s.unresolved("{{base}}/{{nope}}"), vec!["nope".to_string()]);
        assert_eq!(s.resolve("{{$guid}}").len(), 36);
    }
}
