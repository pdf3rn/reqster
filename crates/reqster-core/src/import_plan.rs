//! Imports many things at once: several files, a folder or a .zip, with a
//! preview of what was found before anything changes.
//!
//! [`plan`] reads the sources and says what each one is and whether it
//! already exists; the app shows that and lets the person choose; [`apply`]
//! then writes the choices into the workspace. Updating something that
//! already exists keeps its identity (ids of the collection, its folders and
//! requests), the values the person already filled in and their local
//! options.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::Path;

use serde_json::Value;
use uuid::Uuid;

use crate::interchange;
use crate::model::*;
use crate::t;

/// A file's text and the name to show for it.
#[derive(Clone, Debug)]
pub struct Source {
    pub name: String,
    pub text: String,
}

fn importable(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".json") || n.ends_with(".yaml") || n.ends_with(".yml")
}

/// The index that full data exports carry beside the real files.
fn is_export_index(name: &str) -> bool {
    Path::new(name).file_name().and_then(|n| n.to_str()).map(|n| n.eq_ignore_ascii_case("archive.json")).unwrap_or(false)
}

/// Most files read from a folder or a .zip. More is almost surely the wrong
/// folder.
const MAX_FILES: usize = 2000;

/// Reads the importable files in a .zip.
pub fn sources_from_zip(bytes: &[u8]) -> Result<Vec<Source>, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| t!("Could not open the .zip: {e}", e = e))?;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| t!("Could not open the .zip: {e}", e = e))?;
        if !f.is_file() {
            continue;
        }
        let name = f.name().to_string();
        if !importable(&name) || is_export_index(&name) || name.starts_with("__MACOSX/") {
            continue;
        }
        if out.len() >= MAX_FILES {
            break;
        }
        let mut text = String::new();
        if f.read_to_string(&mut text).is_ok() {
            out.push(Source { name, text });
        }
    }
    Ok(out)
}

fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

/// Reads a file (JSON, YAML or .zip) or every importable file in a folder
/// and its subfolders.
pub fn sources_from_path(path: &Path) -> Result<Vec<Source>, String> {
    if path.is_dir() {
        let mut out = Vec::new();
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let mut entries: Vec<_> = std::fs::read_dir(&dir)
                .map_err(|e| t!("Could not read the folder: {e}", e = e))?
                .flatten()
                .map(|e| e.path())
                .collect();
            entries.sort();
            for p in entries {
                let hidden = p.file_name().and_then(|n| n.to_str()).map(|n| n.starts_with('.')).unwrap_or(false);
                if hidden {
                    continue;
                }
                if p.is_dir() {
                    stack.push(p);
                } else if out.len() < MAX_FILES {
                    let name = p.strip_prefix(path).unwrap_or(&p).to_string_lossy().replace('\\', "/");
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with(".zip") {
                        if let Ok(bytes) = std::fs::read(&p) {
                            out.extend(sources_from_zip(&bytes).unwrap_or_default());
                        }
                    } else if importable(&name) && !is_export_index(&name) {
                        if let Ok(text) = std::fs::read_to_string(&p) {
                            out.push(Source { name, text });
                        }
                    }
                }
            }
        }
        return Ok(out);
    }
    let bytes = std::fs::read(path).map_err(|e| t!("Could not read the file: {e}", e = e))?;
    if is_zip(&bytes) {
        return sources_from_zip(&bytes);
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let text = String::from_utf8(bytes).map_err(|_| t!("'{name}' is not a text file.", name = name))?;
    Ok(vec![Source { name, text }])
}

/// Sources from downloaded bytes: a .zip or one text file.
pub fn sources_from_bytes(name: &str, bytes: Vec<u8>) -> Result<Vec<Source>, String> {
    if is_zip(&bytes) {
        return sources_from_zip(&bytes);
    }
    let text = String::from_utf8(bytes).map_err(|_| t!("'{name}' is not a text file.", name = name))?;
    Ok(vec![Source { name: name.to_string(), text }])
}

