//! Local vault: credentials kept only on this computer, encrypted, and used
//! in requests as `{{vault:name}}`. They are never written to a workspace
//! file, so they never reach a synced Git repo or an export.
//!
//! The vault's key also encrypts the values of secret variables, which are
//! written to the workspace file only that way (see [`seal_value`]).
//!
//! The vault file is encrypted with ChaCha20-Poly1305. Its key is kept in
//! the system keychain (Windows Credential Manager, macOS Keychain, the
//! Secret Service on Linux). On a system without a keychain the key goes to
//! a file next to the vault, readable only by the user.

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use base64::Engine;
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};

use crate::t;

/// What goes before the name in a variable: `{{vault:name}}`.
pub const PREFIX: &str = "vault:";

const SERVICE: &str = "dev.reqster.vault";
const ACCOUNT: &str = "vault-key";
const FILE: &str = "vault.json";
const KEY_FILE: &str = "vault.key";
/// How long to wait for the system keychain before giving up on it.
const KEYCHAIN_WAIT: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Secret {
    pub name: String,
    pub value: String,
}

/// Where the vault's key is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPlace {
    Keychain,
    File,
}

#[derive(Serialize, Deserialize)]
struct Sealed {
    version: u32,
    nonce: String,
    data: String,
}

pub type Key32 = [u8; 32];

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// Encrypts the secrets with `key`; the text that goes to the vault file.
pub fn seal(key: &Key32, secrets: &[Secret]) -> String {
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
    let plain = serde_json::to_vec(secrets).unwrap_or_default();
    let data = cipher.encrypt(&nonce, plain.as_slice()).unwrap_or_default();
    let sealed = Sealed { version: 1, nonce: b64().encode(nonce), data: b64().encode(data) };
    serde_json::to_string_pretty(&sealed).unwrap_or_default()
}

/// Opens the text of a vault file. Fails if the key is not the one it was
/// sealed with or the file was changed.
pub fn open(key: &Key32, text: &str) -> Result<Vec<Secret>, String> {
    let bad = || t!("The vault file is damaged or its key does not match.").to_string();
    let sealed: Sealed = serde_json::from_str(text).map_err(|_| bad())?;
    let nonce = b64().decode(sealed.nonce).map_err(|_| bad())?;
    let data = b64().decode(sealed.data).map_err(|_| bad())?;
    if nonce.len() != 12 {
        return Err(bad());
    }
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let plain = cipher.decrypt(Nonce::from_slice(&nonce), data.as_slice()).map_err(|_| bad())?;
    serde_json::from_slice(&plain).map_err(|_| bad())
}

// ------------------------------------------------------------------ keys

/// Runs a keychain call on its own thread: some keychains need their own
/// event loop, and a call must not hang the app if the keychain is stuck.
fn on_keychain<T: Send + 'static>(f: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send + 'static) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = keyring::Entry::new(SERVICE, ACCOUNT).and_then(f);
        let _ = tx.send(r);
    });
    match rx.recv_timeout(KEYCHAIN_WAIT) {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err(t!("The system keychain did not answer.").to_string()),
    }
}

/// Where keys go. `File` alone is used by tests and when the user asks
/// for it with `REQSTER_VAULT_KEY=file`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStore {
    KeychainOrFile,
    FileOnly,
}

impl KeyStore {
    fn from_env() -> Self {
        match std::env::var("REQSTER_VAULT_KEY") {
            Ok(v) if v.eq_ignore_ascii_case("file") => KeyStore::FileOnly,
            _ => KeyStore::KeychainOrFile,
        }
    }
}

fn decode_key(text: &str) -> Option<Key32> {
    b64().decode(text.trim()).ok()?.try_into().ok()
}

/// The vault's key and where it is. `Ok(None)` if there is none yet.
fn read_key(dir: &Path, store: KeyStore) -> Result<Option<(Key32, KeyPlace)>, String> {
    let mut keychain_error = None;
    if store == KeyStore::KeychainOrFile {
        match on_keychain(|e| match e.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e),
        }) {
            Ok(Some(p)) => {
                if let Some(k) = decode_key(&p) {
                    return Ok(Some((k, KeyPlace::Keychain)));
                }
            }
            Ok(None) => {}
            Err(e) => keychain_error = Some(e),
        }
    }
    match std::fs::read_to_string(dir.join(KEY_FILE)) {
        Ok(text) => match decode_key(&text) {
            Some(k) => Ok(Some((k, KeyPlace::File))),
            None => Err(t!("The vault key file is damaged.").to_string()),
        },
        Err(_) => match keychain_error {
            // Without the keychain we cannot tell whether the key is there.
            Some(e) => Err(t!("The vault key is kept in the system keychain, which could not be reached: {e}", e = e).to_string()),
            None => Ok(None),
        },
    }
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path)
}

