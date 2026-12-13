//! Loading and saving the persisted [`AppState`] as `config.toml`.
//!
//! The path is resolved with `directories` so it follows the XDG base-dir spec:
//! `~/.config/audioclock/config.toml`. A missing file is not an error — it
//! means "first run", and we return [`AppState::default`].

use crate::model::AppState;
use directories::ProjectDirs;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("could not determine a config directory for the current user")]
    NoConfigDir,
    #[error("reading {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("writing {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("parsing {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("serializing config: {0}")]
    Serialize(#[from] toml::ser::Error),
}

/// The reverse-DNS identifier used for all XDG paths.
const QUALIFIER: &str = "dev";
const ORGANIZATION: &str = "mrquantumoff";
const APPLICATION: &str = "audioclock";

/// `~/.config/audioclock/` (or the platform equivalent).
pub fn config_dir() -> Result<PathBuf, StoreError> {
    ProjectDirs::from(QUALIFIER, ORGANIZATION, APPLICATION)
        .map(|dirs| dirs.config_dir().to_path_buf())
        .ok_or(StoreError::NoConfigDir)
}

/// `~/.config/audioclock/config.toml`.
pub fn config_path() -> Result<PathBuf, StoreError> {
    Ok(config_dir()?.join("config.toml"))
}

/// Load persisted state, or [`AppState::default`] if no file exists yet.
pub fn load() -> Result<AppState, StoreError> {
    let path = config_path()?;
    load_from(&path)
}

/// Load state from an explicit path. Testable without touching `$HOME`.
pub fn load_from(path: &std::path::Path) -> Result<AppState, StoreError> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|source| StoreError::Parse {
            path: path.to_path_buf(),
            source,
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(AppState::default()),
        Err(source) => Err(StoreError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Persist state to `config.toml`, creating the directory if needed.
pub fn save(state: &AppState) -> Result<(), StoreError> {
    let path = config_path()?;
    save_to(&path, state)
}

/// Persist state to an explicit path atomically (write temp + rename).
/// Testable without touching `$HOME`.
pub fn save_to(path: &std::path::Path, state: &AppState) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| StoreError::Write {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let text = toml::to_string_pretty(state)?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).map_err(|source| StoreError::Write {
        path: tmp.clone(),
        source,
    })?;
    std::fs::rename(&tmp, path).map_err(|source| StoreError::Write {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ClockSettings, ResampleSettings};
    use pretty_assertions::assert_eq;

    #[test]
    fn missing_file_loads_default() {
        let path = std::env::temp_dir().join("audioclock-does-not-exist-xyz.toml");
        let _ = std::fs::remove_file(&path);
        assert_eq!(load_from(&path).unwrap(), AppState::default());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = std::env::temp_dir().join(format!("audioclock-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let state = AppState {
            clock: ClockSettings {
                force_rate: Some(96_000),
                ..ClockSettings::default()
            },
            resample: ResampleSettings { quality: 12 },
            ..AppState::default()
        };
        save_to(&path, &state).unwrap();
        assert_eq!(load_from(&path).unwrap(), state);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
