//! Cookie jar that remembers cookies between runs.
//!
//! Cookies that responses set are kept in `cookies.json` in the app data
//! folder, outside every workspace, so they never reach a synced Git repo or
//! an export. They are sent back on the next requests to the same site, like
//! a browser does. Each collection can turn this off.

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use cookie_store::CookieStore;
use reqwest::header::HeaderValue;
use url::Url;

use crate::t;

const FILE: &str = "cookies.json";

/// A saved cookie, as the cookie manager shows and edits it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCookie {
    /// Site the cookie belongs to, without a leading dot.
    pub domain: String,
    /// True when the cookie goes only to `domain` itself, not to its
    /// subdomains.
    pub host_only: bool,
    pub path: String,
    pub name: String,
    pub value: String,
    /// Seconds since 1970 (UTC) when it expires; `None` keeps it until it
    /// is deleted.
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
}

impl StoredCookie {
    pub fn new(domain: &str) -> Self {
        Self {
            domain: domain.trim().trim_start_matches('.').to_string(),
            host_only: true,
            path: "/".into(),
            name: String::new(),
            value: String::new(),
            expires: None,
            secure: false,
            http_only: false,
        }
    }

    /// The cookie as a `Set-Cookie` header value.
    fn set_cookie_header(&self) -> String {
        let mut s = format!("{}={}", self.name.trim(), self.value);
        let path = if self.path.trim().is_empty() { "/" } else { self.path.trim() };
        s.push_str(&format!("; Path={path}"));
        if !self.host_only {
            s.push_str(&format!("; Domain={}", self.domain));
        }
        if let Some(at) = self.expires {
            let left = at - chrono::Utc::now().timestamp();
            s.push_str(&format!("; Max-Age={}", left.max(1)));
        }
        if self.secure {
            s.push_str("; Secure");
        }
        if self.http_only {
            s.push_str("; HttpOnly");
        }
        s
    }

    /// An address on the cookie's site, as if the cookie came from it.
    fn origin(&self) -> Option<Url> {
        let path = if self.path.starts_with('/') { self.path.clone() } else { "/".into() };
        Url::parse(&format!("https://{}{}", self.domain, path)).ok()
    }
}

fn to_stored(c: &cookie_store::Cookie<'static>) -> StoredCookie {
    use cookie_store::CookieDomain;
    let (domain, host_only) = match &c.domain {
        CookieDomain::HostOnly(d) => (d.clone(), true),
        CookieDomain::Suffix(d) => (d.clone(), false),
        _ => (String::new(), true),
    };
    let expires = match &c.expires {
        cookie_store::CookieExpiration::AtUtc(at) => Some(at.unix_timestamp()),
        cookie_store::CookieExpiration::SessionEnd => None,
    };
    StoredCookie {
        domain,
        host_only,
        path: String::from(&c.path),
        name: c.name().to_string(),
        value: c.value().to_string(),
        expires,
        secure: c.secure().unwrap_or(false),
        http_only: c.http_only().unwrap_or(false),
    }
}

/// The cookie jar. `reqwest` reads and fills it on every request; the
/// cookie manager lists and edits it.
pub struct Jar {
    store: RwLock<CookieStore>,
    path: Option<PathBuf>,
}

impl Jar {
    /// A jar that forgets everything when the app closes.
    pub fn in_memory() -> Self {
        Self { store: RwLock::new(CookieStore::new()), path: None }
    }

