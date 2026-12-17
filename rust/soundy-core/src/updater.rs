//! Shared release version comparison & GitHub Releases JSON parsing
//! used by both `soundy-desktop` and `soundy-android` for in-app updates.

use serde::{Deserialize, Serialize};

use crate::{CoreError, Result};

pub const GITHUB_LATEST_API: &str =
    "https://api.github.com/repos/vyasvihaanv-cyber/soundy/releases/latest";
pub const GITHUB_RELEASES_WEB: &str =
    "https://github.com/vyasvihaanv-cyber/soundy/releases/latest";
pub const DESKTOP_ASSET_NAME: &str = "soundy-desktop.exe";
pub const ANDROID_ASSET_NAME: &str = "soundy-mixer.apk";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub html_url: String,
    pub notes: String,
    pub desktop_url: Option<String>,
    pub desktop_bytes: u64,
    pub android_url: Option<String>,
    pub android_bytes: u64,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

/// Parses `"v0.5.1"`, `"0.5.1"`, or `"0.5.1-rc1"` into `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?.trim();
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// Returns `true` if `latest` represents a strictly higher semver than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Parses the JSON body returned by `GET /repos/{owner}/{repo}/releases/latest`.
pub fn parse_github_release(current_version: &str, json_body: &str) -> Result<UpdateCheck> {
    let rel: GhRelease = serde_json::from_str(json_body)?;
    if rel.draft {
        return Err(CoreError::Import("Latest release is marked draft".into()));
    }
    let latest_clean = rel.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    let current_clean = current_version.trim().trim_start_matches(['v', 'V']).to_string();

    let mut desktop_url = None;
    let mut desktop_bytes = 0u64;
    let mut android_url = None;
    let mut android_bytes = 0u64;

    for asset in rel.assets {
        if asset.name.eq_ignore_ascii_case(DESKTOP_ASSET_NAME) {
            desktop_url = Some(asset.browser_download_url);
            desktop_bytes = asset.size;
        } else if asset.name.eq_ignore_ascii_case(ANDROID_ASSET_NAME) {
            android_url = Some(asset.browser_download_url);
            android_bytes = asset.size;
        }
    }

    let update_available = !rel.prerelease && is_newer_version(&current_clean, &latest_clean);
    let html_url = if rel.html_url.trim().is_empty() {
        GITHUB_RELEASES_WEB.to_string()
    } else {
        rel.html_url
    };

    Ok(UpdateCheck {
        current_version: current_clean,
        latest_version: latest_clean,
        update_available,
        html_url,
        notes: rel.body,
        desktop_url,
        desktop_bytes,
        android_url,
        android_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_tags_cleanly() {
        assert!(is_newer_version("0.5.1", "v0.5.2"));
        assert!(is_newer_version("v0.5.1", "0.6.0"));
        assert!(is_newer_version("0.5.1", "1.0.0"));
        assert!(!is_newer_version("0.5.1", "v0.5.1"));
        assert!(!is_newer_version("0.5.1", "0.5.0"));
        assert!(!is_newer_version("0.5.2", "0.5.1-beta"));
    }

    #[test]
    fn parses_github_release_assets() {
        let body = r#"{
            "tag_name": "v0.6.0",
            "html_url": "https://github.com/vyasvihaanv-cyber/soundy/releases/tag/v0.6.0",
            "body": "- Self updater added",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "soundy-desktop.exe",
                    "browser_download_url": "https://example.com/soundy-desktop.exe",
                    "size": 15000000
                },
                {
                    "name": "soundy-mixer.apk",
                    "browser_download_url": "https://example.com/soundy-mixer.apk",
                    "size": 6200000
                }
            ]
        }"#;

        let check = parse_github_release("0.5.1", body).unwrap();
        assert!(check.update_available);
        assert_eq!(check.current_version, "0.5.1");
        assert_eq!(check.latest_version, "0.6.0");
        assert_eq!(
            check.desktop_url.as_deref(),
            Some("https://example.com/soundy-desktop.exe")
        );
        assert_eq!(check.desktop_bytes, 15_000_000);
        assert_eq!(
            check.android_url.as_deref(),
            Some("https://example.com/soundy-mixer.apk")
        );
        assert_eq!(check.android_bytes, 6_200_000);
    }
}
