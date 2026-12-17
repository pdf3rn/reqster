//! Secret variables on disk. Their values are written to the workspace file
//! encrypted with the vault's key, so the file never holds them in plain
//! text; in memory they are plain, to resolve and edit them, and keep the
//! sealed text they were read with, so an unchanged value is written the
//! same way and the file does not change on every save.

use std::collections::HashMap;

use crate::model::{var_lists, var_lists_mut, Workspace};
use crate::vault::{open_value, seal_value, Key32};

/// Whether there is anything to seal or open.
pub fn any(ws: &Workspace) -> bool {
    let mut found = false;
    var_lists(ws, &mut |_, list| {
        found |= list.iter().any(|k| (k.secret && !k.value.is_empty()) || !k.sealed.is_empty());
    });
    found
}

/// The workspace as it goes to disk: every secret value sealed. A value
/// that could not be opened is kept as it was; to find it, or the sealed
/// text of a value that did not change, when an editor dropped it,
/// `on_disk` gives what the file holds now.
pub fn seal(ws: &Workspace, key: &Key32, on_disk: &dyn Fn() -> Option<Workspace>) -> Workspace {
    let mut lost = false;
    var_lists(ws, &mut |_, list| {
        lost |= list.iter().any(|k| k.secret && k.sealed.is_empty());
    });
    let mut before: HashMap<(String, String), String> = HashMap::new();
    if lost {
        if let Some(old) = on_disk() {
            var_lists(&old, &mut |place, list| {
                for k in list.iter().filter(|k| k.secret && !k.sealed.is_empty()) {
                    before.insert((place.clone(), k.key.clone()), k.sealed.clone());
                }
            });
        }
    }
    let mut out = ws.clone();
    var_lists_mut(&mut out, &mut |place, list| {
        for k in list.iter_mut() {
            if !k.secret {
                k.sealed.clear();
                continue;
            }
            let prev = if k.sealed.is_empty() { before.get(&(place.clone(), k.key.clone())).cloned() } else { Some(k.sealed.clone()) };
            if k.value.is_empty() {
                // Empty because it could not be opened: keep it. Empty
                // because the person cleared it: drop it.
                k.sealed = prev.filter(|p| open_value(key, p).is_none()).unwrap_or_default();
            } else {
                k.sealed = match prev {
                    // The same value keeps the same text, so the file does
                    // not change on every save.
                    Some(p) if open_value(key, &p).as_deref() == Some(k.value.as_str()) => p,
                    _ => seal_value(key, &k.value),
                };
                k.value.clear();
            }
        }
    });
    out
}

/// Opens the sealed values after loading, keeping the sealed text. Returns
/// how many could not be opened (they stay empty).
pub fn open(ws: &mut Workspace, key: &Key32) -> usize {
    let mut failed = 0;
    var_lists_mut(ws, &mut |_, list| {
        for k in list.iter_mut().filter(|k| !k.sealed.is_empty()) {
            match open_value(key, &k.sealed) {
                Some(v) => k.value = v,
                None => failed += 1,
            }
        }
    });
    failed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Collection, Environment, Folder, Item, KeyValue};

    fn secret(k: &str, v: &str) -> KeyValue {
        KeyValue { secret: true, ..KeyValue::new(k, v) }
    }

    #[test]
    fn seals_every_place_and_opens_back() {
        let key = [9u8; 32];
        let mut ws = Workspace::default();
        ws.globals.push(secret("g", "gv"));
        let mut c = Collection::new("C");
        c.variables.push(secret("c", "cv"));
        c.variables.push(KeyValue::new("plain", "pv"));
        let mut f = Folder::new("F");
        f.variables.push(secret("f", "fv"));
        c.items.push(Item::Folder(f));
        let mut e = Environment::new("Dev");
        e.variables.push(secret("e", "ev"));
        e.section_mut(c.id).push(secret("s", "sv"));
        ws.collections.push(c);
        ws.environments.push(e);
        assert!(any(&ws));

        let disk = seal(&ws, &key, &|| None);
        let text = serde_json::to_string(&disk).unwrap();
        for v in ["gv", "cv", "fv", "ev", "sv"] {
            assert!(!text.contains(&format!("\"{v}\"")), "{v} is in the file");
        }
        assert!(text.contains("\"pv\""));
        // Saving again with nothing changed writes the same text.
        let mut back = disk.clone();
        assert_eq!(open(&mut back, &key), 0);
        assert_eq!(back.globals[0].value, "gv");
        assert_eq!(back.environments[0].section(ws.collections[0].id).unwrap()[0].value, "sv");
        assert_eq!(serde_json::to_string(&seal(&back, &key, &|| None)).unwrap(), text);
        // Also when an editor dropped the sealed text of a value it kept.
        let mut edited = back.clone();
        edited.globals[0].sealed.clear();
        assert_eq!(serde_json::to_string(&seal(&edited, &key, &|| Some(disk.clone()))).unwrap(), text);

        // With another key nothing opens, and nothing is lost on save.
        let mut locked = disk.clone();
        assert_eq!(open(&mut locked, &[1u8; 32]), 5);
        assert_eq!(seal(&locked, &[1u8; 32], &|| None), disk);
        // Even when an editor dropped what it could not open.
        let mut edited = locked.clone();
        edited.globals[0].sealed.clear();
        let again = seal(&edited, &[1u8; 32], &|| Some(disk.clone()));
        assert_eq!(again.globals[0].sealed, disk.globals[0].sealed);
        // A value cleared by hand goes away; one no longer secret is plain.
        let mut cleared = back.clone();
        cleared.globals[0].value.clear();
        cleared.globals[0].sealed.clear();
        cleared.collections[0].variables[0].secret = false;
        let out = seal(&cleared, &key, &|| Some(disk.clone()));
        assert!(out.globals[0].sealed.is_empty());
        assert_eq!(out.collections[0].variables[0].value, "cv");
    }
}
