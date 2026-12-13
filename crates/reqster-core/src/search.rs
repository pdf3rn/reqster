//! Quick request search (Ctrl+K): searches every collection by name,
//! address, method, collection and folder, and sorts by best match. With no
//! text, recently used requests come first.

use std::collections::HashMap;

use uuid::Uuid;

use crate::model::{Item, Method, RequestKind, Workspace, fold_text};

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub collection: Uuid,
    pub request: Uuid,
    pub name: String,
    pub method: Method,
    pub kind: RequestKind,
    pub url: String,
    /// "Collection / Folder" where it is saved.
    pub path: String,
    /// Used recently (it is in the history).
    pub recent: bool,
}

struct Row {
    collection: Uuid,
    /// Index of the folder ("Collection / Folder") in `SearchIndex::paths`.
    path_ix: usize,
    request: Uuid,
    name_raw: String,
    method: Method,
    kind: RequestKind,
    url_raw: String,
    // Texts already normalized (no accents, lowercase) for fast comparison.
    name: String,
    words: Vec<(usize, usize)>,
    url: String,
    method_lc: &'static str,
}

/// Index to search many times without walking the tree again. It is built
/// once (for example when the search opens) and each search only compares
/// prepared texts.
pub struct SearchIndex {
    rows: Vec<Row>,
    paths: Vec<(String, String)>,
    /// Position in the history (0 = most recent) of the 5 most recently used.
    recent: HashMap<Uuid, usize>,
}

fn method_lc(m: Method) -> &'static str {
    match m {
        Method::Get => "get",
        Method::Post => "post",
        Method::Put => "put",
        Method::Patch => "patch",
        Method::Delete => "delete",
        Method::Head => "head",
        Method::Options => "options",
    }
}

/// Where each word of the name starts and ends.
fn word_spans(s: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(st)) => {
                out.push((st, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(st) = start {
        out.push((st, s.len()));
    }
    out
}

impl SearchIndex {
    pub fn new(ws: &Workspace) -> Self {
        fn walk(items: &[Item], cid: Uuid, path_ix: usize, ix: &mut SearchIndex) {
            for it in items {
                match it {
                    Item::Request(r) => {
                        let name = fold_text(&r.name);
                        ix.rows.push(Row {
                            collection: cid,
                            path_ix,
                            request: r.id,
                            name_raw: r.name.clone(),
                            method: r.method,
                            kind: r.kind,
                            url_raw: r.url.clone(),
                            words: word_spans(&name),
                            name,
                            url: fold_text(&r.url),
                            method_lc: method_lc(r.method),
                        })
                    }
                    Item::Folder(f) => {
                        let path = format!("{} / {}", ix.paths[path_ix].1, f.name);
                        ix.paths.push((fold_text(&path), path));
                        let child = ix.paths.len() - 1;
                        walk(&f.items, cid, child, ix);
                    }
                }
            }
        }
        let mut ix = SearchIndex { rows: Vec::new(), paths: Vec::new(), recent: HashMap::new() };
        for c in &ws.collections {
            ix.paths.push((fold_text(&c.name), c.name.clone()));
            let p = ix.paths.len() - 1;
            walk(&c.items, c.id, p, &mut ix);
        }
        // The five most recently used saved requests.
        let mut entries: Vec<_> = ws.history.iter().collect();
        entries.sort_by(|a, b| b.at.cmp(&a.at));
        let saved: std::collections::HashSet<Uuid> = ix.rows.iter().map(|r| r.request).collect();
        for e in entries {
            if ix.recent.len() >= 5 {
                break;
            }
            let id = e.request.id;
            if saved.contains(&id) && !ix.recent.contains_key(&id) {
                let n = ix.recent.len();
                ix.recent.insert(id, n);
            }
        }
        ix
    }

    /// How many requests the index holds.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn hit(&self, row: &Row) -> Hit {
        Hit {
            collection: row.collection,
            request: row.request,
            name: row.name_raw.clone(),
            method: row.method,
            kind: row.kind,
            url: row.url_raw.clone(),
            path: self.paths[row.path_ix].1.clone(),
            recent: self.recent.contains_key(&row.request),
        }
    }

    /// How well it matches, or None if some word does not appear.
    fn score(&self, row: &Row, q: &str, words: &[&str]) -> Option<i32> {
        let mut s = 0;
        for w in words {
            let best = if row.words.iter().any(|&(a, b)| row.name[a..b].starts_with(w)) {
                30
            } else if row.name.contains(w) {
                20
            } else if row.method_lc == *w {
                15
            } else if self.paths[row.path_ix].0.contains(w) {
                10
            } else if row.url.contains(w) {
                6
            } else {
                return None;
            };
            s += best;
        }
        if row.name == q {
            s += 100;
        } else if row.name.starts_with(q) {
            s += 60;
        } else if row.name.contains(q) {
            s += 30;
        }
        Some(s)
    }

    /// Searches requests. With an empty `query`, returns the recent ones and
    /// then the rest in tree order.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Hit> {
        if limit == 0 {
            return Vec::new();
        }
        let q = fold_text(query.trim());
        let words: Vec<&str> = q.split_whitespace().collect();
        if words.is_empty() {
            let mut recent: Vec<(usize, &Row)> =
                self.rows.iter().filter_map(|r| self.recent.get(&r.request).map(|p| (*p, r))).collect();
            recent.sort_by_key(|(p, _)| *p);
            let rest = self.rows.iter().filter(|r| !self.recent.contains_key(&r.request));
            return recent.into_iter().map(|(_, r)| r).chain(rest).take(limit).map(|r| self.hit(r)).collect();
        }
        let mut found: Vec<(i32, usize)> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                // A small boost for recently used ones.
                let bonus = if self.recent.contains_key(&row.request) { 3 } else { 0 };
                self.score(row, &q, &words).map(|s| (s + bonus, i))
            })
            .collect();
        let order = |a: &(i32, usize), b: &(i32, usize)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
        // Only the first `limit` need sorting.
        if found.len() > limit {
            found.select_nth_unstable_by(limit - 1, order);
            found.truncate(limit);
        }
        found.sort_by(order);
        found.into_iter().map(|(_, i)| self.hit(&self.rows[i])).collect()
    }
}

