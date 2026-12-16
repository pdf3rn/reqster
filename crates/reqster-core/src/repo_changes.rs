//! What changed between two versions of a synced space, item by item, for
//! the repo panel and for commit messages.
//!
//! Changes are told in the app's terms (a request, a folder, an
//! environment) and not as lines of the repo's JSON files.

use std::collections::HashMap;

use serde_json::Value;
use uuid::Uuid;

use crate::gitsync::Content;
use crate::model::{Collection, Item, KeyValue, Method, RequestKind};
use crate::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Collection,
    Folder,
    Request,
    Environment,
    Globals,
}

/// One changed field: `None` on a side means it was not there.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffLine {
    pub field: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub kind: ChangeKind,
    pub what: What,
    /// Id of the request, folder, collection or environment (nil for globals).
    pub id: Uuid,
    /// Collection it belongs to, for requests and folders.
    pub coll: Option<Uuid>,
    pub name: String,
    /// Where it is: collection and folders, joined with " / ".
    pub place: String,
    pub method: Option<Method>,
    pub req_kind: Option<RequestKind>,
    pub lines: Vec<DiffLine>,
}

impl Change {
    fn new(kind: ChangeKind, what: What, id: Uuid, name: &str) -> Self {
        Self { kind, what, id, coll: None, name: name.to_string(), place: String::new(), method: None, req_kind: None, lines: vec![] }
    }
}

/// Changes from `before` to `after`. Requests and folders come in the order
/// of `after`'s tree, then what was removed; then environments and globals.
pub fn diff(before: &Content, after: &Content) -> Vec<Change> {
    let mut out = Vec::new();
    for c in &after.collections {
        match before.collections.iter().find(|b| b.id == c.id) {
            None => {
                let mut ch = Change::new(ChangeKind::Added, What::Collection, c.id, &c.name);
                let n = c.requests().len();
                if n > 0 {
                    ch.lines.push(DiffLine { field: t!("Requests").into(), before: None, after: Some(n.to_string()) });
                }
                out.push(ch);
            }
            Some(b) => diff_collection(b, c, &mut out),
        }
    }
    for b in &before.collections {
        if !after.collections.iter().any(|c| c.id == b.id) {
            out.push(Change::new(ChangeKind::Removed, What::Collection, b.id, &b.name));
        }
    }
    for e in &after.environments {
        match before.environments.iter().find(|b| b.id == e.id) {
            None => {
                let mut ch = Change::new(ChangeKind::Added, What::Environment, e.id, &e.name);
                kv_lines(t!("Variable"), &[], &e.variables, &mut ch.lines);
                out.push(ch);
            }
            Some(b) if b != e => {
                let mut ch = Change::new(ChangeKind::Modified, What::Environment, e.id, &e.name);
                if b.name != e.name {
                    ch.lines.push(line(t!("Name"), Some(b.name.clone()), Some(e.name.clone())));
                }
                if b.color != e.color {
                    ch.lines.push(line(t!("Color"), b.color.clone(), e.color.clone()));
                }
                kv_lines(t!("Variable"), &b.variables, &e.variables, &mut ch.lines);
                out.push(ch);
            }
            _ => {}
        }
    }
    for b in &before.environments {
        if !after.environments.iter().any(|e| e.id == b.id) {
            out.push(Change::new(ChangeKind::Removed, What::Environment, b.id, &b.name));
        }
    }
    if before.globals != after.globals {
        let mut ch = Change::new(ChangeKind::Modified, What::Globals, Uuid::nil(), t!("Global variables"));
        kv_lines(t!("Variable"), &before.globals, &after.globals, &mut ch.lines);
        out.push(ch);
    }
    out
}

fn line(field: &str, before: Option<String>, after: Option<String>) -> DiffLine {
    DiffLine { field: field.to_string(), before, after }
}

/// A request or folder with where it sits.
struct Flat<'a> {
    item: &'a Item,
    place: String,
    parent: Option<Uuid>,
}

