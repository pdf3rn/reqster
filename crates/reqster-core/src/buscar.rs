//! Búsqueda rápida de peticiones (Ctrl+K): busca en todas las colecciones
//! por nombre, dirección, método, colección y carpeta, y ordena por lo que
//! mejor coincide. Sin texto, muestra primero las usadas hace poco.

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
    /// «Colección / Carpeta» donde está guardada.
    pub path: String,
    /// Se usó hace poco (aparece en el historial).
    pub recent: bool,
}

struct Row {
    collection: Uuid,
    /// Índice de la carpeta («Colección / Carpeta») en `SearchIndex::paths`.
    path_ix: usize,
    request: Uuid,
    name_raw: String,
    method: Method,
    kind: RequestKind,
    url_raw: String,
    // Textos ya normalizados (sin acentos, en minúsculas) para comparar rápido.
    name: String,
    words: Vec<(usize, usize)>,
    url: String,
    method_lc: &'static str,
}

/// Índice para buscar muchas veces sin volver a recorrer el árbol. Se arma
/// una vez (por ejemplo al abrir el buscador) y cada búsqueda solo compara
/// textos ya preparados.
pub struct SearchIndex {
    rows: Vec<Row>,
    paths: Vec<(String, String)>,
    /// Posición en el historial (0 = la más reciente) de las 5 usadas hace poco.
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

/// Dónde empieza y termina cada palabra del nombre.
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
        // Las cinco peticiones guardadas usadas más recientemente.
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

    /// Cuántas peticiones tiene el índice.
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

    /// Qué tan bien coincide, o None si alguna palabra no aparece.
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

    /// Busca peticiones. Con `query` vacío devuelve las recientes y después el
    /// resto en el orden del árbol.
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
                // Un empujón pequeño a las usadas hace poco.
                let bonus = if self.recent.contains_key(&row.request) { 3 } else { 0 };
                self.score(row, &q, &words).map(|s| (s + bonus, i))
            })
            .collect();
        let order = |a: &(i32, usize), b: &(i32, usize)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
        // Solo hace falta ordenar los primeros `limit`.
        if found.len() > limit {
            found.select_nth_unstable_by(limit - 1, order);
            found.truncate(limit);
        }
        found.sort_by(order);
        found.into_iter().map(|(_, i)| self.hit(&self.rows[i])).collect()
    }
}

/// Busca una sola vez. Para buscar varias veces conviene armar un
/// `SearchIndex` y reutilizarlo.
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
        let mut c = Collection::new("Tienda");
        c.items.push(Item::Request(req("Listar usuarios", Method::Get, "{{base}}/usuarios")));
        c.items.push(Item::Request(req("Crear usuario", Method::Post, "{{base}}/usuarios")));
        let mut f = Folder::new("Pedidos");
        f.items.push(Item::Request(req("Ver pedido", Method::Get, "{{base}}/pedidos/:id")));
        f.items.push(Item::Request(req("Cancelar", Method::Delete, "{{base}}/pedidos/:id")));
        c.items.push(Item::Folder(f));
        Workspace { collections: vec![c], ..Default::default() }
    }

    fn names(h: &[Hit]) -> Vec<&str> {
        h.iter().map(|h| h.name.as_str()).collect()
    }

    #[test]
    fn ranks_name_matches_first_and_searches_everywhere() {
        let ws = sample();
        // Nombre antes que dirección.
        assert_eq!(names(&quick_search(&ws, "usu", 10)), ["Listar usuarios", "Crear usuario"]);
        assert_eq!(names(&quick_search(&ws, "crear", 10)), ["Crear usuario"]);
        // Por carpeta, por método y por dirección, sin importar acentos.
        assert_eq!(names(&quick_search(&ws, "pedidos", 10)), ["Ver pedido", "Cancelar"]);
        assert_eq!(names(&quick_search(&ws, "delete", 10)), ["Cancelar"]);
        assert_eq!(names(&quick_search(&ws, "pedidos cancel", 10)), ["Cancelar"]);
        assert_eq!(quick_search(&ws, "nada que ver", 10), Vec::new());
        let h = &quick_search(&ws, "ver", 10)[0];
        assert_eq!(h.path, "Tienda / Pedidos");
    }

    #[test]
    fn empty_query_shows_recent_first() {
        let mut ws = sample();
        let cancelar = ws.collections[0].requests()[3].1.clone();
        let crear = ws.collections[0].requests()[1].1.clone();
        for (r, mins) in [(crear, 10), (cancelar, 1)] {
            ws.history.push_back(HistoryEntry {
                id: Uuid::new_v4(),
                at: chrono::Utc::now() - chrono::Duration::minutes(mins),
                request: r,
                status: Some(200),
                duration_ms: 5,
            });
        }
        let all = quick_search(&ws, "", 10);
        assert_eq!(names(&all), ["Cancelar", "Crear usuario", "Listar usuarios", "Ver pedido"]);
        assert!(all[0].recent && all[1].recent && !all[2].recent);
        assert_eq!(quick_search(&ws, "", 2).len(), 2);
    }
}

#[cfg(test)]
mod medir {
    use super::*;
    use crate::model::{Collection, Folder, HistoryEntry, Request};

    #[test]
    #[ignore]
    fn medir_con_muchas() {
        let mut ws = Workspace::default();
        for c in 0..50 {
            let mut col = Collection::new(format!("Colección {c}"));
            for f in 0..10 {
                let mut fo = Folder::new(format!("Carpeta {f}"));
                for r in 0..40 {
                    let mut q = Request::new(Method::Get, format!("{{{{base}}}}/recurso/{c}/{f}/{r}?filtro=algo&página=2"));
                    q.name = format!("Petición número {r} de la carpeta {f} sobre usuarios y pedidos");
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
        println!("peticiones: {}", all.len());
        let t = std::time::Instant::now();
        let ix = SearchIndex::new(&ws);
        println!("armar el índice: {:?}", t.elapsed());
        for q in ["", "u", "usuarios", "carpeta 3 número 12", "zzz"] {
            let t = std::time::Instant::now();
            let n = ix.search(q, 60).len();
            println!("{q:?}: {n} resultados en {:?}", t.elapsed());
        }
    }
}
