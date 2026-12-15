//! Open tabs kept between runs, with the changes not saved yet.
//!
//! They go to `open-tabs.json` in the space's folder, beside its
//! workspace and outside its Git copy, so unsaved work never reaches a
//! synced repository.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{Item, Request, Workspace};

const FILE: &str = "open-tabs.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct OpenTab {
    pub req: Request,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coll: Option<Uuid>,
    /// The request has changes not saved in its collection.
    #[serde(default)]
    pub dirty: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct OpenTabs {
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub tabs: Vec<OpenTab>,
    /// Collections and folders left open in the tree. Everything else
    /// starts closed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded: Vec<Uuid>,
}

pub fn path(folder: &Path) -> PathBuf {
    folder.join(FILE)
}

/// Reads the saved tabs; nothing if there are none or the file is damaged.
pub fn load(folder: &Path) -> Option<OpenTabs> {
    let data = std::fs::read(path(folder)).ok()?;
    serde_json::from_slice(&data).ok()
}

/// Writes the tabs as JSON, through a temporary file. Returns the text
/// written, so the caller can skip writing it again.
pub fn to_json(tabs: &OpenTabs) -> String {
    serde_json::to_string(tabs).unwrap_or_default()
}

pub fn save_json(folder: &Path, json: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let file = path(folder);
    let tmp = file.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &file)
}

/// Brings the saved tabs in line with the workspace: a saved tab of a
/// collection shows the request as it is now, and a tab whose request
/// or collection is gone keeps its changes as a loose request, or goes
/// away if it had none.
pub fn reconcile(saved: OpenTabs, ws: &Workspace) -> OpenTabs {
    let mut active = saved.active;
    let mut tabs = Vec::new();
    for (ix, mut tab) in saved.tabs.into_iter().enumerate() {
        if let Some(cid) = tab.coll {
            let current = ws.collection(cid).and_then(|c| match c.find(tab.req.id) {
                Some(Item::Request(r)) => Some(r.clone()),
                _ => None,
            });
            match current {
                Some(r) if !tab.dirty => tab.req = r,
                Some(_) => {}
                None if tab.dirty => tab.coll = None,
                None => {
                    if ix < saved.active {
                        active = active.saturating_sub(1);
                    }
                    continue;
                }
            }
        }
        tabs.push(tab);
    }
    let active = if tabs.is_empty() { 0 } else { active.min(tabs.len() - 1) };
    OpenTabs { active, tabs, expanded: saved.expanded }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Collection;

    fn ws_with(req: &Request) -> (Workspace, Uuid) {
        let mut c = Collection::new("Test");
        c.items.push(Item::Request(req.clone()));
        let id = c.id;
        let ws = Workspace { collections: vec![c], ..Default::default() };
        (ws, id)
    }

    #[test]
    fn saved_tabs_follow_the_collection_and_keep_changes() {
        let mut req = Request::default();
        req.url = "https://a.io/saved".into();
        let (ws, cid) = ws_with(&req);

        let mut old = req.clone();
        old.url = "https://a.io/old".into();
        let mut edited = req.clone();
        edited.url = "https://a.io/edited".into();
        let mut loose = Request::default();
        loose.url = "https://b.io/draft".into();
        let mut gone = Request::default();
        gone.url = "https://c.io/deleted".into();

        let saved = OpenTabs {
            active: 3,
            tabs: vec![
                OpenTab { req: gone, coll: Some(cid), dirty: false },
                OpenTab { req: old, coll: Some(cid), dirty: false },
                OpenTab { req: edited, coll: Some(cid), dirty: true },
                OpenTab { req: loose, coll: None, dirty: true },
            ],
            expanded: vec![],
        };
        let out = reconcile(saved, &ws);
        assert_eq!(out.tabs.len(), 3);
        assert_eq!(out.tabs[0].req.url, "https://a.io/saved");
        assert_eq!(out.tabs[1].req.url, "https://a.io/edited");
        assert_eq!(out.tabs[2].req.url, "https://b.io/draft");
        assert_eq!(out.active, 2);
    }

    #[test]
    fn round_trip_through_a_file() {
        let dir = std::env::temp_dir().join(format!("reqster-session-{}", Uuid::new_v4()));
        let tabs = OpenTabs { active: 0, tabs: vec![OpenTab { req: Request::default(), coll: None, dirty: true }], ..Default::default() };
        save_json(&dir, &to_json(&tabs)).unwrap();
        assert_eq!(load(&dir), Some(tabs));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