fn flatten<'a>(items: &'a [Item], place: &str, parent: Option<Uuid>, out: &mut Vec<(Uuid, Flat<'a>)>) {
    for it in items {
        out.push((it.id(), Flat { item: it, place: place.to_string(), parent }));
        if let Item::Folder(f) = it {
            flatten(&f.items, &format!("{place} / {}", f.name), Some(f.id), out);
        }
    }
}

fn diff_collection(b: &Collection, a: &Collection, out: &mut Vec<Change>) {
    if b == a {
        return;
    }
    // The collection's own settings, without its requests.
    let mut ch = Change::new(ChangeKind::Modified, What::Collection, a.id, &a.name);
    let (mut b0, mut a0) = (b.clone(), a.clone());
    b0.items.clear();
    a0.items.clear();
    if b0 != a0 {
        value_lines("", &to_value(&b0), &to_value(&a0), &mut ch.lines);
    }
    let mut fb = Vec::new();
    let mut fa = Vec::new();
    flatten(&b.items, &b.name, None, &mut fb);
    flatten(&a.items, &a.name, None, &mut fa);
    let before: HashMap<Uuid, &Flat> = fb.iter().map(|(id, f)| (*id, f)).collect();
    let after: HashMap<Uuid, &Flat> = fa.iter().map(|(id, f)| (*id, f)).collect();
    let mut items = Vec::new();
    for (id, f) in &fa {
        let (what, _) = describe(f.item);
        match before.get(id) {
            None => {
                let mut c = item_change(ChangeKind::Added, what, a.id, f);
                match f.item {
                    Item::Request(r) if !r.url.is_empty() => c.lines.push(line(t!("URL"), None, Some(r.url.clone()))),
                    _ => {}
                }
                if let Item::Folder(fo) = f.item {
                    let n = count_requests(&fo.items);
                    if n > 0 {
                        c.lines.push(line(t!("Requests"), None, Some(n.to_string())));
                    }
                }
                items.push(c);
            }
            Some(old) => {
                let mut lines = Vec::new();
                match (old.item, f.item) {
                    (Item::Request(x), Item::Request(y)) if x != y => value_lines("", &to_value(x), &to_value(y), &mut lines),
                    (Item::Folder(x), Item::Folder(y)) => {
                        let (mut x0, mut y0) = (x.clone(), y.clone());
                        x0.items.clear();
                        y0.items.clear();
                        if x0 != y0 {
                            value_lines("", &to_value(&x0), &to_value(&y0), &mut lines);
                        }
                    }
                    _ => {}
                }
                if old.parent != f.parent {
                    lines.push(line(t!("Location"), Some(old.place.clone()), Some(f.place.clone())));
                }
                if !lines.is_empty() {
                    let mut c = item_change(ChangeKind::Modified, what, a.id, f);
                    c.lines = lines;
                    items.push(c);
                }
            }
        }
    }
    for (id, f) in &fb {
        if !after.contains_key(id) && f.parent.is_none_or(|p| after.contains_key(&p)) {
            let (what, _) = describe(f.item);
            let mut c = item_change(ChangeKind::Removed, what, a.id, f);
            match f.item {
                Item::Request(r) if !r.url.is_empty() => c.lines.push(line(t!("URL"), Some(r.url.clone()), None)),
                _ => {}
            }
            items.push(c);
        }
    }
    // Same items, other order.
    if ch.lines.is_empty() && items.is_empty() {
        let order = |v: &[(Uuid, Flat)]| v.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        if order(&fb) != order(&fa) {
            ch.lines.push(line(t!("Order"), None, Some(t!("Requests and folders were reordered.").into())));
        }
    }
    if !ch.lines.is_empty() {
        out.push(ch);
    }
    out.extend(items);
}

fn count_requests(items: &[Item]) -> usize {
    items
        .iter()
        .map(|i| match i {
            Item::Request(_) => 1,
            Item::Folder(f) => count_requests(&f.items),
        })
        .sum()
}

fn describe(item: &Item) -> (What, &str) {
    match item {
        Item::Request(r) => (What::Request, &r.name),
        Item::Folder(f) => (What::Folder, &f.name),
    }
}