/// Searches once. To search several times, build a `SearchIndex` and
/// reuse it.
pub fn quick_search(ws: &Workspace, query: &str, limit: usize) -> Vec<Hit> {
    SearchIndex::new(ws).search(query, limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Collection, Folder, HistoryEntry, Request};

    fn req(name: &str, m: Method, url: &str) -> Request {
        let mut r = Request::new(m, url);
        r.name = name.into();
        r
    }

    fn sample() -> Workspace {
        let mut c = Collection::new("Shop");
        c.items.push(Item::Request(req("List users", Method::Get, "{{base}}/users")));
        c.items.push(Item::Request(req("Create user", Method::Post, "{{base}}/users")));
        let mut f = Folder::new("Orders");
        f.items.push(Item::Request(req("View order", Method::Get, "{{base}}/orders/:id")));
        f.items.push(Item::Request(req("Cancel", Method::Delete, "{{base}}/orders/:id")));
        c.items.push(Item::Folder(f));
        Workspace { collections: vec![c], ..Default::default() }
    }

    fn names(h: &[Hit]) -> Vec<&str> {
        h.iter().map(|h| h.name.as_str()).collect()
    }

    #[test]
    fn ranks_name_matches_first_and_searches_everywhere() {
        let ws = sample();
        // Name before address.
        assert_eq!(names(&quick_search(&ws, "use", 10)), ["List users", "Create user"]);
        assert_eq!(names(&quick_search(&ws, "create", 10)), ["Create user"]);
        // By folder, by method and by address, regardless of accents.
        assert_eq!(names(&quick_search(&ws, "orders", 10)), ["View order", "Cancel"]);
        assert_eq!(names(&quick_search(&ws, "delete", 10)), ["Cancel"]);
        assert_eq!(names(&quick_search(&ws, "orders cancel", 10)), ["Cancel"]);
        assert_eq!(names(&quick_search(&ws, "créate", 10)), ["Create user"]);
        assert_eq!(quick_search(&ws, "nothing matches", 10), Vec::new());
        let h = &quick_search(&ws, "view", 10)[0];
        assert_eq!(h.path, "Shop / Orders");
    }

    #[test]
    fn empty_query_shows_recent_first() {
        let mut ws = sample();
        let cancel_req = ws.collections[0].requests()[3].1.clone();
        let create_req = ws.collections[0].requests()[1].1.clone();
        for (r, mins) in [(create_req, 10), (cancel_req, 1)] {
            ws.history.push_back(HistoryEntry {
                id: Uuid::new_v4(),
                at: chrono::Utc::now() - chrono::Duration::minutes(mins),
                request: r,
                status: Some(200),
                duration_ms: 5,
            });
        }
        let all = quick_search(&ws, "", 10);
        assert_eq!(names(&all), ["Cancel", "Create user", "List users", "View order"]);
        assert!(all[0].recent && all[1].recent && !all[2].recent);
        assert_eq!(quick_search(&ws, "", 2).len(), 2);
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::model::{Collection, Folder, HistoryEntry, Request};

    #[test]
    #[ignore]
    fn bench_with_many() {
        let mut ws = Workspace::default();
        for c in 0..50 {
            let mut col = Collection::new(format!("Collection {c}"));
            for f in 0..10 {
                let mut fo = Folder::new(format!("Folder {f}"));
                for r in 0..40 {
                    let mut q = Request::new(Method::Get, format!("{{{{base}}}}/resource/{c}/{f}/{r}?filter=some&page=2"));
                    q.name = format!("Request number {r} in folder {f} about users and orders");
                    fo.items.push(Item::Request(q));
                }
                col.items.push(Item::Folder(fo));
            }
            ws.collections.push(col);
        }
        let all: Vec<_> = ws.collections.iter().flat_map(|c| c.requests().into_iter().map(|(_, r)| r.clone())).collect();
        for r in all.iter().take(500) {
            ws.history.push_back(HistoryEntry { id: Uuid::new_v4(), at: chrono::Utc::now(), request: r.clone(), status: Some(200), duration_ms: 1 });
        }
        println!("requests: {}", all.len());
        let t = std::time::Instant::now();
        let ix = SearchIndex::new(&ws);
        println!("build the index: {:?}", t.elapsed());
        for q in ["", "u", "users", "folder 3 number 12", "zzz"] {
            let t = std::time::Instant::now();
            let n = ix.search(q, 60).len();
            println!("{q:?}: {n} results in {:?}", t.elapsed());
        }
    }
}
