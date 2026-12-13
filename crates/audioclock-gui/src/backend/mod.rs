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
//!   [`BackendEvent`]s: fresh snapshots of the live graph, connection status,
//!   or errors.
//!
//! The concrete implementation is chosen at compile time: [`pipewire`] when the
//! `real-pipewire` feature is on (the default), [`mock`] otherwise, so the GUI
//! builds and runs on machines without PipeWire.

use audioclock_core::model::ClockSettings;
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
    /// Drop and re-establish the PipeWire connection (e.g. after restarting
    /// audio services).
    Reconnect,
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

impl DeviceInfo {
    /// Human-readable direction label for display in the UI.
    pub fn direction_label(&self) -> &'static str {
        if self.media_class.starts_with("Audio/Sink") {
            "Output"
        } else if self.media_class.starts_with("Audio/Source") {
            "Input"
        } else {
            "Audio Device"
        }
    }

    pub fn is_output(&self) -> bool {
        self.media_class.starts_with("Audio/Sink")
    }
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

    /// The effective active rate (forced rate if set, otherwise current rate).
    pub fn effective_rate(&self) -> Option<u32> {
        self.forced_rate().or_else(|| self.current_rate())
    }

    /// The allowed rates reported in `clock.allowed-rates`, e.g. `[ 44100 48000 ]`.
    pub fn allowed_rates(&self) -> Option<Vec<u32>> {
        let raw = self.values.get("clock.allowed-rates")?;
        parse_rate_list(raw)
    }

    /// The current buffer size in frames (`clock.quantum`).
    pub fn current_quantum(&self) -> Option<u32> {
        self.u32_of("clock.quantum")
    }

    /// The minimum allowed buffer size (`clock.min-quantum`).
    pub fn min_quantum(&self) -> Option<u32> {
        self.u32_of("clock.min-quantum")
    }

    /// The maximum allowed buffer size (`clock.max-quantum`).
    pub fn max_quantum(&self) -> Option<u32> {
        self.u32_of("clock.max-quantum")
    }

    /// The forced buffer size, if pinned (`clock.force-quantum`, non-zero).
    pub fn forced_quantum(&self) -> Option<u32> {
        self.u32_of("clock.force-quantum").filter(|q| *q != 0)
    }

    /// The effective active buffer size (forced quantum if set, otherwise current).
    pub fn effective_quantum(&self) -> Option<u32> {
        self.forced_quantum().or_else(|| self.current_quantum())
    }

    /// Whether the reported live clock settings match `clock`.
    /// Keys not present in PipeWire metadata are treated as matching so missing
    /// metadata keys don't cause false drift warnings.
    pub fn matches_clock(&self, clock: &ClockSettings) -> bool {
        if let Some(rate) = self.current_rate()
            && rate != clock.default_rate
        {
            return false;
        }
        if self.values.contains_key("clock.force-rate") && self.forced_rate() != clock.force_rate {
            return false;
        }
        if let Some(mut live_allowed) = self.allowed_rates() {
            let mut expected = clock.allowed_rates.clone();
            live_allowed.sort_unstable();
            expected.sort_unstable();
            if live_allowed != expected {
                return false;
            }
        }
        if let Some(quantum) = self.current_quantum()
            && quantum != clock.default_quantum
        {
            return false;
        }
        if let Some(min_q) = self.min_quantum()
            && min_q != clock.min_quantum
        {
            return false;
        }
        if let Some(max_q) = self.max_quantum()
            && max_q != clock.max_quantum
        {
            return false;
        }
        !(self.values.contains_key("clock.force-quantum")
            && self.forced_quantum() != clock.force_quantum)
    }

    /// Build a [`ClockSettings`] reflecting the live PipeWire metadata, using
    /// `fallback` for any field PipeWire has not advertised.
    pub fn to_clock_settings(&self, fallback: &ClockSettings) -> ClockSettings {
        let mut allowed_rates = self
            .allowed_rates()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| fallback.allowed_rates.clone());
        allowed_rates.sort_unstable();
        allowed_rates.dedup();

        let force_rate = self.forced_rate();
        let default_rate = self
            .current_rate()
            .filter(|r| *r > 0)
            .unwrap_or(fallback.default_rate);
        if !allowed_rates.contains(&default_rate) {
            allowed_rates.push(default_rate);
            allowed_rates.sort_unstable();
        }
        if let Some(fr) = force_rate
            && !allowed_rates.contains(&fr)
        {
            allowed_rates.push(fr);
            allowed_rates.sort_unstable();
        }

        let min_quantum = self
            .min_quantum()
            .filter(|q| *q > 0)
            .unwrap_or(fallback.min_quantum);
        let max_quantum = self
            .max_quantum()
            .filter(|q| *q > 0)
            .unwrap_or(fallback.max_quantum)
            .max(min_quantum);
        let default_quantum = self
            .current_quantum()
            .filter(|q| *q > 0)
            .unwrap_or(fallback.default_quantum)
            .clamp(min_quantum, max_quantum);
        let force_quantum = self.forced_quantum();

        ClockSettings {
            default_rate,
            allowed_rates,
            force_rate,
            default_quantum,
            min_quantum,
            max_quantum,
            force_quantum,
        }
    }
}

