//! How a synced space is laid out in its Git repo: YAML files that a person
//! can read and edit, one per request, with folders as real folders.
//!
//! ```text
//! reqster.yml                               what wrote the repo, and its format
//! globals.yml                               global variables
//! environments/<environment>.yml
//! collections/<collection>/collection.yml   the collection's own settings
//! collections/<collection>/<request>.yml
//! collections/<collection>/<folder>/folder.yml
//! collections/<collection>/<folder>/<request>.yml
//! ```
//!
//! Files are named after what they hold. Each one keeps only what differs
//! from the defaults, so a request with no headers has no `headers:` line,
//! and ends with its id, so a file renamed by hand is still the same
//! request. `order` is its place among the others in its folder; files
//! without one go last, by name.
//!
//! The format before (1) had one JSON file per collection and per
//! environment. It is still read, and replaced the next time the repo is
//! written.

use std::collections::HashSet;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_norway::{Mapping, Value};

use crate::gitsync::Content;
use crate::model::{Collection, Environment, Folder, Item, KeyValue, Request};
use crate::t;

/// Version of the layout written now.
pub const FORMAT: u64 = 2;

pub const MANIFEST: &str = "reqster.yml";
pub const GLOBALS: &str = "globals.yml";
pub const COLLECTIONS: &str = "collections";
pub const ENVIRONMENTS: &str = "environments";
pub const COLLECTION_FILE: &str = "collection.yml";
pub const FOLDER_FILE: &str = "folder.yml";
const ORDER: &str = "order";

/// Files of the format before, still read.
pub const LEGACY_MANIFEST: &str = "reqster.json";
pub const LEGACY_GLOBALS: &[&str] = &["globals.json", "globales.json"];
pub const LEGACY_DIRS: &[(&str, &str)] = &[("colecciones", COLLECTIONS), ("entornos", ENVIRONMENTS)];

/// What a file of the repo holds, to compare an old file with a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Manifest,
    Globals,
    Environment,
    Collection,
    Folder,
    Request,
}

/// A file to write: its path from the repo's root, with `/`.
#[derive(Clone, Debug)]
pub struct File {
    pub path: String,
    pub kind: Kind,
    pub bytes: Vec<u8>,
}

type R<T> = Result<T, String>;

// ---------------------------------------------------------------- writing

/// The files of the repo for this content.
pub fn render(c: &Content) -> R<Vec<File>> {
    let mut out = vec![File {
        path: MANIFEST.into(),
        kind: Kind::Manifest,
        bytes: format!("app: Reqster\nformat: {FORMAT}\n").into_bytes(),
    }];
    out.push(File { path: GLOBALS.into(), kind: Kind::Globals, bytes: yaml(&c.globals)? });
    let mut names = Names::default();
    for env in &c.environments {
        let path = format!("{ENVIRONMENTS}/{}", names.take(&env.name, ".yml"));
        out.push(File { path, kind: Kind::Environment, bytes: item_yaml(env, None)? });
    }
    let mut names = Names::default();
    for col in &c.collections {
        let dir = format!("{COLLECTIONS}/{}", names.take(&col.name, ""));
        let mut own = col.clone();
        own.items.clear();
        out.push(File { path: format!("{dir}/{COLLECTION_FILE}"), kind: Kind::Collection, bytes: item_yaml(&own, None)? });
        items(&dir, COLLECTION_FILE, &col.items, &mut out)?;
    }
    Ok(out)
}

fn items(dir: &str, own_file: &str, list: &[Item], out: &mut Vec<File>) -> R<()> {
    let mut names = Names::default();
    names.reserve(own_file);
    for (i, it) in list.iter().enumerate() {
        let order = Some(i as u64 + 1);
        match it {
            Item::Request(r) => {
                let path = format!("{dir}/{}", names.take(&r.name, ".yml"));
                out.push(File { path, kind: Kind::Request, bytes: item_yaml(r, order)? });
            }
            Item::Folder(f) => {
                let sub = format!("{dir}/{}", names.take(&f.name, ""));
                let mut own = f.clone();
                own.items.clear();
                out.push(File { path: format!("{sub}/{FOLDER_FILE}"), kind: Kind::Folder, bytes: item_yaml(&own, order)? });
                items(&sub, FOLDER_FILE, &f.items, out)?;
            }
        }
    }
    Ok(())
}

