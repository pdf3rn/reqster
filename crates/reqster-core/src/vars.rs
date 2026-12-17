//! Replaces `{{name}}` variables with this priority order, from the request
//! up: folders (inner first) > collection > environment for that collection
//! > environment shared by every collection > globals. An empty
//! value does not hide the value of a lower level. Also dynamic variables like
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
            if kv.value.is_empty() && self.vars.contains_key(&kv.key) {
                continue;
            }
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

    /// Scope for a request outside a folder.
    pub fn for_request(ws: &Workspace, collection: Option<uuid::Uuid>) -> Self {
        Self::for_item(ws, collection, None)
    }

    /// Scope for a saved request: vault, globals < active environment
    /// (shared, then its section for the collection) < collection < its
    /// folders (outer first).
    pub fn for_item(ws: &Workspace, collection: Option<uuid::Uuid>, item: Option<uuid::Uuid>) -> Self {
        let mut s = VarScope::new().with_vault().layer(&ws.globals);
        if let Some(env) = ws.active_env() {
            s = s.layer(&env.variables);
            if let Some(sec) = collection.and_then(|c| env.section(c)) {
                s = s.layer(sec);
            }
        }
        if let Some(c) = collection.and_then(|id| ws.collection(id)) {
            s = s.layer(&c.variables);
            if let Some(item) = item {
                for f in c.folder_chain(item) {
                    s = s.layer(&f.variables);
                }
            }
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
    Folder,
    Collection,
    Global,
    Vault,
    Dynamic,
}

impl VarOrigin {
    pub fn label(self) -> &'static str {
        match self {
            VarOrigin::Environment => crate::t!("environment"),
            VarOrigin::Folder => crate::t!("folder"),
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
pub fn suggestions(ws: &Workspace, collection: Option<uuid::Uuid>, item: Option<uuid::Uuid>) -> Vec<VarSuggestion> {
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
    if let Some(c) = collection.and_then(|id| ws.collection(id)) {
        if let Some(item) = item {
            for f in c.folder_chain(item).into_iter().rev() {
                push(&f.variables, VarOrigin::Folder);
            }
        }
        push(&c.variables, VarOrigin::Collection);
    }
    if let Some(env) = ws.active_env() {
        if let Some(sec) = collection.and_then(|c| env.section(c)) {
            push(sec, VarOrigin::Environment);
        }
        push(&env.variables, VarOrigin::Environment);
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

/// A list of variables a value can be read from or saved in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarPlace {
    /// Shared by every collection.
    Environment(uuid::Uuid),
    /// The environment's variables for one collection.
    EnvCollection(uuid::Uuid, uuid::Uuid),
    Folder(uuid::Uuid, uuid::Uuid),
    Collection(uuid::Uuid),
    Globals,
}

impl VarPlace {
    pub fn list<'a>(&self, ws: &'a Workspace) -> Option<&'a Vec<KeyValue>> {
        match *self {
            VarPlace::Environment(id) => ws.environments.iter().find(|e| e.id == id).map(|e| &e.variables),
            VarPlace::EnvCollection(id, cid) => ws.environments.iter().find(|e| e.id == id)?.section(cid),
            VarPlace::Folder(cid, fid) => match ws.collection(cid)?.find(fid)? {
                crate::model::Item::Folder(f) => Some(&f.variables),
                _ => None,
            },
            VarPlace::Collection(cid) => ws.collection(cid).map(|c| &c.variables),
            VarPlace::Globals => Some(&ws.globals),
        }
    }

    pub fn list_mut<'a>(&self, ws: &'a mut Workspace) -> Option<&'a mut Vec<KeyValue>> {
        match *self {
            VarPlace::Environment(id) => ws.environments.iter_mut().find(|e| e.id == id).map(|e| &mut e.variables),
            VarPlace::EnvCollection(id, cid) => {
                if ws.collection(cid).is_none() {
                    return None;
                }
                ws.environments.iter_mut().find(|e| e.id == id).map(|e| e.section_mut(cid))
            }
            VarPlace::Folder(cid, fid) => ws.collection_mut(cid)?.folder_mut(fid).map(|f| &mut f.variables),
            VarPlace::Collection(cid) => ws.collection_mut(cid).map(|c| &mut c.variables),
            VarPlace::Globals => Some(&mut ws.globals),
        }
    }

    /// Name to show, like "Environment 'Dev'".
    pub fn label(&self, ws: &Workspace) -> String {
        match *self {
            VarPlace::Environment(id) => {
                let n = ws.environments.iter().find(|e| e.id == id).map(|e| e.name.as_str()).unwrap_or("");
                crate::t!("Environment '{name}'", name = n)
            }
            VarPlace::EnvCollection(id, cid) => {
                let n = ws.environments.iter().find(|e| e.id == id).map(|e| e.name.as_str()).unwrap_or("");
                let c = ws.collection(cid).map(|c| c.name.as_str()).unwrap_or("");
                crate::t!("Environment '{name}' for '{collection}'", name = n, collection = c)
            }
            VarPlace::Folder(cid, fid) => {
                let n = ws.collection(cid).and_then(|c| c.find(fid)).map(|i| i.name().to_string()).unwrap_or_default();
                crate::t!("Folder '{name}'", name = n)
            }
            VarPlace::Collection(cid) => {
                let n = ws.collection(cid).map(|c| c.name.as_str()).unwrap_or("");
                crate::t!("Collection '{name}'", name = n)
            }
            VarPlace::Globals => crate::t!("Globals").to_string(),
        }
    }

    /// The enabled entry for `name` in this place, if any.
    pub fn entry<'a>(&self, ws: &'a Workspace, name: &str) -> Option<&'a KeyValue> {
        self.list(ws)?.iter().rev().find(|k| k.enabled && k.key == name)
    }

    /// Writes `value` to `name` here: the existing entry if there is one,
    /// otherwise a new one at the end.
    pub fn set(&self, ws: &mut Workspace, name: &str, value: &str) -> bool {
        let Some(list) = self.list_mut(ws) else { return false };
        match list.iter_mut().rev().find(|k| k.key == name) {
            Some(k) => {
                k.value = value.to_string();
                k.enabled = true;
            }
            None => {
                list.retain(|k| !k.is_blank());
                list.push(KeyValue::new(name, value));
            }
        }
        true
    }
}

