//! Saves the workspace to a local JSON file.
//!
//! - Writes are atomic (temporary file, fsync and rename), so a power cut
//!   does not leave a half written file.
//! - Before overwriting the file a backup copy is saved in `backups/`, at
//!   most one every [`BACKUP_EVERY`], and the newest [`BACKUPS_KEPT`] are
//!   kept.
//! - If the file is damaged when opening it, it is not overwritten: it is
//!   renamed and the newest valid backup is used.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::model::Workspace;

/// How often, at most, a new backup is saved.
pub const BACKUP_EVERY: Duration = Duration::from_secs(10 * 60);
/// How many backups are kept.
pub const BACKUPS_KEPT: usize = 20;

/// App data folder (e.g. ~/.local/share/reqster on Linux).
/// Can be changed with the REQSTER_DATA_DIR environment variable.
pub fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("REQSTER_DATA_DIR") {
        return PathBuf::from(d);
    }
    directories::ProjectDirs::from("dev", "reqster", "reqster")
        .map(|p| p.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".reqster"))
}

/// File of the active workspace ("Personal" if there is no other).
pub fn workspace_path() -> PathBuf {
    crate::spaces::load_index().active().workspace_file()
}

/// Backups folder next to the workspace file. Older versions used
/// `respaldos/`; it is renamed to `backups/` the first time.
pub fn backup_dir(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or(Path::new("."));
    let dir = parent.join("backups");
    let legacy = parent.join("respaldos");
    if !dir.exists() && legacy.is_dir() && std::fs::rename(&legacy, &dir).is_err() {
        return legacy;
    }
    dir
}

fn parse_raw(s: &str) -> std::io::Result<Workspace> {
    let mut ws: Workspace =
        serde_json::from_str(s).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    ws.ensure_unique_ids();
    Ok(ws)
}

fn parse(s: &str) -> std::io::Result<Workspace> {
    Ok(parse_closed(s)?.0)
}

/// The workspace, and how many secret values could not be opened.
fn parse_closed(s: &str) -> std::io::Result<(Workspace, usize)> {
    let mut ws = parse_raw(s)?;
    let closed = open_secrets(&mut ws);
    Ok((ws, closed))
}

/// Opens the secret values with the vault's key. Returns how many stayed
/// closed.
fn open_secrets(ws: &mut Workspace) -> usize {
    if !crate::secrets::any(ws) {
        return 0;
    }
    let mut closed = 0;
    crate::model::var_lists(ws, &mut |_, l| closed += l.iter().filter(|k| !k.sealed.is_empty()).count());
    if closed == 0 {
        return 0;
    }
    let key = crate::vault::global().write().unwrap_or_else(|e| e.into_inner()).value_key();
    match key {
        Ok(k) => crate::secrets::open(ws, &k),
        Err(_) => closed,
    }
}

fn closed_notice(n: usize) -> Option<String> {
    (n > 0).then(|| {
        crate::t!(
            "{n} secret values could not be opened: the vault key is not on this computer. They are kept as they were.",
            n = n
        )
    })
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Reads the workspace. If it does not exist, returns an empty one.
pub fn load(path: &Path) -> std::io::Result<Workspace> {
    match std::fs::read_to_string(path) {
        Ok(s) => parse(&s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Workspace::default()),
        Err(e) => Err(e),
    }
}

/// Result of opening the workspace with recovery.
#[derive(Debug)]
pub struct Loaded {
    pub workspace: Workspace,
    /// Notice to show the user if something had to be recovered.
    pub notice: Option<String>,
    /// When false, it is better not to save over it (the file could not be
    /// read or moved aside); the app works in memory only.
    pub writable: bool,
}

/// Reads the workspace and, if the file is damaged, moves it aside under
/// another name and uses the newest valid backup.
pub fn load_or_recover(path: &Path) -> Loaded {
    let text = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Loaded { workspace: Workspace::default(), notice: None, writable: true };
        }
        Err(e) => {
            // Not a content problem (permissions, disk): touch nothing.
            return Loaded {
                workspace: Workspace::default(),
                notice: Some(crate::t!(
                    "Could not read {path}: {e}. Changes in this session will not be saved.",
                    path = path.display(),
                    e = e
                )),
                writable: false,
            };
        }
    };
    let err = match parse_closed(&text) {
        Ok((ws, closed)) => {
            let notice = closed_notice(closed);
            return Loaded { workspace: ws, notice, writable: true };
        }
        Err(e) => e,
    };

    // Damaged file: move it aside so it is not lost.
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let aside = path.with_file_name(format!("workspace.damaged-{stamp}.json"));
    let moved = std::fs::rename(path, &aside).is_ok();
    let kept = if moved {
        crate::t!("The damaged file was kept as {name}.", name = file_name(&aside))
    } else {
        crate::t!("Could not move the damaged file aside, so changes in this session will not be saved.")
            .to_string()
    };

    for b in list_backups(path) {
        if let Ok(ws) = std::fs::read_to_string(&b).and_then(|s| parse(&s)) {
            return Loaded {
                workspace: ws,
                notice: Some(crate::t!(
                    "The data file was damaged ({err}). Backup {name} was restored. {kept}",
                    err = err,
                    name = file_name(&b),
                    kept = kept
                )),
                writable: moved,
            };
        }
    }
    Loaded {
        workspace: Workspace::default(),
        notice: Some(crate::t!("The data file was damaged ({err}) and there were no backups. {kept}", err = err, kept = kept)),
        writable: moved,
    }
}