/// Turns a link to a file page into the link of the file itself, for the
/// hosts that show files inside a web page.
pub fn raw_link(url: &str) -> String {
    let u = url.trim();
    for prefix in ["https://github.com/", "http://github.com/"] {
        if let Some(rest) = u.strip_prefix(prefix) {
            let parts: Vec<&str> = rest.splitn(4, '/').collect();
            if parts.len() == 4 && parts[2] == "blob" {
                return format!("https://raw.githubusercontent.com/{}/{}/{}", parts[0], parts[1], parts[3]);
            }
        }
    }
    u.to_string()
}

/// A single line that is a web address.
pub fn is_link(text: &str) -> bool {
    let t = text.trim();
    !t.contains(char::is_whitespace) && (t.starts_with("https://") || t.starts_with("http://"))
}

// ---------------------------------------------------------------- plan

/// What a found item turns into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Replaces the one that already exists, keeping its identity.
    Update,
    /// Adds it next to the existing one.
    Copy,
    /// Leaves the existing one as it is.
    Skip,
}

#[derive(Clone, Debug)]
pub enum Found {
    Collection(Collection),
    Environment(Environment),
    Globals(Vec<KeyValue>),
}

/// Where an environment's variables go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvTarget {
    /// Shared by every collection.
    All,
    /// For one collection: an existing one, or one being imported (its id
    /// in the plan).
    Collection(Uuid),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub found: Found,
    pub include: bool,
    /// The collection or environment with the same name already in the
    /// workspace.
    pub existing: Option<Uuid>,
    pub action: Action,
    /// For environments.
    pub target: EnvTarget,
    /// For collections: request types of authorization that are not
    /// supported, as found in the file, with how many requests use them.
    pub auth_gaps: BTreeMap<String, usize>,
}

impl Entry {
    pub fn name(&self) -> String {
        match &self.found {
            Found::Collection(c) => c.name.clone(),
            Found::Environment(e) => e.name.clone(),
            Found::Globals(_) => t!("Global variables").to_string(),
        }
    }

