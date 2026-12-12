//! Aviso de versión nueva: consulta la última publicación en GitHub.

use serde_json::Value;

/// Dirección de la API con la última publicación del proyecto.
pub const LATEST_RELEASE_API: &str = "https://api.github.com/repos/pdf3rn/reqster/releases/latest";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Sin la `v` del principio, por ejemplo `0.2.0`.
    pub version: String,
    /// Página de la publicación, para descargarla.
    pub url: String,
}

/// Lee la respuesta de `releases/latest`. Ignora borradores y prepublicaciones.
pub fn parse_release(text: &str) -> Option<Release> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("draft").and_then(|d| d.as_bool()) == Some(true)
        || v.get("prerelease").and_then(|d| d.as_bool()) == Some(true)
    {
        return None;
    }
    let tag = v.get("tag_name")?.as_str()?;
    let url = v.get("html_url")?.as_str()?;
    if !url.starts_with("https://github.com/") {
        return None;
    }
    Some(Release { version: tag.trim_start_matches(['v', 'V']).to_string(), url: url.to_string() })
}

/// Números de una versión `1.2.3`; una versión con sufijo (`1.2.3-beta`)
/// queda por debajo de la misma sin sufijo.
fn parts(v: &str) -> Option<(Vec<u64>, bool)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match v.split_once(['-', '+']) {
        Some((c, rest)) => (c, !rest.is_empty() && v.as_bytes()[c.len()] == b'-'),
        None => (v, false),
    };
    let nums: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
    let mut nums = nums?;
    while nums.len() < 3 {
        nums.push(0);
    }
    Some((nums, pre))
}

/// Si `latest` es posterior a `current`.
pub fn is_newer(current: &str, latest: &str) -> bool {
    match (parts(current), parts(latest)) {
        (Some((a, a_pre)), Some((b, b_pre))) => b > a || (b == a && a_pre && !b_pre),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compara_versiones() {
        assert!(is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("0.1.0", "v0.1.1"));
        assert!(is_newer("0.9.9", "1.0"));
        assert!(is_newer("1.0.0-beta", "1.0.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.1.9"));
        assert!(!is_newer("1.0.0", "1.0.0-rc1"));
        assert!(!is_newer("0.1.0", "basura"));
    }

    #[test]
    fn lee_la_publicacion() {
        let r = parse_release(r#"{"tag_name":"v0.2.0","html_url":"https://github.com/pdf3rn/reqster/releases/tag/v0.2.0","draft":false,"prerelease":false}"#).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert!(parse_release(r#"{"tag_name":"v0.3.0","html_url":"https://github.com/x","prerelease":true}"#).is_none());
        assert!(parse_release(r#"{"tag_name":"v0.3.0","html_url":"https://otro.com/x"}"#).is_none());
    }
}
