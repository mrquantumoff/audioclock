//! Real-time filesystem watcher for Audioclock's config and PipeWire/WirePlumber
//! drop-in directories.
//!
//! Uses `notify` to watch `~/.config/audioclock` (for `config.toml` edits),
//! `~/.config/pipewire` and `~/.config/wireplumber` (for foreign conflicts or
//! drop-in changes), and the backups directory. Parent directories are watched
//! non-recursively so directories created *after* startup are picked up too.
//! Bursts of filesystem events (such as atomic save-via-rename) are debounced
//! into a single event.

use crate::system;
use audioclock_core::store;
use cosmic::iced::futures::SinkExt;
use cosmic::iced::{self, Subscription};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// High-level change notifications sent into the GUI's `update` loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatcherEvent {
    /// `~/.config/audioclock/config.toml` (or its directory) changed on disk.
    ConfigChanged,
    /// A PipeWire/WirePlumber drop-in or backup directory changed on disk.
    DiagnosticsChanged,
}

/// Debounce window for coalescing bursts of write/rename events.
const DEBOUNCE: Duration = Duration::from_millis(150);
/// Maximum wait before flushing continuous event bursts so debounce cannot starve.
const MAX_DEBOUNCE_WAIT: Duration = Duration::from_secs(1);

/// Build a subscription that streams [`WatcherEvent`]s as watched paths change.
pub fn subscription() -> Subscription<WatcherEvent> {
    Subscription::run(watch_worker)
}

/// Paths we want to observe, resolved once from XDG dirs.
#[derive(Debug, Clone)]
struct WatchTargets {
    config_root: PathBuf,
    audioclock_dir: PathBuf,
    config_file: PathBuf,
    dropin_roots: Vec<PathBuf>,
    backups_root: PathBuf,
}

impl WatchTargets {
    fn resolve() -> Option<Self> {
        let config_root = system::config_root().ok()?;
        let audioclock_dir = store::config_dir().ok()?;
        let config_file = store::config_path().ok()?;
        let backups_root = system::backups_root().ok()?;
        let dropin_roots = vec![
            config_root.join("pipewire"),
            config_root.join("wireplumber"),
        ];
        Some(Self {
            config_root,
            audioclock_dir,
            config_file,
            dropin_roots,
            backups_root,
        })
    }
}

/// Register watches on every target directory that currently exists, plus
/// non-recursive watches on parent directories so later directory creation is
/// noticed and attached. Stale entries whose paths were deleted are pruned so
/// recreated directories get re-watched.
fn attach_watches(
    watcher: &mut dyn Watcher,
    targets: &WatchTargets,
    watched: &mut HashSet<(PathBuf, bool)>,
) {
    watched.retain(|(path, _)| path.exists());

    let mut try_watch = |path: &Path, recursive: bool| {
        if !path.exists() {
            return;
        }
        let key = (path.to_path_buf(), recursive);
        if watched.contains(&key) {
            return;
        }
        let mode = if recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        match watcher.watch(path, mode) {
            Ok(()) => {
                watched.insert(key);
            }
            Err(err) => {
                tracing::debug!("could not watch {}: {err}", path.display());
            }
        }
    };

    // Parent dir (non-recursive) catches creation of audioclock/, pipewire/, wireplumber/.
    try_watch(&targets.config_root, false);
    try_watch(&targets.audioclock_dir, false);
    for root in &targets.dropin_roots {
        try_watch(root, true);
    }
    if let Some(parent) = targets.backups_root.parent() {
        try_watch(parent, false);
    }
    try_watch(&targets.backups_root, false);
}

/// Pure classifier mapping a notify event's paths to `(config_changed, diagnostics_changed)`.
fn classify_paths(
    paths: &[PathBuf],
    config_file: &Path,
    audioclock_dir: &Path,
    dropin_roots: &[PathBuf],
    backups_root: &Path,
) -> (bool, bool) {
    let mut config_changed = false;
    let mut diagnostics_changed = false;

    for path in paths {
        if path == config_file
            || path == audioclock_dir
            || path.parent() == Some(audioclock_dir)
                && path.file_name().is_some_and(|n| {
                    let s = n.to_string_lossy();
                    s == "config.toml" || s.starts_with("config.toml")
                })
        {
            config_changed = true;
        }
        if dropin_roots.iter().any(|root| path.starts_with(root)) || path.starts_with(backups_root)
        {
            diagnostics_changed = true;
        }
    }

    (config_changed, diagnostics_changed)
}

/// Ignore pure read/access events so opening a file never triggers a reload.
fn is_mutating_event(kind: &EventKind) -> bool {
    !matches!(kind, EventKind::Access(_))
}