    /// Whether it will change anything.
    pub fn active(&self) -> bool {
        self.include && !(self.existing.is_some() && self.action == Action::Skip)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub entries: Vec<Entry>,
    /// Files that were neither a collection, an environment, global
    /// variables nor an OpenAPI spec.
    pub unknown: Vec<String>,
    /// Files that could not be read, with why.
    pub failed: Vec<(String, String)>,
}

/// Unwraps `{"collection": {...}}` and `{"environment": {...}}`, the shape
/// some APIs and shared links answer with.
fn unwrap(v: Value) -> Value {
    if let Value::Object(o) = &v {
        if o.len() <= 2 {
            for k in ["collection", "environment"] {
                if let Some(inner) = o.get(k) {
                    if inner.get("item").is_some() || inner.get("values").is_some() {
                        return inner.clone();
                    }
                }
            }
        }
    }
    v
}

/// Global variables files say so in a `..._variable_scope` field.
fn is_globals(v: &Value) -> bool {
    v.as_object()
        .map(|o| o.iter().any(|(k, val)| k.ends_with("_variable_scope") && val.as_str() == Some("globals")))
        .unwrap_or(false)
}

const AUTH_TYPES: &[&str] = &["noauth", "inherit", "bearer", "basic", "apikey", "oauth2", "digest", "awsv4"];

/// Counts the authorization types that come in as inherited because
/// Reqster does not have them.
fn auth_gaps(v: &Value, out: &mut BTreeMap<String, usize>) {
    match v {
        Value::Object(o) => {
            if let Some(t) = o.get("auth").and_then(|a| a.get("type")).and_then(|t| t.as_str()) {
                if !AUTH_TYPES.contains(&t) {
                    *out.entry(t.to_string()).or_default() += 1;
                }
            }
            for (k, x) in o {
                if k != "auth" {
                    auth_gaps(x, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| auth_gaps(x, out)),
        _ => {}
    }
}

/// Reads every source and matches what it finds against the workspace.
pub fn plan(sources: Vec<Source>, ws: &Workspace) -> Plan {
    let mut p = read(sources);
    p.match_workspace(ws);
    p
}

/// Reads every source, without looking at the workspace yet (so it can run
/// away from the window); [`Plan::match_workspace`] does that part.
pub fn read(sources: Vec<Source>) -> Plan {
    let mut p = Plan::default();
    let mut globals: Vec<KeyValue> = Vec::new();
    let mut saw_globals = false;
    for s in sources {
        let v = match crate::openapi::parse_text(&s.text) {
            Ok(v) => unwrap(v),
            Err(e) => {
                p.failed.push((s.name, e));
                continue;
            }
        };
        if is_globals(&v) {
            saw_globals = true;
            for kv in interchange::environment_from_value(&v).variables {
                match globals.iter_mut().find(|g| g.key == kv.key) {
                    Some(g) => *g = kv,
                    None => globals.push(kv),
                }
            }
            continue;
        }
        let text = serde_json::to_string(&v).unwrap_or_default();
        match interchange::import(&text) {
            Ok(interchange::Imported::Collection(c)) => {
                let mut gaps = BTreeMap::new();
                auth_gaps(&v, &mut gaps);
                p.entries.push(Entry {
                    found: Found::Collection(c),
                    include: true,
                    existing: None,
                    action: Action::Update,
                    target: EnvTarget::All,
                    auth_gaps: gaps,
                });
            }
            Ok(interchange::Imported::Environment(e)) => {
                p.entries.push(Entry {
                    found: Found::Environment(e),
                    include: true,
                    existing: None,
                    action: Action::Update,
                    target: EnvTarget::All,
                    auth_gaps: BTreeMap::new(),
                });
            }
            Err(_) => p.unknown.push(s.name),
        }
    }
    if saw_globals {
        p.entries.push(Entry {
            found: Found::Globals(globals),
            include: true,
            existing: None,
            action: Action::Update,
            target: EnvTarget::All,
            auth_gaps: BTreeMap::new(),
        });
    }
    // Collections first, then environments, then globals.
    p.entries.sort_by_key(|e| match e.found {
        Found::Collection(_) => 0,
        Found::Environment(_) => 1,
        Found::Globals(_) => 2,
    });
    // With one collection in the import, its environments are for it.
    let colls: Vec<Uuid> = p
        .entries
        .iter()
        .filter_map(|e| match &e.found {
            Found::Collection(c) => Some(c.id),
            _ => None,
        })
        .collect();
    let target = if colls.len() == 1 { EnvTarget::Collection(colls[0]) } else { EnvTarget::All };
    for i in 0..p.entries.len() {
        if matches!(p.entries[i].found, Found::Environment(_)) {
            p.entries[i].target = target;
        }
    }
    p
}

impl Plan {
    /// Marks what already exists in the workspace.
    pub fn match_workspace(&mut self, ws: &Workspace) {
        for e in self.entries.iter_mut() {
            if let Found::Collection(c) = &e.found {
                e.existing = ws.collections.iter().find(|x| x.name.eq_ignore_ascii_case(&c.name)).map(|x| x.id);
            }
        }
        self.refresh_existing(ws);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Collections being imported (included), with their plan id and name.
    pub fn collections(&self) -> Vec<(Uuid, String)> {
        self.entries
            .iter()
            .filter(|e| e.active())
            .filter_map(|e| match &e.found {
                Found::Collection(c) => Some((c.id, c.name.clone())),
                _ => None,
            })
            .collect()
    }

    /// The workspace id a collection target ends up with.
    fn final_collection(&self, id: Uuid) -> Uuid {
        self.entries
            .iter()
            .find_map(|e| match &e.found {
                Found::Collection(c) if c.id == id && e.existing.is_some() && e.action == Action::Update => e.existing,
                _ => None,
            })
            .unwrap_or(id)
    }

    /// Recomputes which environments already exist: an environment with
    /// the same name that already has variables for the same place.
    pub fn refresh_existing(&mut self, ws: &Workspace) {
        let finals: Vec<(usize, Option<Uuid>)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match (&e.found, e.target) {
                (Found::Environment(_), EnvTarget::Collection(c)) => Some((i, Some(self.final_collection(c)))),
                (Found::Environment(_), EnvTarget::All) => Some((i, None)),
                _ => None,
            })
            .collect();
        for (i, coll) in finals {
            let Found::Environment(env) = &self.entries[i].found else { continue };
            let existing = ws.environments.iter().find(|x| x.name.eq_ignore_ascii_case(&env.name));
            self.entries[i].existing = existing
                .filter(|x| match coll {
                    None => !x.variables.is_empty(),
                    Some(c) => x.collections.iter().any(|s| s.collection == c),
                })
                .map(|x| x.id);
        }
    }

    /// How many entries will change something.
    pub fn active_count(&self) -> usize {
        self.entries.iter().filter(|e| e.active()).count()
    }

    /// What will not work the same, over the included collections.
    pub fn warnings(&self) -> Vec<String> {
        let mut members: BTreeMap<String, usize> = BTreeMap::new();
        let mut auth: BTreeMap<String, usize> = BTreeMap::new();
        for e in self.entries.iter().filter(|e| e.active()) {
            if let Found::Collection(c) = &e.found {
                for code in all_scripts(c) {
                    let mut seen = HashSet::new();
                    for m in unsupported_members(code) {
                        if seen.insert(m.clone()) {
                            *members.entry(m).or_default() += 1;
                        }
                    }
                }
                for (k, n) in &e.auth_gaps {
                    *auth.entry(k.clone()).or_default() += n;
                }
            }
        }
        let mut out = Vec::new();
        for (m, n) in members {
            out.push(if n == 1 {
                t!("1 script uses {m}, which Reqster does not have. It is kept as written.", m = m)
            } else {
                t!("{n} scripts use {m}, which Reqster does not have. They are kept as written.", n = n, m = m)
            });
        }
        for (k, n) in auth {
            out.push(if n == 1 {
                t!("1 item uses {k} authorization, which Reqster does not have. It comes in without it.", k = k)
            } else {
                t!("{n} items use {k} authorization, which Reqster does not have. They come in without it.", n = n, k = k)
            });
        }
        out
    }
}

fn all_scripts(c: &Collection) -> Vec<&str> {
    fn walk<'a>(items: &'a [Item], out: &mut Vec<&'a str>) {
        for it in items {
            match it {
                Item::Folder(f) => {
                    out.push(&f.scripts.pre_request);
                    out.push(&f.scripts.tests);
                    walk(&f.items, out);
                }
                Item::Request(r) => {
                    out.push(&r.scripts.pre_request);
                    out.push(&r.scripts.tests);
                }
            }
        }
    }
    let mut out = vec![c.scripts.pre_request.as_str(), c.scripts.tests.as_str()];
    walk(&c.items, &mut out);
    out.retain(|s| !s.trim().is_empty());
    out
}

const SCRIPT_API: &[&str] = &[
    "environment",
    "collectionVariables",
    "globals",
    "variables",
    "iterationData",
    "request",
    "response",
    "info",
    "expect",
    "test",
    "sendRequest",
    "execution",
];

/// The `rq.x` members a script uses that the script API does not have.
fn unsupported_members(code: &str) -> Vec<String> {
    let mut out = Vec::new();
    let b = code.as_bytes();
    let mut i = 0;
    while let Some(pos) = code[i..].find("rq.") {
        let start = i + pos;
        i = start + 3;
        if start > 0 && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_' || b[start - 1] == b'.') {
            continue;
        }
        let name: String = code[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if name.is_empty() {
            continue;
        }
        if !SCRIPT_API.contains(&name.as_str()) {
            out.push(format!("rq.{name}"));
        } else if name == "execution" {
            let rest = &code[i + name.len()..];
            if let Some(sub) = rest.strip_prefix('.') {
                let s: String = sub.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                if !s.is_empty() && s != "skipRequest" {
                    out.push(format!("rq.execution.{s}"));
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------- summaries

fn request_paths(items: &[Item], prefix: &str, out: &mut HashSet<String>) {
    for it in items {
        match it {
            Item::Request(r) => {
                out.insert(format!("{prefix}{}", r.name));
            }
            Item::Folder(f) => request_paths(&f.items, &format!("{prefix}{}/", f.name), out),
        }
    }
}

fn folder_count(items: &[Item]) -> usize {
    items
        .iter()
        .map(|i| match i {
            Item::Folder(f) => 1 + folder_count(&f.items),
            _ => 0,
        })
        .sum()
}

fn count(n: usize, one: impl Into<String>, many: impl FnOnce() -> String) -> String {
    if n == 1 {
        one.into()
    } else {
        many()
    }
}

/// One line on what an entry brings, and what changes for an existing one.
pub fn summary(e: &Entry, ws: &Workspace) -> String {
    match &e.found {
        Found::Collection(c) => {
            let n = c.requests().len();
            let mut parts = vec![count(n, t!("1 request"), || t!("{n} requests", n = n))];
            let f = folder_count(&c.items);
            if f > 0 {
                parts.push(count(f, t!("1 folder"), || t!("{n} folders", n = f)));
            }
            match e.existing.and_then(|id| ws.collection(id)) {
                Some(old) if e.action == Action::Update => {
                    let (mut a, mut b) = (HashSet::new(), HashSet::new());
                    request_paths(&old.items, "", &mut a);
                    request_paths(&c.items, "", &mut b);
                    let added = b.difference(&a).count();
                    let gone = a.difference(&b).count();
                    if added > 0 {
                        parts.push(count(added, t!("1 new"), || t!("{n} new", n = added)));
                    }
                    if gone > 0 {
                        parts.push(count(gone, t!("1 removed"), || t!("{n} removed", n = gone)));
                    }
                    if added == 0 && gone == 0 {
                        parts.push(t!("same requests").to_string());
                    }
                }
                _ => {
                    if !c.variables.is_empty() {
                        parts.push(count(c.variables.len(), t!("1 variable"), || t!("{n} variables", n = c.variables.len())));
                    }
                }
            }
            parts.join(" · ")
        }
        Found::Environment(env) => {
            let mut parts = vec![count(env.variables.len(), t!("1 variable"), || t!("{n} variables", n = env.variables.len()))];
            if e.action == Action::Update {
                if let Some(old) = e.existing.and_then(|id| ws.environments.iter().find(|x| x.id == id)) {
                    let keys: HashSet<&str> = env_list(old, e.target, |c| c).iter().map(|k| k.key.as_str()).collect();
                    let added = env.variables.iter().filter(|k| !keys.contains(k.key.as_str())).count();
                    if added > 0 {
                        parts.push(count(added, t!("1 new"), || t!("{n} new", n = added)));
                    }
                }
            }
            parts.join(" · ")
        }
        Found::Globals(list) => {
            let (mut added, mut changed) = (0, 0);
            for kv in list {
                match ws.globals.iter().find(|g| g.key == kv.key) {
                    None => added += 1,
                    Some(g) if !kv.value.is_empty() && g.value != kv.value => changed += 1,
                    _ => {}
                }
            }
            let mut parts = vec![count(list.len(), t!("1 variable"), || t!("{n} variables", n = list.len()))];
            if added > 0 {
                parts.push(count(added, t!("1 new"), || t!("{n} new", n = added)));
            }
            if changed > 0 {
                parts.push(count(changed, t!("1 changes value"), || t!("{n} change value", n = changed)));
            }
            parts.join(" · ")
        }
    }
}

fn env_list(env: &Environment, target: EnvTarget, map: impl Fn(Uuid) -> Uuid) -> &[KeyValue] {
    match target {
        EnvTarget::All => &env.variables,
        EnvTarget::Collection(c) => {
            let c = map(c);
            env.collections.iter().find(|s| s.collection == c).map(|s| s.variables.as_slice()).unwrap_or(&[])
        }
    }
}

// ---------------------------------------------------------------- apply

/// The new list, keeping a value the person already had where the file
/// brings it empty (secrets usually come out blank).
pub fn merge_values(old: &[KeyValue], new: Vec<KeyValue>) -> Vec<KeyValue> {
    let by_key: HashMap<&str, &KeyValue> = old.iter().map(|k| (k.key.as_str(), k)).collect();
    new.into_iter()
        .map(|mut kv| {
            if let Some(o) = by_key.get(kv.key.as_str()) {
                if kv.value.is_empty() && (!o.value.is_empty() || !o.sealed.is_empty()) {
                    kv.value = o.value.clone();
                    kv.sealed = o.sealed.clone();
                    kv.secret = kv.secret || o.secret;
                } else if o.secret {
                    kv.secret = true;
                }
            }
            kv
        })
        .collect()
}

/// Gives the new items the ids of the old ones with the same name and kind
/// at the same place, so open tabs and history keep pointing at them.
fn keep_ids(old: &[Item], new: &mut [Item]) {
    let mut used = HashSet::new();
    for it in new.iter_mut() {
        let found = old.iter().find(|o| {
            !used.contains(&o.id())
                && o.name() == it.name()
                && matches!((o, &*it), (Item::Folder(_), Item::Folder(_)) | (Item::Request(_), Item::Request(_)))
        });
        let Some(o) = found else { continue };
        used.insert(o.id());
        match (o, it) {
            (Item::Folder(of), Item::Folder(nf)) => {
                nf.id = of.id;
                nf.variables = merge_values(&of.variables, std::mem::take(&mut nf.variables));
                keep_ids(&of.items, &mut nf.items);
            }
            (Item::Request(or), Item::Request(nr)) => {
                nr.id = or.id;
                // Local per-request settings are not in the file.
                nr.settings = or.settings.clone();
                nr.auto_headers_off = or.auto_headers_off.clone();
                for ex in nr.examples.iter_mut() {
                    if let Some(oe) = or.examples.iter().find(|e| e.name == ex.name) {
                        ex.id = oe.id;
                    }
                }
            }
            _ => {}
        }
    }
}

/// What [`apply`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub added: usize,
    pub updated: usize,
    /// The first collection added or updated, to show it.
    pub first_collection: Option<Uuid>,
}

pub fn apply(plan: Plan, ws: &mut Workspace) -> Applied {
    let mut out = Applied::default();
    // Plan collection id -> workspace id.
    let mut ids: HashMap<Uuid, Uuid> = HashMap::new();
    let entries = plan.entries;
    for e in entries.iter().filter(|e| e.active()) {
        let Found::Collection(c) = &e.found else { continue };
        // Parsed for this import, so its ids are new and a copy never
        // clashes with the original.
        let mut c = c.clone();
        let plan_id = c.id;
        let target = e.existing.filter(|_| e.action == Action::Update).and_then(|id| ws.collections.iter().position(|x| x.id == id));
        match target {
            Some(ix) => {
                let old = &ws.collections[ix];
                c.id = old.id;
                c.keep_cookies = old.keep_cookies;
                c.variables = merge_values(&old.variables, std::mem::take(&mut c.variables));
                keep_ids(&old.items, &mut c.items);
                ids.insert(plan_id, c.id);
                ws.collections[ix] = c;
                out.updated += 1;
            }
            None => {
                ids.insert(plan_id, c.id);
                ws.collections.push(c);
                out.added += 1;
            }
        }
        out.first_collection.get_or_insert(ids[&plan_id]);
    }
    for e in entries.iter().filter(|e| e.active()) {
        match &e.found {
            Found::Environment(env) => {
                let target = match e.target {
                    EnvTarget::All => EnvTarget::All,
                    EnvTarget::Collection(c) => EnvTarget::Collection(*ids.get(&c).unwrap_or(&c)),
                };
                let into = e
                    .existing
                    .filter(|_| e.action == Action::Update)
                    .or_else(|| {
                        // An environment with the same name that has nothing for
                        // this place yet takes the variables there.
                        if e.existing.is_some() {
                            return None;
                        }
                        match target {
                            EnvTarget::Collection(_) => ws.environments.iter().find(|x| x.name.eq_ignore_ascii_case(&env.name)).map(|x| x.id),
                            EnvTarget::All => ws
                                .environments
                                .iter()
                                .find(|x| x.name.eq_ignore_ascii_case(&env.name) && x.variables.is_empty())
                                .map(|x| x.id),
                        }
                    })
                    .and_then(|id| ws.environments.iter().position(|x| x.id == id));
                match into {
                    Some(ix) => {
                        let old = &mut ws.environments[ix];
                        match target {
                            EnvTarget::All => old.variables = merge_values(&old.variables, env.variables.clone()),
                            EnvTarget::Collection(c) => match old.collections.iter_mut().find(|s| s.collection == c) {
                                Some(s) => s.variables = merge_values(&s.variables, env.variables.clone()),
                                None => old.collections.push(EnvSection { collection: c, variables: env.variables.clone() }),
                            },
                        }
                        out.updated += 1;
                    }
                    None => {
                        let mut n = env.clone();
                        n.id = Uuid::new_v4();
                        if let EnvTarget::Collection(c) = target {
                            let vars = std::mem::take(&mut n.variables);
                            n.collections = vec![EnvSection { collection: c, variables: vars }];
                        }
                        ws.environments.push(n);
                        out.added += 1;
                    }
                }
            }
            Found::Globals(list) => {
                for kv in list {
                    match ws.globals.iter_mut().find(|g| g.key == kv.key) {
                        Some(g) => {
                            if !kv.value.is_empty() {
                                g.value = kv.value.clone();
                                g.sealed.clear();
                            }
                            g.secret = g.secret || kv.secret;
                        }
                        None => ws.globals.push(kv.clone()),
                    }
                }
                out.updated += 1;
            }
            Found::Collection(_) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coll_json(name: &str, reqs: &[&str]) -> String {
        let items: Vec<String> = reqs
            .iter()
            .map(|r| format!(r#"{{"name":"{r}","request":{{"method":"GET","url":"https://x/{r}"}}}}"#))
            .collect();
        format!(
            r#"{{"info":{{"name":"{name}","schema":"collection/v2.1.0/collection.json"}},"item":[{{"name":"F","item":[{}]}}],"variable":[{{"key":"token","value":""}}]}}"#,
            items.join(",")
        )
    }

    fn src(name: &str, text: String) -> Source {
        Source { name: name.into(), text }
    }

    #[test]
    fn plans_collections_environments_and_globals() {
        let ws = Workspace::default();
        let p = plan(
            vec![
                src("env.json", r#"{"name":"Dev","values":[{"key":"a","value":"1"}]}"#.into()),
                src("c.json", coll_json("Billing", &["list", "get"])),
                src("g.json", r#"{"name":"G","values":[{"key":"g","value":"1"}],"x_variable_scope":"globals"}"#.into()),
                src("notes.json", r#"{"hello":1}"#.into()),
                src("bad.json", "{".into()),
            ],
            &ws,
        );
        assert_eq!(p.entries.len(), 3);
        assert!(matches!(p.entries[0].found, Found::Collection(_)));
        assert!(matches!(p.entries[1].found, Found::Environment(_)));
        assert!(matches!(p.entries[2].found, Found::Globals(_)));
        // One collection: the environment is for it.
        let cid = match &p.entries[0].found {
            Found::Collection(c) => c.id,
            _ => unreachable!(),
        };
        assert_eq!(p.entries[1].target, EnvTarget::Collection(cid));
        assert_eq!(p.unknown, vec!["notes.json".to_string()]);
        assert_eq!(p.failed.len(), 1);
        let mut ws = ws;
        let a = apply(p, &mut ws);
        assert_eq!(a.added, 2);
        assert_eq!(ws.collections.len(), 1);
        assert_eq!(ws.environments[0].collections[0].collection, ws.collections[0].id);
        assert!(ws.environments[0].variables.is_empty());
        assert_eq!(ws.globals[0].key, "g");
    }

    #[test]
    fn update_keeps_ids_values_and_removes_what_is_gone() {
        let mut ws = Workspace::default();
        apply(plan(vec![src("c.json", coll_json("Users", &["a", "b"]))], &ws), &mut ws);
        let old = ws.collections[0].clone();
        let old_a = old.requests().iter().find(|(_, r)| r.name == "a").unwrap().1.id;
        ws.collections[0].variables[0].value = "secret".into();
        ws.collections[0].keep_cookies = false;

        let p = plan(vec![src("c.json", coll_json("users", &["a", "c"]))], &ws);
        assert_eq!(p.entries[0].existing, Some(old.id));
        assert_eq!(p.entries[0].action, Action::Update);
        let s = summary(&p.entries[0], &ws);
        assert!(s.contains("1 new") && s.contains("1 removed"), "{s}");
        let a = apply(p, &mut ws);
        assert_eq!(a.updated, 1);
        assert_eq!(ws.collections.len(), 1);
        let c = &ws.collections[0];
        assert_eq!(c.id, old.id);
        assert!(!c.keep_cookies);
        assert_eq!(c.variables[0].value, "secret");
        let names: Vec<_> = c.requests().iter().map(|(_, r)| r.name.clone()).collect();
        assert_eq!(names, vec!["a", "c"]);
        assert_eq!(c.requests().iter().find(|(_, r)| r.name == "a").unwrap().1.id, old_a);
    }

    #[test]
    fn copy_and_skip() {
        let mut ws = Workspace::default();
        apply(plan(vec![src("c.json", coll_json("Users", &["a"]))], &ws), &mut ws);
        let mut p = plan(vec![src("c.json", coll_json("Users", &["a"]))], &ws);
        p.entries[0].action = Action::Copy;
        apply(p, &mut ws);
        assert_eq!(ws.collections.len(), 2);
        assert_ne!(ws.collections[0].id, ws.collections[1].id);
        let mut p = plan(vec![src("c.json", coll_json("Users", &["b"]))], &ws);
        p.entries[0].action = Action::Skip;
        assert_eq!(p.active_count(), 0);
        apply(p, &mut ws);
        assert_eq!(ws.collections.len(), 2);
    }

    #[test]
    fn environments_group_by_collection() {
        let mut ws = Workspace::default();
        apply(
            plan(
                vec![
                    src("a.json", coll_json("A", &["x"])),
                    src("dev.json", r#"{"name":"Dev","values":[{"key":"url","value":"a"}]}"#.into()),
                ],
                &ws,
            ),
            &mut ws,
        );
        apply(
            plan(
                vec![
                    src("b.json", coll_json("B", &["y"])),
                    src("dev.json", r#"{"name":"Dev","values":[{"key":"url","value":"b"}]}"#.into()),
                ],
                &ws,
            ),
            &mut ws,
        );
        assert_eq!(ws.environments.len(), 1);
        assert_eq!(ws.environments[0].collections.len(), 2);
    }

    #[test]
    fn warns_about_missing_script_api_and_auth() {
        let ws = Workspace::default();
        let text = r#"{"info":{"name":"W"},"item":[{"name":"r","request":{"method":"GET","url":"u","auth":{"type":"hawk"}},
            "event":[{"listen":"test","script":{"exec":["pm.visualizer.set('x'); pm.test('t', () => {}); pm.execution.setNextRequest(null);"]}}]}]}"#;
        let p = plan(vec![src("w.json", text.into())], &ws);
        let w = p.warnings().join("\n");
        assert!(w.contains("rq.visualizer"), "{w}");
        assert!(w.contains("rq.execution.setNextRequest"), "{w}");
        assert!(w.contains("hawk"), "{w}");
        assert!(!w.contains("rq.test"), "{w}");
    }

    #[test]
    fn reads_wrapped_files_zip_and_links() {
        let ws = Workspace::default();
        let wrapped = format!(r#"{{"collection":{}}}"#, coll_json("Z", &["a"]));
        let p = plan(vec![src("z.json", wrapped)], &ws);
        assert_eq!(p.entries.len(), 1);

        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o: zip::write::SimpleFileOptions = Default::default();
            use std::io::Write;
            z.start_file("collection/c.json", o).unwrap();
            z.write_all(coll_json("Z", &["a"]).as_bytes()).unwrap();
            z.start_file("archive.json", o).unwrap();
            z.write_all(b"{}").unwrap();
            z.start_file("readme.txt", o).unwrap();
            z.write_all(b"hi").unwrap();
            z.finish().unwrap();
        }
        let s = sources_from_bytes("x.zip", buf.into_inner()).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "collection/c.json");

        assert_eq!(
            raw_link("https://github.com/o/r/blob/main/a/b.json"),
            "https://raw.githubusercontent.com/o/r/main/a/b.json"
        );
        assert!(is_link(" https://x.io/a.json "));
        assert!(!is_link("curl https://x"));
    }
}
