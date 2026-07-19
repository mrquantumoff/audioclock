//! Validation for the domain model.
//!
//! Two severities: [`ValidationError`] means "this config would be rejected or
//! is nonsensical, block it" and [`ValidationWarning`] means "this is legal but
//! probably not what you want, surface it in Diagnostics".

use crate::model::{AppState, COMMON_RATES, ClockSettings, DeviceMatch, DeviceRule, SampleFormat};
use std::collections::BTreeSet;
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ValidationError {
    #[error("sample rate must be a positive integer")]
    InvalidRate,
    #[error("buffer size (quantum) must be a positive integer")]
    InvalidQuantum,
    #[error("allowed rates must not be empty")]
    EmptyAllowedRates,
    #[error("allowed rates contain duplicate value {0}")]
    DuplicateRate(u32),
    #[error("default rate {0} must be one of the allowed rates")]
    DefaultRateNotAllowed(u32),
    #[error("forced rate {0} must be one of the device's allowed rates")]
    ForcedRateNotAllowed(u32),
    #[error("min quantum {min} must not exceed max quantum {max}")]
    QuantumRangeInverted { min: u32, max: u32 },
    #[error("default quantum {value} must lie within [{min}, {max}]")]
    DefaultQuantumOutOfRange { value: u32, min: u32, max: u32 },
    #[error("device match cannot be empty")]
    EmptyDeviceMatch,
    #[error("duplicate device rule for {0}")]
    DuplicateDeviceRule(String),
    #[error("cannot force unknown sample format {0}")]
    UnsupportedForcedFormat(String),
    #[error("resample quality {0} must be between 0 and 14")]
    ResampleQualityOutOfRange(u8),
}

/// A non-fatal note about a legal-but-suspicious value. `field` is a stable
/// identifier the UI can group by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationWarning {
    UncommonRate { field: &'static str, rate: u32 },
}

fn validate_rate(rate: u32) -> Result<(), ValidationError> {
    if rate == 0 {
        return Err(ValidationError::InvalidRate);
    }
    Ok(())
}

/// Collect every unique rate that falls outside [`COMMON_RATES`].
fn uncommon_rate_warnings(
    field: &'static str,
    rates: impl IntoIterator<Item = u32>,
) -> Vec<ValidationWarning> {
    rates
        .into_iter()
        .filter(|rate| !COMMON_RATES.contains(rate))
        .map(|rate| ValidationWarning::UncommonRate { field, rate })
        .collect()
}

/// Validate the graph clock. Errors block applying; warnings are advisory.
pub fn validate_clock(clock: &ClockSettings) -> Result<Vec<ValidationWarning>, ValidationError> {
    validate_rate(clock.default_rate)?;
    if clock.allowed_rates.is_empty() {
        return Err(ValidationError::EmptyAllowedRates);
    }

    let mut seen = BTreeSet::new();
    for &rate in &clock.allowed_rates {
        validate_rate(rate)?;
        if !seen.insert(rate) {
            return Err(ValidationError::DuplicateRate(rate));
        }
    }
    if !seen.contains(&clock.default_rate) {
        return Err(ValidationError::DefaultRateNotAllowed(clock.default_rate));
    }

    if clock.default_quantum == 0 || clock.min_quantum == 0 || clock.max_quantum == 0 {
        return Err(ValidationError::InvalidQuantum);
    }
    if clock.min_quantum > clock.max_quantum {
        return Err(ValidationError::QuantumRangeInverted {
            min: clock.min_quantum,
            max: clock.max_quantum,
        });
    }
    if clock.default_quantum < clock.min_quantum || clock.default_quantum > clock.max_quantum {
        return Err(ValidationError::DefaultQuantumOutOfRange {
            value: clock.default_quantum,
            min: clock.min_quantum,
            max: clock.max_quantum,
        });
    }

    let mut warnings = uncommon_rate_warnings("clock.allowed_rates", clock.allowed_rates.clone());
    if let Some(rate) = clock.force_rate {
        validate_rate(rate)?;
        if !seen.contains(&rate) {
            return Err(ValidationError::ForcedRateNotAllowed(rate));
        }
    }
    warnings.retain_uncommon_dedup();
    Ok(warnings)
}

/// Validate one device rule in isolation.
pub fn validate_device_rule(rule: &DeviceRule) -> Result<Vec<ValidationWarning>, ValidationError> {
    if rule.device_match.value().trim().is_empty() {
        return Err(ValidationError::EmptyDeviceMatch);
    }
    if let Some(SampleFormat::Unknown(value)) = &rule.forced_format {
        return Err(ValidationError::UnsupportedForcedFormat(value.clone()));
    }

    let mut allowed = BTreeSet::new();
    for &rate in &rule.allowed_rates {
        validate_rate(rate)?;
        if !allowed.insert(rate) {
            return Err(ValidationError::DuplicateRate(rate));
        }
    }

    if let Some(rate) = rule.forced_rate {
        validate_rate(rate)?;
        if !allowed.is_empty() && !allowed.contains(&rate) {
            return Err(ValidationError::ForcedRateNotAllowed(rate));
        }
    }

    let mut warnings =
        uncommon_rate_warnings("device_rule.allowed_rates", rule.allowed_rates.clone());
    if let Some(rate) = rule.forced_rate
        && !COMMON_RATES.contains(&rate)
    {
        warnings.push(ValidationWarning::UncommonRate {
            field: "device_rule.forced_rate",
            rate,
        });
    }
    Ok(warnings)
}