fn watch_worker() -> impl iced::futures::Stream<Item = WatcherEvent> {
    iced::stream::channel(
        32,
        |mut output: iced::futures::channel::mpsc::Sender<WatcherEvent>| async move {
            let Some(targets) = WatchTargets::resolve() else {
                tracing::warn!("could not resolve XDG config dirs; real-time watcher disabled");
                std::future::pending::<()>().await;
                return;
            };

            let (bridge_tx, mut bridge_rx) =
                iced::futures::channel::mpsc::unbounded::<WatcherEvent>();

            let thread = std::thread::Builder::new()
                .name("audioclock-watcher".to_owned())
                .spawn(move || run_watcher_thread(targets, bridge_tx));

            if let Err(err) = thread {
                tracing::warn!("could not spawn config watcher thread: {err}");
                std::future::pending::<()>().await;
                return;
            }

            use cosmic::iced::futures::StreamExt;
            while let Some(event) = bridge_rx.next().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
        },
    )
}

fn run_watcher_thread(
    targets: WatchTargets,
    out: iced::futures::channel::mpsc::UnboundedSender<WatcherEvent>,
) {
    let (raw_tx, raw_rx) = mpsc::channel::<notify::Result<Event>>();
    let Ok(mut watcher) = notify::recommended_watcher(move |res| {
        let _ = raw_tx.send(res);
    }) else {
        tracing::warn!("could not create filesystem watcher");
        return;
    };

    let mut watched = HashSet::new();
    attach_watches(&mut watcher, &targets, &mut watched);

    let mut pending_config = false;
    let mut pending_diag = false;
    let mut deadline: Option<Instant> = None;
    let mut max_deadline: Option<Instant> = None;

    loop {
        if out.is_closed() {
            break;
        }

        let effective_deadline = match (deadline, max_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };

        let recv = match effective_deadline {
            Some(until) => {
                let wait = until.saturating_duration_since(Instant::now());
                raw_rx.recv_timeout(wait)
            }
            None => raw_rx
                .recv_timeout(Duration::from_secs(2))
                .map_err(|_| mpsc::RecvTimeoutError::Timeout),
        };

        match recv {
            Ok(Ok(event)) => {
                if !is_mutating_event(&event.kind) {
                    continue;
                }
                // Re-attach watches in case a target directory was deleted or created.
                if matches!(event.kind, EventKind::Create(_) | EventKind::Remove(_)) {
                    attach_watches(&mut watcher, &targets, &mut watched);
                }
                let (cfg, diag) = classify_paths(
                    &event.paths,
                    &targets.config_file,
                    &targets.audioclock_dir,
                    &targets.dropin_roots,
                    &targets.backups_root,
                );
                if cfg || diag {
                    let now = Instant::now();
                    pending_config |= cfg;
                    pending_diag |= diag;
                    deadline = Some(now + DEBOUNCE);
                    if max_deadline.is_none() {
                        max_deadline = Some(now + MAX_DEBOUNCE_WAIT);
                    }
                }
            }
            Ok(Err(err)) => {
                tracing::debug!("watcher error: {err}");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(until) = effective_deadline
                    && Instant::now() >= until
                {
                    if pending_config && out.unbounded_send(WatcherEvent::ConfigChanged).is_err() {
                        break;
                    }
                    if pending_diag
                        && out
                            .unbounded_send(WatcherEvent::DiagnosticsChanged)
                            .is_err()
                    {
                        break;
                    }
                    pending_config = false;
                    pending_diag = false;
                    deadline = None;
                    max_deadline = None;
                } else if effective_deadline.is_none() {
                    // Periodically re-check in case previously missing dirs now exist.
                    attach_watches(&mut watcher, &targets, &mut watched);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_config_and_dropin_events() {
        let cfg_dir = PathBuf::from("/home/u/.config/audioclock");
        let cfg_file = cfg_dir.join("config.toml");
        let dropins = vec![
            PathBuf::from("/home/u/.config/pipewire"),
            PathBuf::from("/home/u/.config/wireplumber"),
        ];
        let backups = PathBuf::from("/home/u/.local/state/audioclock/backups");

        assert_eq!(
            classify_paths(
                std::slice::from_ref(&cfg_file),
                &cfg_file,
                &cfg_dir,
                &dropins,
                &backups,
            ),
            (true, false)
        );
        assert_eq!(
            classify_paths(
                &[PathBuf::from(
                    "/home/u/.config/pipewire/pipewire.conf.d/90-custom.conf"
                )],
                &cfg_file,
                &cfg_dir,
                &dropins,
                &backups,
            ),
            (false, true)
        );
        assert_eq!(
            classify_paths(
                &[PathBuf::from("/home/u/.local/state/audioclock/backups/123")],
                &cfg_file,
                &cfg_dir,
                &dropins,
                &backups,
            ),
            (false, true)
        );
        assert_eq!(
            classify_paths(
                &[PathBuf::from("/home/u/.config/unrelated/foo.conf")],
                &cfg_file,
                &cfg_dir,
                &dropins,
                &backups,
            ),
            (false, false)
        );
    }

    #[test]
    fn ignores_access_events() {
        assert!(!is_mutating_event(&EventKind::Access(
            notify::event::AccessKind::Read
        )));
        assert!(is_mutating_event(&EventKind::Modify(
            notify::event::ModifyKind::Data(notify::event::DataChange::Content)
        )));
    }
}
