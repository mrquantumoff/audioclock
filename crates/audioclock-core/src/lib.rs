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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRule {
    pub device_match: DeviceMatch,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced_format: Option<SampleFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced_rate: Option<u32>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub clock: ClockConfig,
    #[serde(default)]
    pub device_rules: Vec<DeviceRule>,
    pub enabled: bool,
}

impl Profile {
    pub fn validate(&self) -> Result<Vec<ValidationWarning>, ValidationError> {
        validate_clock(&self.clock)?;
        let mut warnings = uncommon_rate_warnings(self.clock.allowed_rates.iter().copied());
        if let Some(rate) = self.clock.force_rate {
            validate_rate(rate)?;
            if !COMMON_RATES.contains(&rate) {
                warnings.push(ValidationWarning::UncommonRate {
                    field: "clock.force_rate",
                    rate,
                });
            }
        }

        let mut seen_devices = BTreeSet::new();
        for rule in &self.device_rules {
            if rule.device_match.key().trim().is_empty() {
                return Err(ValidationError::EmptyDeviceMatch);
            }
            if !seen_devices.insert(rule.device_match.clone()) {
                return Err(ValidationError::DuplicateDeviceRule(
                    rule.device_match.key().to_owned(),
                ));
            }
            if let Some(SampleFormat::Unknown(value)) = &rule.forced_format {
                return Err(ValidationError::UnsupportedForcedFormat(value.clone()));
            }
            if let Some(rate) = rule.forced_rate {
                validate_rate(rate)?;
                if !COMMON_RATES.contains(&rate) {
                    warnings.push(ValidationWarning::UncommonRate {
                        field: "device_rule.forced_rate",
                        rate,
                    });
                }
            }
        }

        Ok(warnings)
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileDiff {
    pub entries: Vec<ProfileDiffEntry>,
}

impl ProfileDiff {
    pub fn between(left: &Profile, right: &Profile) -> Self {
        let mut entries = Vec::new();

        push_change(&mut entries, "name", &left.name, &right.name);
        push_change(
            &mut entries,
            "enabled",
            &left.enabled.to_string(),
            &right.enabled.to_string(),
        );
        push_change(
            &mut entries,
            "clock.default_rate",
            &left.clock.default_rate.to_string(),
            &right.clock.default_rate.to_string(),
        );
        push_change(
            &mut entries,
            "clock.allowed_rates",
            &format!("{:?}", left.clock.allowed_rates),
            &format!("{:?}", right.clock.allowed_rates),
        );
        push_change(
            &mut entries,
            "clock.force_rate",
            &format!("{:?}", left.clock.force_rate),
            &format!("{:?}", right.clock.force_rate),
        );
        push_change(
            &mut entries,
            "device_rules",
            &format!("{:?}", left.device_rules),
            &format!("{:?}", right.device_rules),
        );

        Self { entries }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileDiffEntry {
    pub field: String,
    pub before: String,
    pub after: String,
}

fn push_change<T: AsRef<str>>(
    entries: &mut Vec<ProfileDiffEntry>,
    field: &str,
    before: T,
    after: T,
) {
    let before = before.as_ref();
    let after = after.as_ref();
    if before != after {
        entries.push(ProfileDiffEntry {
            field: field.to_owned(),
            before: before.to_owned(),
            after: after.to_owned(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn profile() -> Profile {
        Profile {
            id: "studio".to_owned(),
            name: "Studio".to_owned(),
            clock: ClockConfig::default(),
            device_rules: vec![DeviceRule {
                device_match: DeviceMatch::NodeName {
                    value: "alsa_output.usb.Focusrite".to_owned(),
                },
                display_name: Some("Focusrite".to_owned()),
                forced_format: Some(SampleFormat::S24LE),
                forced_rate: Some(96_000),
            }],
            enabled: true,
        }
    }

    #[test]
    fn validates_default_clock() {
        assert_eq!(validate_clock(&ClockConfig::default()), Ok(()));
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
        let mut profile = profile();
        profile.clock.allowed_rates.push(123_456);

        assert_eq!(
            profile.validate(),
            Ok(vec![ValidationWarning::UncommonRate {
                field: "clock.allowed_rates",
                rate: 123_456,
            }])
        );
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
    fn profile_round_trips_through_toml() {
        let original = profile();
        let encoded = toml::to_string(&original).expect("serialize profile");
        let decoded: Profile = toml::from_str(&encoded).expect("deserialize profile");

        assert_eq!(decoded, original);
    }

    #[test]
    fn profile_diff_reports_changed_clock() {
        let left = profile();
        let mut right = profile();
        right.clock.force_rate = Some(44_100);

        let diff = ProfileDiff::between(&left, &right);

        assert_eq!(diff.entries.len(), 1);
        assert_eq!(diff.entries[0].field, "clock.force_rate");
    }
}