/// Validate the entire app state: clock, every device rule, and cross-rule
/// invariants (no two rules target the same device), plus resample bounds.
pub fn validate_app_state(state: &AppState) -> Result<Vec<ValidationWarning>, ValidationError> {
    let mut warnings = validate_clock(&state.clock)?;

    let mut seen_devices: BTreeSet<&DeviceMatch> = BTreeSet::new();
    for rule in &state.devices {
        warnings.extend(validate_device_rule(rule)?);
        if !seen_devices.insert(&rule.device_match) {
            return Err(ValidationError::DuplicateDeviceRule(
                rule.device_match.value().to_owned(),
            ));
        }
    }

    if state.resample.quality > crate::model::ResampleSettings::MAX_QUALITY {
        return Err(ValidationError::ResampleQualityOutOfRange(
            state.resample.quality,
        ));
    }

    Ok(warnings)
}

/// Small helper: warnings can duplicate when a rate is both a default and an
/// allowed value; keep the collection stable and duplicate-free.
trait DedupUncommon {
    fn retain_uncommon_dedup(&mut self);
}

impl DedupUncommon for Vec<ValidationWarning> {
    fn retain_uncommon_dedup(&mut self) {
        let mut seen = BTreeSet::new();
        self.retain(|w| match w {
            ValidationWarning::UncommonRate { field, rate } => seen.insert((*field, *rate)),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DeviceMatch, ResampleSettings};
    use pretty_assertions::assert_eq;

    fn device_rule() -> DeviceRule {
        DeviceRule {
            forced_format: Some(SampleFormat::S24LE),
            forced_rate: Some(96_000),
            allowed_rates: vec![48_000, 96_000],
            display_name: Some("Focusrite".to_owned()),
            ..DeviceRule::new(DeviceMatch::NodeName {
                value: "alsa_output.usb.Focusrite".to_owned(),
            })
        }
    }

    #[test]
    fn default_clock_is_valid_without_warnings() {
        assert_eq!(validate_clock(&ClockSettings::default()), Ok(Vec::new()));
    }

    #[test]
    fn rejects_duplicate_rates() {
        let clock = ClockSettings {
            default_rate: 48_000,
            allowed_rates: vec![48_000, 48_000],
            ..ClockSettings::default()
        };
        assert_eq!(
            validate_clock(&clock),
            Err(ValidationError::DuplicateRate(48_000))
        );
    }

    #[test]
    fn rejects_default_rate_outside_allowed() {
        let clock = ClockSettings {
            default_rate: 44_100,
            allowed_rates: vec![48_000, 96_000],
            ..ClockSettings::default()
        };
        assert_eq!(
            validate_clock(&clock),
            Err(ValidationError::DefaultRateNotAllowed(44_100))
        );
    }

    #[test]
    fn rejects_forced_rate_outside_allowed() {
        let clock = ClockSettings {
            force_rate: Some(44_100),
            ..ClockSettings::default()
        };
        // default allowed_rates includes 44_100, so choose a value not present.
        let clock = ClockSettings {
            allowed_rates: vec![48_000, 96_000],
            default_rate: 48_000,
            ..clock
        };
        assert_eq!(
            validate_clock(&clock),
            Err(ValidationError::ForcedRateNotAllowed(44_100))
        );
    }

    #[test]
    fn rejects_inverted_quantum_range() {
        let clock = ClockSettings {
            min_quantum: 2048,
            max_quantum: 256,
            default_quantum: 1024,
            ..ClockSettings::default()
        };
        assert_eq!(
            validate_clock(&clock),
            Err(ValidationError::QuantumRangeInverted {
                min: 2048,
                max: 256
            })
        );
    }

    #[test]
    fn warns_for_uncommon_custom_rate() {
        let mut clock = ClockSettings::default();
        clock.allowed_rates.push(123_456);
        assert_eq!(
            validate_clock(&clock),
            Ok(vec![ValidationWarning::UncommonRate {
                field: "clock.allowed_rates",
                rate: 123_456,
            }])
        );
    }

    #[test]
    fn rejects_forced_rate_outside_device_allowed() {
        let mut rule = device_rule();
        rule.forced_rate = Some(44_100);
        assert_eq!(
            validate_device_rule(&rule),
            Err(ValidationError::ForcedRateNotAllowed(44_100))
        );
    }

    #[test]
    fn allows_forced_rate_when_device_has_no_allowed_override() {
        let mut rule = device_rule();
        rule.allowed_rates = Vec::new();
        rule.forced_rate = Some(44_100);
        assert_eq!(validate_device_rule(&rule), Ok(Vec::new()));
    }

    #[test]
    fn rejects_forcing_unknown_format() {
        let mut rule = device_rule();
        rule.forced_format = Some(SampleFormat::Unknown("DSD".to_owned()));
        assert_eq!(
            validate_device_rule(&rule),
            Err(ValidationError::UnsupportedForcedFormat("DSD".to_owned()))
        );
    }

    #[test]
    fn rejects_duplicate_device_rules() {
        let state = AppState {
            devices: vec![device_rule(), device_rule()],
            ..AppState::default()
        };
        assert_eq!(
            validate_app_state(&state),
            Err(ValidationError::DuplicateDeviceRule(
                "alsa_output.usb.Focusrite".to_owned()
            ))
        );
    }

    #[test]
    fn rejects_out_of_range_resample_quality() {
        let state = AppState {
            resample: ResampleSettings { quality: 15 },
            ..AppState::default()
        };
        assert_eq!(
            validate_app_state(&state),
            Err(ValidationError::ResampleQualityOutOfRange(15))
        );
    }
}