/// Existing backups, newest first.
pub fn list_backups(path: &Path) -> Vec<PathBuf> {
    let dir = backup_dir(path);
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("workspace-") && n.ends_with(".json"))
                })
                .collect()
        })
        .unwrap_or_default();
    // Names carry the date in year-month-day-hour order, so they sort by themselves.
    v.sort();
    v.reverse();
    v
}

/// Copies the current file to the backups folder if the last backup is
/// older than [`BACKUP_EVERY`], and removes the extra ones.
fn rotate_backup(path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let dir = backup_dir(path);
    if let Some(last) = list_backups(path).first() {
        let age = std::fs::metadata(last)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .unwrap_or(Duration::MAX);
        if age < BACKUP_EVERY {
            return Ok(());
        }
    }
    std::fs::create_dir_all(&dir)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f");
    std::fs::copy(path, dir.join(format!("workspace-{stamp}.json")))?;
    for old in list_backups(path).into_iter().skip(BACKUPS_KEPT) {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

/// The bytes of the file: secret values sealed with the vault's key. If the
/// key cannot be had, they are written as they are, as before there was a
/// vault, so nothing is lost.
fn to_disk(path: &Path, ws: &Workspace) -> std::io::Result<Vec<u8>> {
    if crate::secrets::any(ws) {
        let key = crate::vault::global().write().unwrap_or_else(|e| e.into_inner()).value_key();
        if let Ok(key) = key {
            let on_disk = || std::fs::read_to_string(path).ok().and_then(|s| parse_raw(&s).ok());
            let sealed = crate::secrets::seal(ws, &key, &on_disk);
            return serde_json::to_vec_pretty(&sealed).map_err(std::io::Error::other);
        }
    }
    serde_json::to_vec_pretty(ws).map_err(std::io::Error::other)
}

/// Atomic write: first to a .tmp (with fsync) and then renamed.
pub fn save(path: &Path, ws: &Workspace) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let data = to_disk(path, ws)?;
    // If the content did not change, there is no need to write.
    if std::fs::read(path).is_ok_and(|old| old == data) {
        return Ok(());
    }
    if let Err(e) = rotate_backup(path) {
        eprintln!("could not save the backup: {e}");
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("reqster-store-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn save_keeps_backup_and_recovers() {
        let dir = tmpdir("rec");
        let path = dir.join("workspace.json");
        let mut ws = Workspace::default();
        ws.settings.timeout_secs = 11;
        save(&path, &ws).unwrap();
        ws.settings.timeout_secs = 22;
        save(&path, &ws).unwrap();
        // The first save had no previous file; the second one leaves a backup.
        assert_eq!(list_backups(&path).len(), 1);
        // A third one within 10 minutes does not add another.
        ws.settings.timeout_secs = 33;
        save(&path, &ws).unwrap();
        assert_eq!(list_backups(&path).len(), 1);

        std::fs::write(&path, b"{ broken").unwrap();
        let l = load_or_recover(&path);
        assert!(l.writable);
        assert!(l.notice.unwrap().contains("Backup"));
        assert_eq!(l.workspace.settings.timeout_secs, 11);
        // The damaged one was moved aside, not deleted.
        let aside = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().starts_with("workspace.damaged-"));
        assert!(aside);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_without_backup_starts_empty_but_keeps_file() {
        let dir = tmpdir("nobk");
        let path = dir.join("workspace.json");
        std::fs::write(&path, b"not json").unwrap();
        let l = load_or_recover(&path);
        assert!(l.notice.is_some());
        assert!(l.writable);
        assert!(l.workspace.collections.is_empty());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