    /// Opens the jar kept in `folder`. A missing or damaged file gives an
    /// empty jar.
    pub fn open_at(folder: &Path) -> Self {
        let path = folder.join(FILE);
        let store = std::fs::File::open(&path)
            .ok()
            .and_then(|f| cookie_store::serde::json::load(BufReader::new(f)).ok())
            .unwrap_or_default();
        Self { store: RwLock::new(store), path: Some(path) }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, CookieStore> {
        self.store.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, CookieStore> {
        self.store.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes the jar to its file. Cookies that last until the app closes
    /// are kept too, so a login survives a restart.
    fn save(&self, store: &CookieStore) {
        let Some(path) = &self.path else { return };
        let mut out = Vec::new();
        if cookie_store::serde::json::save_incl_expired_and_nonpersistent(store, &mut out).is_err() {
            return;
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &out).is_ok() {
            restrict(&tmp);
            let _ = std::fs::rename(&tmp, path);
        }
    }

    /// The saved cookies that have not expired, by site, path and name.
    pub fn list(&self) -> Vec<StoredCookie> {
        let mut all: Vec<StoredCookie> = self.read().iter_unexpired().map(to_stored).collect();
        all.sort_by(|a, b| {
            (site_key(&a.domain), &a.path, a.name.to_lowercase()).cmp(&(site_key(&b.domain), &b.path, b.name.to_lowercase()))
        });
        all
    }

    pub fn len(&self) -> usize {
        self.read().iter_unexpired().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Adds or changes a cookie. With `replacing`, that cookie is removed
    /// first, so the name, site or path can change.
    pub fn put(&self, c: &StoredCookie, replacing: Option<&StoredCookie>) -> Result<(), String> {
        let name = c.name.trim();
        if name.is_empty() {
            return Err(t!("The cookie needs a name.").into());
        }
        if name.contains(['=', ';', ' ']) || c.value.contains(';') {
            return Err(t!("Names cannot have spaces, = or ; and values cannot have ;.").into());
        }
        let Some(url) = c.origin().filter(|u| u.host_str().is_some_and(|h| !h.is_empty())) else {
            return Err(t!("Write a valid site, for example api.example.com.").into());
        };
        let mut store = self.write();
        let old = replacing.and_then(|r| store.remove(&r.domain, &r.path, &r.name));
        let parsed = cookie_store::Cookie::parse(c.set_cookie_header(), &url)
            .map_err(|e| e.to_string())
            .and_then(|ck| store.insert(ck.into_owned(), &url).map_err(|e| e.to_string()));
        if let Err(e) = parsed {
            if let (Some(old), Some(r)) = (old, replacing) {
                if let Some(u) = r.origin() {
                    let _ = store.insert(old, &u);
                }
            }
            return Err(t!("The cookie could not be saved: {e}", e = e));
        }
        self.save(&store);
        Ok(())
    }

    pub fn remove(&self, c: &StoredCookie) {
        let mut store = self.write();
        if store.remove(&c.domain, &c.path, &c.name).is_some() {
            self.save(&store);
        }
    }

    /// Removes every cookie of a site.
    pub fn remove_site(&self, domain: &str) {
        let mut store = self.write();
        let gone: Vec<StoredCookie> =
            store.iter_any().map(to_stored).filter(|c| c.domain.eq_ignore_ascii_case(domain)).collect();
        for c in &gone {
            store.remove(&c.domain, &c.path, &c.name);
        }
        if !gone.is_empty() {
            self.save(&store);
        }
    }

    pub fn clear(&self) {
        let mut store = self.write();
        store.clear();
        self.save(&store);
    }
}

/// Sort key that keeps a site next to its subdomains: `com.example.api`.
fn site_key(domain: &str) -> String {
    domain.to_lowercase().rsplit('.').collect::<Vec<_>>().join(".")
}

#[cfg(unix)]
fn restrict(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict(_: &Path) {}

impl reqwest::cookie::CookieStore for Jar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let mut store = self.write();
        let mut changed = false;
        for h in headers {
            let Ok(text) = h.to_str() else { continue };
            if let Ok(c) = cookie_store::Cookie::parse(text, url) {
                changed |= store.insert(c.into_owned(), url).is_ok();
            } else if let Ok(raw) = cookie_store::RawCookie::parse(text) {
                // An expired cookie fails to parse into the store but still
                // means "delete it".
                if let Some(d) = url.host_str() {
                    let path = raw.path().map(str::to_string).unwrap_or_else(|| "/".into());
                    changed |= store.remove(d, &path, raw.name()).is_some();
                }
            }
        }
        if changed {
            self.save(&store);
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let s = self
            .read()
            .get_request_values(url)
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        if s.is_empty() {
            return None;
        }
        HeaderValue::from_str(&s).ok()
    }
}

static GLOBAL: OnceLock<Arc<Jar>> = OnceLock::new();

/// The app's cookie jar. Tests get one that is never written to disk.
pub fn global() -> Arc<Jar> {
    GLOBAL
        .get_or_init(|| {
            if cfg!(test) {
                Arc::new(Jar::in_memory())
            } else {
                Arc::new(Jar::open_at(&crate::store::data_dir()))
            }
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::cookie::CookieStore as _;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn set(jar: &Jar, u: &str, header: &str) {
        let h = HeaderValue::from_str(header).unwrap();
        jar.set_cookies(&mut std::iter::once(&h), &url(u));
    }

    #[test]
    fn keeps_cookies_between_runs() {
        let dir = std::env::temp_dir().join(format!("reqster-cookies-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let jar = Jar::open_at(&dir);
        set(&jar, "http://api.example.com/login", "session=abc; Path=/");
        set(&jar, "http://api.example.com/login", "theme=dark; Path=/; Max-Age=3600");
        let again = Jar::open_at(&dir);
        let header = again.cookies(&url("http://api.example.com/users")).unwrap();
        let text = header.to_str().unwrap();
        assert!(text.contains("session=abc") && text.contains("theme=dark"), "{text}");
        assert!(again.cookies(&url("http://other.example.com/")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_expired_cookie_deletes_the_saved_one() {
        let jar = Jar::in_memory();
        set(&jar, "http://localhost:8080/", "session=abc; Path=/");
        assert_eq!(jar.len(), 1);
        set(&jar, "http://localhost:8080/logout", "session=; Path=/; Max-Age=0");
        assert!(jar.is_empty());
    }

    #[test]
    fn edits_and_removes_cookies() {
        let jar = Jar::in_memory();
        set(&jar, "https://example.com/", "a=1; Path=/; Secure; HttpOnly");
        let old = jar.list().remove(0);
        assert!(old.secure && old.http_only && old.host_only);
        let mut new = old.clone();
        new.name = "b".into();
        new.value = "2".into();
        new.host_only = false;
        jar.put(&new, Some(&old)).unwrap();
        let list = jar.list();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].name.as_str(), list[0].value.as_str(), list[0].host_only), ("b", "2", false));
        assert!(jar.cookies(&url("https://www.example.com/x")).is_some());
        assert!(jar.put(&StoredCookie::new("example.com"), None).is_err());
        jar.remove_site("example.com");
        assert!(jar.is_empty());
    }

    #[test]
    fn lists_by_site() {
        let jar = Jar::in_memory();
        set(&jar, "http://b.test/", "x=1");
        set(&jar, "http://api.a.test/", "y=1");
        set(&jar, "http://a.test/", "z=1");
        let sites: Vec<String> = jar.list().into_iter().map(|c| c.domain).collect();
        assert_eq!(sites, ["a.test", "api.a.test", "b.test"]);
    }
}
