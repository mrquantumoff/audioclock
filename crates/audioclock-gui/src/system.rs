//! Side-effecting host operations: writing config fragments (with backups),
//! restarting the user audio services, scanning for conflicts, and reading the
//! *actual* hardware format out of ALSA's procfs.
//!
//! Everything the app does to the filesystem or to systemd lives here so the
//! rest of the GUI stays declarative. All writes stay inside Audioclock-owned
//! paths (see `README`), and every overwrite is backed up first.

use audioclock_core::conflict::{self, Conflict};
use audioclock_core::fragment::{self, ALL_OWNED_PATHS};
use audioclock_core::model::{AppState, SampleFormat};
use audioclock_core::store;
use directories::{BaseDirs, ProjectDirs};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SystemError {
    #[error("no home/config directory for the current user")]
    NoConfigDir,
    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("saving config: {0}")]
    Store(#[from] store::StoreError),
    #[error("restarting services: {0}")]
    ServiceRestart(String),
}

fn io_err<'p>(
    action: &'static str,
    path: &'p Path,
) -> impl FnOnce(std::io::Error) -> SystemError + 'p {
    move |source| SystemError::Io {
        action,
        path: path.to_path_buf(),
        source,
    }
}

/// `~/.config` (the root the fragment relative paths are joined onto).
pub fn config_root() -> Result<PathBuf, SystemError> {
    BaseDirs::new()
        .map(|dirs| dirs.config_dir().to_path_buf())
        .ok_or(SystemError::NoConfigDir)
}

/// `~/.local/state/audioclock/backups` (or a data-dir fallback).
pub fn backups_root() -> Result<PathBuf, SystemError> {
    let dirs =
        ProjectDirs::from("dev", "mrquantumoff", "audioclock").ok_or(SystemError::NoConfigDir)?;
    let base = dirs
        .state_dir()
        .unwrap_or_else(|| dirs.data_local_dir())
        .to_path_buf();
    Ok(base.join("backups"))
}

/// The result of a persist operation, for reporting back to the user.
#[derive(Debug, Clone, Default)]
pub struct PersistOutcome {
    /// Owned fragment files (absolute paths) written this time.
    pub written: Vec<PathBuf>,
    /// Owned fragment files removed because their feature is now unused.
    pub removed: Vec<PathBuf>,
    /// The backup directory created, if any existing file was overwritten.
    pub backup_dir: Option<PathBuf>,
}

/// A monotonic-ish backup directory name. Seconds since the epoch is plenty to
/// keep successive persists apart and reads naturally in `ls`.
fn backup_stamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Regenerate every owned fragment from `state`, backing up anything we replace,
/// deleting owned files whose feature is now off, and saving `config.toml`.
///
/// This is the single "write it all to disk" entry point; it is idempotent —
/// running it twice with the same state produces the same files.
pub fn apply_persistent(state: &AppState) -> Result<PersistOutcome, SystemError> {
    let root = config_root()?;
    let fragments = fragment::all_fragments(state);
    let wanted: std::collections::BTreeSet<&str> =
        fragments.iter().map(|f| f.relative_path).collect();

    let mut outcome = PersistOutcome::default();
    let backup_dir = backups_root()?.join(backup_stamp().to_string());

    // Back up then write each wanted fragment.
    for frag in &fragments {
        let dest = root.join(frag.relative_path);
        if dest.exists() {
            back_up(&dest, frag.relative_path, &backup_dir, &mut outcome)?;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(io_err("creating", parent))?;
        }
        std::fs::write(&dest, &frag.contents).map_err(io_err("writing", &dest))?;
        outcome.written.push(dest);
    }

    // Remove owned files that are no longer wanted (e.g. all device rules gone),
    // backing them up first so a removal is never silently destructive.
    for rel in ALL_OWNED_PATHS {
        if wanted.contains(rel) {
            continue;
        }
        let path = root.join(rel);
        if path.exists() {
            back_up(&path, rel, &backup_dir, &mut outcome)?;
            std::fs::remove_file(&path).map_err(io_err("removing", &path))?;
            outcome.removed.push(path);
        }
    }

    store::save(state)?;
    Ok(outcome)
}