fn yaml<T: Serialize>(v: &T) -> R<Vec<u8>> {
    serde_norway::to_string(v).map(String::into_bytes).map_err(|e| e.to_string())
}

/// A request, folder, collection or environment, with what equals its
/// default left out, its place, and its id last.
fn item_yaml<T>(v: &T, order: Option<u64>) -> R<Vec<u8>>
where
    T: Serialize + DeserializeOwned + PartialEq,
{
    let full = serde_norway::to_value(v).map_err(|e| e.to_string())?;
    let mut doc = lean(v, full);
    if let Value::Mapping(m) = &mut doc {
        // Name first, then the place, the rest, and the id last: the name
        // is what a person looks for, the id what Reqster does.
        let mut sorted = Mapping::new();
        let id = m.shift_remove("id");
        if let Some(name) = m.shift_remove("name") {
            sorted.insert("name".into(), name);
        }
        if let Some(o) = order {
            sorted.insert(ORDER.into(), o.into());
        }
        for (k, val) in std::mem::take(m) {
            sorted.insert(k, val);
        }
        if let Some(id) = id {
            sorted.insert("id".into(), id);
        }
        *m = sorted;
    }
    yaml(&doc)
}

/// `full` without what equals the defaults, if reading it back gives `v`
/// again; otherwise with as much left out as can be.
fn lean<T>(v: &T, full: Value) -> Value
where
    T: Serialize + DeserializeOwned + PartialEq,
{
    let defaults = default_of::<T>();
    let mut both = full.clone();
    if let Some(d) = &defaults {
        drop_defaults(&mut both, d, true);
    }
    drop_empty(&mut both);
    let mut only_empty = full.clone();
    drop_empty(&mut only_empty);
    let mut only_defaults = full.clone();
    if let Some(d) = &defaults {
        drop_defaults(&mut only_defaults, d, true);
    }
    for doc in [both, only_empty, only_defaults] {
        if serde_norway::from_value::<T>(doc.clone()).is_ok_and(|back| back == *v) {
            return doc;
        }
    }
    full
}

/// What a value of `T` holds when its file only gives a name.
fn default_of<T: Serialize + DeserializeOwned>() -> Option<Value> {
    let mut m = Mapping::new();
    m.insert("name".into(), "".into());
    let v: T = serde_norway::from_value(Value::Mapping(m)).ok()?;
    serde_norway::to_value(&v).ok()
}

/// Fields a request file always shows, though they hold the default.
const ALWAYS: &[&str] = &["id", "name", "method", "url"];

fn drop_defaults(doc: &mut Value, defaults: &Value, top: bool) {
    let (Value::Mapping(m), Value::Mapping(d)) = (doc, defaults) else { return };
    let keys: Vec<Value> = m.keys().cloned().collect();
    for k in keys {
        if top && k.as_str().is_some_and(|k| ALWAYS.contains(&k)) {
            continue;
        }
        let Some(dv) = d.get(&k) else { continue };
        if m.get(&k) == Some(dv) {
            m.shift_remove(&k);
        } else if let Some(v) = m.get_mut(&k) {
            drop_defaults(v, dv, false);
        }
    }
}

/// Leaves out empty texts, lists and groups, and `enabled: true`, which is
/// what a row has when the file does not say.
fn drop_empty(doc: &mut Value) {
    match doc {
        Value::Mapping(m) => {
            let keys: Vec<Value> = m.keys().cloned().collect();
            for k in keys {
                let Some(v) = m.get_mut(&k) else { continue };
                drop_empty(v);
                let gone = match v {
                    Value::Null => true,
                    Value::String(s) => s.is_empty(),
                    Value::Sequence(s) => s.is_empty(),
                    Value::Mapping(x) => x.is_empty(),
                    Value::Bool(true) => k.as_str() == Some("enabled"),
                    _ => false,
                };
                if gone && !k.as_str().is_some_and(|k| k == "name") {
                    m.shift_remove(&k);
                }
            }
        }
        Value::Sequence(s) => s.iter_mut().for_each(drop_empty),
        _ => {}
    }
}