/// Makes a new key and keeps it in the keychain or, if there is none, in a
/// file next to the vault.
fn new_key(dir: &Path, store: KeyStore) -> Result<(Key32, KeyPlace), String> {
    let key: Key32 = ChaCha20Poly1305::generate_key(&mut OsRng).into();
    let text = b64().encode(key);
    if store == KeyStore::KeychainOrFile {
        let t2 = text.clone();
        if on_keychain(move |e| e.set_password(&t2)).is_ok() {
            // A key file from before would win over nothing, so drop it.
            let _ = std::fs::remove_file(dir.join(KEY_FILE));
            return Ok((key, KeyPlace::Keychain));
        }
    }
    write_private(&dir.join(KEY_FILE), &text).map_err(|e| t!("Could not save the vault key: {e}", e = e).to_string())?;
    Ok((key, KeyPlace::File))
}

// ---------------------------------------------------------- vault on disk

/// The vault of one folder. The app uses [`global`]; tests make their own.
#[derive(Debug)]
pub struct Vault {
    dir: PathBuf,
    store: KeyStore,
    secrets: Vec<Secret>,
    /// Why the vault could not be opened. While set, nothing is saved over it.
    error: Option<String>,
    place: Option<KeyPlace>,
    /// The key, once read or made.
    key: Option<Key32>,
    /// Why the key could not be read or made, so it is not tried again.
    key_error: Option<String>,
}

impl Vault {
    pub fn open_at(dir: &Path, store: KeyStore) -> Self {
        let mut v = Vault { dir: dir.to_path_buf(), store, secrets: Vec::new(), error: None, place: None, key: None, key_error: None };
        v.reload();
        v
    }

    pub fn reload(&mut self) {
        self.secrets.clear();
        self.error = None;
        self.place = None;
        let text = match std::fs::read_to_string(self.dir.join(FILE)) {
            Ok(t) => t,
            Err(_) => return,
        };
        match read_key(&self.dir, self.store) {
            Ok(Some((key, place))) => match open(&key, &text) {
                Ok(s) => {
                    self.secrets = s;
                    self.place = Some(place);
                    self.key = Some(key);
                }
                Err(e) => self.error = Some(e),
            },
            Ok(None) => self.error = Some(t!("The vault key is not on this computer, so the vault cannot be opened.").to_string()),
            Err(e) => self.error = Some(e),
        }
    }

    pub fn secrets(&self) -> &[Secret] {
        &self.secrets
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn key_place(&self) -> Option<KeyPlace> {
        self.place
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.secrets.iter().find(|s| s.name == name).map(|s| s.value.as_str())
    }

    /// Replaces every secret and writes the vault.
    pub fn save(&mut self, secrets: Vec<Secret>) -> Result<KeyPlace, String> {
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        // With no vault written yet, a keychain that cannot be reached is
        // no reason to stop: the new key goes to a file.
        let fresh = !self.dir.join(FILE).exists();
        let found = match read_key(&self.dir, self.store) {
            Ok(k) => k,
            Err(_) if fresh => None,
            Err(e) => return Err(e),
        };
        let (key, place) = match found {
            Some(k) => k,
            None => new_key(&self.dir, self.store)?,
        };
        let mut clean: Vec<Secret> = Vec::new();
        for s in secrets {
            let name = s.name.trim().to_string();
            if name.is_empty() || clean.iter().any(|c| c.name == name) {
                continue;
            }
            clean.push(Secret { name, value: s.value });
        }
        write_private(&self.dir.join(FILE), &seal(&key, &clean)).map_err(|e| t!("Could not save the vault: {e}", e = e).to_string())?;
        self.secrets = clean;
        self.place = Some(place);
        self.key = Some(key);
        Ok(place)
    }

    /// The key that encrypts secret variables: the vault's own, made now if
    /// there is none yet.
    pub fn value_key(&mut self) -> Result<Key32, String> {
        if let Some(k) = self.key {
            return Ok(k);
        }
        if let Some(e) = &self.key_error {
            return Err(e.clone());
        }
        let found = read_key(&self.dir, self.store).and_then(|k| match k {
            Some(k) => Ok(k),
            None => new_key(&self.dir, self.store),
        });
        let (key, place) = match found {
            Ok(k) => k,
            Err(e) => {
                self.key_error = Some(e.clone());
                return Err(e);
            }
        };
        self.place.get_or_insert(place);
        self.key = Some(key);
        Ok(key)
    }

    /// Adds or changes one secret.
    pub fn set(&mut self, name: &str, value: &str) -> Result<KeyPlace, String> {
        let mut all = self.secrets.clone();
        match all.iter_mut().find(|s| s.name == name) {
            Some(s) => s.value = value.to_string(),
            None => all.push(Secret { name: name.to_string(), value: value.to_string() }),
        }
        self.save(all)
    }

    /// Puts an unreadable vault aside (it is renamed, not deleted) and
    /// starts an empty one.
    pub fn start_over(&mut self) -> Result<(), String> {
        let file = self.dir.join(FILE);
        if file.exists() {
            let aside = self.dir.join(format!("vault-{}.json.old", chrono::Local::now().format("%Y%m%d-%H%M%S")));
            std::fs::rename(&file, &aside).map_err(|e| e.to_string())?;
        }
        // The key stays when it can be read: secret variables use it too.
        if read_key(&self.dir, self.store).is_err() {
            let _ = std::fs::remove_file(self.dir.join(KEY_FILE));
            self.key = None;
        }
        self.secrets.clear();
        self.error = None;
        self.place = None;
        Ok(())
    }

    /// A name not used yet, starting from `base`.
    pub fn free_name(&self, base: &str) -> String {
        let base = if base.is_empty() { "secret" } else { base };
        if self.get(base).is_none() {
            return base.to_string();
        }
        (2..).map(|n| format!("{base}-{n}")).find(|n| self.get(n).is_none()).unwrap_or_default()
    }
}

static GLOBAL: OnceLock<RwLock<Vault>> = OnceLock::new();

/// The app's vault, in the data folder. Opened the first time it is used.
pub fn global() -> &'static RwLock<Vault> {
    GLOBAL.get_or_init(|| RwLock::new(Vault::open_at(&crate::store::data_dir(), KeyStore::from_env())))
}

