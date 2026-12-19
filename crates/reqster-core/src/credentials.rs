//! Finds credentials written as they are (not as `{{variables}}`) in what a
//! workspace syncs to a Git repo, and turns them into secret variables.
//!
//! Secret variables are already left out of the repo, and so are the OAuth
//! 2.0 tokens the app gets on its own. What is looked at here: the
//! passwords, tokens and keys of authorization, headers, query parameters
//! and form fields with a sensitive name, and variables with a sensitive
//! name that are not marked secret.

use std::collections::HashMap;

use uuid::Uuid;

use crate::gitsync::Content;
use crate::model::{Auth, Collection, Item, KeyValue};
use crate::vault;

/// A credential that would go to the repo as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Where it is: `Collection › Folder › Request`, or the environment.
    pub place: String,
    /// What it is: `Bearer token`, `Header X-Api-Key`, `Variable token`.
    pub field: String,
    /// The value that would be uploaded (the part after `Bearer `, if any).
    pub value: String,
    /// Name of the secret variable it becomes.
    pub name: String,
    /// A variable that is only marked secret, keeping its name.
    pub in_place: bool,
}

/// Words that make a name sensitive, compared without case or symbols.
const SENSITIVE: &[&str] = &[
    "token", "secret", "password", "passwd", "passphrase", "apikey", "authorization", "cookie", "credential",
    "privatekey", "accesskey", "sessionid", "signature",
];
/// Exact names that are sensitive.
const SENSITIVE_EXACT: &[&str] = &["key", "auth", "pwd", "pass", "sig"];
/// Endings that make a sensitive-looking name harmless (`token_url`).
const HARMLESS_ENDINGS: &[&str] = &["url", "uri", "endpoint", "type", "expiry", "expires", "expiresin", "prefix", "header", "name", "location", "path"];
/// Words that start an Authorization value and are not secret.
const SCHEMES: &[&str] = &["bearer", "basic", "token", "digest", "apikey", "bot"];

/// Is a header, parameter or variable name one that usually holds a secret?
pub fn is_sensitive_name(name: &str) -> bool {
    let n: String = name.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect();
    if n.is_empty() || HARMLESS_ENDINGS.iter().any(|e| n.ends_with(e) && n.len() > e.len()) {
        return false;
    }
    SENSITIVE_EXACT.contains(&n.as_str()) || SENSITIVE.iter().any(|w| n.contains(w))
}

