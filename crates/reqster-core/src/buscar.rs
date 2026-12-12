//! Búsqueda rápida de peticiones (Ctrl+K): busca en todas las colecciones
//! por nombre, dirección, método, colección y carpeta, y ordena por lo que
//! mejor coincide. Sin texto, muestra primero las usadas hace poco.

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
    hit: Hit,
    name: String,
    url: String,
    path: String,
    method: String,
}

fn rows(ws: &Workspace) -> Vec<Row> {
    fn walk(items: &[Item], cid: Uuid, path: &str, out: &mut Vec<Row>) {
        for it in items {
            match it {
                Item::Request(r) => out.push(Row {
                    name: fold_text(&r.name),
                    url: fold_text(&r.url),
                    path: fold_text(path),
                    method: r.method.as_str().to_lowercase(),
                    hit: Hit {
                        collection: cid,
                        request: r.id,
                        name: r.name.clone(),
                        method: r.method,
                        kind: r.kind,
                        url: r.url.clone(),
                        path: path.to_string(),
                        recent: false,
                    },
                }),
                Item::Folder(f) => walk(&f.items, cid, &format!("{path} / {}", f.name), out),
            }
        }
    }
    let mut out = Vec::new();
    for c in &ws.collections {
        walk(&c.items, c.id, &c.name, &mut out);
    }
    out
}

/// Ids de peticiones guardadas, de la usada más recientemente a la más vieja.
fn recent_ids(ws: &Workspace) -> Vec<Uuid> {
    let mut entries: Vec<_> = ws.history.iter().collect();
    entries.sort_by(|a, b| b.at.cmp(&a.at));
    let mut out = Vec::new();
    for e in entries {
        if !out.contains(&e.request.id) {
            out.push(e.request.id);
        }
    }
    out
}

/// Qué tan bien coincide, o None si alguna palabra no aparece.
fn score(row: &Row, q: &str, words: &[&str]) -> Option<i32> {
    let mut s = 0;
    for w in words {
        let mut best = 0;
        if row.name.split(|c: char| !c.is_alphanumeric()).any(|p| p.starts_with(w)) {
            best = 30;
        } else if row.name.contains(w) {
            best = 20;
        }
        if best == 0 && row.method == *w {
            best = 15;
        }
        if best == 0 && row.path.contains(w) {
            best = 10;
        }
        if best == 0 && row.url.contains(w) {
            best = 6;
        }
        if best == 0 {
            return None;
        }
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
pub fn quick_search(ws: &Workspace, query: &str, limit: usize) -> Vec<Hit> {
    let recent = recent_ids(ws);
    let rank = |id: Uuid| recent.iter().position(|r| *r == id);
    let q = fold_text(query.trim());
    let words: Vec<&str> = q.split_whitespace().collect();
    let mut found: Vec<(i32, usize, Row)> = rows(ws)
        .into_iter()
        .enumerate()
        .filter_map(|(i, mut row)| {
            row.hit.recent = rank(row.hit.request).is_some_and(|p| p < 5);
            if words.is_empty() {
                // Las recientes primero, en orden de uso.
                let s = match rank(row.hit.request) {
                    Some(p) if p < 5 => 1000 - p as i32,
                    _ => 0,
                };
                Some((s, i, row))
            } else {
                // Un empujón pequeño a las usadas hace poco.
                score(&row, &q, &words).map(|s| (s + if row.hit.recent { 3 } else { 0 }, i, row))
            }
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    found.into_iter().take(limit).map(|(_, _, r)| r.hit).collect()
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
