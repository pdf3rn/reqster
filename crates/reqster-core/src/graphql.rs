//! Esquema de GraphQL por introspección y sugerencias mientras se escribe
//! la consulta.

use std::collections::HashMap;

use serde_json::Value;

/// Consulta de introspección estándar.
pub const INTROSPECTION_QUERY: &str = r#"query IntrospectionQuery {
  __schema {
    queryType { name }
    mutationType { name }
    subscriptionType { name }
    types { ...FullType }
  }
}
fragment FullType on __Type {
  kind
  name
  description
  fields(includeDeprecated: true) {
    name
    description
    args { ...InputValue }
    type { ...TypeRef }
    isDeprecated
  }
  inputFields { ...InputValue }
  interfaces { ...TypeRef }
  enumValues(includeDeprecated: true) { name description isDeprecated }
  possibleTypes { ...TypeRef }
}
fragment InputValue on __InputValue {
  name
  description
  type { ...TypeRef }
  defaultValue
}
fragment TypeRef on __Type {
  kind
  name
  ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name } } } } } } }
}"#;

/// Tipo tal como se escribe (`[User!]!`) y el tipo con nombre de adentro.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TypeRef {
    pub display: String,
    pub named: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GqlArg {
    pub name: String,
    pub ty: TypeRef,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GqlField {
    pub name: String,
    pub ty: TypeRef,
    pub args: Vec<GqlArg>,
    pub description: String,
    pub deprecated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GqlType {
    pub kind: String,
    pub name: String,
    pub description: String,
    pub fields: Vec<GqlField>,
    pub input_fields: Vec<GqlArg>,
    pub enum_values: Vec<String>,
    pub possible_types: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GqlSchema {
    pub query: Option<String>,
    pub mutation: Option<String>,
    pub subscription: Option<String>,
    pub types: HashMap<String, GqlType>,
}

fn text(v: Option<&Value>) -> String {
    v.and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn type_ref(v: Option<&Value>) -> TypeRef {
    fn walk(v: &Value) -> (String, String) {
        match v.get("kind").and_then(|k| k.as_str()) {
            Some("NON_NULL") => {
                let (d, n) = v.get("ofType").map(walk).unwrap_or_default();
                (format!("{d}!"), n)
            }
            Some("LIST") => {
                let (d, n) = v.get("ofType").map(walk).unwrap_or_default();
                (format!("[{d}]"), n)
            }
            _ => {
                let n = text(v.get("name"));
                (n.clone(), n)
            }
        }
    }
    let (display, named) = v.map(walk).unwrap_or_default();
    TypeRef { display, named }
}

fn args(v: Option<&Value>) -> Vec<GqlArg> {
    v.and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|x| GqlArg {
                    name: text(x.get("name")),
                    ty: type_ref(x.get("type")),
                    description: text(x.get("description")),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Lee la respuesta de la consulta de introspección.
pub fn parse_introspection(body: &str) -> Result<GqlSchema, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "La respuesta no es JSON.".to_string())?;
    let schema = v.get("data").and_then(|d| d.get("__schema")).or_else(|| v.get("__schema"));
    let Some(schema) = schema.filter(|s| s.is_object()) else {
        let msg = v
            .get("errors")
            .and_then(|e| e.as_array())
            .and_then(|e| e.first())
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .map(|m| format!("El servidor no devolvió el esquema: {m}"))
            .unwrap_or_else(|| "El servidor no devolvió el esquema (¿tiene la introspección desactivada?).".into());
        return Err(msg);
    };
    let root = |k: &str| schema.get(k).and_then(|t| t.get("name")).and_then(|n| n.as_str()).map(String::from);
    let mut types = HashMap::new();
    for t in schema.get("types").and_then(|t| t.as_array()).into_iter().flatten() {
        let name = text(t.get("name"));
        if name.is_empty() {
            continue;
        }
        let fields = t
            .get("fields")
            .and_then(|f| f.as_array())
            .map(|a| {
                a.iter()
                    .map(|f| GqlField {
                        name: text(f.get("name")),
                        ty: type_ref(f.get("type")),
                        args: args(f.get("args")),
                        description: text(f.get("description")),
                        deprecated: f.get("isDeprecated").and_then(|d| d.as_bool()).unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let enum_values = t
            .get("enumValues")
            .and_then(|e| e.as_array())
            .map(|a| a.iter().map(|e| text(e.get("name"))).collect())
            .unwrap_or_default();
        let possible_types = t
            .get("possibleTypes")
            .and_then(|e| e.as_array())
            .map(|a| a.iter().map(|e| text(e.get("name"))).collect())
            .unwrap_or_default();
        types.insert(
            name.clone(),
            GqlType {
                kind: text(t.get("kind")),
                name,
                description: text(t.get("description")),
                fields,
                input_fields: args(t.get("inputFields")),
                enum_values,
                possible_types,
            },
        );
    }
    Ok(GqlSchema {
        query: root("queryType"),
        mutation: root("mutationType"),
        subscription: root("subscriptionType"),
        types,
    })
}

impl GqlSchema {
    /// Cantidad de tipos propios (sin los internos `__Type`, etc.).
    pub fn user_type_count(&self) -> usize {
        self.types.keys().filter(|k| !k.starts_with("__")).count()
    }

    fn field(&self, ty: &str, name: &str) -> Option<&GqlField> {
        self.types.get(ty)?.fields.iter().find(|f| f.name == name)
    }
}

// ---------------------------------------------------------------- sugerencias

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    Field,
    Argument,
    Value,
    Keyword,
    Fragment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    /// Tipo o explicación corta.
    pub detail: String,
    pub doc: String,
    pub kind: SuggestionKind,
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Var,
    Punct(char),
    Spread,
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn tokenize(src: &str) -> Vec<Tok> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() || c == ',' {
            i += 1;
        } else if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '"' {
            let block = chars[i..].starts_with(&['"', '"', '"']);
            i += if block { 3 } else { 1 };
            while i < chars.len() {
                if block && chars[i..].starts_with(&['"', '"', '"']) {
                    i += 3;
                    break;
                }
                if !block && chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                if !block && (chars[i] == '"' || chars[i] == '\n') {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(Tok::Name(String::new()));
        } else if c == '.' && chars[i..].starts_with(&['.', '.', '.']) {
            out.push(Tok::Spread);
            i += 3;
        } else if c == '$' {
            i += 1;
            while i < chars.len() && is_name_char(chars[i]) {
                i += 1;
            }
            out.push(Tok::Var);
        } else if is_name_char(c) || c == '-' {
            let start = i;
            i += 1;
            while i < chars.len() && (is_name_char(chars[i]) || chars[i] == '.') {
                i += 1;
            }
            out.push(Tok::Name(chars[start..i].iter().collect()));
        } else {
            out.push(Tok::Punct(c));
            i += 1;
        }
    }
    out
}

#[derive(Clone, Debug)]
enum Frame {
    /// Llaves de una selección, con el tipo de sus campos.
    Selection { ty: Option<String> },
    /// Paréntesis de los argumentos de un campo.
    Args { field: Option<GqlField> },
    /// Paréntesis de las variables de la operación, o de una directiva.
    Ignore(char),
    /// Objeto o lista dentro de un valor.
    Value { input: Option<String>, close: char },
}

/// Dónde está el cursor.
#[derive(Debug, PartialEq)]
enum Spot {
    Top,
    Fields(Option<String>),
    ArgName(Option<GqlField>),
    ArgValue(Option<GqlField>, String),
    InputField(Option<String>),
    TypeCondition,
    Nothing,
}

fn find_spot(schema: &GqlSchema, toks: &[Tok]) -> Spot {
    let mut stack: Vec<Frame> = Vec::new();
    // Antes de abrir una selección: tipo raíz de la operación o tipo del fragmento.
    let mut pending_root: Option<Option<String>> = None;
    let mut last_field: Option<GqlField> = None;
    let mut last_arg: Option<String> = None;
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        let top = stack.last().cloned();
        match (&top, t) {
            (None, Tok::Name(n)) => match n.as_str() {
                "query" => pending_root = Some(schema.query.clone()),
                "mutation" => pending_root = Some(schema.mutation.clone()),
                "subscription" => pending_root = Some(schema.subscription.clone()),
                "fragment" => pending_root = Some(None),
                "on" => {
                    if let Some(Tok::Name(ty)) = toks.get(i + 1) {
                        pending_root = Some(Some(ty.clone()));
                        i += 1;
                    }
                }
                _ => {}
            },
            (None, Tok::Punct('(')) => stack.push(Frame::Ignore(')')),
            (None, Tok::Punct('{')) => {
                let ty = pending_root.take().unwrap_or_else(|| schema.query.clone());
                stack.push(Frame::Selection { ty });
            }
            (Some(Frame::Selection { ty }), Tok::Name(n)) => {
                // alias: campo
                if toks.get(i + 1) == Some(&Tok::Punct(':')) {
                    i += 1;
                } else {
                    last_field = ty.as_deref().and_then(|t| schema.field(t, n)).cloned();
                    if last_field.is_none() && n == "__typename" {
                        last_field = None;
                    }
                }
            }
            (Some(Frame::Selection { .. }), Tok::Spread) => {
                if toks.get(i + 1) == Some(&Tok::Name("on".into())) {
                    if let Some(Tok::Name(ty)) = toks.get(i + 2) {
                        last_field = Some(GqlField {
                            ty: TypeRef { display: ty.clone(), named: ty.clone() },
                            ..Default::default()
                        });
                        i += 2;
                    } else {
                        i += 1;
                        if i + 1 == toks.len() {
                            return Spot::TypeCondition;
                        }
                    }
                } else {
                    last_field = None;
                    if let Some(Tok::Name(_)) = toks.get(i + 1) {
                        i += 1;
                    }
                }
            }
            (Some(Frame::Selection { .. }), Tok::Punct('(')) => {
                last_arg = None;
                stack.push(Frame::Args { field: last_field.clone() });
            }
            (Some(Frame::Selection { .. }), Tok::Punct('@')) => {
                if let Some(Tok::Name(_)) = toks.get(i + 1) {
                    i += 1;
                }
                if toks.get(i + 1) == Some(&Tok::Punct('(')) {
                    stack.push(Frame::Ignore(')'));
                    i += 1;
                }
            }
            (Some(Frame::Selection { .. }), Tok::Punct('{')) => {
                let ty = last_field.take().map(|f| f.ty.named);
                stack.push(Frame::Selection { ty });
            }
            (Some(Frame::Selection { .. }), Tok::Punct('}')) => {
                stack.pop();
                last_field = None;
            }
            (Some(Frame::Args { field }), Tok::Name(n)) => {
                if toks.get(i + 1) == Some(&Tok::Punct(':')) {
                    last_arg = Some(n.clone());
                    i += 1;
                    let _ = field;
                }
            }
            (Some(Frame::Args { field }), Tok::Punct(c @ ('{' | '['))) => {
                let input = last_arg
                    .as_ref()
                    .and_then(|a| field.as_ref()?.args.iter().find(|x| &x.name == a))
                    .map(|a| a.ty.named.clone());
                stack.push(Frame::Value { input, close: if *c == '{' { '}' } else { ']' } });
            }
            (Some(Frame::Args { .. }), Tok::Punct(')')) => {
                stack.pop();
            }
            (Some(Frame::Value { input, .. }), Tok::Punct(c @ ('{' | '['))) => {
                // objeto anidado: el tipo de su campo no se sigue, alcanza con no romper
                let inner = if *c == '[' { input.clone() } else { None };
                stack.push(Frame::Value { input: inner, close: if *c == '{' { '}' } else { ']' } });
            }
            (Some(Frame::Value { close, .. }), Tok::Punct(c)) if c == close => {
                stack.pop();
            }
            (Some(Frame::Ignore(close)), Tok::Punct(c)) if c == close => {
                stack.pop();
            }
            (Some(Frame::Ignore(_)), Tok::Punct(c @ ('(' | '[' | '{'))) => {
                let close = match c {
                    '(' => ')',
                    '[' => ']',
                    _ => '}',
                };
                stack.push(Frame::Ignore(close));
            }
            _ => {}
        }
        i += 1;
    }
    let prev = toks.last();
    match stack.last() {
        None => {
            if pending_root.is_some() || matches!(prev, Some(Tok::Name(_))) {
                Spot::Nothing
            } else {
                Spot::Top
            }
        }
        Some(Frame::Selection { ty }) => match prev {
            Some(Tok::Punct(':')) => Spot::Fields(ty.clone()),
            Some(Tok::Spread) => Spot::Nothing,
            _ => Spot::Fields(ty.clone()),
        },
        Some(Frame::Args { field }) => match prev {
            Some(Tok::Punct(':')) => Spot::ArgValue(field.clone(), last_arg.unwrap_or_default()),
            _ => Spot::ArgName(field.clone()),
        },
        Some(Frame::Value { input, close: '}' }) => match prev {
            Some(Tok::Punct(':')) => Spot::Nothing,
            _ => Spot::InputField(input.clone()),
        },
        _ => Spot::Nothing,
    }
}

/// Sugerencias para el cursor en `offset` (bytes). Devuelve dónde empieza
/// la palabra que se está escribiendo y las opciones que la completan.
pub fn complete(schema: &GqlSchema, text: &str, offset: usize) -> (usize, Vec<Suggestion>) {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &text[..offset];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_name_char(*c))
        .last()
        .map(|(i, _)| i)
        .unwrap_or(offset);
    let prefix = &before[start..];
    // dentro de un comentario o de un texto no se sugiere nada
    let line = &before[before.rfind('\n').map(|i| i + 1).unwrap_or(0)..];
    if line.contains('#') || line.matches('"').count() % 2 == 1 {
        return (start, Vec::new());
    }
    let toks = tokenize(&before[..start]);
    let spot = find_spot(schema, &toks);
    let low = prefix.to_ascii_lowercase();
    let keep = |s: &str| s.to_ascii_lowercase().starts_with(&low);
    let mut out: Vec<Suggestion> = Vec::new();
    match spot {
        Spot::Top => {
            for k in ["query", "mutation", "subscription", "fragment"] {
                let available = match k {
                    "mutation" => schema.mutation.is_some(),
                    "subscription" => schema.subscription.is_some(),
                    _ => true,
                };
                if available && keep(k) {
                    out.push(Suggestion { label: k.into(), detail: String::new(), doc: String::new(), kind: SuggestionKind::Keyword });
                }
            }
        }
        Spot::Fields(Some(ty)) => {
            if let Some(t) = schema.types.get(&ty) {
                for f in &t.fields {
                    if keep(&f.name) {
                        out.push(Suggestion {
                            label: f.name.clone(),
                            detail: f.ty.display.clone(),
                            doc: if f.deprecated { format!("(Obsoleto) {}", f.description) } else { f.description.clone() },
                            kind: SuggestionKind::Field,
                        });
                    }
                }
                if prefix.is_empty() {
                    for p in &t.possible_types {
                        out.push(Suggestion {
                            label: format!("... on {p}"),
                            detail: "fragmento".into(),
                            doc: String::new(),
                            kind: SuggestionKind::Fragment,
                        });
                    }
                }
                if keep("__typename") && !prefix.is_empty() {
                    out.push(Suggestion { label: "__typename".into(), detail: "String!".into(), doc: String::new(), kind: SuggestionKind::Field });
                }
            }
        }
        Spot::ArgName(Some(f)) => {
            for a in &f.args {
                if keep(&a.name) {
                    out.push(Suggestion { label: a.name.clone(), detail: a.ty.display.clone(), doc: a.description.clone(), kind: SuggestionKind::Argument });
                }
            }
        }
        Spot::ArgValue(Some(f), arg) => {
            if let Some(a) = f.args.iter().find(|a| a.name == arg) {
                out.extend(values_of(schema, &a.ty.named, &keep));
            }
        }
        Spot::InputField(Some(ty)) => {
            if let Some(t) = schema.types.get(&ty) {
                for a in &t.input_fields {
                    if keep(&a.name) {
                        out.push(Suggestion { label: a.name.clone(), detail: a.ty.display.clone(), doc: a.description.clone(), kind: SuggestionKind::Argument });
                    }
                }
            }
        }
        Spot::TypeCondition => {
            let mut names: Vec<&String> = schema
                .types
                .values()
                .filter(|t| matches!(t.kind.as_str(), "OBJECT" | "INTERFACE" | "UNION") && !t.name.starts_with("__"))
                .map(|t| &t.name)
                .filter(|n| keep(n))
                .collect();
            names.sort();
            out.extend(names.into_iter().map(|n| Suggestion { label: n.clone(), detail: String::new(), doc: String::new(), kind: SuggestionKind::Value }));
        }
        _ => {}
    }
    (start, out)
}

fn values_of(schema: &GqlSchema, ty: &str, keep: &dyn Fn(&str) -> bool) -> Vec<Suggestion> {
    let v = |s: &str| Suggestion { label: s.to_string(), detail: ty.to_string(), doc: String::new(), kind: SuggestionKind::Value };
    if ty == "Boolean" {
        return ["true", "false"].into_iter().filter(|s| keep(s)).map(v).collect();
    }
    match schema.types.get(ty) {
        Some(t) if t.kind == "ENUM" => t.enum_values.iter().filter(|s| keep(s)).map(|s| v(s)).collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> GqlSchema {
        let json = r#"{"data":{"__schema":{
          "queryType":{"name":"Query"},"mutationType":{"name":"Mutation"},"subscriptionType":null,
          "types":[
            {"kind":"OBJECT","name":"Query","fields":[
              {"name":"user","args":[{"name":"id","type":{"kind":"NON_NULL","ofType":{"kind":"SCALAR","name":"ID"}}}],
               "type":{"kind":"OBJECT","name":"User"},"isDeprecated":false,"description":"Un usuario"},
              {"name":"users","args":[{"name":"role","type":{"kind":"ENUM","name":"Role"}},{"name":"filter","type":{"kind":"INPUT_OBJECT","name":"UserFilter"}}],
               "type":{"kind":"NON_NULL","ofType":{"kind":"LIST","ofType":{"kind":"NON_NULL","ofType":{"kind":"OBJECT","name":"User"}}}},"isDeprecated":false},
              {"name":"search","args":[],"type":{"kind":"UNION","name":"Result"},"isDeprecated":false}
            ]},
            {"kind":"OBJECT","name":"Mutation","fields":[{"name":"addUser","args":[],"type":{"kind":"OBJECT","name":"User"},"isDeprecated":false}]},
            {"kind":"OBJECT","name":"User","fields":[
              {"name":"id","args":[],"type":{"kind":"SCALAR","name":"ID"},"isDeprecated":false},
              {"name":"name","args":[],"type":{"kind":"SCALAR","name":"String"},"isDeprecated":false},
              {"name":"friends","args":[],"type":{"kind":"LIST","ofType":{"kind":"OBJECT","name":"User"}},"isDeprecated":false},
              {"name":"role","args":[],"type":{"kind":"ENUM","name":"Role"},"isDeprecated":false}
            ]},
            {"kind":"UNION","name":"Result","possibleTypes":[{"kind":"OBJECT","name":"User"}]},
            {"kind":"ENUM","name":"Role","enumValues":[{"name":"ADMIN"},{"name":"GUEST"}]},
            {"kind":"INPUT_OBJECT","name":"UserFilter","inputFields":[{"name":"nameContains","type":{"kind":"SCALAR","name":"String"}}]},
            {"kind":"SCALAR","name":"ID"},{"kind":"SCALAR","name":"String"}
          ]}}}"#;
        parse_introspection(json).unwrap()
    }

    fn labels(text: &str) -> Vec<String> {
        let s = schema();
        let at = text.find('|').unwrap();
        let t = text.replace('|', "");
        complete(&s, &t, at).1.into_iter().map(|x| x.label).collect()
    }

    #[test]
    fn lee_el_esquema() {
        let s = schema();
        assert_eq!(s.query.as_deref(), Some("Query"));
        let users = s.field("Query", "users").unwrap();
        assert_eq!(users.ty.display, "[User!]!");
        assert_eq!(users.ty.named, "User");
    }

    #[test]
    fn sugiere_campos_por_nivel() {
        assert_eq!(labels("{ u| }"), vec!["user", "users"]);
        assert_eq!(labels("query Q { user(id: 1) { n| } }"), vec!["name"]);
        assert_eq!(labels("{ users { friends { |"), vec!["id", "name", "friends", "role"]);
        assert_eq!(labels("{ yo: user(id: 2) { id } users { r| } }"), vec!["role"]);
        assert_eq!(labels("mutation { a| }"), vec!["addUser"]);
    }

    #[test]
    fn sugiere_argumentos_y_valores() {
        assert_eq!(labels("{ users(|) { id } }"), vec!["role", "filter"]);
        assert_eq!(labels("{ users(role: |) { id } }"), vec!["ADMIN", "GUEST"]);
        assert_eq!(labels("{ users(filter: { n| }) { id } }"), vec!["nameContains"]);
        assert_eq!(labels("{ users(role: ADMIN) { i| } }"), vec!["id"]);
    }

    #[test]
    fn sugiere_palabras_y_fragmentos() {
        assert_eq!(labels("|"), vec!["query", "mutation", "fragment"]);
        assert_eq!(labels("{ search { | } }"), vec!["... on User"]);
        assert_eq!(labels("{ search { ... on User { n| } } }"), vec!["name"]);
        assert_eq!(labels("fragment F on User { r| }"), vec!["role"]);
        assert!(labels("{ user(id: \"a|\") }").is_empty());
        assert!(labels("{ # u|").is_empty());
    }
}
