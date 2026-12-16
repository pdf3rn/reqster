//! Syncs the collections, environments and global variables of a workspace
//! with a Git repository, using the installed `git` (and its credentials:
//! SSH or the system credential manager).
//!
//! In the repo each collection and each environment is its own JSON file, so
//! two people changing different collections never conflict. Values of
//! secret variables are not pushed: they stay empty in the repo and each
//! machine keeps its own.
//!
//! To avoid overwriting other people's changes, local changes are saved as a
//! commit on top of the last synced state (the "base") and then replayed on
//! top of whatever is in the repo, like `git pull --rebase` would do.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use uuid::Uuid;

use crate::spaces::GitSync;
use crate::model::{Collection, Environment, KeyValue, Workspace};
use crate::t;

/// What gets synced from a workspace.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Content {
    pub collections: Vec<Collection>,
    pub environments: Vec<Environment>,
    pub globals: Vec<KeyValue>,
}

impl Content {
    pub fn from_workspace(ws: &Workspace) -> Self {
        Self {
            collections: ws.collections.clone(),
            environments: ws.environments.clone(),
            globals: ws.globals.clone(),
        }
    }
}

/// What to do if local changes conflict with the repo's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prefer {
    /// Merge, and report a conflict if there is one.
    Merge,
    /// On a conflict, keep the local version.
    Local,
    /// Discard local changes and take the repo's.
    Remote,
}

#[derive(Debug)]
pub struct Outcome {
    /// Commit the workspace ended up at.
    pub head: String,
    /// Final content, with the local secret values restored.
    pub content: Content,
    /// Whether local changes were pushed.
    pub uploaded: bool,
    /// Whether changes came from the repo.
    pub pulled: bool,
}

#[derive(Debug)]
pub enum SyncError {
    /// `git` is not installed.
    NoGit,
    /// Local changes and the repo's touch the same thing.
    Conflict(String),
    Other(String),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::NoGit => write!(f, "{}", t!("git was not found on this computer. Install it to sync.")),
            SyncError::Conflict(m) => write!(f, "{}", t!("Your changes conflict with the repo's in {what}.", what = m)),
            SyncError::Other(m) => write!(f, "{m}"),
        }
    }
}

type R<T> = Result<T, SyncError>;

fn git_cmd(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir);
    // Never wait for a password typed by hand.
    c.env("GIT_TERMINAL_PROMPT", "0");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        c.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    c.env("LC_ALL", "C");
    // On Windows a console program opens its own window unless told not
    // to; without this a black window flashes on every git call.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

fn run(dir: &Path, args: &[&str]) -> R<(bool, String)> {
    let out = git_cmd(dir).args(args).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SyncError::NoGit
        } else {
            SyncError::Other(t!("Could not run git: {e}", e = e))
        }
    })?;
    let mut text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !err.is_empty() {
            text = err;
        }
    }
    Ok((out.status.success(), text))
}

fn ok(dir: &Path, args: &[&str]) -> R<String> {
    match run(dir, args)? {
        (true, out) => Ok(out),
        (false, err) => Err(SyncError::Other(explain(&err))),
    }
}

/// Turns the most common git errors into plain words.
fn explain(err: &str) -> String {
    let e = err.to_lowercase();
    let first = err.lines().last().unwrap_or(err).trim().to_string();
    if e.contains("could not read username") || e.contains("authentication failed") || e.contains("permission denied") {
        t!("The repo asked for credentials and none are saved. Set up an SSH key or the git credential manager.").into()
    } else if e.contains("repository not found") || e.contains("does not appear to be a git repository") || e.contains("not found") {
        t!("The repo was not found. Check the address and that you have access.").into()
    } else if e.contains("could not resolve host") || e.contains("unable to access") {
        t!("Could not connect to the repo: {error}", error = first)
    } else {
        first
    }
}

fn identity_args(dir: &Path) -> R<Vec<String>> {
    let mut a = vec!["-c".to_string(), "commit.gpgsign=false".to_string()];
    let (_, email) = run(dir, &["config", "user.email"])?;
    if email.trim().is_empty() {
        a.extend(["-c".into(), "user.name=Reqster".into(), "-c".into(), "user.email=reqster@localhost".into()]);
    }
    Ok(a)
}

