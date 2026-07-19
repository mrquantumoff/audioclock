//! Detection of foreign config that fights with Audioclock's settings.
//!
//! Audioclock never edits files it does not own. But a user (or their distro)
//! may already set `default.clock.rate` in another drop-in, and PipeWire merges
//! drop-ins by filename order — so a `90-*.conf` would silently win over our
//! `60-audioclock-*.conf`. Rather than fight that, we *report* it.
//!
//! This module is a deliberately shallow text scanner, not a SPA-JSON parser:
//! it looks for the config *keys* Audioclock manages appearing in files it does
//! not own. That is enough to warn "something else also sets this", which is the
//! only claim we make.

use crate::fragment::GENERATED_HEADER;
use std::path::{Path, PathBuf};

/// The config keys Audioclock manages, grouped by which surface they belong to.
/// If any of these appears in a foreign fragment, it may override us.
pub const MANAGED_KEYS: &[&str] = &[
    "default.clock.rate",
    "default.clock.allowed-rates",
    "default.clock.quantum",
    "default.clock.min-quantum",
    "default.clock.max-quantum",
    "clock.force-rate",
    "clock.force-quantum",
    "audio.format",
    "audio.rate",
    "audio.allowed-rates",
    "resample.quality",
];

/// One foreign file setting a key Audioclock also manages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// Absolute path of the foreign fragment.
    pub path: PathBuf,
    /// The managed key found inside it.
    pub key: String,
    /// 1-based line number where the key appears, for a helpful diagnostic.
    pub line: usize,
}

/// Directories, relative to a config root, that PipeWire/WirePlumber load
/// drop-ins from. Scanned recursively-shallow (one level of `.conf` files).
pub const SCANNED_DIRS: &[&str] = &[
    "pipewire/pipewire.conf.d",
    "pipewire/client.conf.d",
    "pipewire/pipewire-pulse.conf.d",
    "wireplumber/wireplumber.conf.d",
];

/// Whether a fragment's text marks it as Audioclock-generated. Owned files are
/// never reported as conflicts — overwriting them is the whole point.
fn is_owned(contents: &str) -> bool {
    contents.lines().any(|line| line.trim() == GENERATED_HEADER)
}

/// Scan a single fragment's text for managed keys. A key "appears" when it is
/// the left-hand side of an assignment (ignoring comments and matches inside
/// string values), approximated by: first non-whitespace token on the line is
/// the key and is followed by `=`.
fn keys_in(contents: &str) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    for (idx, raw) in contents.lines().enumerate() {
        let line = raw.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        for key in MANAGED_KEYS {
            // Match `key` at the start followed by whitespace or `=`, so
            // `audio.rate` does not match `audio.rate-something`.
            if let Some(rest) = line.strip_prefix(key) {
                let next = rest.trim_start();
                if next.starts_with('=') {
                    found.push(((*key).to_owned(), idx + 1));
                }
            }
        }
    }
    found
}

/// Scan one directory (non-recursively) for foreign `.conf` fragments touching
/// managed keys. Missing directories yield no conflicts.
fn scan_dir(dir: &Path) -> Vec<Conflict> {
    let mut conflicts = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return conflicts;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("conf") {
            continue;
        }
        let Ok(contents) = std::fs::read_to_string(&path) else {
            continue;
        };
        if is_owned(&contents) {
            continue;
        }
        for (key, line) in keys_in(&contents) {
            conflicts.push(Conflict {
                path: path.clone(),
                key,
                line,
            });
        }
    }
    conflicts.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    conflicts
}

/// Scan every [`SCANNED_DIRS`] entry under `config_root` (e.g. `~/.config`) for
/// foreign fragments that set keys Audioclock manages.
pub fn scan(config_root: &Path) -> Vec<Conflict> {
    SCANNED_DIRS
        .iter()
        .flat_map(|rel| scan_dir(&config_root.join(rel)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn ignores_our_own_generated_files() {
        let contents = format!("{GENERATED_HEADER}\ndefault.clock.rate = 96000\n");
        assert!(
            keys_in(&contents)
                .iter()
                .any(|(k, _)| k == "default.clock.rate")
        );
        assert!(is_owned(&contents));
    }

    #[test]
    fn detects_managed_key_in_foreign_file() {
        let root = std::env::temp_dir().join(format!("audioclock-conflict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let file = root.join("pipewire/pipewire.conf.d/90-user.conf");
        write(
            &file,
            "context.properties = {\n    default.clock.rate = 44100\n}\n",
        );

        let conflicts = scan(&root);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].key, "default.clock.rate");
        assert_eq!(conflicts[0].line, 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn does_not_match_key_prefix() {
        let found = keys_in("audio.rate-thing = 5\n");
        assert!(found.is_empty());
    }

    #[test]
    fn ignores_commented_lines() {
        let found = keys_in("# default.clock.rate = 48000\n");
        assert!(found.is_empty());
    }
}