fn item_change(kind: ChangeKind, what: What, coll: Uuid, f: &Flat) -> Change {
    let (_, name) = describe(f.item);
    let mut c = Change::new(kind, what, f.item.id(), name);
    c.coll = Some(coll);
    c.place = f.place.clone();
    if let Item::Request(r) = f.item {
        c.method = Some(r.method);
        c.req_kind = Some(r.kind);
    }
    c
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// Friendly name of a field of the saved JSON.
fn field_name(key: &str) -> String {
    match key {
        "name" => t!("Name").into(),
        "method" => t!("Method").into(),
        "url" => "URL".into(),
        "params" => "Params".into(),
        "path_vars" => t!("Path variables").into(),
        "headers" => "Headers".into(),
        "auth" => t!("Authorization").into(),
        "body" => "Body".into(),
        "description" => t!("Docs").into(),
        "protocol" => t!("Type").into(),
        "scripts" => "Scripts".into(),
        "examples" => t!("Examples").into(),
        "variables" => t!("Variables").into(),
        "keep_cookies" => t!("Save cookies").into(),
        "auto_headers_off" => t!("Automatic headers turned off").into(),
        other => {
            let s = other.replace('_', " ");
            let mut c = s.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => s,
            }
        }
    }
}

/// Text of a value: strings as they are, the rest as compact JSON.
fn show(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        Value::Array(a) if a.is_empty() => None,
        Value::Object(o) if o.is_empty() => None,
        other => Some(other.to_string()),
    }
}

/// Lists of name and value pairs: matched by name.
fn is_kv_list(v: &Value) -> bool {
    matches!(v, Value::Array(a) if !a.is_empty() && a.iter().all(|x| x.get("key").is_some()))
}

/// Fields that differ between two values, walking into objects.
fn value_lines(prefix: &str, a: &Value, b: &Value, out: &mut Vec<DiffLine>) {
    if a == b {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let mut keys: Vec<&String> = y.keys().collect();
            for k in x.keys() {
                if !y.contains_key(k) {
                    keys.push(k);
                }
            }
            for k in keys {
                let label = if prefix.is_empty() { field_name(k) } else { format!("{prefix} › {}", field_name(k)) };
                value_lines(&label, x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), out);
            }
        }
        _ if (is_kv_list(a) || a.is_null() || a == &Value::Array(vec![])) && (is_kv_list(b) || b.is_null() || b == &Value::Array(vec![])) => {
            let parse = |v: &Value| serde_json::from_value::<Vec<KeyValue>>(v.clone()).unwrap_or_default();
            kv_lines(prefix, &parse(a), &parse(b), out);
        }
        _ => {
            let label = if prefix.is_empty() { t!("Settings").to_string() } else { prefix.to_string() };
            out.push(DiffLine { field: label, before: show(a), after: show(b) });
        }
    }
}

fn kv_text(k: &KeyValue) -> String {
    let v = if k.secret && !k.value.is_empty() { "••••••".to_string() } else { k.value.clone() };
    if k.enabled { v } else { format!("{v} ({})", t!("off")) }
}

/// Name and value pairs, matched by name.
fn kv_lines(label: &str, a: &[KeyValue], b: &[KeyValue], out: &mut Vec<DiffLine>) {
    let field = |k: &str| if k.is_empty() { label.to_string() } else { format!("{label} › {k}") };
    for kb in b {
        match a.iter().find(|ka| ka.key == kb.key) {
            None => out.push(DiffLine { field: field(&kb.key), before: None, after: Some(kv_text(kb)) }),
            Some(ka) if ka != kb => {
                let (x, y) = (kv_text(ka), kv_text(kb));
                if x == y {
                    out.push(DiffLine { field: field(&kb.key), before: None, after: Some(t!("Description or order changed").into()) });
                } else {
                    out.push(DiffLine { field: field(&kb.key), before: Some(x), after: Some(y) });
                }
            }
            _ => {}
        }
    }
    for ka in a {
        if !b.iter().any(|kb| kb.key == ka.key) {
            out.push(DiffLine { field: field(&ka.key), before: Some(kv_text(ka)), after: None });
        }
    }
}

// ------------------------------------------------------------ discard