impl VarPlace {
    /// Removes `name` from here. Returns whether something was removed.
    pub fn remove(&self, ws: &mut Workspace, name: &str) -> bool {
        let Some(list) = self.list_mut(ws) else { return false };
        let before = list.len();
        list.retain(|k| k.key != name);
        before != list.len()
    }

    /// Writes `name` here with its value and whether it is secret.
    pub fn put(&self, ws: &mut Workspace, name: &str, value: &str, secret: bool) -> bool {
        if !self.set(ws, name, value) {
            return false;
        }
        if let Some(k) = self.list_mut(ws).and_then(|l| l.iter_mut().rev().find(|k| k.key == name)) {
            if k.secret != secret {
                k.secret = secret;
                k.sealed.clear();
            }
        }
        true
    }
}

/// What kind of variable a row of the request's table is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReqVarKind {
    /// Written in one of the places a request reads from (or nowhere yet).
    Normal,
    /// `{{vault:name}}`.
    Vault,
    /// `{{$guid}}` and the like.
    Dynamic,
}

/// A variable a request uses, where its value comes from and the places
/// it is also written in but loses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReqVar {
    pub name: String,
    pub kind: ReqVarKind,
    /// Where the value comes from; `None` if it has none.
    pub place: Option<VarPlace>,
    pub value: String,
    pub secret: bool,
    /// Places that also have it, with their value and whether it is secret,
    /// from the one that would win next.
    pub hidden: Vec<(VarPlace, String, bool)>,
    /// Not in the request itself but inside the value of another variable.
    pub nested: bool,
}