/// Compute single-buffer latency in milliseconds for `quantum` frames at `rate` Hz.
pub fn latency_ms(rate: u32, quantum: u32) -> f64 {
    if rate == 0 {
        return 0.0;
    }
    (f64::from(quantum) / f64::from(rate)) * 1000.0
}

/// Parse a PipeWire SPA-JSON integer array like `[ 44100 48000 ]` or `[44100, 48000]`.
fn parse_rate_list(raw: &str) -> Option<Vec<u32>> {
    let trimmed = raw.trim().trim_start_matches('[').trim_end_matches(']');
    let mut rates: Vec<u32> = trimmed
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|tok| !tok.is_empty())
        .filter_map(|tok| tok.parse::<u32>().ok())
        .filter(|&r| r > 0)
        .collect();
    if rates.is_empty() {
        return None;
    }
    rates.sort_unstable();
    rates.dedup();
    Some(rates)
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
    /// Connected to the audio backend.
    Connected { is_mock: bool },
    /// Disconnected from PipeWire (the backend will attempt to reconnect).
    #[allow(dead_code)]
    Disconnected(String),
    /// A fresh view of the live graph.
    Snapshot(Snapshot),
    /// A non-fatal backend error; the message is user-facing.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pipewire_allowed_rates_formats() {
        assert_eq!(
            parse_rate_list("[ 44100 48000 96000 ]"),
            Some(vec![44_100, 48_000, 96_000])
        );
        assert_eq!(
            parse_rate_list("[48000, 44100, 48000]"),
            Some(vec![44_100, 48_000])
        );
        assert_eq!(parse_rate_list("[ ]"), None);
    }

    #[test]
    fn computes_latency_in_milliseconds() {
        let ms = latency_ms(48_000, 480);
        assert!((ms - 10.0).abs() < 1e-6);
        assert_eq!(latency_ms(0, 1024), 0.0);
    }

    #[test]
    fn matches_and_converts_live_settings() {
        let mut values = BTreeMap::new();
        values.insert("clock.rate".into(), "48000".into());
        values.insert("clock.force-rate".into(), "96000".into());
        values.insert("clock.allowed-rates".into(), "[ 48000 96000 ]".into());
        values.insert("clock.quantum".into(), "1024".into());
        values.insert("clock.min-quantum".into(), "64".into());
        values.insert("clock.max-quantum".into(), "2048".into());
        values.insert("clock.force-quantum".into(), "256".into());

        let live = LiveSettings { values };
        let synced = live.to_clock_settings(&ClockSettings::default());
        assert_eq!(synced.default_rate, 48_000);
        assert_eq!(synced.force_rate, Some(96_000));
        assert_eq!(synced.allowed_rates, vec![48_000, 96_000]);
        assert_eq!(synced.default_quantum, 1024);
        assert_eq!(synced.min_quantum, 64);
        assert_eq!(synced.max_quantum, 2048);
        assert_eq!(synced.force_quantum, Some(256));
        assert!(live.matches_clock(&synced));
    }
}
