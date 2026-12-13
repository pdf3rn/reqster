//! Tree view of a JSON value: the visible rows given which nodes are
//! collapsed, and an optional filter by key or value.

use std::collections::HashSet;

use serde_json::Value;

/// Type of a row's value, used to color it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
}

/// One visible row of the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub depth: usize,
    /// Object key or position in the list; empty at the root.
    pub label: String,
    /// The label is a list position (`0`, `1`…), not a key.
    pub index: bool,
    pub kind: Kind,
    /// Value already written for display (strings in quotes). For objects
    /// and lists, the number of items.
    pub preview: String,
    /// JSON Pointer (RFC 6901) to look up the value: `/users/0/name`.
    pub pointer: String,
    /// JavaScript access from the root: `users[0].name`.
    pub path: String,
    pub expandable: bool,
    pub expanded: bool,
    /// The key or the value matches the filter.
    pub hit: bool,
}

fn kind(v: &Value) -> Kind {
    match v {
        Value::Object(_) => Kind::Object,
        Value::Array(_) => Kind::Array,
        Value::String(_) => Kind::String,
        Value::Number(_) => Kind::Number,
        Value::Bool(_) => Kind::Bool,
        Value::Null => Kind::Null,
    }
}

fn preview(v: &Value) -> String {
    match v {
        Value::Object(m) => match m.len() {
            1 => crate::t!("1 field").into(),
            n => crate::t!("{n} fields", n = n),
        },
        Value::Array(a) => match a.len() {
            1 => crate::t!("1 item").into(),
            n => crate::t!("{n} items", n = n),
        },
        Value::String(s) => {
            let mut out = serde_json::to_string(s).unwrap_or_default();
            if out.chars().count() > 500 {
                out = out.chars().take(500).collect::<String>() + "…\"";
            }
            out
        }
        other => other.to_string(),
    }
}

fn is_ident(k: &str) -> bool {
    let mut chars = k.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// Appends a key to the JavaScript access path.
pub fn join_path(base: &str, key: &str) -> String {
    if is_ident(key) {
        if base.is_empty() {
            key.to_string()
        } else {
            format!("{base}.{key}")
        }
    } else {
        format!("{base}[{}]", serde_json::to_string(key).unwrap_or_default())
    }
}

fn escape_pointer(k: &str) -> String {
    k.replace('~', "~0").replace('/', "~1")
}

fn text_matches(v: &Value, needle: &str) -> bool {
    match v {
        Value::String(s) => s.to_lowercase().contains(needle),
        Value::Number(_) | Value::Bool(_) | Value::Null => v.to_string().to_lowercase().contains(needle),
        _ => false,
    }
}

/// Does the node or any of its descendants match the filter?
fn subtree_matches(label: &str, v: &Value, needle: &str) -> bool {
    if label.to_lowercase().contains(needle) || text_matches(v, needle) {
        return true;
    }
    match v {
        Value::Object(m) => m.iter().any(|(k, c)| subtree_matches(k, c, needle)),
        Value::Array(a) => a.iter().any(|c| subtree_matches("", c, needle)),
        _ => false,
    }
}

/// Every pointer to an object or list with content, except the root:
/// used for "Collapse all".
pub fn container_pointers(v: &Value) -> HashSet<String> {
    fn walk(v: &Value, ptr: &str, out: &mut HashSet<String>) {
        match v {
            Value::Object(m) => {
                if !ptr.is_empty() && !m.is_empty() {
                    out.insert(ptr.to_string());
                }
                for (k, c) in m {
                    walk(c, &format!("{ptr}/{}", escape_pointer(k)), out);
                }
            }
            Value::Array(a) => {
                if !ptr.is_empty() && !a.is_empty() {
                    out.insert(ptr.to_string());
                }
                for (i, c) in a.iter().enumerate() {
                    walk(c, &format!("{ptr}/{i}"), out);
                }
            }
            _ => {}
        }
    }
    let mut out = HashSet::new();
    walk(v, "", &mut out);
    out
}

/// Visible rows. `collapsed` holds the collapsed pointers. With a filter,
/// only matching nodes and the path to them are shown, fully expanded, and
/// `limit` cuts the list so the view does not hang.
pub fn rows(root: &Value, collapsed: &HashSet<String>, filter: &str, limit: usize) -> Vec<Row> {
    let needle = filter.trim().to_lowercase();
    let mut out = Vec::new();
    struct Ctx<'a> {
        collapsed: &'a HashSet<String>,
        needle: &'a str,
        limit: usize,
    }
    fn walk(
        v: &Value,
        label: &str,
        index: bool,
        depth: usize,
        ptr: String,
        path: String,
        cx: &Ctx,
        out: &mut Vec<Row>,
    ) {
        if out.len() >= cx.limit {
            return;
        }
        let filtering = !cx.needle.is_empty();
        if filtering && !subtree_matches(if index { "" } else { label }, v, cx.needle) {
            return;
        }
        let expandable = match v {
            Value::Object(m) => !m.is_empty(),
            Value::Array(a) => !a.is_empty(),
            _ => false,
        };
        let expanded = expandable && (filtering || !cx.collapsed.contains(&ptr));
        let hit = filtering
            && ((!index && label.to_lowercase().contains(cx.needle)) || text_matches(v, cx.needle));
        out.push(Row {
            depth,
            label: label.to_string(),
            index,
            kind: kind(v),
            preview: preview(v),
            pointer: ptr.clone(),
            path: path.clone(),
            expandable,
            expanded,
            hit,
        });
        if !expanded {
            return;
        }
        match v {
            Value::Object(m) => {
                for (k, c) in m {
                    let p = format!("{ptr}/{}", escape_pointer(k));
                    walk(c, k, false, depth + 1, p, join_path(&path, k), cx, out);
                }
            }
            Value::Array(a) => {
                for (i, c) in a.iter().enumerate() {
                    walk(c, &i.to_string(), true, depth + 1, format!("{ptr}/{i}"), format!("{path}[{i}]"), cx, out);
                }
            }
            _ => {}
        }
    }
    let cx = Ctx { collapsed, needle: &needle, limit };
    // The root is not shown as a row: its children start at depth 0.
    match root {
        Value::Object(m) => {
            for (k, c) in m {
                walk(c, k, false, 0, format!("/{}", escape_pointer(k)), join_path("", k), &cx, &mut out);
            }
        }
        Value::Array(a) => {
            for (i, c) in a.iter().enumerate() {
                walk(c, &i.to_string(), true, 0, format!("/{i}"), format!("[{i}]"), &cx, &mut out);
            }
        }
        other => {
            if needle.is_empty() || text_matches(other, &needle) {
                out.push(Row {
                    depth: 0,
                    label: String::new(),
                    index: false,
                    kind: kind(other),
                    preview: preview(other),
                    pointer: String::new(),
                    path: String::new(),
                    expandable: false,
                    expanded: false,
                    hit: !needle.is_empty(),
                });
            }
        }
    }
    out
}