/// The variables a request uses (`names`, in order), and the ones their
/// values use in turn.
pub fn request_vars(ws: &Workspace, collection: Option<uuid::Uuid>, item: Option<uuid::Uuid>, names: Vec<String>) -> Vec<ReqVar> {
    let ps = places(ws, collection, item);
    let mut out: Vec<ReqVar> = Vec::new();
    for name in names {
        push_req_var(ws, &ps, name, false, &mut out);
    }
    out
}

/// Adds `name` to the rows, then the variables its value uses right after it.
fn push_req_var(ws: &Workspace, ps: &[VarPlace], name: String, nested: bool, out: &mut Vec<ReqVar>) {
    if out.len() >= 200 || out.iter().any(|v| v.name == name) {
        return;
    }
    if name.starts_with('$') {
        out.push(ReqVar { name, kind: ReqVarKind::Dynamic, place: None, value: String::new(), secret: false, hidden: Vec::new(), nested });
        return;
    }
    if let Some(sec) = name.strip_prefix(crate::vault::PREFIX) {
        let value = crate::vault::global().read().unwrap_or_else(|e| e.into_inner()).get(sec).unwrap_or_default().to_string();
        out.push(ReqVar { place: None, secret: true, kind: ReqVarKind::Vault, value, hidden: Vec::new(), name, nested });
        return;
    }
    let place = used_place(ws, ps, &name);
    let (value, secret) = place.and_then(|p| p.entry(ws, &name)).map(|k| (k.value.clone(), k.secret)).unwrap_or_default();
    let hidden = ps
        .iter()
        .filter(|p| Some(**p) != place)
        .filter_map(|p| p.entry(ws, &name).map(|k| (*p, k.value.clone(), k.secret)))
        .collect();
    let inner = names_in(&value);
    out.push(ReqVar { name, kind: ReqVarKind::Normal, place, value, secret, hidden, nested });
    for n in inner {
        push_req_var(ws, ps, n, true, out);
    }
}

/// Where to write a variable that has no value yet: the active environment
/// for the collection, else the collection, else the globals.
pub fn default_place(ws: &Workspace, collection: Option<uuid::Uuid>) -> VarPlace {
    let coll = collection.filter(|c| ws.collection(*c).is_some());
    match (ws.active_env(), coll) {
        (Some(e), Some(c)) => VarPlace::EnvCollection(e.id, c),
        (None, Some(c)) => VarPlace::Collection(c),
        (Some(e), None) => VarPlace::Environment(e.id),
        (None, None) => VarPlace::Globals,
    }
}

/// Places a request can read variables from, from the one that wins to the
/// one that loses: its folders (inner first), its collection, the active
/// environment for that collection, the environment's shared variables and
/// the globals.
pub fn places(ws: &Workspace, collection: Option<uuid::Uuid>, item: Option<uuid::Uuid>) -> Vec<VarPlace> {
    let mut out = Vec::new();
    let coll = collection.and_then(|id| ws.collection(id));
    if let Some(c) = coll {
        if let Some(item) = item {
            for f in c.folder_chain(item).into_iter().rev() {
                out.push(VarPlace::Folder(c.id, f.id));
            }
        }
        out.push(VarPlace::Collection(c.id));
    }
    if let Some(env) = ws.active_env() {
        if let Some(c) = coll {
            out.push(VarPlace::EnvCollection(env.id, c.id));
        }
        out.push(VarPlace::Environment(env.id));
    }
    out.push(VarPlace::Globals);
    out
}

/// The place whose value is used for `name`: the first one with a value,
/// or else the first one where it is written empty.
pub fn used_place(ws: &Workspace, places: &[VarPlace], name: &str) -> Option<VarPlace> {
    let with = |empty_ok: bool| {
        places.iter().copied().find(|p| p.entry(ws, name).is_some_and(|k| empty_ok || !k.value.is_empty()))
    };
    with(false).or_else(|| with(true))
}

/// Whether a name is one a person fills in (not dynamic, not a vault secret).
fn fillable(name: &str) -> bool {
    !name.starts_with('$') && !name.starts_with(crate::vault::PREFIX)
}

