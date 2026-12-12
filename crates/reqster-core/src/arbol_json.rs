//! Vista de árbol de un JSON: las filas visibles según qué nodos están
//! plegados y un filtro opcional por clave o valor.

use std::collections::HashSet;

use serde_json::Value;

/// Tipo del valor de una fila, para darle color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
}

/// Una fila visible del árbol.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub depth: usize,
    /// Clave del objeto o posición en la lista; vacía en la raíz.
    pub label: String,
    /// La etiqueta es una posición de lista (`0`, `1`…), no una clave.
    pub index: bool,
    pub kind: Kind,
    /// Valor ya escrito para mostrar (los textos van entre comillas). En
    /// objetos y listas, la cantidad de elementos.
    pub preview: String,
    /// Puntero JSON (RFC 6901) para buscar el valor: `/usuarios/0/nombre`.
    pub pointer: String,
    /// Acceso en JavaScript desde la raíz: `usuarios[0].nombre`.
    pub path: String,
    pub expandable: bool,
    pub expanded: bool,
    /// La clave o el valor coincide con el filtro.
    pub hit: bool,
}

fn kind(v: &Value) -> Kind {
    match v {
        Value::Object(_) => Kind::Object,
        Value::Array(_) => Kind::Array,
        Value::String(_) => Kind::String,
        Value::Number(_) => Kind::Number,
        Value::Bool(_) => Kind::Bool,
        Value::Null => Kind::Null,
    }
}

fn preview(v: &Value) -> String {
    match v {
        Value::Object(m) => match m.len() {
            1 => "1 campo".into(),
            n => format!("{n} campos"),
        },
        Value::Array(a) => match a.len() {
            1 => "1 elemento".into(),
            n => format!("{n} elementos"),
        },
        Value::String(s) => {
            let mut out = serde_json::to_string(s).unwrap_or_default();
            if out.chars().count() > 500 {
                out = out.chars().take(500).collect::<String>() + "…\"";
            }
            out
        }
        other => other.to_string(),
    }
}

fn is_ident(k: &str) -> bool {
    let mut chars = k.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// Agrega una clave al acceso en JavaScript.
pub fn join_path(base: &str, key: &str) -> String {
    if is_ident(key) {
        if base.is_empty() {
            key.to_string()
        } else {
            format!("{base}.{key}")
        }
    } else {
        format!("{base}[{}]", serde_json::to_string(key).unwrap_or_default())
    }
}

fn escape_pointer(k: &str) -> String {
    k.replace('~', "~0").replace('/', "~1")
}

fn text_matches(v: &Value, needle: &str) -> bool {
    match v {
        Value::String(s) => s.to_lowercase().contains(needle),
        Value::Number(_) | Value::Bool(_) | Value::Null => v.to_string().to_lowercase().contains(needle),
        _ => false,
    }
}

/// ¿El nodo o alguno de sus descendientes coincide con el filtro?
fn subtree_matches(label: &str, v: &Value, needle: &str) -> bool {
    if label.to_lowercase().contains(needle) || text_matches(v, needle) {
        return true;
    }
    match v {
        Value::Object(m) => m.iter().any(|(k, c)| subtree_matches(k, c, needle)),
        Value::Array(a) => a.iter().any(|c| subtree_matches("", c, needle)),
        _ => false,
    }
}

/// Todos los punteros de objetos y listas que tienen contenido, salvo la
/// raíz: sirve para «Contraer todo».
pub fn container_pointers(v: &Value) -> HashSet<String> {
    fn walk(v: &Value, ptr: &str, out: &mut HashSet<String>) {
        match v {
            Value::Object(m) => {
                if !ptr.is_empty() && !m.is_empty() {
                    out.insert(ptr.to_string());
                }
                for (k, c) in m {
                    walk(c, &format!("{ptr}/{}", escape_pointer(k)), out);
                }
            }
            Value::Array(a) => {
                if !ptr.is_empty() && !a.is_empty() {
                    out.insert(ptr.to_string());
                }
                for (i, c) in a.iter().enumerate() {
                    walk(c, &format!("{ptr}/{i}"), out);
                }
            }
            _ => {}
        }
    }
    let mut out = HashSet::new();
    walk(v, "", &mut out);
    out
}

/// Filas visibles. `collapsed` tiene los punteros plegados. Con filtro se
/// muestran solo los nodos que coinciden y el camino hasta ellos, todo
/// desplegado, y `limit` corta la lista para no colgar la vista.
pub fn rows(root: &Value, collapsed: &HashSet<String>, filter: &str, limit: usize) -> Vec<Row> {
    let needle = filter.trim().to_lowercase();
    let mut out = Vec::new();
    struct Ctx<'a> {
        collapsed: &'a HashSet<String>,
        needle: &'a str,
        limit: usize,
    }
    fn walk(
        v: &Value,
        label: &str,
        index: bool,
        depth: usize,
        ptr: String,
        path: String,
        cx: &Ctx,
        out: &mut Vec<Row>,
    ) {
        if out.len() >= cx.limit {
            return;
        }
        let filtering = !cx.needle.is_empty();
        if filtering && !subtree_matches(if index { "" } else { label }, v, cx.needle) {
            return;
        }
        let expandable = match v {
            Value::Object(m) => !m.is_empty(),
            Value::Array(a) => !a.is_empty(),
            _ => false,
        };
        let expanded = expandable && (filtering || !cx.collapsed.contains(&ptr));
        let hit = filtering
            && ((!index && label.to_lowercase().contains(cx.needle)) || text_matches(v, cx.needle));
        out.push(Row {
            depth,
            label: label.to_string(),
            index,
            kind: kind(v),
            preview: preview(v),
            pointer: ptr.clone(),
            path: path.clone(),
            expandable,
            expanded,
            hit,
        });
        if !expanded {
            return;
        }
        match v {
            Value::Object(m) => {
                for (k, c) in m {
                    let p = format!("{ptr}/{}", escape_pointer(k));
                    walk(c, k, false, depth + 1, p, join_path(&path, k), cx, out);
                }
            }
            Value::Array(a) => {
                for (i, c) in a.iter().enumerate() {
                    walk(c, &i.to_string(), true, depth + 1, format!("{ptr}/{i}"), format!("{path}[{i}]"), cx, out);
                }
            }
            _ => {}
        }
    }
    let cx = Ctx { collapsed, needle: &needle, limit };
    // La raíz no se muestra como fila: sus hijos empiezan en profundidad 0.
    match root {
        Value::Object(m) => {
            for (k, c) in m {
                walk(c, k, false, 0, format!("/{}", escape_pointer(k)), join_path("", k), &cx, &mut out);
            }
        }
        Value::Array(a) => {
            for (i, c) in a.iter().enumerate() {
                walk(c, &i.to_string(), true, 0, format!("/{i}"), format!("[{i}]"), &cx, &mut out);
            }
        }
        other => {
            if needle.is_empty() || text_matches(other, &needle) {
                out.push(Row {
                    depth: 0,
                    label: String::new(),
                    index: false,
                    kind: kind(other),
                    preview: preview(other),
                    pointer: String::new(),
                    path: String::new(),
                    expandable: false,
                    expanded: false,
                    hit: !needle.is_empty(),
                });
            }
        }
    }
    out
}

