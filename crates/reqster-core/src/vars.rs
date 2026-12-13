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

    /// Scope for a request: globals < collection < active environment.
    pub fn for_request(ws: &Workspace, collection: Option<uuid::Uuid>) -> Self {
        let mut s = VarScope::new().layer(&ws.globals);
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