/// `{{names}}` the requests of the collections use that have no value in
/// their collection, their folders or the globals. With `only`, looks at
/// that collection alone. Sorted, without repeats.
pub fn used_without_value(ws: &Workspace, only: Option<uuid::Uuid>) -> Vec<String> {
    missing_vars(ws, only).into_iter().map(|m| m.name).collect()
}

/// A variable the requests use that has no value, with where it is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingVar {
    pub name: String,
    /// "Collection / Request" for each request that uses it, or the
    /// collection alone when its authorization does.
    pub places: Vec<String>,
}

/// Like [`used_without_value`], with the requests that use each one.
pub fn missing_vars(ws: &Workspace, only: Option<uuid::Uuid>) -> Vec<MissingVar> {
    let mut out: Vec<MissingVar> = Vec::new();
    for c in ws.collections.iter().filter(|c| only.is_none_or(|id| id == c.id)) {
        let mut texts: Vec<(Option<uuid::Uuid>, String, String)> = Vec::new();
        texts.push((None, c.name.clone(), serde_json::to_string(&c.auth).unwrap_or_default()));
        for (_, r) in c.requests() {
            texts.push((Some(r.id), format!("{} / {}", c.name, r.name), serde_json::to_string(r).unwrap_or_default()));
        }
        for (item, place, text) in texts {
            let scope = VarScope::new().layer(&ws.globals).layer(&c.variables);
            let scope = match item {
                Some(id) => c.folder_chain(id).into_iter().fold(scope, |s, f| s.layer(&f.variables)),
                None => scope,
            };
            for name in names_in(&text) {
                if !fillable(&name) || scope.has_value(&name) {
                    continue;
                }
                match out.iter_mut().find(|m| m.name == name) {
                    Some(m) if !m.places.contains(&place) => m.places.push(place.clone()),
                    Some(_) => {}
                    None => out.push(MissingVar { name, places: vec![place.clone()] }),
                }
            }
        }
    }
    out.sort_by_key(|m| m.name.to_lowercase());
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
        ws.globals.push(KeyValue::new("host", "g"));
        ws.globals.push(KeyValue { secret: true, ..KeyValue::new("token", "abc") });
        let all = suggestions(&ws, None, None);
        let host = all.iter().find(|s| s.name == "host").unwrap();
        assert_eq!(host.origin, VarOrigin::Global);
        let tok = all.iter().find(|s| s.name == "token").unwrap();
        assert!(!tok.preview.contains("abc"));
        let f = filter_suggestions(&all, "TO");
        assert_eq!(f[0].name, "token");
        assert!(all.iter().any(|s| s.name == "$guid"));
    }

    #[test]
    fn empty_values_do_not_hide_lower_levels() {
        let s = VarScope::new()
            .layer(&[KeyValue::new("host", "global.io")])
            .layer(&[KeyValue::new("host", "")]);
        assert_eq!(s.resolve("{{host}}"), "global.io");
        let s = VarScope::new().layer(&[KeyValue::new("host", "")]);
        assert!(!s.has_value("host"));
    }

    #[test]
    fn folders_win_then_collection_then_environment() {
        use crate::model::{Collection, Environment, Folder, Item, Request};
        let mut ws = Workspace::default();
        let mut c = Collection::new("C");
        c.variables.push(KeyValue::new("host", "coll.io"));
        c.variables.push(KeyValue::new("v", "1"));
        let mut outer = Folder::new("Outer");
        outer.variables.push(KeyValue::new("host", "outer.io"));
        let mut inner = Folder::new("Inner");
        inner.variables.push(KeyValue::new("v", "2"));
        let req = Request { url: "{{host}}/{{v}}/{{token}}/{{$guid}}".into(), ..Default::default() };
        let rid = req.id;
        inner.items.push(Item::Request(req));
        let (oid, iid) = (outer.id, inner.id);
        outer.items.push(Item::Folder(inner));
        c.items.push(Item::Folder(outer));
        let cid = c.id;
        ws.collections.push(c);
        let s = VarScope::for_item(&ws, Some(cid), Some(rid));
        assert_eq!(s.resolve("{{host}}/{{v}}"), "outer.io/2");
        assert_eq!(used_without_value(&ws, None), vec!["token".to_string()]);
        let req_name = ws.collections[0].requests().first().map(|(_, r)| r.name.clone()).unwrap();
        assert_eq!(missing_vars(&ws, None), vec![MissingVar { name: "token".into(), places: vec![format!("C / {req_name}")] }]);

        let mut env = Environment::new("Dev");
        env.variables.push(KeyValue::new("host", "env.io"));
        env.variables.push(KeyValue::new("base", "shared"));
        env.variables.push(KeyValue::new("only", "shared"));
        env.section_mut(cid).push(KeyValue::new("base", "for-c"));
        ws.active_environment = Some(env.id);
        let eid = env.id;
        ws.environments.push(env);
        let ps = places(&ws, Some(cid), Some(rid));
        assert_eq!(
            ps,
            vec![
                VarPlace::Folder(cid, iid),
                VarPlace::Folder(cid, oid),
                VarPlace::Collection(cid),
                VarPlace::EnvCollection(eid, cid),
                VarPlace::Environment(eid),
                VarPlace::Globals
            ]
        );
        assert_eq!(used_place(&ws, &ps, "host"), Some(VarPlace::Folder(cid, oid)));
        assert_eq!(used_place(&ws, &ps, "v"), Some(VarPlace::Folder(cid, iid)));
        assert_eq!(used_place(&ws, &ps, "base"), Some(VarPlace::EnvCollection(eid, cid)));
        let s = VarScope::for_item(&ws, Some(cid), Some(rid));
        assert_eq!(s.resolve("{{host}} {{base}} {{only}}"), "outer.io for-c shared");
        // Another collection only sees the shared value.
        let other = crate::model::Collection::new("D");
        let did = other.id;
        ws.collections.push(other);
        assert_eq!(VarScope::for_item(&ws, Some(did), None).resolve("{{base}}"), "shared");
        assert!(VarPlace::EnvCollection(eid, did).set(&mut ws, "base", "for-d"));
        assert_eq!(VarScope::for_item(&ws, Some(did), None).resolve("{{base}}"), "for-d");
        assert_eq!(VarScope::for_item(&ws, Some(cid), None).resolve("{{base}}"), "for-c");

        // The request's table: where each comes from and what it hides.
        let names = vec!["host".to_string(), "base".to_string(), "nope".to_string(), "$guid".to_string()];
        let rows = request_vars(&ws, Some(cid), Some(rid), names);
        assert_eq!(rows[0].place, Some(VarPlace::Folder(cid, oid)));
        assert_eq!(rows[0].hidden, vec![(VarPlace::Collection(cid), "coll.io".to_string(), false), (VarPlace::Environment(eid), "env.io".to_string(), false)]);
        assert_eq!(rows[1].value, "for-c");
        assert_eq!(rows[2].place, None);
        assert_eq!(rows[3].kind, ReqVarKind::Dynamic);
        assert_eq!(default_place(&ws, Some(cid)), VarPlace::EnvCollection(eid, cid));
        // Moving one: out of the collection and into the environment, secret.
        assert!(VarPlace::Collection(cid).remove(&mut ws, "host"));
        assert!(VarPlace::Environment(eid).put(&mut ws, "nested", "{{host}}/x", true));
        let rows = request_vars(&ws, Some(cid), Some(rid), vec!["nested".into()]);
        assert!(rows[0].secret);
        assert_eq!(rows[1].name, "host");
        assert!(rows[1].nested);
        assert!(VarPlace::Folder(cid, oid).set(&mut ws, "token", "abc"));
        assert_eq!(VarScope::for_item(&ws, Some(cid), Some(rid)).resolve("{{token}}"), "abc");
        assert!(used_without_value(&ws, None).is_empty());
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