/// Texto para copiar el valor de un puntero: los textos sin comillas y el
/// resto como JSON con formato.
pub fn value_text(root: &Value, pointer: &str) -> Option<String> {
    let v = root.pointer(pointer)?;
    Some(match v {
        Value::String(s) => s.clone(),
        Value::Object(_) | Value::Array(_) => serde_json::to_string_pretty(v).unwrap_or_default(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "usuarios": [
                {"id": 1, "nombre": "Ana", "activo": true},
                {"id": 2, "nombre": "Luis", "dato-raro": null}
            ],
            "total": 2,
            "a/b": "x"
        })
    }

    #[test]
    fn filas_desplegadas_y_plegadas() {
        let v = sample();
        let all = rows(&v, &HashSet::new(), "", 1000);
        let labels: Vec<_> = all.iter().map(|r| (r.depth, r.label.as_str())).collect();
        assert_eq!(
            labels,
            vec![
                (0, "usuarios"),
                (1, "0"),
                (2, "id"),
                (2, "nombre"),
                (2, "activo"),
                (1, "1"),
                (2, "id"),
                (2, "nombre"),
                (2, "dato-raro"),
                (0, "total"),
                (0, "a/b"),
            ]
        );
        assert_eq!(all[0].preview, "2 elementos");
        assert_eq!(all[3].preview, "\"Ana\"");
        assert_eq!(all[3].path, "usuarios[0].nombre");
        assert_eq!(all[8].path, "usuarios[1][\"dato-raro\"]");
        assert_eq!(all[10].pointer, "/a~1b");

        let collapsed: HashSet<String> = ["/usuarios/0".to_string()].into();
        let some = rows(&v, &collapsed, "", 1000);
        assert_eq!(some.len(), 8);
        assert!(!some[1].expanded && some[1].expandable);

        let none = rows(&v, &container_pointers(&v), "", 1000);
        assert_eq!(none.len(), 3);
    }

    #[test]
    fn filtro_por_clave_o_valor() {
        let v = sample();
        // Aunque esté plegado, el filtro muestra el camino hasta lo que coincide.
        let collapsed = container_pointers(&v);
        let r = rows(&v, &collapsed, "luis", 1000);
        let labels: Vec<_> = r.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, vec!["usuarios", "1", "nombre"]);
        assert!(r[2].hit && !r[0].hit);

        let r = rows(&v, &HashSet::new(), "TOTAL", 1000);
        assert_eq!(r.len(), 1);
        assert!(r[0].hit);

        assert!(rows(&v, &HashSet::new(), "nada que ver", 1000).is_empty());
        assert_eq!(rows(&v, &HashSet::new(), "", 4).len(), 4);
    }

    #[test]
    fn copiar_valores() {
        let v = sample();
        assert_eq!(value_text(&v, "/usuarios/0/nombre").as_deref(), Some("Ana"));
        assert_eq!(value_text(&v, "/total").as_deref(), Some("2"));
        assert!(value_text(&v, "/usuarios/1").unwrap().contains("\"Luis\""));
        assert_eq!(value_text(&v, "/no"), None);
        assert_eq!(join_path("", "1abc"), "[\"1abc\"]");
    }

    #[test]
    fn raiz_simple() {
        let r = rows(&json!(42), &HashSet::new(), "", 10);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].preview, "42");
    }
}