/// Folder and position of an item in a tree.
fn parent_of(items: &[Item], id: Uuid, parent: Option<Uuid>) -> Option<(Option<Uuid>, usize)> {
    for (i, it) in items.iter().enumerate() {
        if it.id() == id {
            return Some((parent, i));
        }
        if let Item::Folder(f) = it {
            if let Some(x) = parent_of(&f.items, id, Some(f.id)) {
                return Some(x);
            }
        }
    }
    None
}

fn all_ids(items: &[Item], out: &mut Vec<Uuid>) {
    for it in items {
        out.push(it.id());
        if let Item::Folder(f) = it {
            all_ids(&f.items, out);
        }
    }
}

/// Drops from a folder's tree whatever is already somewhere in `keep`.
fn strip(items: &mut Vec<Item>, keep: &[Uuid]) {
    items.retain(|i| !keep.contains(&i.id()));
    for it in items.iter_mut() {
        if let Item::Folder(f) = it {
            strip(&mut f.items, keep);
        }
    }
}

/// Puts `item` in `now` where it was in `base` (same folder and position),
/// or at the end of the collection when that folder is gone.
fn put_back(now: &mut Collection, base: &Collection, item: Item) {
    let (parent, pos) = parent_of(&base.items, item.id(), None).unwrap_or((None, usize::MAX));
    let list = match now.children_mut(parent) {
        Some(l) => l,
        None => &mut now.items,
    };
    let pos = pos.min(list.len());
    list.insert(pos, item);
}

/// `now` with one change undone, going back to `base`.
pub fn discard(now: &Content, base: &Content, ch: &Change) -> Content {
    let mut out = now.clone();
    match ch.what {
        What::Globals => out.globals = base.globals.clone(),
        What::Environment => {
            let old = base.environments.iter().find(|e| e.id == ch.id);
            match (out.environments.iter().position(|e| e.id == ch.id), old) {
                (Some(i), Some(o)) => out.environments[i] = o.clone(),
                (Some(i), None) => {
                    out.environments.remove(i);
                }
                (None, Some(o)) => {
                    let pos = base.environments.iter().position(|e| e.id == ch.id).unwrap_or(0).min(out.environments.len());
                    out.environments.insert(pos, o.clone());
                }
                (None, None) => {}
            }
        }
        What::Collection => {
            let old = base.collections.iter().find(|c| c.id == ch.id);
            match (out.collections.iter().position(|c| c.id == ch.id), old) {
                (Some(i), Some(o)) => {
                    let items = std::mem::take(&mut out.collections[i].items);
                    let mut back = o.clone();
                    // Same requests in another order: the old order.
                    let (mut a, mut b) = (vec![], vec![]);
                    all_ids(&items, &mut a);
                    all_ids(&o.items, &mut b);
                    a.sort();
                    b.sort();
                    if a != b {
                        back.items = items;
                    }
                    out.collections[i] = back;
                }
                (Some(i), None) => {
                    out.collections.remove(i);
                }
                (None, Some(o)) => {
                    let pos = base.collections.iter().position(|c| c.id == ch.id).unwrap_or(0).min(out.collections.len());
                    out.collections.insert(pos, o.clone());
                }
                (None, None) => {}
            }
        }
        What::Request | What::Folder => {
            let Some(cid) = ch.coll else { return out };
            let Some(coll) = out.collections.iter_mut().find(|c| c.id == cid) else { return out };
            let empty = Collection::new("");
            let bcoll = base.collections.iter().find(|c| c.id == cid).unwrap_or(&empty);
            let old = bcoll.find(ch.id).cloned();
            match coll.remove(ch.id) {
                // Added: take it out, and give back to their old place the
                // requests that were moved into it.
                Some(Item::Folder(f)) if old.is_none() => {
                    let mut ids = vec![];
                    all_ids(&f.items, &mut ids);
                    let mut moved: Vec<Item> = vec![];
                    let mut items = f.items;
                    for id in ids {
                        if bcoll.find(id).is_some() {
                            let mut tmp = Collection::new("");
                            tmp.items = std::mem::take(&mut items);
                            if let Some(it) = tmp.remove(id) {
                                moved.push(it);
                            }
                            items = tmp.items;
                        }
                    }
                    for it in moved {
                        put_back(coll, bcoll, it);
                    }
                }
                Some(_) if old.is_none() => {}
                Some(current) => {
                    let mut it = old.unwrap_or(current.clone());
                    // A folder keeps what it holds now.
                    if let (Item::Folder(back), Item::Folder(cur)) = (&mut it, current) {
                        back.items = cur.items;
                    }
                    put_back(coll, bcoll, it);
                }
                None => {
                    if let Some(mut it) = old {
                        if let Item::Folder(f) = &mut it {
                            let mut keep = vec![];
                            all_ids(&coll.items, &mut keep);
                            strip(&mut f.items, &keep);
                        }
                        put_back(coll, bcoll, it);
                    }
                }
            }
        }
    }
    out
}