/// Names of the files in one folder of the repo, so two never clash, also
/// on disks that do not tell capitals apart.
#[derive(Default)]
struct Names(HashSet<String>);

impl Names {
    fn reserve(&mut self, name: &str) {
        self.0.insert(name.to_lowercase());
    }

    fn take(&mut self, name: &str, ext: &str) -> String {
        let base = file_stem(name);
        let mut n = 1;
        loop {
            let cand = if n == 1 { format!("{base}{ext}") } else { format!("{base} {n}{ext}") };
            if self.0.insert(cand.to_lowercase()) {
                return cand;
            }
            n += 1;
        }
    }
}

/// Longest file or folder name written, in characters.
const MAX_STEM: usize = 60;

/// A name that works as a file name on every system.
pub fn file_stem(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c })
        .collect();
    let mut s = clean.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).trim().to_string();
    // Short enough that a few nested folders stay inside Windows' path
    // limit, along with the folder Reqster keeps the repo in.
    if s.chars().count() > MAX_STEM {
        s = s.chars().take(MAX_STEM).collect::<String>().trim_end_matches(['.', ' ']).to_string();
    }
    if s.is_empty() {
        s = "Untitled".into();
    }
    let upper = s.split('.').next().unwrap_or("").to_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT")) && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        s = match s.split_once('.') {
            Some((first, rest)) => format!("{first}_.{rest}"),
            None => format!("{s}_"),
        };
    }
    s
}

// ---------------------------------------------------------------- reading

/// Whether two versions of a file say the same thing, though written in
/// another layout (by hand, or by an older version): rewriting it would
/// make a commit that changes nothing.
pub fn same(kind: Kind, old: &[u8], new: &[u8]) -> bool {
    fn eq<T: DeserializeOwned + PartialEq>(old: &[u8], new: &[u8]) -> bool {
        match (parse::<T>(old, "", false), parse::<T>(new, "", false)) {
            (Ok(a), Ok(b)) => a.0 == b.0 && a.1 == b.1,
            _ => false,
        }
    }
    match kind {
        Kind::Manifest => old == new,
        Kind::Globals => eq::<Vec<KeyValue>>(old, new),
        Kind::Environment => eq::<Environment>(old, new),
        Kind::Collection => eq::<Collection>(old, new),
        Kind::Folder => eq::<Folder>(old, new),
        Kind::Request => eq::<Request>(old, new),
    }
}

/// Reads a file: its content and its place. A missing name is taken from
/// the file's name.
fn parse<T: DeserializeOwned>(bytes: &[u8], stem: &str, name_from_stem: bool) -> R<(T, Option<u64>)> {
    let mut v: Value = serde_norway::from_slice(bytes).map_err(|e| e.to_string())?;
    let mut order = None;
    if let Value::Mapping(m) = &mut v {
        order = m.shift_remove(ORDER).and_then(|o| o.as_u64());
        if name_from_stem && !m.contains_key("name") {
            m.insert("name".into(), stem.into());
        }
    }
    let t = serde_norway::from_value(v).map_err(|e| e.to_string())?;
    Ok((t, order))
}

fn bad(path: &Path, e: impl std::fmt::Display) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    t!("The repo file {file} is not valid: {e}", file = name, e = e)
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn read<T: DeserializeOwned>(path: &Path) -> R<(T, Option<u64>)> {
    let bytes = std::fs::read(path).map_err(|e| bad(path, e))?;
    if path.extension().is_some_and(|x| x == "json") {
        return serde_json::from_slice(&bytes).map(|t| (t, None)).map_err(|e| bad(path, e));
    }
    parse(&bytes, &stem(path), true).map_err(|e| bad(path, e))
}

fn is_yaml(p: &Path) -> bool {
    p.extension().is_some_and(|x| x == "yml" || x == "yaml")
}

fn entries(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = match std::fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(_) => Vec::new(),
    };
    v.sort();
    v
}

