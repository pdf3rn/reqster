//! New version notice: checks the latest release on GitHub.

use serde_json::Value;

/// API address with the project's latest release.
pub const LATEST_RELEASE_API: &str = "https://api.github.com/repos/pdf3rn/reqster/releases/latest";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Without the leading `v`, for example `0.2.0`.
    pub version: String,
    /// Release page, to download it.
    pub url: String,
}

/// Reads the `releases/latest` response. Ignores drafts and prereleases.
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

/// Numbers of a `1.2.3` version; a version with a suffix (`1.2.3-beta`)
/// ranks below the same version without one.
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

/// Whether `latest` is newer than `current`.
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
    fn compare_versions() {
        assert!(is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("0.1.0", "v0.1.1"));
        assert!(is_newer("0.9.9", "1.0"));
        assert!(is_newer("1.0.0-beta", "1.0.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.1.9"));
        assert!(!is_newer("1.0.0", "1.0.0-rc1"));
        assert!(!is_newer("0.1.0", "garbage"));
    }

    #[test]
    fn reads_the_release() {
        let r = parse_release(r#"{"tag_name":"v0.2.0","html_url":"https://github.com/pdf3rn/reqster/releases/tag/v0.2.0","draft":false,"prerelease":false}"#).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert!(parse_release(r#"{"tag_name":"v0.3.0","html_url":"https://github.com/x","prerelease":true}"#).is_none());
        assert!(parse_release(r#"{"tag_name":"v0.3.0","html_url":"https://other.com/x"}"#).is_none());
    }
}