// ------------------------------------------------------------ messages

fn noun(what: What, n: usize) -> String {
    let (one, many) = match what {
        What::Collection => ("collection", "collections"),
        What::Folder => ("folder", "folders"),
        What::Request => ("request", "requests"),
        What::Environment => ("environment", "environments"),
        What::Globals => ("global variables", "global variables"),
    };
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

fn verb(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "add",
        ChangeKind::Modified => "update",
        ChangeKind::Removed => "remove",
    }
}

fn label(c: &Change) -> String {
    match c.what {
        What::Request => c.name.clone(),
        What::Folder => format!("{} folder", c.name),
        What::Collection => format!("{} collection", c.name),
        What::Environment => format!("{} environment", c.name),
        What::Globals => "global variables".into(),
    }
}

/// A one line summary of the changes, in English as commit messages
/// usually are: "Update List users, Create user in Shop".
pub fn summary(changes: &[Change]) -> String {
    if changes.is_empty() {
        return String::new();
    }
    // Requests and folders of one collection get its name at the end.
    let colls: Vec<Option<Uuid>> = changes.iter().map(|c| if c.what == What::Collection { Some(c.id) } else { c.coll }).collect();
    let one_coll = colls.iter().all(|c| c.is_some() && *c == colls[0]);
    let coll_name = if one_coll {
        changes.iter().find_map(|c| (c.what != What::Collection && c.what != What::Environment).then(|| c.place.split(" / ").next().unwrap_or("").to_string()))
    } else {
        None
    };
    let named = changes.len() <= 4;
    let mut parts = Vec::new();
    for kind in [ChangeKind::Modified, ChangeKind::Added, ChangeKind::Removed] {
        let of_kind: Vec<&Change> = changes.iter().filter(|c| c.kind == kind).collect();
        if of_kind.is_empty() {
            continue;
        }
        let list = if named {
            of_kind.iter().map(|c| label(c)).collect::<Vec<_>>().join(", ")
        } else {
            let mut counts: Vec<(What, usize)> = Vec::new();
            for c in &of_kind {
                match counts.iter_mut().find(|(w, _)| *w == c.what) {
                    Some((_, n)) => *n += 1,
                    None => counts.push((c.what, 1)),
                }
            }
            counts.iter().map(|(w, n)| noun(*w, *n)).collect::<Vec<_>>().join(", ")
        };
        parts.push(format!("{} {list}", verb(kind)));
    }
    let mut s = parts.join("; ");
    if let Some(name) = coll_name.filter(|n| !n.is_empty()) {
        s.push_str(&format!(" in {name}"));
    }
    let mut ch = s.chars();
    match ch.next() {
        Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
        None => s,
    }
}