/// Copy `src` into the backup dir under its relative path, recording the dir.
fn back_up(
    src: &Path,
    rel: &str,
    backup_dir: &Path,
    outcome: &mut PersistOutcome,
) -> Result<(), SystemError> {
    let dest = backup_dir.join(rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(io_err("creating", parent))?;
    }
    std::fs::copy(src, &dest).map_err(io_err("backing up", src))?;
    outcome.backup_dir = Some(backup_dir.to_path_buf());
    Ok(())
}

/// Restart the user PipeWire/WirePlumber stack so freshly-written fragments take
/// effect. Uses `systemctl --user`; a non-zero exit is surfaced verbatim.
pub fn restart_services() -> Result<(), SystemError> {
    let output = std::process::Command::new("systemctl")
        .args([
            "--user",
            "restart",
            "wireplumber.service",
            "pipewire.service",
            "pipewire-pulse.service",
        ])
        .output()
        .map_err(|e| SystemError::ServiceRestart(format!("could not run systemctl: {e}")))?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(SystemError::ServiceRestart(stderr.trim().to_owned()))
    }
}

/// Scan the user's config for foreign fragments that fight Audioclock's keys.
pub fn scan_conflicts() -> Result<Vec<Conflict>, SystemError> {
    Ok(conflict::scan(&config_root()?))
}

/// List existing backup directories, newest first.
pub fn list_backups() -> Result<Vec<PathBuf>, SystemError> {
    let root = backups_root()?;
    let mut dirs: Vec<PathBuf> = match std::fs::read_dir(&root) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(source) => return Err(io_err("reading", &root)(source)),
    };
    // Directory names are epoch seconds, so lexical-desc == newest-first.
    dirs.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    Ok(dirs)
}

/// The live hardware state of one ALSA device, read from procfs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlsaState {
    pub rate: Option<u32>,
    pub format: Option<SampleFormat>,
}

impl AlsaState {
    pub fn is_open(&self) -> bool {
        self.rate.is_some() || self.format.is_some()
    }
}

/// Read the actual rate/format a card is currently running at, by finding an
/// open PCM substream under `/proc/asound/card<N>`.
///
/// `hw_params` reads `closed` when nothing holds the device open, in which case
/// this returns an empty [`AlsaState`] — the graph rate still tells the user
/// what *will* be used. When a stream is active, this is ground truth: it
/// proves whether a forced format/rate actually took hold.
pub fn read_alsa_state(card: u32) -> AlsaState {
    let card_dir = PathBuf::from(format!("/proc/asound/card{card}"));
    let Ok(entries) = std::fs::read_dir(&card_dir) else {
        return AlsaState::default();
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // Playback and capture substreams: pcm0p, pcm1c, ...
        if !name.starts_with("pcm") {
            continue;
        }
        let hw_params = entry.path().join("sub0/hw_params");
        let Ok(contents) = std::fs::read_to_string(&hw_params) else {
            continue;
        };
        if let Some(state) = parse_hw_params(&contents) {
            return state;
        }
    }
    AlsaState::default()
}

/// Parse a `hw_params` file body. Returns `None` when the device is closed.
fn parse_hw_params(contents: &str) -> Option<AlsaState> {
    if contents.trim() == "closed" {
        return None;
    }
    let mut state = AlsaState::default();
    for line in contents.lines() {
        let (key, value) = line.split_once(':')?;
        let value = value.trim();
        match key.trim() {
            "rate" => {
                // e.g. "48000 (48000/1)"
                state.rate = value.split_whitespace().next().and_then(|v| v.parse().ok());
            }
            "format" => state.format = Some(SampleFormat::parse(value)),
            _ => {}
        }
    }
    state.is_open().then_some(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_device_yields_none() {
        assert_eq!(parse_hw_params("closed\n"), None);
    }

    #[test]
    fn parses_open_device() {
        let body = "access: RW_INTERLEAVED\nformat: S32_LE\nrate: 96000 (96000/1)\nchannels: 2\n";
        let state = parse_hw_params(body).expect("open");
        assert_eq!(state.rate, Some(96_000));
        assert_eq!(state.format, Some(SampleFormat::S32LE));
    }
}