/// Puts things in their order; those without one go last, by name.
fn by_order<T>(mut v: Vec<(T, Option<u64>, String)>) -> Vec<T> {
    v.sort_by(|a, b| a.1.unwrap_or(u64::MAX).cmp(&b.1.unwrap_or(u64::MAX)).then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase())));
    v.into_iter().map(|x| x.0).collect()
}

/// The format the repo was written in, from its manifest. A repo written by
/// a newer Reqster is not touched, so nothing of it is lost.
pub fn check_format(dir: &Path) -> R<()> {
    match std::fs::read_to_string(dir.join(MANIFEST)) {
        Ok(text) => check_manifest(&text),
        Err(_) => Ok(()),
    }
}

/// Fails when the manifest's text says a newer format than this one.
pub fn check_manifest(text: &str) -> R<()> {
    let v: Value = serde_norway::from_str(text).unwrap_or(Value::Null);
    match v.get("format").and_then(Value::as_u64) {
        Some(f) if f > FORMAT => Err(t!("This repo was saved by a newer version of Reqster. Update the app to sync it.").into()),
        _ => Ok(()),
    }
}

/// Whether the repo is still in the format before, which writing replaces.
pub fn is_legacy(dir: &Path) -> bool {
    dir.join(LEGACY_MANIFEST).exists() && !dir.join(MANIFEST).exists()
}

/// Reads what the repo holds, in either format. Order of collections and
/// environments is left to the caller.
pub fn read_all(dir: &Path) -> R<Content> {
    check_format(dir)?;
    let pick = |new: &str| {
        let p = dir.join(new);
        if p.exists() {
            return p;
        }
        LEGACY_DIRS.iter().find(|(_, n)| *n == new).map(|(old, _)| dir.join(old)).filter(|p| p.exists()).unwrap_or(p)
    };
    let mut collections = Vec::new();
    for p in entries(&pick(COLLECTIONS)) {
        if p.is_dir() {
            collections.push(read_collection(&p)?);
        } else if p.extension().is_some_and(|x| x == "json") || is_yaml(&p) {
            collections.push(read::<Collection>(&p)?.0);
        }
    }
    let mut environments = Vec::new();
    for p in entries(&pick(ENVIRONMENTS)) {
        if p.is_file() && (p.extension().is_some_and(|x| x == "json") || is_yaml(&p)) {
            environments.push(read::<Environment>(&p)?.0);
        }
    }
    let globals_file = std::iter::once(GLOBALS).chain(LEGACY_GLOBALS.iter().copied()).map(|f| dir.join(f)).find(|p| p.exists());
    let globals = match globals_file {
        Some(p) => {
            let bytes = std::fs::read(&p).map_err(|e| bad(&p, e))?;
            if bytes.iter().all(u8::is_ascii_whitespace) {
                Vec::new()
            } else if p.extension().is_some_and(|x| x == "json") {
                serde_json::from_slice(&bytes).map_err(|e| bad(&p, e))?
            } else {
                serde_norway::from_slice::<Option<Vec<KeyValue>>>(&bytes).map_err(|e| bad(&p, e))?.unwrap_or_default()
            }
        }
        None => Vec::new(),
    };
    Ok(Content { collections, environments, globals })
}

fn read_collection(dir: &Path) -> R<Collection> {
    let own = dir.join(COLLECTION_FILE);
    let mut col: Collection = if own.exists() {
        read(&own)?.0
    } else {
        Collection::new(stem(dir))
    };
    col.items.extend(read_items(dir, COLLECTION_FILE)?);
    Ok(col)
}

fn read_items(dir: &Path, own_file: &str) -> R<Vec<Item>> {
    let mut found = Vec::new();
    for p in entries(dir) {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if p.is_dir() {
            if name.starts_with('.') {
                continue;
            }
            let own = p.join(FOLDER_FILE);
            let (mut f, order): (Folder, Option<u64>) = if own.exists() { read(&own)? } else { (Folder::new(stem(&p)), None) };
            f.items.extend(read_items(&p, FOLDER_FILE)?);
            found.push((Item::Folder(f), order, name));
        } else if is_yaml(&p) && name != own_file {
            let (r, order): (Request, Option<u64>) = read(&p)?;
            found.push((Item::Request(r), order, name));
        }
    }
    Ok(by_order(found))
}

