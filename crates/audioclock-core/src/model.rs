//! Core Audioclock domain model.
//!
//! These types are the source of truth for what the user wants their audio
//! stack to do. They know nothing about PipeWire's live API or the GUI; they
//! serialize to `~/.config/audioclock/config.toml` and drive fragment
//! generation ([`crate::fragment`]).

use serde::{Deserialize, Serialize};
use std::fmt;

/// Sample rates the industry actually uses, offered as presets in the UI.
///
/// The 44.1 kHz and 48 kHz families both matter: CD/streaming content is
/// 44.1-derived, film/pro content is 48-derived, and resampling between the
/// two is exactly what a fixed graph rate can avoid.
pub const COMMON_RATES: &[u32] = &[
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000,
];

/// Buffer sizes (frames) offered as quantum presets. Powers of two from 32 to
/// 8192; smaller means lower latency, larger means fewer xruns.
pub const COMMON_QUANTA: &[u32] = &[32, 64, 128, 256, 512, 1024, 2048, 4096, 8192];

/// A PCM sample format, i.e. the on-the-wire bit depth and layout.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SampleFormat {
    S16LE,
    S24LE,
    S24_3LE,
    S32LE,
    F32LE,
    /// Any format Audioclock does not model (e.g. DSD). Never written back out
    /// as a forced format; only used to faithfully report what a device runs.
    Unknown(String),
}

impl SampleFormat {
    /// Every format the user may *force* onto a device, in UI order.
    pub const FORCEABLE: &'static [SampleFormat] = &[
        SampleFormat::S16LE,
        SampleFormat::S24LE,
        SampleFormat::S24_3LE,
        SampleFormat::S32LE,
        SampleFormat::F32LE,
    ];

    /// The string PipeWire/WirePlumber expect for `audio.format`, or `None`
    /// for [`SampleFormat::Unknown`], which cannot be forced.
    pub fn pipewire_value(&self) -> Option<&str> {
        match self {
            Self::S16LE => Some("S16LE"),
            Self::S24LE => Some("S24LE"),
            Self::S24_3LE => Some("S24_3LE"),
            Self::S32LE => Some("S32LE"),
            Self::F32LE => Some("F32LE"),
            Self::Unknown(_) => None,
        }
    }

    /// Bit depth this format carries. `F32LE` reports 32 (its container width).
    pub fn bit_depth(&self) -> Option<u32> {
        match self {
            Self::S16LE => Some(16),
            Self::S24LE | Self::S24_3LE => Some(24),
            Self::S32LE | Self::F32LE => Some(32),
            Self::Unknown(_) => None,
        }
    }

    /// Parse the `format:` token from `/proc/asound/.../hw_params` or a
    /// PipeWire `audio.format` property.
    pub fn parse(value: &str) -> Self {
        match value.trim() {
            "S16_LE" | "S16LE" => Self::S16LE,
            "S24_LE" | "S24LE" => Self::S24LE,
            "S24_3LE" | "S24_3_LE" => Self::S24_3LE,
            "S32_LE" | "S32LE" => Self::S32LE,
            "FLOAT_LE" | "F32LE" => Self::F32LE,
            other => Self::Unknown(other.to_owned()),
        }
    }
}

impl fmt::Display for SampleFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(value) => f.write_str(value),
            known => f.write_str(known.pipewire_value().unwrap_or("unknown")),
        }
    }
}

/// Graph-wide clock configuration: the rate and buffer size the whole PipeWire
/// graph runs at, plus the set of rates it is allowed to switch between.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockSettings {
    /// The rate the graph idles at (`default.clock.rate`).
    pub default_rate: u32,
    /// Rates the graph may dynamically switch to (`default.clock.allowed-rates`).
    pub allowed_rates: Vec<u32>,
    /// Pin the graph to exactly this rate, ignoring stream requests
    /// (`clock.force-rate`). `None` means "follow streams within allowed-rates".
    pub force_rate: Option<u32>,
    /// Default buffer size in frames (`default.clock.quantum`).
    pub default_quantum: u32,
    /// Lower/upper bounds the graph may pick within (`min`/`max-quantum`).
    pub min_quantum: u32,
    pub max_quantum: u32,
    /// Pin the buffer size exactly (`clock.force-quantum`). `None` = adaptive.
    pub force_quantum: Option<u32>,
}

impl Default for ClockSettings {
    fn default() -> Self {
        Self {
            default_rate: 48_000,
            allowed_rates: vec![44_100, 48_000, 88_200, 96_000, 176_400, 192_000],
            force_rate: None,
            default_quantum: 1024,
            min_quantum: 32,
            max_quantum: 8192,
            force_quantum: None,
        }
    }
}