fn with_identity<'a>(id: &'a [String], args: &[&'a str]) -> Vec<&'a str> {
    let mut v: Vec<&str> = id.iter().map(|s| s.as_str()).collect();
    v.extend_from_slice(args);
    v
}

// ---------------------------------------------------------------- files

const COLLECTIONS_DIR: &str = "collections";
const ENVIRONMENTS_DIR: &str = "environments";
const GLOBALS_FILE: &str = "globals.json";
const MANIFEST_FILE: &str = "reqster.json";
/// Names used by versions that wrote the repo with Spanish names. They are
/// still read, and removed the next time the repo is written.
const LEGACY_COLLECTIONS_DIR: &str = "colecciones";
const LEGACY_ENVIRONMENTS_DIR: &str = "entornos";
const LEGACY_GLOBALS_FILE: &str = "globales.json";

fn blank_secrets(kvs: &mut [KeyValue]) {
    for k in kvs.iter_mut().filter(|k| k.secret) {
        k.value.clear();
    }
}

fn restore_secrets(kvs: &mut [KeyValue], local: Option<&[KeyValue]>) {
    let Some(local) = local else { return };
    for k in kvs.iter_mut().filter(|k| k.secret && k.value.is_empty()) {
        if let Some(l) = local.iter().find(|l| l.key == k.key && l.secret) {
            k.value = l.value.clone();
        }
    }
}

fn pretty<T: serde::Serialize>(v: &T) -> R<Vec<u8>> {
    let mut s = serde_json::to_vec_pretty(v).map_err(|e| SyncError::Other(e.to_string()))?;
    s.push(b'\n');
    Ok(s)
}

fn io(e: std::io::Error) -> SyncError {
    SyncError::Other(t!("Could not write to the local copy of the repo: {e}", e = e))
}

/// Writes the content to the repo folder, replacing what was there.
/// Writes `v` to `path`, unless the file that was there says the same thing in
/// another layout (written by hand, or by an older version): rewriting it
/// would make a commit that changes nothing.
fn put<T>(path: &Path, old: &mut HashMap<PathBuf, Vec<u8>>, v: &T) -> R<()>
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq,
{
    let bytes = match old.remove(path) {
        Some(prev) if serde_json::from_slice::<T>(&prev).is_ok_and(|p| p == *v) => prev,
        _ => pretty(v)?,
    };
    std::fs::write(path, bytes).map_err(io)
}

fn write_files(dir: &Path, c: &Content) -> R<()> {
    let mut old: HashMap<PathBuf, Vec<u8>> = HashMap::new();
    for sub in [COLLECTIONS_DIR, ENVIRONMENTS_DIR] {
        if let Ok(rd) = std::fs::read_dir(dir.join(sub)) {
            for p in rd.filter_map(|e| e.ok().map(|e| e.path())) {
                if let Ok(b) = std::fs::read(&p) {
                    old.insert(p, b);
                }
            }
        }
    }
    if let Ok(b) = std::fs::read(dir.join(GLOBALS_FILE)) {
        old.insert(dir.join(GLOBALS_FILE), b);
    }
    for sub in [COLLECTIONS_DIR, ENVIRONMENTS_DIR, LEGACY_COLLECTIONS_DIR, LEGACY_ENVIRONMENTS_DIR] {
        let p = dir.join(sub);
        if p.exists() {
            std::fs::remove_dir_all(&p).map_err(io)?;
        }
    }
    for sub in [COLLECTIONS_DIR, ENVIRONMENTS_DIR] {
        std::fs::create_dir_all(dir.join(sub)).map_err(io)?;
    }
    let legacy_globals = dir.join(LEGACY_GLOBALS_FILE);
    if legacy_globals.exists() {
        std::fs::remove_file(&legacy_globals).map_err(io)?;
    }
    std::fs::write(
        dir.join(MANIFEST_FILE),
        b"{\n  \"app\": \"Reqster\",\n  \"format\": 1\n}\n",
    )
    .map_err(io)?;
    for col in &c.collections {
        let mut col = col.clone();
        blank_secrets(&mut col.variables);
        crate::credentials::blank_oauth_tokens(&mut col);
        put(&dir.join(COLLECTIONS_DIR).join(format!("{}.json", col.id)), &mut old, &col)?;
    }
    for env in &c.environments {
        let mut env = env.clone();
        blank_secrets(&mut env.variables);
        put(&dir.join(ENVIRONMENTS_DIR).join(format!("{}.json", env.id)), &mut old, &env)?;
    }
    let mut globals = c.globals.clone();
    blank_secrets(&mut globals);
    put(&dir.join(GLOBALS_FILE), &mut old, &globals)?;
    Ok(())
}

fn read_dir_json<T: serde::de::DeserializeOwned>(dir: &Path) -> R<Vec<T>> {
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect(),
        Err(_) => return Ok(Vec::new()),
    };
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f).map_err(io)?;
        let v = serde_json::from_str(&text).map_err(|e| {
            SyncError::Other(t!("The repo file {file} is not valid: {e}", file = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), e = e))
        })?;
        out.push(v);
    }
    Ok(out)
}