/// What the files of a repo are about, for a conflict: "the request
/// \"Login\"", or the path when it is none of these.
pub fn describe(path: &str, text: &str) -> String {
    let p = Path::new(path);
    let own_file = path.ends_with(&format!("/{COLLECTION_FILE}")) || path.ends_with(&format!("/{FOLDER_FILE}"));
    let fallback = if own_file { p.parent().map(stem).unwrap_or_default() } else { stem(p) };
    let name = serde_norway::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(String::from))
        .unwrap_or(fallback);
    let in_dir = |d: &str| path.starts_with(&format!("{d}/")) || LEGACY_DIRS.iter().any(|(old, new)| *new == d && path.starts_with(&format!("{old}/")));
    let what = if in_dir(ENVIRONMENTS) {
        t!("the environment")
    } else if in_dir(COLLECTIONS) {
        let depth = path.matches('/').count();
        if path.ends_with(".json") || path.ends_with(&format!("/{COLLECTION_FILE}")) || depth == 1 {
            t!("the collection")
        } else if path.ends_with(&format!("/{FOLDER_FILE}")) {
            t!("the folder")
        } else {
            t!("the request")
        }
    } else {
        return path.to_string();
    };
    format!("{what} \"{name}\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Auth, BodyMode, Method, RawLang};

    fn sample() -> Content {
        let mut c = Collection::new("Shop: API");
        c.variables.push(KeyValue::new("baseUrl", "http://x"));
        let mut login = Request::new(Method::Post, "{{baseUrl}}/login");
        login.name = "Login".into();
        login.headers.push(KeyValue::new("Accept", "application/json"));
        let mut off = KeyValue::new("X-Debug", "1");
        off.enabled = false;
        login.headers.push(off);
        login.body.mode = BodyMode::Raw;
        login.body.raw_lang = RawLang::Json;
        login.body.raw = "{\n  \"user\": \"ana\",\n  \"pass\": \"{{pass}}\"\n}".into();
        login.auth = Auth::Bearer { token: "{{token}}".into() };
        let mut list = Request::new(Method::Get, "{{baseUrl}}/users");
        list.name = "List".into();
        let mut twin = Request::new(Method::Get, "{{baseUrl}}/users?all");
        twin.name = "list".into();
        let mut f = Folder::new("Orders");
        let mut cancel = Request::new(Method::Delete, "{{baseUrl}}/orders/:id");
        cancel.name = "Cancel / refund".into();
        f.items.push(Item::Request(cancel));
        let mut col_req = Request::new(Method::Get, "http://x");
        col_req.name = "collection".into();
        c.items = vec![Item::Request(login), Item::Folder(f), Item::Request(list), Item::Request(twin), Item::Request(col_req)];
        let mut env = Environment::new("Production");
        env.variables.push(KeyValue::new("pass", "secret"));
        Content { collections: vec![c], environments: vec![env], globals: vec![KeyValue::new("g", "1")] }
    }

    fn write(dir: &Path, files: &[File]) {
        for f in files {
            let p = dir.join(&f.path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, &f.bytes).unwrap();
        }
    }

    fn tmp() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("reqster-files-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn one_readable_file_per_request_and_back() {
        let c = sample();
        let files = render(&c).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "reqster.yml",
                "globals.yml",
                "environments/Production.yml",
                "collections/Shop- API/collection.yml",
                "collections/Shop- API/Login.yml",
                "collections/Shop- API/Orders/folder.yml",
                "collections/Shop- API/Orders/Cancel - refund.yml",
                "collections/Shop- API/List.yml",
                "collections/Shop- API/list 2.yml",
                "collections/Shop- API/collection 2.yml",
            ]
        );
        let login = String::from_utf8(files[4].bytes.clone()).unwrap();
        let id = match &c.collections[0].items[0] {
            Item::Request(r) => r.id,
            _ => unreachable!(),
        };
        assert_eq!(
            login,
            format!(
                "name: Login\norder: 1\nmethod: POST\nurl: '{{{{baseUrl}}}}/login'\nheaders:\n- key: Accept\n  value: application/json\n- enabled: false\n  key: X-Debug\n  value: '1'\nauth:\n  type: bearer\n  token: '{{{{token}}}}'\nbody:\n  mode: raw\n  raw: |-\n    {{\n      \"user\": \"ana\",\n      \"pass\": \"{{{{pass}}}}\"\n    }}\nid: {id}\n"
            )
        );
        let dir = tmp();
        write(&dir, &files);
        let back = read_all(&dir).unwrap();
        assert_eq!(back, c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hand_written_files_are_read() {
        let dir = tmp();
        let col = dir.join("collections/Pets");
        std::fs::create_dir_all(col.join("Cats")).unwrap();
        std::fs::write(col.join("Add pet.yml"), "method: POST\nurl: http://pets/add\n").unwrap();
        std::fs::write(col.join("All pets.yml"), "method: GET\nurl: http://pets\norder: 1\n").unwrap();
        std::fs::write(col.join("Cats/Feed.yml"), "url: http://pets/cats/feed\n").unwrap();
        std::fs::write(dir.join(GLOBALS), "").unwrap();
        let c = read_all(&dir).unwrap();
        let col = &c.collections[0];
        assert_eq!(col.name, "Pets");
        let names: Vec<&str> = col.items.iter().map(|i| i.name()).collect();
        assert_eq!(names, ["All pets", "Add pet", "Cats"]);
        match &col.items[2] {
            Item::Folder(f) => assert_eq!(f.items[0].name(), "Feed"),
            _ => panic!("expected a folder"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_format_before_is_still_read() {
        let c = sample();
        let dir = tmp();
        std::fs::create_dir_all(dir.join("collections")).unwrap();
        std::fs::create_dir_all(dir.join("environments")).unwrap();
        let col = &c.collections[0];
        std::fs::write(dir.join(format!("collections/{}.json", col.id)), serde_json::to_vec_pretty(col).unwrap()).unwrap();
        let env = &c.environments[0];
        std::fs::write(dir.join(format!("environments/{}.json", env.id)), serde_json::to_vec_pretty(env).unwrap()).unwrap();
        std::fs::write(dir.join("globals.json"), serde_json::to_vec_pretty(&c.globals).unwrap()).unwrap();
        std::fs::write(dir.join(LEGACY_MANIFEST), "{\"app\":\"Reqster\",\"format\":1}").unwrap();
        assert!(is_legacy(&dir));
        assert_eq!(read_all(&dir).unwrap(), c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repo_from_a_newer_version_is_left_alone() {
        let dir = tmp();
        std::fs::write(dir.join(MANIFEST), "app: Reqster\nformat: 9\n").unwrap();
        assert!(read_all(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_content_in_another_layout_counts_as_the_same() {
        let mut r = Request::new(Method::Get, "http://x");
        r.name = "R".into();
        let new = item_yaml(&r, Some(2)).unwrap();
        let old = format!("id: {}\nname: R\nmethod: GET\nurl: http://x\nheaders: []\norder: 2\n", r.id);
        assert!(same(Kind::Request, old.as_bytes(), &new));
        let moved = format!("id: {}\nname: R\nmethod: GET\nurl: http://x\norder: 3\n", r.id);
        assert!(!same(Kind::Request, moved.as_bytes(), &new), "a new place is written");
        assert!(!same(Kind::Request, b"url: http://y\n", &new));
    }

    #[test]
    fn file_names_work_everywhere() {
        assert_eq!(file_stem("a/b:c*?"), "a-b-c--");
        assert_eq!(file_stem("  .hidden. "), "hidden");
        assert_eq!(file_stem(""), "Untitled");
        assert_eq!(file_stem("con"), "con_");
        assert_eq!(file_stem("COM1.txt"), "COM1_.txt");
        assert_eq!(file_stem(&"x".repeat(200)).chars().count(), MAX_STEM);
    }
}
