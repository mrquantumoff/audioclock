//! Installed version and GitHub release checking for the About view.

use serde::Deserialize;
use std::cmp::Ordering;
use std::process::Command;
use std::time::Duration;

/// Version compiled into this binary from `Cargo.toml`.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Upstream source repository.
pub const REPO_URL: &str = "https://github.com/mrquantumoff/audioclock";

/// Upstream GitHub releases page.
pub const RELEASES_URL: &str = "https://github.com/mrquantumoff/audioclock/releases";

const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/mrquantumoff/audioclock/releases/latest";

/// Subset of the GitHub Releases API payload we display.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LatestRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
}

/// UI state of the latest-release check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ReleaseStatus {
    #[default]
    Idle,
    Checking,
    Checked(LatestRelease),
    NoReleases,
    Error(String),
}

/// Comparison between [`CURRENT_VERSION`] and a fetched release tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionComparison {
    UpToDate,
    UpdateAvailable,
    AheadOfRelease,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedVersion<'a> {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<&'a str>,
}

fn parse_version(raw: &str) -> Option<ParsedVersion<'_>> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    let without_build = stripped.split('+').next()?;
    let (core, prerelease) = match without_build.split_once('-') {
        Some((core, pre)) => (core, (!pre.is_empty()).then_some(pre)),
        None => (without_build, None),
    };

    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }

    Some(ParsedVersion {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Compare the running version against a GitHub release tag (e.g. `"v0.4.0"`).
pub fn compare_versions(current: &str, latest_tag: &str) -> VersionComparison {
    let (Some(cur), Some(lat)) = (parse_version(current), parse_version(latest_tag)) else {
        return VersionComparison::Unknown;
    };

    let ord = (cur.major, cur.minor, cur.patch)
        .cmp(&(lat.major, lat.minor, lat.patch))
        .then_with(|| match (cur.prerelease, lat.prerelease) {
            (None, None) => Ordering::Equal,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a), Some(b)) => a.cmp(b),
        });

    match ord {
        Ordering::Less => VersionComparison::UpdateAvailable,
        Ordering::Equal => VersionComparison::UpToDate,
        Ordering::Greater => VersionComparison::AheadOfRelease,
    }
}

/// Format an ISO-8601 timestamp (e.g. `"2026-12-13T10:00:00Z"`) as `YYYY-MM-DD`.
pub fn format_release_date(published_at: &str) -> &str {
    let trimmed = published_at.trim();
    trimmed.split('T').next().unwrap_or(trimmed)
}

/// Query GitHub for the latest published release. Returns `Ok(None)` when the
/// repository has no published releases yet (HTTP 404).
pub fn fetch_latest_release() -> Result<Option<LatestRelease>, String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .build();
    let agent: ureq::Agent = config.into();
    let user_agent = format!("audioclock/{CURRENT_VERSION}");

    let response = agent
        .get(LATEST_RELEASE_API)
        .header("User-Agent", &user_agent)
        .header("Accept", "application/vnd.github+json")
        .call();

    match response {
        Ok(mut resp) => {
            let mut release = resp
                .body_mut()
                .read_json::<LatestRelease>()
                .map_err(|e| format!("Failed to parse GitHub release response: {e}"))?;
            if !release
                .html_url
                .starts_with("https://github.com/mrquantumoff/")
            {
                release.html_url = RELEASES_URL.to_owned();
            }
            Ok(Some(release))
        }
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(err) => Err(format!("Could not check GitHub releases: {err}")),
    }
}

/// Open an `https://` URL in the user's default browser without blocking or
/// leaving zombie child processes behind.
pub fn open_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Refusing to open non-HTTPS URL".to_owned());
    }
    let mut child = Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map_err(|e| format!("Could not launch browser: {e}"))?;
    let _ = std::thread::Builder::new()
        .name("audioclock-xdg-open-reap".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_including_prereleases() {
        assert_eq!(
            compare_versions("0.3.0", "v0.3.0"),
            VersionComparison::UpToDate
        );
        assert_eq!(
            compare_versions("0.3.0", "v0.3.1"),
            VersionComparison::UpdateAvailable
        );
        assert_eq!(
            compare_versions("0.3.0", "v0.4.0"),
            VersionComparison::UpdateAvailable
        );
        assert_eq!(
            compare_versions("0.4.0", "v0.3.0"),
            VersionComparison::AheadOfRelease
        );
        assert_eq!(
            compare_versions("0.3.0-beta.1", "v0.3.0"),
            VersionComparison::UpdateAvailable
        );
        assert_eq!(
            compare_versions("0.3.0", "not-a-version"),
            VersionComparison::Unknown
        );
    }

    #[test]
    fn formats_iso_release_dates() {
        assert_eq!(format_release_date("2026-12-13T11:13:10Z"), "2026-12-13");
        assert_eq!(format_release_date("  2026-07-19  "), "2026-07-19");
    }

    #[test]
    fn rejects_non_https_urls() {
        assert!(open_url("http://example.com").is_err());
        assert!(open_url("file:///etc/passwd").is_err());
    }
}
