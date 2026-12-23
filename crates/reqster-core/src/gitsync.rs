//! Syncs the collections, environments and global variables of a workspace
//! with a Git repository, using the installed `git` (and its credentials:
//! SSH or the system credential manager).
//!
//! In the repo each request, folder and environment is its own YAML file
//! (see `repo_files`), so two people changing different requests never
//! conflict. Values of secret variables are not pushed: they stay empty in
//! the repo and each machine keeps its own.
//!
//! To avoid overwriting other people's changes, local changes are saved as a
//! commit on top of the last synced state (the "base") and then replayed on
//! top of whatever is in the repo, like `git pull --rebase` would do.

use std::collections::HashMap;
use std::path::Path;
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
    // Windows limits paths to 260 characters unless git is told it may go
    // past that; nested folders with long names reach it. The hint git adds
    // about it would otherwise be the last line of every such error.
    c.args(["-c", "core.longpaths=true", "-c", "advice.nameTooLong=false"]);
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
    // The line that says what went wrong: the last one that is not one of
    // git's hints on how to silence or fix it.
    let lines: Vec<&str> = err.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("hint:")).collect();
    let first = lines
        .iter()
        .rev()
        .find(|l| l.starts_with("error:") || l.starts_with("fatal:"))
        .or(lines.last())
        .copied()
        .unwrap_or(err.trim())
        .to_string();
    if e.contains("filename too long") {
        t!("A file name in the repo is too long for Windows. Shorten the names of deep folders or requests, or turn on long paths in Windows.").into()
    } else if e.contains("could not read username") || e.contains("authentication failed") || e.contains("permission denied") {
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

use crate::repo_files as files;

/// Every list of variables in the content, named as
/// [`crate::model::var_lists_mut`] names them.
fn content_var_lists_mut(c: &mut Content, f: &mut dyn FnMut(String, &mut Vec<KeyValue>)) {
    f("g".into(), &mut c.globals);
    for e in &mut c.environments {
        f(format!("e:{}", e.id), &mut e.variables);
        for s in &mut e.collections {
            f(format!("e:{}:{}", e.id, s.collection), &mut s.variables);
        }
    }
    for col in &mut c.collections {
        crate::model::collection_var_lists_mut(col, f);
    }
}

/// Secret values never go to the repo, not even sealed.
fn blank_secrets(c: &mut Content) {
    content_var_lists_mut(c, &mut |_, l| {
        for k in l.iter_mut() {
            k.sealed.clear();
            if k.secret {
                k.value.clear();
            }
        }
    });
}

/// Puts back the secret values this machine had, in the same places.
fn restore_secrets(c: &mut Content, local: &Content) {
    let mut had: HashMap<(String, String), String> = HashMap::new();
    content_var_lists_mut(&mut local.clone(), &mut |place, l| {
        for k in l.iter().filter(|k| k.secret) {
            had.insert((place.clone(), k.key.clone()), k.value.clone());
        }
    });
    content_var_lists_mut(c, &mut |place, l| {
        for k in l.iter_mut().filter(|k| k.secret && k.value.is_empty()) {
            if let Some(v) = had.get(&(place.clone(), k.key.clone())) {
                k.value = v.clone();
            }
        }
    });
}

fn io(e: std::io::Error) -> SyncError {
    SyncError::Other(t!("Could not write to the local copy of the repo: {e}", e = e))
}

/// Every file under `dir`, by its path from `root` with `/`.
fn walk(root: &Path, dir: &Path, out: &mut HashMap<String, Vec<u8>>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for p in rd.filter_map(|e| e.ok().map(|e| e.path())) {
        if p.is_dir() {
            walk(root, &p, out);
        } else if let (Ok(rel), Ok(b)) = (p.strip_prefix(root), std::fs::read(&p)) {
            out.insert(rel.to_string_lossy().replace('\\', "/"), b);
        }
    }
}

/// Writes the content to the repo folder, replacing what was there (also
/// files of the format before). A file that says the same thing as the
/// one that was there in another layout (written by hand, or by an older
/// version) is left as it was: rewriting it would make a commit that
/// changes nothing.
fn write_files(dir: &Path, c: &Content) -> R<()> {
    let mut c = c.clone();
    blank_secrets(&mut c);
    for col in &mut c.collections {
        crate::credentials::blank_oauth_tokens(col);
    }
    let rendered = files::render(&c).map_err(SyncError::Other)?;

    let mut old: HashMap<String, Vec<u8>> = HashMap::new();
    for sub in [files::COLLECTIONS, files::ENVIRONMENTS] {
        walk(dir, &dir.join(sub), &mut old);
    }
    if let Ok(b) = std::fs::read(dir.join(files::GLOBALS)) {
        old.insert(files::GLOBALS.into(), b);
    }
    let mut dirs = vec![files::COLLECTIONS, files::ENVIRONMENTS];
    dirs.extend(files::LEGACY_DIRS.iter().map(|(old, _)| *old));
    for sub in dirs {
        let p = dir.join(sub);
        if p.exists() {
            std::fs::remove_dir_all(&p).map_err(io)?;
        }
    }
    for f in std::iter::once(files::LEGACY_MANIFEST).chain(files::LEGACY_GLOBALS.iter().copied()) {
        let p = dir.join(f);
        if p.exists() {
            std::fs::remove_file(&p).map_err(io)?;
        }
    }
    for f in rendered {
        let bytes = match old.remove(&f.path) {
            Some(prev) if files::same(f.kind, &prev, &f.bytes) => prev,
            _ => f.bytes,
        };
        let path = dir.join(&f.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        std::fs::write(path, bytes).map_err(io)?;
    }
    Ok(())
}

/// Reads the repo content, in the local order when possible, and with the
/// secret values this machine had.
fn read_files(dir: &Path, local: &Content) -> R<Content> {
    let Content { mut collections, environments, globals } = files::read_all(dir).map_err(SyncError::Other)?;
    for c in &mut collections {
        if let Some(lc) = local.collections.iter().find(|x| x.id == c.id) {
            crate::credentials::restore_oauth_tokens(c, lc);
        }
    }
    let mut read = Content { collections, environments, globals };
    restore_secrets(&mut read, local);
    let Content { mut collections, mut environments, globals } = read;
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

/// Conflicting files, with the name of the request, folder, collection or
/// environment when possible.
fn conflict_names(dir: &Path) -> String {
    let (_, out) = run(dir, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or((false, String::new()));
    let names: Vec<String> = out
        .lines()
        .map(|f| {
            // The name is looked up in the repo's version.
            let (_, text) = run(dir, &["show", &format!("REBASE_HEAD:{f}")]).unwrap_or((false, String::new()));
            files::describe(f, &text)
        })
        .collect();
    if names.is_empty() {
        t!("the same files").into()
    } else {
        names.join(", ")
    }
}

/// Stops before touching a repo that a newer Reqster saved, so nothing of
/// it is lost.
fn newer_check(dir: &Path, at: &str) -> R<()> {
    let (found, text) = run(dir, &["show", &format!("{at}:{}", files::MANIFEST)])?;
    if found {
        files::check_manifest(&text).map_err(SyncError::Other)?;
    }
    Ok(())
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
    if let Some(up) = &upstream {
        newer_check(dir, up)?;
    }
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
        if changes.is_empty() && files::is_legacy(dir) {
            t!("Save the repo as YAML, one file per request").to_string()
        } else {
            crate::repo_changes::message(&cfg.message, &changes, space_name, chrono::Local::now())
        }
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
                match rebase(dir, &id, up, prefer) {
                    // Some conflicts git cannot settle by itself, such as a
                    // collection renamed on both sides: keeping the local
                    // version is then done item by item.
                    Err(SyncError::Conflict(_)) if prefer == Prefer::Local => {
                        let before = match &base {
                            Some(b) => content_at(dir, b, local)?,
                            None => Content::default(),
                        };
                        let theirs = content_at(dir, up, local)?;
                        let merged = apply_changes(to_write, &before, &theirs);
                        checkout(dir, Some(up))?;
                        write_files(dir, &merged)?;
                        commit_all(dir, &id, &msg)?;
                    }
                    r => r?,
                }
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
        for f in list.lines().filter(|f| [".json", ".yml", ".yaml"].iter().any(|x| f.ends_with(x))) {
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
    #[test]
    fn explain_skips_git_hints() {
        let err = "error: unable to open object x: oops\nhint: Disable this message with \"git config set advice.foo false\"";
        assert_eq!(super::explain(err), "error: unable to open object x: oops");
        let long = "error: unable to create file a/b.yaml: Filename too long\nhint: Disable this message with \"git config set advice.nameTooLong false\"";
        assert!(super::explain(long).contains("too long"));
    }

    use super::*;
    use crate::model::{Item, Method, Request};
    use std::path::PathBuf;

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
        let uploaded = std::fs::read_to_string(a_dir.join("environments/Prod.yml")).unwrap();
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
    fn edits_to_two_requests_of_one_collection_merge() {
        if !git_available() {
            return;
        }
        let remote = bare();
        let (a_dir, b_dir) = (tmp("a"), tmp("b"));
        let mut col = collection_with("Shop", "http://x/one");
        col.items.push(Item::Request(Request { name: "Two".into(), url: "http://x/two".into(), ..Default::default() }));
        let start = Content { collections: vec![col], ..Default::default() };
        let ra = sync(&a_dir, &cfg(&remote, None), &start, Prefer::Merge, "Team", "").unwrap();
        let rb = sync(&b_dir, &cfg(&remote, None), &Content::default(), Prefer::Merge, "Team", "").unwrap();
        assert_eq!(rb.content, ra.content);

        let set_url = |c: &Content, name: &str, url: &str| {
            let mut c = c.clone();
            for it in &mut c.collections[0].items {
                if let Item::Request(r) = it {
                    if r.name == name {
                        r.url = url.into();
                    }
                }
            }
            c
        };
        let a2 = set_url(&ra.content, "R", "http://x/one?a");
        let b2 = set_url(&rb.content, "Two", "http://x/two?b");
        sync(&a_dir, &cfg(&remote, Some(ra.head.clone())), &a2, Prefer::Merge, "Team", "").unwrap();
        let rb2 = sync(&b_dir, &cfg(&remote, Some(rb.head.clone())), &b2, Prefer::Merge, "Team", "").unwrap();
        let urls: Vec<String> = rb2.content.collections[0].requests().iter().map(|r| r.1.url.clone()).collect();
        assert_eq!(urls, ["http://x/one?a", "http://x/two?b"]);
        assert!(b_dir.join("collections/Shop/R.yml").exists());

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
        let path = dir.join("collections/One/collection.yml");
        // Someone wrote it by hand, with the defaults spelled out.
        let col = &c.collections[0];
        let by_hand = format!("id: {}\nname: One\nvariables: []\nauth:\n  type: none\n", col.id);
        std::fs::write(&path, &by_hand).unwrap();
        write_files(&dir, &c).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), by_hand);
        // A real change writes it again.
        c.collections[0].description = "Two".into();
        write_files(&dir, &c).unwrap();
        assert_ne!(std::fs::read_to_string(&path).unwrap(), by_hand);
    }

    #[test]
    fn replaces_the_format_before() {
        let dir = tmp("legacy");
        let c = Content { collections: vec![collection_with("One", "http://x")], ..Default::default() };
        std::fs::create_dir_all(dir.join("collections")).unwrap();
        let json = dir.join(format!("collections/{}.json", c.collections[0].id));
        std::fs::write(&json, serde_json::to_vec_pretty(&c.collections[0]).unwrap()).unwrap();
        std::fs::write(dir.join("globals.json"), "[]").unwrap();
        std::fs::write(dir.join("reqster.json"), "{}").unwrap();
        assert_eq!(read_files(&dir, &c).unwrap(), c);
        write_files(&dir, &c).unwrap();
        assert!(!json.exists() && !dir.join("globals.json").exists() && !dir.join("reqster.json").exists());
        assert!(dir.join("collections/One/collection.yml").exists());
        assert!(dir.join("reqster.yml").exists());
        assert_eq!(read_files(&dir, &c).unwrap(), c);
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