/// The vault's secrets as variables (`vault:name` = value).
pub fn variables() -> Vec<(String, String)> {
    let v = global().read().unwrap_or_else(|e| e.into_inner());
    v.secrets().iter().map(|s| (format!("{PREFIX}{}", s.name), s.value.clone())).collect()
}

/// The global variable a vault secret ends up as: one with the same name
/// and value, or a new secret one (`name-2` and so on when the name is
/// taken by another value).
fn global_for(ws: &mut crate::model::Workspace, name: &str, value: &str) -> String {
    let base = if name.is_empty() { "secret" } else { name };
    for n in std::iter::once(base.to_string()).chain((2..).map(|i| format!("{base}-{i}"))) {
        match ws.globals.iter_mut().find(|k| k.key == n) {
            Some(k) if k.value == value => {
                k.secret = true;
                return n;
            }
            Some(_) => continue,
            None => {
                ws.globals.retain(|k| !k.is_blank());
                ws.globals.push(crate::model::KeyValue { secret: true, ..crate::model::KeyValue::new(n.clone(), value) });
                return n;
            }
        }
    }
    unreachable!()
}

/// Joins the old local vault into the workspace: the first time, every
/// secret becomes a secret global variable; after that, only one that is
/// still written as `{{vault:name}}` (as when it comes from a synced repo).
/// Every `{{vault:name}}` becomes `{{name}}`. Returns whether anything
/// changed.
pub fn fold_into(ws: &mut crate::model::Workspace, secrets: &[Secret]) -> bool {
    let mut changed = false;
    let mut map: std::collections::HashMap<String, String> = Default::default();
    if !ws.vault_folded {
        for s in secrets {
            let before = ws.globals.len();
            let to = global_for(ws, &s.name, &s.value);
            changed |= ws.globals.len() != before;
            map.insert(s.name.clone(), to);
        }
        ws.vault_folded = true;
    }
    let text = serde_json::to_string(&(&ws.collections, &ws.environments, &ws.globals)).unwrap_or_default();
    let open = format!("{{{{{PREFIX}");
    if !text.contains(&open) {
        return changed;
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find(&open) {
        out.push_str(&rest[..at]);
        let after = &rest[at + open.len()..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[at..]);
            rest = "";
            break;
        };
        let name = &after[..end];
        let to = match map.get(name) {
            Some(n) => n.clone(),
            None => match secrets.iter().find(|s| s.name == name) {
                Some(s) => {
                    let n = global_for(ws, &s.name, &s.value);
                    map.insert(name.to_string(), n.clone());
                    n
                }
                None => name.to_string(),
            },
        };
        out.push_str(&format!("{{{{{to}}}}}"));
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    type Parts = (Vec<crate::model::Collection>, Vec<crate::model::Environment>, Vec<crate::model::KeyValue>);
    if let Ok((collections, environments, globals)) = serde_json::from_str::<Parts>(&out) {
        // Globals may have grown while rewriting; keep the new ones.
        let extra: Vec<_> = ws.globals.iter().filter(|k| !globals.iter().any(|g| g.key == k.key)).cloned().collect();
        ws.collections = collections;
        ws.environments = environments;
        ws.globals = globals;
        ws.globals.extend(extra);
        changed = true;
    }
    changed
}

/// What a sealed value starts with.
const SEALED: &str = "rqs1:";

/// Encrypts the value of a secret variable with the vault's key.
pub fn seal_value(key: &Key32, value: &str) -> String {
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
    let data = cipher.encrypt(&nonce, value.as_bytes()).unwrap_or_default();
    let mut all = nonce.to_vec();
    all.extend(data);
    format!("{SEALED}{}", b64().encode(all))
}

/// Opens what [`seal_value`] made. `None` with another key or a changed text.
pub fn open_value(key: &Key32, sealed: &str) -> Option<String> {
    let all = b64().decode(sealed.strip_prefix(SEALED)?).ok()?;
    if all.len() < 12 {
        return None;
    }
    let (nonce, data) = all.split_at(12);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    String::from_utf8(cipher.decrypt(Nonce::from_slice(nonce), data).ok()?).ok()
}

/// Turns any text into a vault name: lowercase words joined with `-`.
pub fn name_for(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(48).collect::<String>().trim_end_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_into_global_secrets() {
        use crate::model::{Collection, Item, KeyValue, Method, Request, Workspace};
        let mut ws = Workspace::default();
        let mut c = Collection::new("C");
        let mut r = Request::new(Method::Get, "https://x.test/{{vault:path}}");
        r.headers.push(KeyValue::new("X-Key", "{{vault:api-key}}"));
        c.items.push(Item::Request(r));
        ws.collections.push(c);
        ws.globals.push(KeyValue::new("api-key", "something else"));
        let secrets = vec![
            Secret { name: "api-key".into(), value: "k1".into() },
            Secret { name: "path".into(), value: "v1".into() },
            Secret { name: "unused".into(), value: "u".into() },
        ];
        assert!(fold_into(&mut ws, &secrets));
        let Item::Request(r) = &ws.collections[0].items[0] else { panic!() };
        assert_eq!(r.url, "https://x.test/{{path}}");
        assert_eq!(r.headers[0].value, "{{api-key-2}}");
        fn g(ws: &Workspace, n: &str) -> Option<(String, bool)> {
            ws.globals.iter().find(|k| k.key == n).map(|k| (k.value.clone(), k.secret))
        }
        assert_eq!(g(&ws, "api-key-2"), Some(("k1".into(), true)));
        assert_eq!(g(&ws, "unused"), Some(("u".into(), true)));
        // A second time changes nothing, and a deleted one stays deleted.
        ws.globals.retain(|k| k.key != "unused");
        assert!(!fold_into(&mut ws, &secrets));
        assert!(g(&ws, "unused").is_none());
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("reqster-vault-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn seals_and_opens() {
        let key = [7u8; 32];
        let s = vec![Secret { name: "token".into(), value: "abc".into() }];
        let text = seal(&key, &s);
        assert!(!text.contains("abc"));
        assert_eq!(open(&key, &text).unwrap(), s);
        assert!(open(&[8u8; 32], &text).is_err());
    }

    #[test]
    fn saves_and_reads_back_with_a_key_file() {
        let dir = tmp();
        let mut v = Vault::open_at(&dir, KeyStore::FileOnly);
        assert!(v.secrets().is_empty() && v.error().is_none());
        v.set("api-key", "s3cret").unwrap();
        v.set("api-key", "changed").unwrap();
        v.set("other", "x").unwrap();
        let raw = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!raw.contains("changed"));
        let again = Vault::open_at(&dir, KeyStore::FileOnly);
        assert_eq!(again.get("api-key"), Some("changed"));
        assert_eq!(again.free_name("api-key"), "api-key-2");
        // Without its key the vault stays closed and is not overwritten.
        std::fs::remove_file(dir.join(KEY_FILE)).unwrap();
        let mut locked = Vault::open_at(&dir, KeyStore::FileOnly);
        assert!(locked.error().is_some());
        assert!(locked.set("x", "y").is_err());
        locked.start_over().unwrap();
        locked.set("x", "y").unwrap();
        assert_eq!(Vault::open_at(&dir, KeyStore::FileOnly).get("x"), Some("y"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seals_single_values() {
        let key = [3u8; 32];
        let s = seal_value(&key, "p4ss");
        assert!(!s.contains("p4ss"));
        assert_eq!(open_value(&key, &s).as_deref(), Some("p4ss"));
        assert_eq!(open_value(&[4u8; 32], &s), None);
        assert_eq!(open_value(&key, "plain"), None);
        let dir = tmp();
        let mut v = Vault::open_at(&dir, KeyStore::FileOnly);
        let k = v.value_key().unwrap();
        assert_eq!(Vault::open_at(&dir, KeyStore::FileOnly).value_key().unwrap(), k);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_from_text() {
        assert_eq!(name_for("List users · Bearer token"), "list-users-bearer-token");
        assert_eq!(name_for("  API_KEY "), "api-key");
    }
}