/// Fills a message template. An empty template is just `{changes}`.
pub fn message(template: &str, changes: &[Change], space: &str, now: chrono::DateTime<chrono::Local>) -> String {
    let template = if template.trim().is_empty() { "{changes}" } else { template.trim() };
    let changes_text = summary(changes);
    let changes_text = if changes_text.is_empty() { "Sync".to_string() } else { changes_text };
    template
        .replace("{changes}", &changes_text)
        .replace("{count}", &changes.len().to_string())
        .replace("{space}", space)
        .replace("{date}", &now.format("%Y-%m-%d %H:%M").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Environment, Folder, Request};

    fn req(name: &str, url: &str) -> Request {
        let mut r = Request::new(Method::Get, url);
        r.name = name.into();
        r
    }

    #[test]
    fn tells_changes_by_request_and_writes_a_message() {
        let mut c = Collection::new("Shop");
        let list = req("List users", "http://x/users");
        let gone = req("Old", "http://x/old");
        c.items.push(Item::Request(list.clone()));
        c.items.push(Item::Request(gone.clone()));
        let before = Content { collections: vec![c.clone()], ..Default::default() };

        let mut after = before.clone();
        let col = &mut after.collections[0];
        if let Some(Item::Request(r)) = col.find_mut(list.id) {
            r.url = "http://x/users?page=2".into();
            r.headers.push(KeyValue::new("x-client", "reqster"));
        }
        col.remove(gone.id);
        let mut f = Folder::new("Orders");
        f.items.push(Item::Request(req("Cancel", "http://x/cancel")));
        col.items.push(Item::Folder(f));
        let mut env = Environment::new("Prod");
        env.variables.push(KeyValue { secret: true, ..KeyValue::new("token", "s3cret") });
        after.environments.push(env);

        let ch = diff(&before, &after);
        let kinds: Vec<(ChangeKind, What, &str)> = ch.iter().map(|c| (c.kind, c.what, c.name.as_str())).collect();
        assert_eq!(
            kinds,
            [
                (ChangeKind::Modified, What::Request, "List users"),
                (ChangeKind::Added, What::Folder, "Orders"),
                (ChangeKind::Added, What::Request, "Cancel"),
                (ChangeKind::Removed, What::Request, "Old"),
                (ChangeKind::Added, What::Environment, "Prod"),
            ]
        );
        let lines = &ch[0].lines;
        assert!(lines.iter().any(|l| l.field == "URL" && l.after.as_deref() == Some("http://x/users?page=2")), "{lines:?}");
        assert!(lines.iter().any(|l| l.field == "Headers › x-client" && l.before.is_none()), "{lines:?}");
        assert_eq!(ch[2].place, "Shop / Orders");
        // Secrets never show.
        assert!(ch[4].lines.iter().all(|l| l.after.as_deref() != Some("s3cret")));

        assert_eq!(summary(&ch[..1]), "Update List users in Shop");
        assert_eq!(summary(&ch[..4]), "Update List users; add Orders folder, Cancel; remove Old in Shop");
        assert_eq!(summary(&ch), "Update 1 request; add 1 folder, 1 request, 1 environment; remove 1 request");
        let now = chrono::Local::now();
        assert_eq!(message("[{space}] {changes}", &ch[..1], "Team", now), "[Team] Update List users in Shop");
        assert!(diff(&before, &before).is_empty());

        // Undoing every change, one at a time, leaves what was there.
        let mut now = after.clone();
        for c in diff(&before, &after) {
            if let Some(c) = diff(&before, &now).into_iter().find(|x| x.id == c.id) {
                now = discard(&now, &before, &c);
            }
        }
        assert_eq!(now, before);
    }

    #[test]
    fn notices_moves_and_reordering() {
        let mut c = Collection::new("Shop");
        let a = req("A", "http://x/a");
        let b = req("B", "http://x/b");
        let f = Folder::new("F");
        let fid = f.id;
        c.items = vec![Item::Request(a.clone()), Item::Request(b.clone()), Item::Folder(f)];
        let before = Content { collections: vec![c.clone()], ..Default::default() };
        let mut swapped = before.clone();
        swapped.collections[0].items.swap(0, 1);
        let ch = diff(&before, &swapped);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].what, What::Collection);
        let mut moved = before.clone();
        let it = moved.collections[0].remove(a.id).unwrap();
        if let Some(Item::Folder(f)) = moved.collections[0].find_mut(fid) {
            f.items.push(it);
        }
        let ch = diff(&before, &moved);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].lines[0].field, "Location");
        assert_eq!(ch[0].lines[0].after.as_deref(), Some("Shop / F"));
        assert_eq!(discard(&moved, &before, &ch[0]), before);
        let ch = diff(&before, &swapped);
        assert_eq!(discard(&swapped, &before, &ch[0]), before);
    }
}