/// Reads the repo content, in the local order when possible, and with the
/// secret values this machine had.
fn read_files(dir: &Path, local: &Content) -> R<Content> {
    let pick = |new: &str, old: &str| if !dir.join(new).exists() && dir.join(old).exists() { dir.join(old) } else { dir.join(new) };
    let mut collections: Vec<Collection> = read_dir_json(&pick(COLLECTIONS_DIR, LEGACY_COLLECTIONS_DIR))?;
    let mut environments: Vec<Environment> = read_dir_json(&pick(ENVIRONMENTS_DIR, LEGACY_ENVIRONMENTS_DIR))?;
    let mut globals: Vec<KeyValue> = match std::fs::read_to_string(pick(GLOBALS_FILE, LEGACY_GLOBALS_FILE)) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| SyncError::Other(t!("globals.json is not valid: {e}", e = e)))?,
        Err(_) => Vec::new(),
    };
    for c in &mut collections {
        let lc = local.collections.iter().find(|x| x.id == c.id);
        restore_secrets(&mut c.variables, lc.map(|x| x.variables.as_slice()));
        if let Some(lc) = lc {
            crate::credentials::restore_oauth_tokens(c, lc);
        }
    }
    for e in &mut environments {
        let l = local.environments.iter().find(|x| x.id == e.id).map(|x| x.variables.as_slice());
        restore_secrets(&mut e.variables, l);
    }
    restore_secrets(&mut globals, Some(&local.globals));
    let pos_c = |id: Uuid| local.collections.iter().position(|c| c.id == id).unwrap_or(usize::MAX);
    collections.sort_by(|a, b| pos_c(a.id).cmp(&pos_c(b.id)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    let pos_e = |id: Uuid| local.environments.iter().position(|e| e.id == id).unwrap_or(usize::MAX);
    environments.sort_by(|a, b| pos_e(a.id).cmp(&pos_e(b.id)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(Content { collections, environments, globals })
}

/// First time with a repo that already has data: keeps everything from the
/// repo and adds whatever local items are not there.
fn union(remote: Content, local: &Content) -> Content {
    let mut out = remote;
    for c in &local.collections {
        if !out.collections.iter().any(|x| x.id == c.id) {
            out.collections.push(c.clone());
        }
    }
    for e in &local.environments {
        if !out.environments.iter().any(|x| x.id == e.id) {
            out.environments.push(e.clone());
        }
    }
    for g in &local.globals {
        if !out.globals.iter().any(|x| x.key == g.key) {
            out.globals.push(g.clone());
        }
    }
    out
}

/// Combines what came from the repo with what the workspace has now. `base`
/// is what was sent to sync: if something changed in the workspace since
/// then, that local version is kept and pushed next time.
pub fn apply_changes(actual: &Content, base: &Content, incoming: &Content) -> Content {
    Content {
        collections: merge_by_id(&actual.collections, &base.collections, &incoming.collections, |c| c.id),
        environments: merge_by_id(&actual.environments, &base.environments, &incoming.environments, |e| e.id),
        globals: if actual.globals == base.globals { incoming.globals.clone() } else { actual.globals.clone() },
    }
}

fn merge_by_id<T: Clone + PartialEq>(actual: &[T], base: &[T], incoming: &[T], id: impl Fn(&T) -> Uuid) -> Vec<T> {
    let find = |v: &[T], k: Uuid| v.iter().find(|x| id(x) == k).cloned();
    let mut out = Vec::new();
    for n in incoming {
        let k = id(n);
        match (find(actual, k), find(base, k)) {
            // Untouched since it was sent: the repo's version wins.
            (Some(a), Some(b)) if a == b => out.push(n.clone()),
            // Edited in the meantime: the local version stays.
            (Some(a), _) => out.push(a),
            // Deleted here in the meantime.
            (None, Some(_)) => {}
            // New in the repo.
            (None, None) => out.push(n.clone()),
        }
    }
    for a in actual {
        let k = id(a);
        if incoming.iter().any(|n| id(n) == k) {
            continue;
        }
        match find(base, k) {
            // Deleted in the repo and not touched here.
            Some(b) if b == *a => {}
            // New here, or edited here afterwards.
            _ => out.push(a.clone()),
        }
    }
    out
}

// ---------------------------------------------------------------- git

fn ensure_repo(dir: &Path, remote: &str) -> R<()> {
    std::fs::create_dir_all(dir).map_err(io)?;
    if !dir.join(".git").exists() {
        ok(dir, &["init", "-q"])?;
    }
    let (has, current) = run(dir, &["remote", "get-url", "origin"])?;
    if !has {
        ok(dir, &["remote", "add", "origin", remote])?;
    } else if current != remote {
        ok(dir, &["remote", "set-url", "origin", remote])?;
    }
    Ok(())
}

fn rev(dir: &Path, r: &str) -> R<Option<String>> {
    let (found, out) = run(dir, &["rev-parse", "--verify", "-q", &format!("{r}^{{commit}}")])?;
    Ok(found.then_some(out).filter(|s| !s.is_empty()))
}

fn is_ancestor(dir: &Path, a: &str, b: &str) -> R<bool> {
    Ok(run(dir, &["merge-base", "--is-ancestor", a, b])?.0)
}

/// Leaves the working tree at `at` (or empty if None), with no branch.
fn checkout(dir: &Path, at: Option<&str>) -> R<()> {
    // If a rebase was left half done from an earlier run, it is discarded.
    if dir.join(".git").join("rebase-merge").exists() || dir.join(".git").join("rebase-apply").exists() {
        let _ = run(dir, &["rebase", "--abort"]);
    }
    match at {
        Some(c) => {
            ok(dir, &["checkout", "-q", "-f", "--detach", c])?;
        }
        None => {
            if rev(dir, "HEAD")?.is_some() {
                let tmp = format!("reqster-new-{}", Uuid::new_v4().simple());
                ok(dir, &["checkout", "-q", "-f", "--orphan", &tmp])?;
                let _ = run(dir, &["rm", "-rfq", "--cached", "."]);
            }
        }
    }
    ok(dir, &["clean", "-fdq"])?;
    Ok(())
}

/// Commits whatever changed. Returns whether there were changes.
fn commit_all(dir: &Path, id: &[String], msg: &str) -> R<bool> {
    ok(dir, &["add", "-A"])?;
    let (same, _) = run(dir, &["diff", "--cached", "--quiet"])?;
    let unborn = rev(dir, "HEAD")?.is_none();
    if same && !unborn {
        return Ok(false);
    }
    ok(dir, &with_identity(id, &["commit", "-q", "--allow-empty", "-m", msg]))?;
    Ok(true)
}

/// Conflicting files, with the name of the collection or environment when possible.
fn conflict_names(dir: &Path) -> String {
    let (_, out) = run(dir, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or((false, String::new()));
    let names: Vec<String> = out
        .lines()
        .map(|f| {
            let what = if f.starts_with(COLLECTIONS_DIR) || f.starts_with(LEGACY_COLLECTIONS_DIR) {
                t!("the collection")
            } else if f.starts_with(ENVIRONMENTS_DIR) || f.starts_with(LEGACY_ENVIRONMENTS_DIR) {
                t!("the environment")
            } else {
                return f.to_string();
            };
            // The name is looked up in the repo's version.
            let (_, text) = run(dir, &["show", &format!("REBASE_HEAD:{f}")]).unwrap_or((false, String::new()));
            let name = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(String::from))
                .unwrap_or_else(|| f.to_string());
            format!("{what} \"{name}\"")
        })
        .collect();
    if names.is_empty() {
        t!("the same files").into()
    } else {
        names.join(", ")
    }
}

/// Replays HEAD on top of `onto`.
fn rebase(dir: &Path, id: &[String], onto: &str, prefer: Prefer) -> R<()> {
    let mut args = vec!["rebase", "-q"];
    if prefer == Prefer::Local {
        // In a rebase, "theirs" are the commits being replayed: the local ones.
        args.extend(["-X", "theirs"]);
    }
    args.push(onto);
    let (done, _) = run(dir, &with_identity(id, &args))?;
    if done {
        return Ok(());
    }
    let names = conflict_names(dir);
    let _ = run(dir, &["rebase", "--abort"]);
    Err(SyncError::Conflict(names))
}

/// Syncs the workspace with the repo. `local` is the workspace's current
/// content; `cfg.base`, the last synced commit.
/// `message` is the commit message for local changes; when empty it is
/// made from `cfg.message` and what changed (see `repo_changes`).
pub fn sync(dir: &Path, cfg: &GitSync, local: &Content, prefer: Prefer, space_name: &str, message: &str) -> R<Outcome> {
    let remote = cfg.remote.trim();
    if remote.is_empty() {
        return Err(SyncError::Other(t!("The repo address is missing.").into()));
    }
    let branch = if cfg.branch.trim().is_empty() { "main" } else { cfg.branch.trim() };
    ensure_repo(dir, remote)?;
    let id = identity_args(dir)?;
    ok(dir, &["fetch", "-q", "--prune", "origin"])?;
    let tracking = format!("refs/remotes/origin/{branch}");
    let mut upstream = rev(dir, &tracking)?;
    let base = match &cfg.base {
        Some(b) => rev(dir, b)?,
        None => None,
    };

    if prefer == Prefer::Remote {
        let Some(up) = &upstream else {
            return Err(SyncError::Other(t!("The branch {branch} does not exist in the repo yet.", branch = branch)));
        };
        checkout(dir, Some(up))?;
        let content = read_files(dir, local)?;
        let _ = run(dir, &["checkout", "-q", "-B", branch]);
        return Ok(Outcome { head: up.clone(), content, uploaded: false, pulled: true });
    }

    let mut first_merge = None;
    match (&base, &upstream) {
        (Some(b), _) => checkout(dir, Some(b))?,
        (None, Some(up)) => {
            // First time with a repo that already has data.
            checkout(dir, Some(up))?;
            let remote = read_files(dir, local)?;
            first_merge = Some(union(remote, local));
        }
        (None, None) => checkout(dir, None)?,
    }
    let to_write = first_merge.as_ref().unwrap_or(local);
    // The message tells what changed from what is checked out now, unless
    // one was written.
    let msg = if message.trim().is_empty() {
        let before = read_files(dir, local).unwrap_or_default();
        let changes = crate::repo_changes::diff(&before, to_write);
        crate::repo_changes::message(&cfg.message, &changes, space_name, chrono::Local::now())
    } else {
        message.trim().to_string()
    };
    write_files(dir, to_write)?;
    let committed = commit_all(dir, &id, &msg)?;

    // Up to two attempts, in case someone pushed something right in between.
    let mut pushed = false;
    for attempt in 0..2 {
        let head = rev(dir, "HEAD")?.unwrap_or_default();
        if let Some(up) = &upstream {
            if !is_ancestor(dir, up, &head)? {
                rebase(dir, &id, up, prefer)?;
            }
        }
        let head = rev(dir, "HEAD")?.unwrap_or_default();
        if upstream.as_deref() == Some(head.as_str()) {
            break;
        }
        let (done, err) = run(dir, &["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")])?;
        if done {
            pushed = true;
            break;
        }
        let rejected = err.contains("rejected") || err.contains("fetch first") || err.contains("non-fast-forward");
        if attempt == 1 || !rejected {
            return Err(SyncError::Other(explain(&err)));
        }
        ok(dir, &["fetch", "-q", "--prune", "origin"])?;
        upstream = rev(dir, &tracking)?;
    }

    let head = rev(dir, "HEAD")?.unwrap_or_default();
    let content = read_files(dir, local)?;
    let pulled = content != *local;
    let _ = run(dir, &["checkout", "-q", "-B", branch]);
    Ok(Outcome { head, content, uploaded: pushed && (committed || first_merge.is_some()), pulled })
}

// ---------------------------------------------------------------- status

/// One commit of the branch's history.
#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub subject: String,
    pub author: String,
    /// Seconds since 1970.
    pub time: i64,
}

/// What the repo panel shows: the content of the last sync, the content
/// of the branch in the repo, its history and the other branches.
#[derive(Clone, Debug, Default)]
pub struct RepoStatus {
    /// Content of the last synced commit; `None` before the first sync.
    pub base: Option<Content>,
    /// Content at the tip of the branch in the repo; `None` if the branch
    /// does not exist there yet.
    pub upstream: Option<Content>,
    /// Commits in the repo that are not in this space yet.
    pub incoming: usize,
    /// Latest commits of the branch, newest first.
    pub log: Vec<Commit>,
    /// Branches in the repo.
    pub branches: Vec<String>,
    /// The repo could not be reached: the rest comes from the local copy.
    pub offline: Option<String>,
}

/// Reads the content of a commit without touching the working tree.
fn content_at(dir: &Path, at: &str, local: &Content) -> R<Content> {
    let tmp = std::env::temp_dir().join(format!("reqster-peek-{}", Uuid::new_v4().simple()));
    let res = (|| {
        let list = ok(dir, &["ls-tree", "-r", "--name-only", at])?;
        for f in list.lines().filter(|f| f.ends_with(".json")) {
            let text = ok(dir, &["show", &format!("{at}:{f}")])?;
            let path = tmp.join(f);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(io)?;
            }
            std::fs::write(&path, text).map_err(io)?;
        }
        std::fs::create_dir_all(&tmp).map_err(io)?;
        read_files(&tmp, local)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

/// Looks at the repo without changing anything: fetches, and reads the
/// last synced content, the branch's content, its history and branches.
pub fn status(dir: &Path, cfg: &GitSync, local: &Content) -> R<RepoStatus> {
    let remote = cfg.remote.trim();
    if remote.is_empty() {
        return Err(SyncError::Other(t!("The repo address is missing.").into()));
    }
    let branch = if cfg.branch.trim().is_empty() { "main" } else { cfg.branch.trim() };
    ensure_repo(dir, remote)?;
    let mut out = RepoStatus::default();
    if let (false, err) = run(dir, &["fetch", "-q", "--prune", "origin"])? {
        out.offline = Some(explain(&err));
    }
    let base = match &cfg.base {
        Some(b) => rev(dir, b)?,
        None => None,
    };
    let upstream = rev(dir, &format!("refs/remotes/origin/{branch}"))?;
    if let Some(b) = &base {
        out.base = Some(content_at(dir, b, local)?);
    }
    if let Some(up) = &upstream {
        out.upstream = Some(if base.as_deref() == Some(up.as_str()) {
            out.base.clone().unwrap_or_default()
        } else {
            content_at(dir, up, local)?
        });
        out.incoming = match &base {
            Some(b) => ok(dir, &["rev-list", "--count", &format!("{b}..{up}")])?.trim().parse().unwrap_or(0),
            None => ok(dir, &["rev-list", "--count", up])?.trim().parse().unwrap_or(0),
        };
    }
    let tip = upstream.clone().or(base.clone());
    if let Some(tip) = &tip {
        let text = ok(dir, &["log", "-n", "30", "--format=%H%x1f%s%x1f%an%x1f%at", tip])?;
        out.log = text
            .lines()
            .filter_map(|l| {
                let mut p = l.split('\u{1f}');
                Some(Commit {
                    hash: p.next()?.to_string(),
                    subject: p.next()?.to_string(),
                    author: p.next()?.to_string(),
                    time: p.next()?.trim().parse().unwrap_or(0),
                })
            })
            .collect();
    }
    let refs = ok(dir, &["for-each-ref", "--format=%(refname:short)", "refs/remotes/origin"])?;
    out.branches = refs
        .lines()
        .filter_map(|r| r.strip_prefix("origin/"))
        .filter(|r| *r != "HEAD" && !r.is_empty())
        .map(String::from)
        .collect();
    if !out.branches.iter().any(|b| b == branch) {
        out.branches.push(branch.to_string());
    }
    out.branches.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Item, Method, Request};

    fn git_available() -> bool {
        Command::new("git").arg("--version").output().is_ok()
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("reqster-git-{name}-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn bare() -> PathBuf {
        let d = tmp("remote");
        let out = Command::new("git").args(["init", "-q", "--bare", "-b", "main"]).arg(&d).output().unwrap();
        assert!(out.status.success());
        d
    }

    fn collection_with(name: &str, url: &str) -> Collection {
        let mut c = Collection::new(name);
        c.items.push(Item::Request(Request { name: "R".into(), method: Method::Get, url: url.into(), ..Default::default() }));
        c
    }

    fn cfg(remote: &Path, base: Option<String>) -> GitSync {
        GitSync { remote: remote.to_string_lossy().into_owned(), base, ..Default::default() }
    }

    #[test]
    fn status_shows_what_came_in_and_the_history() {
        if !git_available() {
            return;
        }
        let remote = bare();
        let (a_dir, b_dir) = (tmp("sa"), tmp("sb"));
        let mut a = Content::default();
        a.collections.push(collection_with("Users", "http://x/users"));
        let ra = sync(&a_dir, &cfg(&remote, None), &a, Prefer::Merge, "Team", "Add users").unwrap();
        let rb = sync(&b_dir, &cfg(&remote, None), &Content::default(), Prefer::Merge, "Team", "").unwrap();
        let mut b = rb.content.clone();
        b.collections[0].name = "Users v2".into();
        sync(&b_dir, &cfg(&remote, Some(rb.head.clone())), &b, Prefer::Merge, "Team", "  ").unwrap();

        let st = status(&a_dir, &cfg(&remote, Some(ra.head.clone())), &ra.content).unwrap();
        assert!(st.offline.is_none());
        assert_eq!(st.incoming, 1);
        assert_eq!(st.base.as_ref().unwrap().collections[0].name, "Users");
        assert_eq!(st.upstream.as_ref().unwrap().collections[0].name, "Users v2");
        let subjects: Vec<&str> = st.log.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, ["Update Users v2 collection", "Add users"]);
        assert_eq!(st.branches, ["main"]);
    }

    #[test]
    fn two_machines_share_changes_without_losing_any() {
        if !git_available() {
            return;
        }
        let remote = bare();
        let (a_dir, b_dir) = (tmp("a"), tmp("b"));

        // A pushes a collection and an environment with a secret variable.
        let mut a = Content::default();
        a.collections.push(collection_with("Users", "http://x/users"));
        let mut env = Environment::new("Prod");
        env.variables.push(KeyValue { secret: true, ..KeyValue::new("token", "s3cret") });
        a.environments.push(env);
        let ra = sync(&a_dir, &cfg(&remote, None), &a, Prefer::Merge, "Team", "").unwrap();
        assert!(ra.uploaded);
        let a_base = ra.head.clone();
        // The secret is not pushed.
        let uploaded = std::fs::read_to_string(a_dir.join(ENVIRONMENTS_DIR).join(format!("{}.json", a.environments[0].id))).unwrap();
        assert!(!uploaded.contains("s3cret"));
        // But A keeps it.
        assert_eq!(ra.content.environments[0].variables[0].value, "s3cret");

        // B had something of its own and connects: the union stays.
        let mut b = Content::default();
        b.collections.push(collection_with("Payments", "http://x/pay"));
        let rb = sync(&b_dir, &cfg(&remote, None), &b, Prefer::Merge, "Team", "").unwrap();
        assert_eq!(rb.content.collections.len(), 2);
        assert!(rb.pulled);
        let mut b = rb.content.clone();
        let b_base = rb.head.clone();

        // A changes "Users" and B changes "Payments" at the same time.
        let mut a2 = ra.content.clone();
        a2.collections[0].name = "Users v2".into();
        b.collections.iter_mut().find(|c| c.name == "Payments").unwrap().name = "Payments v2".into();
        let rb2 = sync(&b_dir, &cfg(&remote, Some(b_base)), &b, Prefer::Merge, "Team", "").unwrap();
        assert!(rb2.uploaded);
        let ra2 = sync(&a_dir, &cfg(&remote, Some(a_base)), &a2, Prefer::Merge, "Team", "").unwrap();
        let names: Vec<&str> = ra2.content.collections.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"Users v2"), "{names:?}");
        assert!(names.contains(&"Payments v2"), "{names:?}");
        // The local order is respected: A's comes first.
        assert_eq!(names[0], "Users v2");

        // Both change the same collection: conflict.
        let a_base = ra2.head.clone();
        let rb3 = sync(&b_dir, &cfg(&remote, Some(rb2.head.clone())), &rb2.content, Prefer::Merge, "Team", "").unwrap();
        let mut b3 = rb3.content.clone();
        b3.collections.iter_mut().find(|c| c.name == "Users v2").unwrap().name = "Users B".into();
        sync(&b_dir, &cfg(&remote, Some(rb3.head.clone())), &b3, Prefer::Merge, "Team", "").unwrap();
        let mut a3 = ra2.content.clone();
        a3.collections[0].name = "Users A".into();
        match sync(&a_dir, &cfg(&remote, Some(a_base.clone())), &a3, Prefer::Merge, "Team", "") {
            Err(SyncError::Conflict(m)) => assert!(m.contains("Users"), "{m}"),
            other => panic!("expected a conflict: {other:?}"),
        }
        // Keep the local version.
        let mine = sync(&a_dir, &cfg(&remote, Some(a_base.clone())), &a3, Prefer::Local, "Team", "").unwrap();
        assert_eq!(mine.content.collections[0].name, "Users A");
        // And on the other side, taking the repo's version discards the local one.
        let theirs = sync(&b_dir, &cfg(&remote, None), &b3, Prefer::Remote, "Team", "").unwrap();
        assert!(theirs.content.collections.iter().any(|c| c.name == "Users A"));

        for d in [remote, a_dir, b_dir] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn apply_keeps_edits_made_while_syncing() {
        let a = collection_with("A", "http://a");
        let b = collection_with("B", "http://b");
        let base = Content { collections: vec![a.clone(), b.clone()], ..Default::default() };
        // In the repo: A changed, B was deleted and C appeared.
        let mut a_repo = a.clone();
        a_repo.name = "A repo".into();
        let c = collection_with("C", "http://c");
        let incoming = Content { collections: vec![a_repo.clone(), c.clone()], ..Default::default() };
        // Meanwhile, B was edited here and D was added.
        let mut b_local = b.clone();
        b_local.name = "B local".into();
        let d = collection_with("D", "http://d");
        let actual = Content { collections: vec![a.clone(), b_local.clone(), d.clone()], ..Default::default() };
        let out = apply_changes(&actual, &base, &incoming);
        let names: Vec<&str> = out.collections.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["A repo", "C", "B local", "D"]);
        // With no local changes, exactly the repo's version stays.
        assert_eq!(apply_changes(&base, &base, &incoming), incoming);
    }

    #[test]
    fn leaves_files_that_say_the_same_in_another_layout() {
        let dir = tmp("layout");
        let mut c = Content::default();
        c.collections.push(collection_with("One", "http://x"));
        write_files(&dir, &c).unwrap();
        let path = dir.join(COLLECTIONS_DIR).join(format!("{}.json", c.collections[0].id));
        // Someone saved it compact, with no newline at the end.
        let compact = serde_json::to_vec(&c.collections[0]).unwrap();
        std::fs::write(&path, &compact).unwrap();
        write_files(&dir, &c).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), compact);
        // A real change writes it again.
        c.collections[0].name = "Two".into();
        write_files(&dir, &c).unwrap();
        assert_ne!(std::fs::read(&path).unwrap(), compact);
    }

    #[test]
    fn nothing_to_push_when_unchanged() {
        if !git_available() {
            return;
        }
        let remote = bare();
        let dir = tmp("idle");
        let mut c = Content::default();
        c.collections.push(collection_with("One", "http://x"));
        let r1 = sync(&dir, &cfg(&remote, None), &c, Prefer::Merge, "E", "").unwrap();
        let r2 = sync(&dir, &cfg(&remote, Some(r1.head.clone())), &r1.content, Prefer::Merge, "E", "").unwrap();
        assert!(!r2.uploaded);
        assert!(!r2.pulled);
        assert_eq!(r1.head, r2.head);
        let _ = std::fs::remove_dir_all(remote);
        let _ = std::fs::remove_dir_all(dir);
    }
}
