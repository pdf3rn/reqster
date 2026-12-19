//! Workspaces: each one keeps its collections, environments and history in
//! its own folder. The list lives in `spaces.json` inside the data folder
//! (older versions used `espacios.json`). The first one is called "Personal"
//! and uses the data folder directly, so data from earlier versions is still there.

use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::data_dir;

/// Sync of a workspace with a Git repository.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GitSync {
    /// Address of the remote repository (https, ssh or a local path).
    pub remote: String,
    pub branch: String,
    /// Sync automatically, after a change and every few minutes.
    pub auto: bool,
    /// Commit the current state of the workspace came from. Used as the base
    /// to merge local changes with the repo's without overwriting anything.
    pub base: Option<String>,
    pub last_sync: Option<DateTime<Local>>,
    pub last_error: Option<String>,
    /// Template for commit messages: `{changes}`, `{count}`, `{space}` and
    /// `{date}` are filled in. Empty means just the list of changes.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

impl Default for GitSync {
    fn default() -> Self {
        Self {
            remote: String::new(),
            branch: "main".into(),
            auto: true,
            base: None,
            last_sync: None,
            last_error: None,
            message: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Space {
    pub id: Uuid,
    pub name: String,
    /// Folder relative to the data folder. Empty for "Personal".
    #[serde(default)]
    pub dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitSync>,
}

impl Space {
    pub fn folder(&self) -> PathBuf {
        if self.dir.is_empty() {
            data_dir()
        } else {
            data_dir().join(&self.dir)
        }
    }

    pub fn workspace_file(&self) -> PathBuf {
        self.folder().join("workspace.json")
    }

    /// Local copy of the Git repository.
    pub fn repo_dir(&self) -> PathBuf {
        self.folder().join("repo-git")
    }

    /// "Personal" cannot be deleted: it is the data folder itself.
    pub fn is_personal(&self) -> bool {
        self.dir.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SpaceIndex {
    pub active: Uuid,
    pub spaces: Vec<Space>,
    /// App language for every space: empty follows the system, or "en" / "es".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
    /// App theme: empty is dark, or "light" / "system".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub theme: String,
    /// Text size: empty is small, or "normal" / "large".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text_size: String,
    /// Use the system's window title bar instead of the app's own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system_title_bar: bool,
}

impl Default for SpaceIndex {
    fn default() -> Self {
        let id = Uuid::new_v4();
        Self {
            active: id,
            spaces: vec![Space { id, name: "Personal".into(), dir: String::new(), git: None }],
            language: String::new(),
            theme: String::new(),
            text_size: String::new(),
            system_title_bar: false,
        }
    }
}

impl SpaceIndex {
    pub fn active(&self) -> &Space {
        self.spaces.iter().find(|e| e.id == self.active).unwrap_or(&self.spaces[0])
    }

    pub fn get(&self, id: Uuid) -> Option<&Space> {
        self.spaces.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: Uuid) -> Option<&mut Space> {
        self.spaces.iter_mut().find(|e| e.id == id)
    }

    /// Adds a new workspace (without activating it) and returns its id.
    pub fn add(&mut self, name: &str) -> Uuid {
        let id = Uuid::new_v4();
        self.spaces.push(Space { id, name: name.trim().to_string(), dir: format!("spaces/{id}"), git: None });
        id
    }

    /// Removes a workspace from the list and deletes its folder. "Personal" is never removed.
    pub fn remove(&mut self, id: Uuid) -> std::io::Result<bool> {
        let Some(pos) = self.spaces.iter().position(|e| e.id == id) else { return Ok(false) };
        if self.spaces[pos].is_personal() || self.spaces.len() == 1 {
            return Ok(false);
        }
        let folder = self.spaces[pos].folder();
        self.spaces.remove(pos);
        if self.active == id {
            self.active = self.spaces[0].id;
        }
        let managed = folder.starts_with(data_dir().join("spaces")) || folder.starts_with(data_dir().join(LEGACY_DIR));
        if managed && folder.exists() {
            std::fs::remove_dir_all(&folder)?;
        }
        Ok(true)
    }

    fn fix(&mut self) {
        if self.spaces.is_empty() {
            *self = SpaceIndex::default();
        }
        if !self.spaces.iter().any(|e| e.is_personal()) {
            self.spaces.insert(0, Space { id: Uuid::new_v4(), name: "Personal".into(), dir: String::new(), git: None });
        }
        if self.get(self.active).is_none() {
            self.active = self.spaces[0].id;
        }
    }
}

/// Folder for workspaces created by versions that used Spanish names.
const LEGACY_DIR: &str = "espacios";

pub fn index_path() -> PathBuf {
    data_dir().join("spaces.json")
}

/// Reads the list of workspaces. If it does not exist or cannot be read, it
/// starts with "Personal". Falls back to the list written by older versions.
pub fn load_index() -> SpaceIndex {
    let path = index_path();
    if !path.exists() {
        let legacy = data_dir().join("espacios.json");
        if legacy.exists() {
            return load_index_from(&legacy);
        }
    }
    load_index_from(&path)
}

pub fn load_index_from(path: &Path) -> SpaceIndex {
    let mut ix: SpaceIndex = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    ix.fix();
    ix
}

pub fn save_index(ix: &SpaceIndex) -> std::io::Result<()> {
    save_index_to(&index_path(), ix)
}

pub fn save_index_to(path: &Path, ix: &SpaceIndex) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let data = serde_json::to_vec_pretty(ix).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&data)?;
        f.sync_all()?;
    }
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_has_personal_and_fixes_bad_active() {
        let dir = std::env::temp_dir().join(format!("reqster-spaces-{}", Uuid::new_v4()));
        let p = dir.join("spaces.json");
        let mut ix = load_index_from(&p);
        assert_eq!(ix.spaces.len(), 1);
        assert_eq!(ix.active().name, "Personal");
        assert!(ix.active().is_personal());
        let id = ix.add(" Work ");
        assert_eq!(ix.get(id).unwrap().name, "Work");
        assert_eq!(ix.get(id).unwrap().dir, format!("spaces/{id}"));
        ix.active = Uuid::new_v4();
        save_index_to(&p, &ix).unwrap();
        let back = load_index_from(&p);
        assert_eq!(back.spaces.len(), 2);
        assert_eq!(back.active().name, "Personal");
        let _ = std::fs::remove_dir_all(dir);
    }
}