/// Text to copy for the value at a pointer: strings without quotes and
/// everything else as formatted JSON.
pub fn value_text(root: &Value, pointer: &str) -> Option<String> {
    let v = root.pointer(pointer)?;
    Some(match v {
        Value::String(s) => s.clone(),
        Value::Object(_) | Value::Array(_) => serde_json::to_string_pretty(v).unwrap_or_default(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "users": [
                {"id": 1, "name": "Ana", "active": true},
                {"id": 2, "name": "Luis", "odd-field": null}
            ],
            "total": 2,
            "a/b": "x"
        })
    }

    #[test]
    fn rows_expanded_and_collapsed() {
        let v = sample();
        let all = rows(&v, &HashSet::new(), "", 1000);
        let labels: Vec<_> = all.iter().map(|r| (r.depth, r.label.as_str())).collect();
        assert_eq!(
            labels,
            vec![
                (0, "users"),
                (1, "0"),
                (2, "id"),
                (2, "name"),
                (2, "active"),
                (1, "1"),
                (2, "id"),
                (2, "name"),
                (2, "odd-field"),
                (0, "total"),
                (0, "a/b"),
            ]
        );
        assert_eq!(all[0].preview, "2 items");
        assert_eq!(all[3].preview, "\"Ana\"");
        assert_eq!(all[3].path, "users[0].name");
        assert_eq!(all[8].path, "users[1][\"odd-field\"]");
        assert_eq!(all[10].pointer, "/a~1b");

        let collapsed: HashSet<String> = ["/users/0".to_string()].into();
        let some = rows(&v, &collapsed, "", 1000);
        assert_eq!(some.len(), 8);
        assert!(!some[1].expanded && some[1].expandable);

        let none = rows(&v, &container_pointers(&v), "", 1000);
        assert_eq!(none.len(), 3);
    }

    #[test]
    fn filter_by_key_or_value() {
        let v = sample();
        // Even when collapsed, the filter shows the path to what matches.
        let collapsed = container_pointers(&v);
        let r = rows(&v, &collapsed, "luis", 1000);
        let labels: Vec<_> = r.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, vec!["users", "1", "name"]);
        assert!(r[2].hit && !r[0].hit);

        let r = rows(&v, &HashSet::new(), "TOTAL", 1000);
        assert_eq!(r.len(), 1);
        assert!(r[0].hit);

        assert!(rows(&v, &HashSet::new(), "nothing matches", 1000).is_empty());
        assert_eq!(rows(&v, &HashSet::new(), "", 4).len(), 4);
    }

    #[test]
    fn copies_values() {
        let v = sample();
        assert_eq!(value_text(&v, "/users/0/name").as_deref(), Some("Ana"));
        assert_eq!(value_text(&v, "/total").as_deref(), Some("2"));
        assert!(value_text(&v, "/users/1").unwrap().contains("\"Luis\""));
        assert_eq!(value_text(&v, "/no"), None);
        assert_eq!(join_path("", "1abc"), "[\"1abc\"]");
    }

    #[test]
    fn simple_root() {
        let r = rows(&json!(42), &HashSet::new(), "", 10);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].preview, "42");
    }
}