/// How a [`DeviceRule`] selects the device(s) it applies to.
///
/// WirePlumber matches on node/device properties; `node.name` is the stable
/// per-endpoint key (e.g. `alsa_output.usb-Focusrite...`), `device.name` the
/// per-card key (e.g. `alsa_card.usb-Focusrite...`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeviceMatch {
    NodeName { value: String },
    DeviceName { value: String },
}

impl DeviceMatch {
    /// The property key WirePlumber matches on.
    pub fn property_key(&self) -> &'static str {
        match self {
            Self::NodeName { .. } => "node.name",
            Self::DeviceName { .. } => "device.name",
        }
    }

    /// The matched value.
    pub fn value(&self) -> &str {
        match self {
            Self::NodeName { value } | Self::DeviceName { value } => value,
        }
    }
}

/// A standalone override for one audio device, applied via WirePlumber ALSA
/// monitor rules. A rule is "in effect" exactly when it overrides something;
/// an override-free rule is dropped from the generated fragment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRule {
    pub device_match: DeviceMatch,
    /// Human label for the UI only; never affects generated config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Force `audio.format` (bit depth) for this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced_format: Option<SampleFormat>,
    /// Force `audio.rate` for this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced_rate: Option<u32>,
    /// Override the rates this device may run at (`audio.allowed-rates`).
    /// Empty means "follow the graph".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_rates: Vec<u32>,
    /// Never suspend this device when idle (`session.suspend-timeout-seconds
    /// = 0`). Avoids pops and slow wakeups on some USB DACs at the cost of
    /// keeping the device powered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disable_suspend: bool,
}

impl DeviceRule {
    /// A rule for `device_match` with no overrides set yet.
    pub fn new(device_match: DeviceMatch) -> Self {
        Self {
            device_match,
            display_name: None,
            forced_format: None,
            forced_rate: None,
            allowed_rates: Vec::new(),
            disable_suspend: false,
        }
    }

    /// Whether this rule overrides anything, i.e. whether it appears in output.
    pub fn has_overrides(&self) -> bool {
        self.forced_format.is_some()
            || self.forced_rate.is_some()
            || !self.allowed_rates.is_empty()
            || self.disable_suspend
    }
}

/// Stream resampler quality (`resample.quality`, 0..=14). Higher is better
/// quality and more CPU; PipeWire's own default is 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResampleSettings {
    pub quality: u8,
}

impl Default for ResampleSettings {
    fn default() -> Self {
        Self { quality: 4 }
    }
}

impl ResampleSettings {
    pub const MAX_QUALITY: u8 = 14;
}

/// The complete persisted configuration. Everything Audioclock writes to disk
/// is regenerated from one of these; it is the single source of truth.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub clock: ClockSettings,
    pub devices: Vec<DeviceRule>,
    pub resample: ResampleSettings,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn maps_sample_formats_to_bit_depth() {
        assert_eq!(SampleFormat::S16LE.bit_depth(), Some(16));
        assert_eq!(SampleFormat::S24_3LE.bit_depth(), Some(24));
        assert_eq!(SampleFormat::S32LE.bit_depth(), Some(32));
        assert_eq!(SampleFormat::Unknown("DSD".to_owned()).bit_depth(), None);
    }

    #[test]
    fn parses_alsa_and_pipewire_format_tokens() {
        assert_eq!(SampleFormat::parse("S24_3LE"), SampleFormat::S24_3LE);
        assert_eq!(SampleFormat::parse("S32_LE"), SampleFormat::S32LE);
        assert_eq!(SampleFormat::parse("FLOAT_LE"), SampleFormat::F32LE);
        assert_eq!(
            SampleFormat::parse("DSD_U32_BE"),
            SampleFormat::Unknown("DSD_U32_BE".to_owned())
        );
    }

    #[test]
    fn new_device_rule_has_no_overrides() {
        let rule = DeviceRule::new(DeviceMatch::NodeName {
            value: "alsa_output.usb".to_owned(),
        });
        assert!(!rule.has_overrides());
    }

    #[test]
    fn app_state_round_trips_through_toml() {
        let state = AppState {
            clock: ClockSettings {
                force_rate: Some(96_000),
                force_quantum: Some(512),
                ..ClockSettings::default()
            },
            devices: vec![DeviceRule {
                forced_format: Some(SampleFormat::S24LE),
                forced_rate: Some(96_000),
                allowed_rates: vec![48_000, 96_000],
                display_name: Some("Focusrite".to_owned()),
                ..DeviceRule::new(DeviceMatch::NodeName {
                    value: "alsa_output.usb-Focusrite".to_owned(),
                })
            }],
            resample: ResampleSettings { quality: 10 },
        };

        let encoded = toml::to_string(&state).expect("serialize");
        let decoded: AppState = toml::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, state);
    }
}