/// If the value has text that is not a `{{variable}}`, where that text
/// starts. A leading `Bearer ` (and the like) is kept out when `scheme`.
fn literal_start(value: &str, scheme: bool) -> Option<usize> {
    let mut start = value.len() - value.trim_start().len();
    if scheme {
        let rest = &value[start..];
        if let Some(sp) = rest.find(' ') {
            if SCHEMES.contains(&rest[..sp].to_ascii_lowercase().as_str()) {
                let after = &rest[sp..];
                start += sp + (after.len() - after.trim_start().len());
            }
        }
    }
    let part = &value[start..];
    let mut outside = String::new();
    let mut rest = part;
    while let Some(i) = rest.find("{{") {
        outside.push_str(&rest[..i]);
        match rest[i..].find("}}") {
            Some(j) => rest = &rest[i + j + 2..],
            None => {
                outside.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    outside.push_str(rest);
    (!outside.trim().is_empty()).then_some(start)
}

/// One place that holds a value, given to the visitor.
struct Spot<'a> {
    place: &'a str,
    field: String,
    name: String,
    scheme: bool,
    /// Collection the value belongs to, where its secret variable goes.
    coll: Option<Uuid>,
}

/// Gets each spot, its value and, for a variable, its secret mark.
type Visit<'f> = dyn FnMut(&Spot, &mut String, Option<&mut bool>) + 'f;

/// Variables (`vars`) are marked secret where they are; other rows get a
/// secret variable of their own.
fn visit_kvs(kvs: &mut [KeyValue], place: &str, kind: &'static str, prefix: &str, vars: bool, coll: Option<Uuid>, f: &mut Visit) {
    for kv in kvs.iter_mut() {
        if (vars && kv.secret) || !is_sensitive_name(&kv.key) {
            continue;
        }
        let lower = kv.key.to_ascii_lowercase();
        let spot = Spot {
            place,
            field: format!("{} {}", crate::i18n::tr(kind), kv.key),
            name: if prefix.is_empty() { kv.key.trim().to_string() } else { vault::name_for(&format!("{prefix} {}", kv.key)) },
            scheme: lower.contains("authorization"),
            coll,
        };
        if vars {
            f(&spot, &mut kv.value, Some(&mut kv.secret));
        } else {
            f(&spot, &mut kv.value, None);
        }
    }
}

fn visit_auth(auth: &mut Auth, place: &str, prefix: &str, coll: Uuid, f: &mut Visit) {
    let mut one = |field: &'static str, value: &mut String| {
        let spot = Spot {
            place,
            field: crate::i18n::tr(field).to_string(),
            name: vault::name_for(&format!("{prefix} {field}")),
            scheme: false,
            coll: Some(coll),
        };
        f(&spot, value, None);
    };
    match auth {
        Auth::Bearer { token } => one(crate::tk!("Bearer token"), token),
        Auth::Basic { password, .. } => one(crate::tk!("Basic password"), password),
        Auth::Digest { password, .. } => one(crate::tk!("Digest password"), password),
        Auth::ApiKey { value, .. } => one(crate::tk!("API key"), value),
        Auth::OAuth2(o) => {
            one(crate::tk!("OAuth 2.0 client secret"), &mut o.client_secret);
            one(crate::tk!("OAuth 2.0 password"), &mut o.password);
        }
        Auth::AwsSigV4 { secret_key, session_token, .. } => {
            one(crate::tk!("AWS secret key"), secret_key);
            one(crate::tk!("AWS session token"), session_token);
        }
        Auth::Inherit | Auth::None => {}
    }
}

fn visit_items(items: &mut [Item], path: &str, coll: Uuid, f: &mut Visit) {
    for item in items.iter_mut() {
        match item {
            Item::Folder(fo) => {
                let place = format!("{path} \u{203a} {}", fo.name);
                visit_auth(&mut fo.auth, &place, &fo.name, coll, f);
                visit_kvs(&mut fo.variables, &place, crate::tk!("Variable"), "", true, Some(coll), f);
                visit_items(&mut fo.items, &place, coll, f);
            }
            Item::Request(r) => {
                let place = format!("{path} \u{203a} {}", r.name);
                visit_auth(&mut r.auth, &place, &r.name, coll, f);
                visit_kvs(&mut r.headers, &place, crate::tk!("Header"), &r.name, false, Some(coll), f);
                visit_kvs(&mut r.params, &place, crate::tk!("Parameter"), &r.name, false, Some(coll), f);
                visit_kvs(&mut r.body.urlencoded, &place, crate::tk!("Form field"), &r.name, false, Some(coll), f);
                for ff in r.body.form_data.iter_mut().filter(|ff| matches!(ff.kind, crate::model::FormFieldKind::Text)) {
                    if is_sensitive_name(&ff.key) {
                        let spot = Spot {
                            place: &place,
                            field: format!("{} {}", crate::i18n::tr(crate::tk!("Form field")), ff.key),
                            name: vault::name_for(&format!("{} {}", r.name, ff.key)),
                            scheme: false,
                            coll: Some(coll),
                        };
                        f(&spot, &mut ff.value, None);
                    }
                }
            }
        }
    }
}

fn visit(c: &mut Content, f: &mut Visit) {
    let names: Vec<(uuid::Uuid, String)> = c.collections.iter().map(|x| (x.id, x.name.clone())).collect();
    for env in c.environments.iter_mut() {
        let place = env.name.clone();
        visit_kvs(&mut env.variables, &place, crate::tk!("Variable"), "", true, None, f);
        for s in env.collections.iter_mut() {
            let coll = names.iter().find(|(id, _)| *id == s.collection).map(|(_, n)| n.as_str()).unwrap_or("");
            let place = format!("{} \u{b7} {coll}", env.name);
            visit_kvs(&mut s.variables, &place, crate::tk!("Variable"), "", true, Some(s.collection), f);
        }
    }
    visit_kvs(&mut c.globals, crate::t!("Global variables"), crate::tk!("Variable"), "", true, None, f);
    for col in c.collections.iter_mut() {
        let place = col.name.clone();
        let id = col.id;
        visit_kvs(&mut col.variables, &place, crate::tk!("Variable"), "", true, Some(id), f);
        visit_auth(&mut col.auth, &place, &col.name, id, f);
        visit_items(&mut col.items, &place, id, f);
    }
}

/// Credentials that would be uploaded as they are.
pub fn scan(c: &Content) -> Vec<Found> {
    let mut c = c.clone();
    let mut out = Vec::new();
    visit(&mut c, &mut |spot, value, secret| {
        if let Some(start) = literal_start(value, spot.scheme) {
            out.push(Found {
                place: spot.place.to_string(),
                field: spot.field.clone(),
                value: value[start..].to_string(),
                name: spot.name.clone(),
                in_place: secret.is_some(),
            });
        }
    });
    let names = move_to_secrets(&mut c);
    for (f, n) in out.iter_mut().zip(names) {
        f.name = n;
    }
    out
}

/// Short fingerprint of what was found, to remember that the user chose to
/// upload exactly these.
pub fn fingerprint(found: &[Found]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in found {
        (&f.place, &f.field, &f.value).hash(&mut h);
    }
    h.finish()
}

/// The variable name for a value in a collection: the secret variable that
/// already holds it, or a free name from `base` (added to `vars`).
fn pick_name(vars: &mut Vec<KeyValue>, base: &str, value: String) -> String {
    if let Some(k) = vars.iter().find(|k| k.secret && k.value == value) {
        return k.key.clone();
    }
    let base = if base.is_empty() { "secret" } else { base };
    let taken = |n: &str, vars: &[KeyValue]| vars.iter().any(|k| k.key == n);
    let name = if taken(base, vars) {
        (2..).map(|n| format!("{base}-{n}")).find(|n| !taken(n, vars)).unwrap_or_default()
    } else {
        base.to_string()
    };
    vars.push(KeyValue { secret: true, ..KeyValue::new(name.clone(), value) });
    name
}

/// Turns every credential found into a secret variable: a variable is
/// marked secret where it is, and any other value becomes `{{name}}` with a
/// secret variable of that name in its collection (one that already holds
/// the same value is reused). Returns the name for each credential, in the
/// order [`scan`] lists them.
pub fn move_to_secrets(c: &mut Content) -> Vec<String> {
    let mut added: Vec<(Uuid, Vec<KeyValue>)> =
        c.collections.iter().map(|col| (col.id, col.variables.clone())).collect();
    let mut names = Vec::new();
    visit(c, &mut |spot, value, secret| {
        let Some(start) = literal_start(value, spot.scheme) else { return };
        if let Some(mark) = secret {
            *mark = true;
            names.push(spot.name.clone());
            return;
        }
        let Some(vars) = spot.coll.and_then(|id| added.iter_mut().find(|(i, _)| *i == id)).map(|(_, v)| v) else { return };
        let name = pick_name(vars, &spot.name, value[start..].to_string());
        value.replace_range(start.., &format!("{{{{{name}}}}}"));
        names.push(name);
    });
    for (id, vars) in added {
        if let Some(col) = c.collections.iter_mut().find(|col| col.id == id) {
            // A variable marked secret above stays marked in `col`.
            for k in vars.into_iter().skip(col.variables.len()) {
                col.variables.push(k);
            }
        }
    }
    names
}

// ------------------------------------------------- OAuth 2.0 tokens in Git

type Tokens = (String, String, Option<i64>);

fn each_oauth(col: &mut Collection, f: &mut dyn FnMut(Uuid, &mut crate::model::OAuth2)) {
    fn items(list: &mut [Item], f: &mut dyn FnMut(Uuid, &mut crate::model::OAuth2)) {
        for it in list.iter_mut() {
            match it {
                Item::Folder(fo) => {
                    if let Auth::OAuth2(o) = &mut fo.auth {
                        f(fo.id, o);
                    }
                    items(&mut fo.items, f);
                }
                Item::Request(r) => {
                    if let Auth::OAuth2(o) = &mut r.auth {
                        f(r.id, o);
                    }
                }
            }
        }
    }
    if let Auth::OAuth2(o) = &mut col.auth {
        f(col.id, o);
    }
    items(&mut col.items, f);
}

/// Clears the OAuth 2.0 tokens the app obtained: they do not go to the repo.
pub fn blank_oauth_tokens(col: &mut Collection) {
    each_oauth(col, &mut |_, o| {
        o.access_token.clear();
        o.refresh_token.clear();
        o.expires_at = None;
    });
}

/// Puts back the tokens this computer had, matching by request, folder or
/// collection.
pub fn restore_oauth_tokens(col: &mut Collection, local: &Collection) {
    let mut have: HashMap<Uuid, Tokens> = HashMap::new();
    let mut local = local.clone();
    each_oauth(&mut local, &mut |id, o| {
        have.insert(id, (o.access_token.clone(), o.refresh_token.clone(), o.expires_at));
    });
    each_oauth(col, &mut |id, o| {
        if o.access_token.is_empty() && o.refresh_token.is_empty() {
            if let Some((a, r, e)) = have.get(&id) {
                o.access_token = a.clone();
                o.refresh_token = r.clone();
                o.expires_at = *e;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Environment, Request};

    fn sample() -> Content {
        let mut col = Collection::new("Shop");
        let mut r = Request::new(crate::model::Method::Get, "https://shop.test/orders");
        r.name = "List orders".into();
        r.auth = Auth::Bearer { token: "abc123".into() };
        r.headers.push(KeyValue::new("Authorization", "Bearer {{token}}"));
        r.headers.push(KeyValue::new("X-Api-Key", "k-999"));
        r.headers.push(KeyValue::new("Accept", "application/json"));
        r.params.push(KeyValue::new("api_key", "{{vault:shop}}"));
        col.items.push(Item::Request(r));
        let mut env = Environment::new("Local");
        env.variables.push(KeyValue::new("token", "t-1"));
        env.variables.push(KeyValue::new("token_url", "https://x/token"));
        env.variables.push(KeyValue { secret: true, ..KeyValue::new("password", "hidden") });
        Content { collections: vec![col], environments: vec![env], globals: vec![] }
    }

    #[test]
    fn names() {
        for n in ["Authorization", "X-Api-Key", "api_key", "client_secret", "password", "key", "Cookie"] {
            assert!(is_sensitive_name(n), "{n}");
        }
        for n in ["Accept", "token_url", "keyword", "auth_url", "Content-Type", "token_type"] {
            assert!(!is_sensitive_name(n), "{n}");
        }
    }

    #[test]
    fn literal_parts() {
        assert_eq!(literal_start("{{token}}", false), None);
        assert_eq!(literal_start("Bearer {{token}}", true), None);
        assert_eq!(literal_start("Bearer abc", true), Some(7));
        assert_eq!(literal_start("abc{{x}}", false), Some(0));
        assert_eq!(literal_start("  ", false), None);
    }

    #[test]
    fn finds_what_would_be_uploaded() {
        let found = scan(&sample());
        let fields: Vec<(&str, &str)> = found.iter().map(|f| (f.field.as_str(), f.value.as_str())).collect();
        assert_eq!(fields, vec![("Variable token", "t-1"), ("Bearer token", "abc123"), ("Header X-Api-Key", "k-999")]);
        assert_eq!(found[1].place, "Shop \u{203a} List orders");
    }

    #[test]
    fn turns_them_into_secret_variables() {
        let mut c = sample();
        let names = move_to_secrets(&mut c);
        assert_eq!(names, vec!["token", "list-orders-bearer-token", "list-orders-x-api-key"]);
        assert!(scan(&c).is_empty());
        // A variable keeps its name and value and is only marked secret.
        let v = &c.environments[0].variables[0];
        assert!(v.secret && v.value == "t-1");
        let Item::Request(r) = &c.collections[0].items[0] else { panic!() };
        assert_eq!(r.auth, Auth::Bearer { token: "{{list-orders-bearer-token}}".into() });
        assert_eq!(r.headers[1].value, "{{list-orders-x-api-key}}");
        let k = c.collections[0].variables.iter().find(|k| k.key == "list-orders-x-api-key").unwrap();
        assert!(k.secret && k.value == "k-999");
    }

    #[test]
    fn planned_names_match_the_move() {
        let mut c = sample();
        c.collections[0].variables.push(KeyValue::new("list-orders-x-api-key", "other"));
        let found = scan(&c);
        move_to_secrets(&mut c);
        let vars = &c.collections[0].variables;
        for f in found.iter().filter(|f| !f.in_place) {
            assert_eq!(vars.iter().find(|k| k.key == f.name).map(|k| k.value.as_str()), Some(f.value.as_str()), "{}", f.name);
        }
        assert!(found.iter().any(|f| f.name == "list-orders-x-api-key-2"));
    }

    #[test]
    fn reuses_a_secret_with_the_same_value() {
        let mut c = sample();
        c.collections[0].variables.push(KeyValue { secret: true, ..KeyValue::new("shop-key", "k-999") });
        let names = move_to_secrets(&mut c);
        assert_eq!(names[2], "shop-key");
    }

    #[test]
    fn oauth_tokens_stay_out() {
        let mut col = Collection::new("C");
        col.auth = Auth::OAuth2(crate::model::OAuth2 { access_token: "at".into(), refresh_token: "rt".into(), expires_at: Some(9), ..Default::default() });
        let local = col.clone();
        blank_oauth_tokens(&mut col);
        let Auth::OAuth2(o) = &col.auth else { panic!() };
        assert!(o.access_token.is_empty() && o.expires_at.is_none());
        restore_oauth_tokens(&mut col, &local);
        assert_eq!(col, local);
    }
}
