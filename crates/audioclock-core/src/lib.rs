//! Core Audioclock domain model and validation.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use thiserror::Error;

pub const COMMON_RATES: &[u32] = &[
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000,
];

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId {
    pub stable_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipewire_id: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioFormat {
    pub sample_format: SampleFormat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SampleFormat {
    S16LE,
    S24LE,
    S24_3LE,
    S32LE,
    F32LE,
    Unknown(String),
}

impl SampleFormat {
    pub fn wireplumber_value(&self) -> Option<&str> {
        match self {
            Self::S16LE => Some("S16LE"),
            Self::S24LE => Some("S24LE"),
            Self::S24_3LE => Some("S24_3LE"),
            Self::S32LE => Some("S32LE"),
            Self::F32LE => Some("F32LE"),
            Self::Unknown(_) => None,
        }
    }

    /// Bit depth carried by this sample format, when it is a known PCM format.
    ///
    /// `F32LE` is reported as 32-bit since that is its container width.
    pub fn bit_depth(&self) -> Option<u32> {
        match self {
            Self::S16LE => Some(16),
            Self::S24LE | Self::S24_3LE => Some(24),
            Self::S32LE | Self::F32LE => Some(32),
            Self::Unknown(_) => None,
        }
    }

    pub fn from_alsa_hw_params(value: &str) -> Self {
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
            known => f.write_str(known.wireplumber_value().unwrap_or("unknown")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockConfig {
    pub default_rate: u32,
    pub allowed_rates: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_rate: Option<u32>,
}

impl Default for ClockConfig {
    fn default() -> Self {
        Self {
            default_rate: 48_000,
            allowed_rates: vec![44_100, 48_000, 96_000, 192_000],
            force_rate: None,
        }
    }
}

impl ClockConfig {
    /// Validate the graph-wide clock, returning any non-fatal warnings.
    pub fn validate(&self) -> Result<Vec<ValidationWarning>, ValidationError> {
        validate_clock(self)?;
        let mut warnings = uncommon_rate_warnings(self.allowed_rates.iter().copied());
        if let Some(rate) = self.force_rate {
            validate_rate(rate)?;
            if !COMMON_RATES.contains(&rate) {
                warnings.push(ValidationWarning::UncommonRate {
                    field: "clock.force_rate",
                    rate,
                });
            }
        }
        Ok(warnings)
    }
}

/// A standalone, independently editable override for a single audio device.
///
/// Device rules are top-level entities: each one is matched, validated, and
/// applied on its own. A rule is "in effect" exactly when it has at least one
/// override; rules with no overrides are simply absent from the generated
/// fragment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRule {
    pub device_match: DeviceMatch,
    /// Whether this rule contributes to the generated `WirePlumber` config.
    ///
    /// Held over from the historical profile model for export compatibility,
    /// but the GUI no longer exposes a way to flip it. Importing an
    /// `enabled = false` rule drops it from the generated fragment.
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced_format: Option<SampleFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced_rate: Option<u32>,
    /// Per-device override for the clock rates this device is allowed to run at.
    ///
    /// Empty means "no override": the device follows the graph-wide allowed
    /// rates. When set, these become the device's `audio.allowed-rates`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_rates: Vec<u32>,
}

fn default_true() -> bool {
    true
}

impl DeviceRule {
    /// Build a rule for `device_match` with no overrides set.
    pub fn new(device_match: DeviceMatch) -> Self {
        Self {
            device_match,
            enabled: true,
            display_name: None,
            forced_format: None,
            forced_rate: None,
            allowed_rates: Vec::new(),
        }
    }

    /// Whether this rule actually overrides anything in the generated config.
    pub fn has_overrides(&self) -> bool {
        self.forced_format.is_some() || self.forced_rate.is_some() || !self.allowed_rates.is_empty()
    }

    /// Validate this single rule in isolation, returning any non-fatal warnings.
    pub fn validate(&self) -> Result<Vec<ValidationWarning>, ValidationError> {
        if self.device_match.key().trim().is_empty() {
            return Err(ValidationError::EmptyDeviceMatch);
        }
        if let Some(SampleFormat::Unknown(value)) = &self.forced_format {
            return Err(ValidationError::UnsupportedForcedFormat(value.clone()));
        }

        let mut warnings = Vec::new();
        let mut allowed = BTreeSet::new();
        for rate in &self.allowed_rates {
            validate_rate(*rate)?;
            if !allowed.insert(*rate) {
                return Err(ValidationError::DuplicateRate(*rate));
            }
            if !COMMON_RATES.contains(rate) {
                warnings.push(ValidationWarning::UncommonRate {
                    field: "device_rule.allowed_rates",
                    rate: *rate,
                });
            }
        }

        if let Some(rate) = self.forced_rate {
            validate_rate(rate)?;
            if !allowed.is_empty() && !allowed.contains(&rate) {
                return Err(ValidationError::ForcedRateNotAllowed(rate));
            }
            if !COMMON_RATES.contains(&rate) {
                warnings.push(ValidationWarning::UncommonRate {
                    field: "device_rule.forced_rate",
                    rate,
                });
            }
        }

        Ok(warnings)
    }
}

/// Validate a flat collection of independent device rules.
///
/// Each rule is validated on its own, and the set is checked for duplicate
/// device matches.
pub fn validate_device_rules(
    rules: &[DeviceRule],
) -> Result<Vec<ValidationWarning>, ValidationError> {
    let mut warnings = Vec::new();
    let mut seen_devices = BTreeSet::new();
    for rule in rules {
        warnings.extend(rule.validate()?);
        if !seen_devices.insert(rule.device_match.clone()) {
            return Err(ValidationError::DuplicateDeviceRule(
                rule.device_match.key().to_owned(),
            ));
        }
    }
    Ok(warnings)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeviceMatch {
    NodeName { value: String },
    DeviceName { value: String },
}

impl DeviceMatch {
    pub fn key(&self) -> &str {
        match self {
            Self::NodeName { value } | Self::DeviceName { value } => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationWarning {
    UncommonRate { field: &'static str, rate: u32 },
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ValidationError {
    #[error("rate must be a positive integer")]
    InvalidRate,
    #[error("allowed rates must not be empty")]
    EmptyAllowedRates,
    #[error("allowed rates contain duplicate value {0}")]
    DuplicateRate(u32),
    #[error("default rate {0} must be included in allowed rates")]
    DefaultRateNotAllowed(u32),
    #[error("forced rate {0} must be included in the device's allowed rates")]
    ForcedRateNotAllowed(u32),
    #[error("device match cannot be empty")]
    EmptyDeviceMatch,
    #[error("duplicate device rule for {0}")]
    DuplicateDeviceRule(String),
    #[error("cannot force unknown sample format {0}")]
    UnsupportedForcedFormat(String),
}

pub fn validate_rate(rate: u32) -> Result<(), ValidationError> {
    if rate == 0 {
        return Err(ValidationError::InvalidRate);
    }
    Ok(())
}

pub fn validate_clock(clock: &ClockConfig) -> Result<(), ValidationError> {
    validate_rate(clock.default_rate)?;
    if clock.allowed_rates.is_empty() {
        return Err(ValidationError::EmptyAllowedRates);
    }

    let mut seen = BTreeSet::new();
    for rate in &clock.allowed_rates {
        validate_rate(*rate)?;
        if !seen.insert(*rate) {
            return Err(ValidationError::DuplicateRate(*rate));
        }
    }

    if !seen.contains(&clock.default_rate) {
        return Err(ValidationError::DefaultRateNotAllowed(clock.default_rate));
    }

    Ok(())
}

fn uncommon_rate_warnings(rates: impl Iterator<Item = u32>) -> Vec<ValidationWarning> {
    rates
        .filter(|rate| !COMMON_RATES.contains(rate))
        .map(|rate| ValidationWarning::UncommonRate {
            field: "clock.allowed_rates",
            rate,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn device_rule() -> DeviceRule {
        DeviceRule {
            device_match: DeviceMatch::NodeName {
                value: "alsa_output.usb.Focusrite".to_owned(),
            },
            enabled: true,
            display_name: Some("Focusrite".to_owned()),
            forced_format: Some(SampleFormat::S24LE),
            forced_rate: Some(96_000),
            allowed_rates: vec![48_000, 96_000],
        }
    }

    #[test]
    fn validates_default_clock() {
        assert_eq!(validate_clock(&ClockConfig::default()), Ok(()));
        assert_eq!(ClockConfig::default().validate(), Ok(Vec::new()));
    }

    #[test]
    fn rejects_duplicate_rates() {
        let clock = ClockConfig {
            default_rate: 48_000,
            allowed_rates: vec![48_000, 48_000],
            force_rate: None,
        };

        assert_eq!(
            validate_clock(&clock),
            Err(ValidationError::DuplicateRate(48_000))
        );
    }

    #[test]
    fn warns_for_uncommon_custom_rates() {
        let mut clock = ClockConfig::default();
        clock.allowed_rates.push(123_456);

        assert_eq!(
            clock.validate(),
            Ok(vec![ValidationWarning::UncommonRate {
                field: "clock.allowed_rates",
                rate: 123_456,
            }])
        );
    }

    #[test]
    fn maps_sample_formats_to_bit_depth() {
        assert_eq!(SampleFormat::S16LE.bit_depth(), Some(16));
        assert_eq!(SampleFormat::S24_3LE.bit_depth(), Some(24));
        assert_eq!(SampleFormat::S32LE.bit_depth(), Some(32));
        assert_eq!(SampleFormat::Unknown("DSD".to_owned()).bit_depth(), None);
    }

    #[test]
    fn warns_for_uncommon_device_allowed_rate() {
        let mut rule = device_rule();
        // 96_000 is the fixture's forced_rate and must stay in the allowed set.
        rule.allowed_rates = vec![48_000, 96_000, 64_000];

        assert_eq!(
            rule.validate(),
            Ok(vec![ValidationWarning::UncommonRate {
                field: "device_rule.allowed_rates",
                rate: 64_000,
            }])
        );
    }

    #[test]
    fn rejects_duplicate_device_allowed_rates() {
        let mut rule = device_rule();
        rule.allowed_rates = vec![48_000, 48_000];

        assert_eq!(rule.validate(), Err(ValidationError::DuplicateRate(48_000)));
    }

    #[test]
    fn rejects_forced_rate_outside_device_allowed_rates() {
        let mut rule = device_rule();
        rule.allowed_rates = vec![48_000, 96_000];
        rule.forced_rate = Some(44_100);

        assert_eq!(
            rule.validate(),
            Err(ValidationError::ForcedRateNotAllowed(44_100))
        );
    }

    #[test]
    fn allows_forced_rate_without_device_allowed_rates_override() {
        let mut rule = device_rule();
        rule.allowed_rates = Vec::new();
        rule.forced_rate = Some(44_100);

        assert_eq!(rule.validate(), Ok(Vec::new()));
    }

    #[test]
    fn rejects_duplicate_device_rules_in_collection() {
        let rules = vec![device_rule(), device_rule()];

        assert_eq!(
            validate_device_rules(&rules),
            Err(ValidationError::DuplicateDeviceRule(
                "alsa_output.usb.Focusrite".to_owned()
            ))
        );
    }

    #[test]
    fn validates_independent_rules_separately() {
        let rules = vec![
            DeviceRule::new(DeviceMatch::NodeName {
                value: "alsa_output.a".to_owned(),
            }),
            DeviceRule::new(DeviceMatch::DeviceName {
                value: "alsa_card.b".to_owned(),
            }),
        ];

        assert_eq!(validate_device_rules(&rules), Ok(Vec::new()));
    }

    #[test]
    fn new_rule_has_no_overrides_and_is_enabled() {
        let rule = DeviceRule::new(DeviceMatch::NodeName {
            value: "alsa_output.usb".to_owned(),
        });

        assert!(rule.enabled);
        assert!(!rule.has_overrides());
    }

    #[test]
    fn maps_alsa_formats() {
        assert_eq!(
            SampleFormat::from_alsa_hw_params("S24_3LE"),
            SampleFormat::S24_3LE
        );
        assert_eq!(
            SampleFormat::from_alsa_hw_params("S32_LE"),
            SampleFormat::S32LE
        );
    }

    #[test]
    fn device_rule_round_trips_through_toml() {
        let original = device_rule();
        let encoded = toml::to_string(&original).expect("serialize rule");
        let decoded: DeviceRule = toml::from_str(&encoded).expect("deserialize rule");

        assert_eq!(decoded, original);
    }

    #[test]
    fn device_rule_defaults_enabled_when_field_missing() {
        let decoded: DeviceRule = toml::from_str(
            "[device_match]\nkind = \"node_name\"\nvalue = \"alsa_output.legacy\"\n",
        )
        .expect("deserialize legacy rule");

        assert!(decoded.enabled);
    }
}
