//! The PipeWire backend: a dedicated OS thread that owns the PipeWire main loop
//! and talks to the GUI over channels.
//!
//! PipeWire's Rust objects are `!Send` (they wrap `Rc`s and raw pointers), so
//! they can never cross a thread boundary or live inside iced's async runtime.
//! The whole live integration therefore runs on one plain `std::thread`, and
//! communicates with the GUI exclusively through two channels:
//!
//! * **Commands in** — a [`pipewire::channel`] whose receiver is attached to the
//!   loop, so sending a [`Command`] wakes the loop even while it is blocked.
//!   (In mock builds this is a plain [`std::sync::mpsc`].)
//! * **Events out** — a futures channel (iced's async side) carrying
//!   [`BackendEvent`]s: fresh snapshots of the live graph, or errors.
//!
//! The concrete implementation is chosen at compile time: [`pipewire`] when the
//! `real-pipewire` feature is on (the default), [`mock`] otherwise, so the GUI
//! builds and runs on machines without PipeWire.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

#[cfg(feature = "real-pipewire")]
mod pipewire;
#[cfg(feature = "real-pipewire")]
pub use pipewire::spawn;

#[cfg(not(feature = "real-pipewire"))]
mod mock;
#[cfg(not(feature = "real-pipewire"))]
pub use mock::spawn;

/// The `settings` metadata subject for graph-wide keys is always object id 0.
/// (Unused by the mock backend, hence the allow.)
#[allow(dead_code)]
pub const SETTINGS_SUBJECT: u32 = 0;

/// A command sent from the GUI into the backend loop.
#[derive(Debug, Clone)]
pub enum Command {
    /// Set (or, with `None`, clear) keys on the PipeWire `settings` metadata.
    /// This is the instant, no-restart apply path for the graph clock.
    SetSettings(Vec<(String, Option<String>)>),
    /// Re-emit the current snapshot (used after the GUI (re)connects).
    Refresh,
    /// Quit the loop and end the thread.
    Terminate,
}

/// One audio endpoint discovered on the graph, as seen from the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// PipeWire global id (not stable across restarts).
    pub id: u32,
    /// `node.name` — the stable key device rules match on.
    pub node_name: String,
    /// Human-friendly `node.description`, falling back to the name.
    pub description: String,
    /// `media.class`, e.g. `Audio/Sink` or `Audio/Source`.
    pub media_class: String,
    /// ALSA card index parsed from `api.alsa.path`/`device.string`, if this is
    /// an ALSA device — used to correlate with `/proc/asound` hw_params.
    pub alsa_card: Option<u32>,
}

/// The live values Audioclock cares about, read from the `settings` metadata.
///
/// Kept as raw strings (the metadata's native form) plus typed accessors, so an
/// unexpected key never breaks parsing — it just shows up verbatim.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveSettings {
    pub values: BTreeMap<String, String>,
}

impl LiveSettings {
    fn u32_of(&self, key: &str) -> Option<u32> {
        self.values.get(key).and_then(|v| v.trim().parse().ok())
    }

    /// The rate the graph is currently running at (`clock.rate`).
    pub fn current_rate(&self) -> Option<u32> {
        self.u32_of("clock.rate")
    }

    /// The forced rate, if the graph is pinned (`clock.force-rate`, non-zero).
    pub fn forced_rate(&self) -> Option<u32> {
        self.u32_of("clock.force-rate").filter(|r| *r != 0)
    }

    /// The current buffer size in frames (`clock.quantum`).
    pub fn current_quantum(&self) -> Option<u32> {
        self.u32_of("clock.quantum")
    }

    /// The forced buffer size, if pinned (`clock.force-quantum`, non-zero).
    pub fn forced_quantum(&self) -> Option<u32> {
        self.u32_of("clock.force-quantum").filter(|q| *q != 0)
    }
}

/// A complete picture of the live graph, emitted whenever anything changes.
///
/// The backend sends whole snapshots rather than deltas: the state is small,
/// snapshots are trivially correct, and the GUI can compare-and-ignore
/// identical ones. Simplicity beats cleverness here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub devices: Vec<DeviceInfo>,
    pub settings: LiveSettings,
}

/// An event emitted by the backend to the GUI.
#[derive(Debug, Clone)]
pub enum BackendEvent {
    /// A fresh view of the live graph.
    Snapshot(Snapshot),
    /// The backend failed; the message is user-facing. The GUI keeps running
    /// (config editing and persistence still work without a live connection).
    /// The mock backend never errors, so it is dead code in that build.
    #[allow(dead_code)]
    Error(String),
}

/// A cloneable, thread-safe handle for sending [`Command`]s into the loop.
///
/// This erases the difference between the real [`pipewire::channel::Sender`]
/// and the mock's [`std::sync::mpsc::Sender`] behind one `Fn`, so the GUI and
/// its `Message` type never need to know which backend is compiled in.
#[derive(Clone)]
pub struct CommandSender(Arc<dyn Fn(Command) + Send + Sync>);

impl CommandSender {
    pub(crate) fn new(sink: impl Fn(Command) + Send + Sync + 'static) -> Self {
        Self(Arc::new(sink))
    }

    /// Send a command into the loop. Errors (a dead loop) are intentionally
    /// swallowed: the GUI treats a gone backend as "offline", not a crash.
    pub fn send(&self, command: Command) {
        (self.0)(command);
    }
}

impl fmt::Debug for CommandSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CommandSender")
    }
}

/// The events channel the backend pushes [`BackendEvent`]s into. This is iced's
/// futures mpsc so the GUI subscription can await it directly.
pub type EventSender = cosmic::iced::futures::channel::mpsc::UnboundedSender<BackendEvent>;
