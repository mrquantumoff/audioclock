//! User-level Audioclock profile storage and generated audio config fragments.

use audioclock_core::{
    ClockConfig, DeviceMatch, DeviceRule, SampleFormat, ValidationError, ValidationWarning,
    validate_clock, validate_device_rules,
};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;
use thiserror::Error;

pub const PIPEWIRE_CLOCK_FILE: &str = "60-audioclock-clock.conf";
pub const WIREPLUMBER_ALSA_FILE: &str = "60-audioclock-alsa.conf";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not determine user config directories")]
    MissingProjectDirs,
    #[error("invalid config: {0}")]
    Validation(#[from] ValidationError),
    #[error("unsupported forced format {0}")]
    UnsupportedForcedFormat(SampleFormat),
    #[error("no device rule matches {0}")]
    DeviceRuleNotFound(String),
    #[error("backup {0} was not found")]
    BackupNotFound(String),
    #[error("unsupported config export format version {0}")]
    UnsupportedExportVersion(u32),
    #[error("could not parse live config fragment: {0}")]
    Parse(String),
    #[error("i/o error at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("service command failed: {program} {args:?}: {stderr}")]
    ServiceCommand {
        program: String,
        args: Vec<String>,
        stderr: String,
    },
    #[error("toml error: {0}")]
    TomlSerialize(#[from] toml::ser::Error),
    #[error("toml error: {0}")]
    TomlDeserialize(#[from] toml::de::Error),
}

pub type Result<T> = std::result::Result<T, ConfigError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    pub app_state: PathBuf,
    pub pipewire_conf_d: PathBuf,
    pub wireplumber_conf_d: PathBuf,
}

impl ConfigPaths {
    pub fn discover() -> Result<Self> {
        let dirs =
            ProjectDirs::from("", "", "audioclock").ok_or(ConfigError::MissingProjectDirs)?;
        let config_home = dirs
            .config_dir()
            .parent()
            .map(Path::to_path_buf)
            .ok_or(ConfigError::MissingProjectDirs)?;

        Ok(Self {
            app_state: dirs
                .state_dir()
                .unwrap_or_else(|| dirs.data_local_dir())
                .to_path_buf(),
            pipewire_conf_d: config_home.join("pipewire").join("pipewire.conf.d"),
            wireplumber_conf_d: config_home.join("wireplumber").join("wireplumber.conf.d"),
        })
    }

    pub fn for_base(config_home: impl Into<PathBuf>, state_home: impl Into<PathBuf>) -> Self {
        let config_home = config_home.into();
        Self {
            app_state: state_home.into().join("audioclock"),
            pipewire_conf_d: config_home.join("pipewire").join("pipewire.conf.d"),
            wireplumber_conf_d: config_home.join("wireplumber").join("wireplumber.conf.d"),
        }
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.app_state.join("backups")
    }

    pub fn runtime_cache_file(&self) -> PathBuf {
        self.app_state.join("runtime-cache.toml")
    }

    pub fn pipewire_clock_file(&self) -> PathBuf {
        self.pipewire_conf_d.join(PIPEWIRE_CLOCK_FILE)
    }

    pub fn wireplumber_alsa_file(&self) -> PathBuf {
        self.wireplumber_conf_d.join(WIREPLUMBER_ALSA_FILE)
    }
}

/// The complete user configuration: one graph-wide clock plus a flat list of
/// independent device rules. There is no profile layer — each device rule
/// stands on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StoredConfig {
    #[serde(default)]
    pub clock: ClockConfig,
    #[serde(default)]
    pub device_rules: Vec<DeviceRule>,
}

impl StoredConfig {
    /// Validate the clock and every device rule, returning non-fatal warnings.
    pub fn validate(&self) -> std::result::Result<Vec<ValidationWarning>, ValidationError> {
        let mut warnings = self.clock.validate()?;
        warnings.extend(validate_device_rules(&self.device_rules)?);
        Ok(warnings)
    }

    fn find_rule_mut(&mut self, key: &str) -> Option<&mut DeviceRule> {
        self.device_rules
            .iter_mut()
            .find(|rule| rule.device_match.key() == key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RuntimeCache {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_graph_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_force_rate: Option<u32>,
    #[serde(default)]
    pub last_allowed_rates: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigExport {
    pub format_version: u32,
    pub config: StoredConfig,
}

impl ConfigExport {
    pub const CURRENT_FORMAT_VERSION: u32 = 1;

    pub fn new(config: StoredConfig) -> Self {
        Self {
            format_version: Self::CURRENT_FORMAT_VERSION,
            config,
        }
    }
}

/// Serialize a config for export/sharing (the inverse of `import_config`).
pub fn export_string(config: &StoredConfig) -> Result<String> {
    Ok(toml::to_string_pretty(&ConfigExport::new(config.clone()))?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    pub pipewire_fragment: PathBuf,
    pub wireplumber_fragment: PathBuf,
    pub backup: BackupId,
    pub restart_recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedConfigPreview {
    pub pipewire_clock_path: PathBuf,
    pub pipewire_clock_contents: String,
    pub wireplumber_alsa_path: PathBuf,
    pub wireplumber_alsa_contents: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupId(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigConflict {
    pub path: PathBuf,
    pub key: String,
}

pub trait ConfigStore {
    fn load_config(&self) -> Result<StoredConfig>;
    fn save_config(&self, config: &StoredConfig) -> Result<()>;
    fn save_clock(&self, clock: &ClockConfig) -> Result<()>;
    /// Insert or update a single device rule, keyed by its device match.
    fn save_device_rule(&self, rule: &DeviceRule) -> Result<()>;
    fn delete_device_rule(&self, key: &str) -> Result<()>;
    fn export_config(&self) -> Result<String>;
    fn import_config(&self, input: &str) -> Result<StoredConfig>;
    fn preview(&self, config: &StoredConfig) -> Result<GeneratedConfigPreview>;
    fn apply(&self, config: &StoredConfig) -> Result<ApplyReport>;
    fn backup_current_generated_files(&self) -> Result<BackupId>;
    fn list_backups(&self) -> Result<Vec<BackupId>>;
    fn restore_backup(&self, backup: &BackupId) -> Result<()>;
    fn load_runtime_cache(&self) -> Result<Option<RuntimeCache>>;
    fn save_runtime_cache(&self, cache: &RuntimeCache) -> Result<()>;
    fn detect_conflicts(&self) -> Result<Vec<ConfigConflict>>;
}

#[derive(Debug, Clone)]
pub struct FileConfigStore {
    paths: ConfigPaths,
}

impl FileConfigStore {
    pub fn new(paths: ConfigPaths) -> Self {
        Self { paths }
    }

    pub fn paths(&self) -> &ConfigPaths {
        &self.paths
    }

    pub fn detect_conflicts(&self) -> Result<Vec<ConfigConflict>> {
        let mut conflicts = Vec::new();
        scan_conflicts(
            &self.paths.pipewire_conf_d,
            PIPEWIRE_CLOCK_FILE,
            &["default.clock.rate", "default.clock.allowed-rates"],
            &mut conflicts,
        )?;
        scan_conflicts(
            &self.paths.wireplumber_conf_d,
            WIREPLUMBER_ALSA_FILE,
            &["audio.format", "audio.rate", "audio.allowed-rates"],
            &mut conflicts,
        )?;
        Ok(conflicts)
    }

    fn read_config(&self) -> Result<StoredConfig> {
        let clock_path = self.paths.pipewire_clock_file();
        let alsa_path = self.paths.wireplumber_alsa_file();
        let clock = if clock_path.exists() {
            let input = read_to_string(&clock_path)?;
            Some(parse_pipewire_clock_fragment(&input).map_err(ConfigError::Parse)?)
        } else {
            None
        };
        let rules = if alsa_path.exists() {
            let input = read_to_string(&alsa_path)?;
            parse_wireplumber_alsa_fragment(&input).map_err(ConfigError::Parse)?
        } else {
            Vec::new()
        };
        Ok(StoredConfig {
            clock: clock.unwrap_or_default(),
            device_rules: rules,
        })
    }

    fn write_config(&self, config: &StoredConfig) -> Result<()> {
        let clock_fragment = generate_pipewire_clock_fragment(&config.clock)?;
        let alsa_fragment = generate_wireplumber_alsa_fragment(&config.device_rules)?;
        write_atomic(&self.paths.pipewire_clock_file(), &clock_fragment)?;
        write_atomic(&self.paths.wireplumber_alsa_file(), &alsa_fragment)?;
        Ok(())
    }
}

impl ConfigStore for FileConfigStore {
    fn load_config(&self) -> Result<StoredConfig> {
        self.read_config()
    }

    fn save_config(&self, config: &StoredConfig) -> Result<()> {
        config.validate()?;
        self.write_config(config)
    }

    fn save_clock(&self, clock: &ClockConfig) -> Result<()> {
        clock.validate()?;
        let mut config = self.read_config()?;
        config.clock = clock.clone();
        self.write_config(&config)
    }

    fn save_device_rule(&self, rule: &DeviceRule) -> Result<()> {
        rule.validate()?;
        let mut config = self.read_config()?;
        if let Some(existing) = config.find_rule_mut(rule.device_match.key()) {
            *existing = rule.clone();
        } else {
            config.device_rules.push(rule.clone());
        }
        self.write_config(&config)
    }

    fn delete_device_rule(&self, key: &str) -> Result<()> {
        let mut config = self.read_config()?;
        let original_len = config.device_rules.len();
        config
            .device_rules
            .retain(|rule| rule.device_match.key() != key);
        if config.device_rules.len() == original_len {
            return Err(ConfigError::DeviceRuleNotFound(key.to_owned()));
        }
        self.write_config(&config)
    }

    fn export_config(&self) -> Result<String> {
        export_string(&self.read_config()?)
    }

    fn import_config(&self, input: &str) -> Result<StoredConfig> {
        let export: ConfigExport = toml::from_str(input)?;
        if export.format_version != ConfigExport::CURRENT_FORMAT_VERSION {
            return Err(ConfigError::UnsupportedExportVersion(export.format_version));
        }
        export.config.validate()?;
        self.write_config(&export.config)?;
        // Re-read so the returned config matches what's actually persisted to the
        // live fragments (which is the source of truth for future loads).
        self.read_config()
    }

    fn preview(&self, config: &StoredConfig) -> Result<GeneratedConfigPreview> {
        Ok(GeneratedConfigPreview {
            pipewire_clock_path: self.paths.pipewire_clock_file(),
            pipewire_clock_contents: generate_pipewire_clock_fragment(&config.clock)?,
            wireplumber_alsa_path: self.paths.wireplumber_alsa_file(),
            wireplumber_alsa_contents: generate_wireplumber_alsa_fragment(&config.device_rules)?,
        })
    }

    fn apply(&self, config: &StoredConfig) -> Result<ApplyReport> {
        config.validate()?;
        let backup = self.backup_current_generated_files()?;

        let preview = self.preview(config)?;
        write_atomic(
            &preview.pipewire_clock_path,
            &preview.pipewire_clock_contents,
        )?;
        write_atomic(
            &preview.wireplumber_alsa_path,
            &preview.wireplumber_alsa_contents,
        )?;

        Ok(ApplyReport {
            pipewire_fragment: preview.pipewire_clock_path,
            wireplumber_fragment: preview.wireplumber_alsa_path,
            backup,
            restart_recommended: true,
        })
    }

    fn backup_current_generated_files(&self) -> Result<BackupId> {
        let id = BackupId(timestamp_id());
        let dest = self.paths.backup_dir().join(&id.0);
        ensure_dir(&self.paths.backup_dir())?;
        ensure_dir(&dest)?;

        copy_if_exists(
            &self.paths.pipewire_clock_file(),
            &dest.join(PIPEWIRE_CLOCK_FILE),
        )?;
        copy_if_exists(
            &self.paths.wireplumber_alsa_file(),
            &dest.join(WIREPLUMBER_ALSA_FILE),
        )?;

        Ok(id)
    }

    fn list_backups(&self) -> Result<Vec<BackupId>> {
        let backup_dir = self.paths.backup_dir();
        if !backup_dir.exists() {
            return Ok(Vec::new());
        }
        let mut backups = Vec::new();
        for entry in fs::read_dir(&backup_dir).map_err(|source| ConfigError::Io {
            path: backup_dir.clone(),
            source,
        })? {
            let path = entry
                .map_err(|source| ConfigError::Io {
                    path: backup_dir.clone(),
                    source,
                })?
                .path();
            if path.is_dir()
                && let Some(name) = path.file_name().and_then(OsStr::to_str)
            {
                backups.push(BackupId(name.to_owned()));
            }
        }
        backups.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(backups)
    }

    fn restore_backup(&self, backup: &BackupId) -> Result<()> {
        let src = self.paths.backup_dir().join(&backup.0);
        if !src.exists() {
            return Err(ConfigError::BackupNotFound(backup.0.clone()));
        }
        restore_one(
            &src.join(PIPEWIRE_CLOCK_FILE),
            &self.paths.pipewire_clock_file(),
        )?;
        restore_one(
            &src.join(WIREPLUMBER_ALSA_FILE),
            &self.paths.wireplumber_alsa_file(),
        )?;
        Ok(())
    }

    fn load_runtime_cache(&self) -> Result<Option<RuntimeCache>> {
        let path = self.paths.runtime_cache_file();
        if !path.exists() {
            return Ok(None);
        }
        let input = read_to_string(&path)?;
        Ok(Some(toml::from_str(&input)?))
    }

    fn save_runtime_cache(&self, cache: &RuntimeCache) -> Result<()> {
        let encoded = toml::to_string_pretty(cache)?;
        write_atomic(&self.paths.runtime_cache_file(), &encoded)
    }

    fn detect_conflicts(&self) -> Result<Vec<ConfigConflict>> {
        FileConfigStore::detect_conflicts(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserService {
    PipeWire,
    PipeWirePulse,
    WirePlumber,
}

impl UserService {
    pub const RESTART_ORDER: [Self; 3] = [Self::PipeWire, Self::PipeWirePulse, Self::WirePlumber];

    pub fn systemd_unit(self) -> &'static str {
        match self {
            Self::PipeWire => "pipewire.service",
            Self::PipeWirePulse => "pipewire-pulse.service",
            Self::WirePlumber => "wireplumber.service",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    Active,
    Inactive,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceStatus {
    pub service: UserService,
    pub state: ServiceState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartPlan {
    pub services: Vec<UserService>,
    pub warning: &'static str,
}

impl RestartPlan {
    pub fn from_statuses(statuses: &[ServiceStatus]) -> Self {
        let active: BTreeSet<UserService> = statuses
            .iter()
            .filter(|status| status.state == ServiceState::Active)
            .map(|status| status.service)
            .collect();
        let services = UserService::RESTART_ORDER
            .into_iter()
            .filter(|service| active.contains(service))
            .collect();

        Self {
            services,
            warning: "Active audio streams may drop while PipeWire and WirePlumber restart.",
        }
    }
}

impl Ord for UserService {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.systemd_unit().cmp(other.systemd_unit())
    }
}

impl PartialOrd for UserService {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

pub trait ServiceController {
    fn service_statuses(&self) -> Result<Vec<ServiceStatus>>;
    fn restart(&self, plan: &RestartPlan) -> Result<()>;
}

#[derive(Debug, Default, Clone)]
pub struct SystemctlUserServiceController;

impl ServiceController for SystemctlUserServiceController {
    fn service_statuses(&self) -> Result<Vec<ServiceStatus>> {
        UserService::RESTART_ORDER
            .into_iter()
            .map(|service| {
                Ok(ServiceStatus {
                    service,
                    state: systemctl_is_active(service)?,
                })
            })
            .collect()
    }

    fn restart(&self, plan: &RestartPlan) -> Result<()> {
        for service in &plan.services {
            systemctl_restart(*service)?;
        }
        Ok(())
    }
}

fn systemctl_is_active(service: UserService) -> Result<ServiceState> {
    let output = Command::new("systemctl")
        .args(["--user", "is-active", service.systemd_unit()])
        .output()
        .map_err(|source| ConfigError::Io {
            path: PathBuf::from("systemctl"),
            source,
        })?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let state = match stdout.trim() {
        "active" => ServiceState::Active,
        "inactive" | "failed" | "activating" | "deactivating" => ServiceState::Inactive,
        "unknown" => ServiceState::Missing,
        _ if output.status.success() => ServiceState::Unknown,
        _ => ServiceState::Missing,
    };
    Ok(state)
}

fn systemctl_restart(service: UserService) -> Result<()> {
    let args = ["--user", "restart", service.systemd_unit()];
    let output = Command::new("systemctl")
        .args(args)
        .output()
        .map_err(|source| ConfigError::Io {
            path: PathBuf::from("systemctl"),
            source,
        })?;

    if !output.status.success() {
        return Err(ConfigError::ServiceCommand {
            program: "systemctl".to_owned(),
            args: args.iter().map(ToString::to_string).collect(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }

    Ok(())
}

pub fn generate_pipewire_clock_fragment(clock: &ClockConfig) -> Result<String> {
    validate_clock(clock)?;
    let rates = clock
        .allowed_rates
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(" ");

    Ok(format!(
        "# Generated by Audioclock. Do not edit by hand.\n\
context.properties = {{\n\
    default.clock.rate = {}\n\
    default.clock.allowed-rates = [ {} ]\n\
}}\n",
        clock.default_rate, rates
    ))
}

pub fn generate_wireplumber_alsa_fragment(rules: &[DeviceRule]) -> Result<String> {
    validate_device_rules(rules)?;
    let mut output =
        String::from("# Generated by Audioclock. Do not edit by hand.\nmonitor.alsa.rules = [\n");

    for rule in rules {
        // Disabled rules and rules with nothing to override produce no output,
        // so each rule contributes independently.
        if !rule.enabled || !rule.has_overrides() {
            continue;
        }
        output.push_str(&wireplumber_rule(rule)?);
    }

    output.push_str("]\n");
    Ok(output)
}

fn wireplumber_rule(rule: &DeviceRule) -> Result<String> {
    let (key, value) = match &rule.device_match {
        DeviceMatch::NodeName { value } => ("node.name", value),
        DeviceMatch::DeviceName { value } => ("device.name", value),
    };

    let mut props = Vec::new();
    if let Some(format) = &rule.forced_format {
        let Some(value) = format.wireplumber_value() else {
            return Err(ConfigError::UnsupportedForcedFormat(format.clone()));
        };
        props.push(format!("      audio.format = \"{value}\""));
    }
    if let Some(rate) = rule.forced_rate {
        props.push(format!("      audio.rate = {rate}"));
    }
    if !rule.allowed_rates.is_empty() {
        let rates = rule
            .allowed_rates
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        props.push(format!("      audio.allowed-rates = [ {rates} ]"));
    }

    Ok(format!(
        "  {{\n\
    matches = [ {{ {} = \"{}\" }} ]\n\
    actions = {{\n\
      update-props = {{\n{}\n\
      }}\n\
    }}\n\
  }}\n",
        key,
        escape_wp_string(value),
        props.join("\n")
    ))
}

fn escape_wp_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Parse a `PipeWire` `60-audioclock-clock.conf` fragment back into a `ClockConfig`.
///
/// The format produced by `generate_pipewire_clock_fragment` is:
///
/// ```text
/// context.properties = {
///     default.clock.rate = 48000
///     default.clock.allowed-rates = [ 44100 48000 96000 ]
/// }
/// ```
///
/// `clock.force-rate` is intentionally not parsed: it is a runtime `PipeWire`
/// metadata property, not part of the persisted file, so the live fragment
/// cannot tell us what the user is currently forcing.
pub fn parse_pipewire_clock_fragment(input: &str) -> std::result::Result<ClockConfig, String> {
    let mut default_rate = None;
    let mut allowed_rates: Vec<u32> = Vec::new();

    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim().trim_end_matches(',');

        match key {
            "default.clock.rate" => default_rate = value.parse().ok(),
            "default.clock.allowed-rates" => {
                allowed_rates = parse_rate_list(value);
            }
            _ => {}
        }
    }

    let default_rate =
        default_rate.ok_or_else(|| "clock fragment is missing `default.clock.rate`".to_owned())?;
    if allowed_rates.is_empty() {
        return Err("clock fragment has empty `default.clock.allowed-rates`".to_owned());
    }

    Ok(ClockConfig {
        default_rate,
        allowed_rates,
        force_rate: None,
    })
}

/// Parse a `WirePlumber` `60-audioclock-alsa.conf` fragment back into device rules.
///
/// The format produced by `generate_wireplumber_alsa_fragment` is a `monitor.alsa.rules`
/// array whose entries look like:
///
/// ```text
///   {
///     matches = [ { node.name = "alsa_output.usb" } ]
///     actions = {
///       update-props = {
///         audio.format = "S24LE"
///         audio.rate = 96000
///         audio.allowed-rates = [ 48000 96000 ]
///       }
///     }
///   }
/// ```
pub fn parse_wireplumber_alsa_fragment(
    input: &str,
) -> std::result::Result<Vec<DeviceRule>, String> {
    let mut rules = Vec::new();
    let mut pending: Option<PendingRule> = None;

    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let stripped = line.trim_end_matches(',');

        if let Some(rest) = strip_prefix(stripped, "matches = [") {
            if let Some(rule) = pending.as_mut() {
                rule.match_key = parse_single_match(rest);
            }
            continue;
        }
        if let Some(rest) = strip_prefix(stripped, "audio.format =") {
            if let Some(rule) = pending.as_mut() {
                rule.forced_format = Some(unquote(rest));
            }
            continue;
        }
        if let Some(rest) = strip_prefix(stripped, "audio.rate =") {
            if let Some(rule) = pending.as_mut()
                && let Ok(rate) = rest.trim().parse()
            {
                rule.forced_rate = Some(rate);
            }
            continue;
        }
        if let Some(rest) = strip_prefix(stripped, "audio.allowed-rates =") {
            if let Some(rule) = pending.as_mut() {
                rule.allowed_rates = parse_rate_list(rest);
            }
            continue;
        }

        match stripped {
            "{" => {
                if pending.is_none() {
                    pending = Some(PendingRule::default());
                } else {
                    return Err("nested block inside device rule".to_owned());
                }
            }
            "}" => {
                if let Some(rule) = pending.take() {
                    rules.push(rule.into_device_rule()?);
                }
            }
            _ => {}
        }
    }

    if pending.is_some() {
        return Err("unterminated device rule block".to_owned());
    }

    Ok(rules)
}

#[derive(Debug, Default)]
struct PendingRule {
    match_key: Option<(String, String)>,
    forced_format: Option<String>,
    forced_rate: Option<u32>,
    allowed_rates: Vec<u32>,
}

impl PendingRule {
    fn into_device_rule(self) -> std::result::Result<DeviceRule, String> {
        let (kind, value) = self
            .match_key
            .ok_or_else(|| "device rule is missing a matches entry".to_owned())?;
        let device_match = match kind.as_str() {
            "node.name" => DeviceMatch::NodeName { value },
            "device.name" => DeviceMatch::DeviceName { value },
            other => return Err(format!("unsupported match key `{other}`")),
        };
        let forced_format = self
            .forced_format
            .map(|raw| parse_sample_format_token(&raw))
            .transpose()?
            .flatten();
        Ok(DeviceRule {
            device_match,
            enabled: true,
            display_name: None,
            forced_format,
            forced_rate: self.forced_rate,
            allowed_rates: self.allowed_rates,
        })
    }
}

fn parse_sample_format_token(raw: &str) -> std::result::Result<Option<SampleFormat>, String> {
    if raw.is_empty() {
        return Ok(None);
    }
    let parsed = match raw {
        "S16LE" => SampleFormat::S16LE,
        "S24LE" => SampleFormat::S24LE,
        "S24_3LE" => SampleFormat::S24_3LE,
        "S32LE" => SampleFormat::S32LE,
        "F32LE" => SampleFormat::F32LE,
        other => return Err(format!("unsupported forced format `{other}`")),
    };
    Ok(Some(parsed))
}

fn parse_single_match(input: &str) -> Option<(String, String)> {
    let trimmed = input
        .trim()
        .trim_end_matches(']')
        .trim_end_matches(',')
        .trim();
    let (key, value) = trimmed.split_once('=')?;
    let key = key.trim().trim_matches('{').trim().to_owned();
    let value = unquote(value);
    Some((key, value))
}

fn strip_prefix<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = input.strip_prefix(prefix)?;
    Some(rest.trim())
}

fn unquote(input: &str) -> String {
    let trimmed = input.trim();
    let body = trimmed
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim()
        .trim_start_matches(',')
        .trim();
    let stripped = body
        .strip_prefix('"')
        .and_then(|rest| rest.find('"').map(|end| &rest[..end]))
        .unwrap_or(body);
    unescape_wp_string(stripped)
}

fn unescape_wp_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        if character == '\\' {
            match chars.next() {
                Some('\\') | None => out.push('\\'),
                Some('"') => out.push('"'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(character);
        }
    }
    out
}

fn parse_rate_list(value: &str) -> Vec<u32> {
    value
        .trim_matches(|character| matches!(character, '[' | ']'))
        .split(|character: char| character.is_ascii_whitespace() || character == ',')
        .filter_map(|token| token.trim().parse().ok())
        .collect()
}

fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    ensure_dir(parent)?;
    let mut temp = NamedTempFile::new_in(parent).map_err(|source| ConfigError::Io {
        path: parent.to_path_buf(),
        source,
    })?;
    temp.write_all(contents.as_bytes())
        .map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    temp.persist(path).map_err(|error| ConfigError::Io {
        path: path.to_path_buf(),
        source: error.error,
    })?;
    Ok(())
}

fn ensure_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn read_to_string(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn copy_if_exists(src: &Path, dest: &Path) -> Result<()> {
    if src.exists() {
        fs::copy(src, dest).map_err(|source| ConfigError::Io {
            path: dest.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

fn restore_one(src: &Path, dest: &Path) -> Result<()> {
    if src.exists() {
        let parent = dest.parent().unwrap_or_else(|| Path::new("."));
        ensure_dir(parent)?;
        fs::copy(src, dest).map_err(|source| ConfigError::Io {
            path: dest.to_path_buf(),
            source,
        })?;
    } else if dest.exists() {
        fs::remove_file(dest).map_err(|source| ConfigError::Io {
            path: dest.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

fn timestamp_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    format!("backup-{millis}")
}

fn scan_conflicts(
    dir: &Path,
    audioclock_file: &str,
    keys: &[&str],
    conflicts: &mut Vec<ConfigConflict>,
) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }

    for entry in fs::read_dir(dir).map_err(|source| ConfigError::Io {
        path: dir.to_path_buf(),
        source,
    })? {
        let path = entry
            .map_err(|source| ConfigError::Io {
                path: dir.to_path_buf(),
                source,
            })?
            .path();
        if path.file_name().and_then(|name| name.to_str()) == Some(audioclock_file) {
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let Ok(contents) = fs::read_to_string(&path) else {
            continue;
        };
        for key in keys {
            if contents.contains(key) {
                conflicts.push(ConfigConflict {
                    path: path.clone(),
                    key: (*key).to_owned(),
                });
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioclock_core::{ClockConfig, DeviceMatch, DeviceRule, SampleFormat};
    use pretty_assertions::assert_eq;
    use tempfile::TempDir;

    fn clock() -> ClockConfig {
        ClockConfig {
            default_rate: 48_000,
            allowed_rates: vec![44_100, 48_000, 96_000, 192_000],
            force_rate: None,
        }
    }

    fn device_rule() -> DeviceRule {
        DeviceRule {
            device_match: DeviceMatch::NodeName {
                value: "alsa_output.test".to_owned(),
            },
            enabled: true,
            display_name: None,
            forced_format: Some(SampleFormat::S24_3LE),
            forced_rate: Some(96_000),
            allowed_rates: vec![48_000, 96_000],
        }
    }

    fn config() -> StoredConfig {
        StoredConfig {
            clock: clock(),
            device_rules: vec![device_rule()],
        }
    }

    fn store_for(temp: &TempDir) -> (ConfigPaths, FileConfigStore) {
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        (paths.clone(), FileConfigStore::new(paths))
    }

    #[test]
    fn generates_pipewire_clock_fragment() {
        let fragment = generate_pipewire_clock_fragment(&clock()).expect("fragment");

        assert!(fragment.contains("default.clock.rate = 48000"));
        assert!(fragment.contains("default.clock.allowed-rates = [ 44100 48000 96000 192000 ]"));
    }

    #[test]
    fn parses_pipewire_clock_fragment_round_trip() {
        let fragment = generate_pipewire_clock_fragment(&clock()).expect("fragment");
        let parsed = parse_pipewire_clock_fragment(&fragment).expect("parse");

        assert_eq!(parsed, clock());
    }

    #[test]
    fn parses_wireplumber_alsa_fragment_round_trip() {
        let fragment = generate_wireplumber_alsa_fragment(&[device_rule()]).expect("fragment");
        let parsed = parse_wireplumber_alsa_fragment(&fragment).expect("parse");

        assert_eq!(parsed, vec![device_rule()]);
    }

    #[test]
    fn parses_empty_wireplumber_alsa_fragment() {
        let parsed = parse_wireplumber_alsa_fragment(
            "# Generated by Audioclock. Do not edit by hand.\nmonitor.alsa.rules = [\n]\n",
        )
        .expect("parse");
        assert!(parsed.is_empty());
    }

    #[test]
    fn pipewire_clock_fragment_parser_rejects_missing_rate() {
        let err = parse_pipewire_clock_fragment("context.properties = {}\n").unwrap_err();
        assert!(err.contains("default.clock.rate"));
    }

    #[test]
    fn generates_wireplumber_alsa_fragment() {
        let fragment = generate_wireplumber_alsa_fragment(&[device_rule()]).expect("fragment");

        assert!(fragment.contains("node.name = \"alsa_output.test\""));
        assert!(fragment.contains("audio.format = \"S24_3LE\""));
        assert!(fragment.contains("audio.rate = 96000"));
        assert!(fragment.contains("audio.allowed-rates = [ 48000 96000 ]"));
    }

    #[test]
    fn generates_allowed_rates_only_device_rule() {
        let mut rule = device_rule();
        rule.forced_format = None;
        rule.forced_rate = None;
        rule.allowed_rates = vec![44_100, 48_000];

        let fragment = generate_wireplumber_alsa_fragment(&[rule]).expect("fragment");

        assert!(fragment.contains("node.name = \"alsa_output.test\""));
        assert!(fragment.contains("audio.allowed-rates = [ 44100 48000 ]"));
        assert!(!fragment.contains("audio.format"));
        assert!(!fragment.contains("audio.rate ="));
    }

    #[test]
    fn disabled_rules_are_omitted_from_fragment() {
        let mut rule = device_rule();
        rule.enabled = false;

        let fragment = generate_wireplumber_alsa_fragment(&[rule]).expect("fragment");

        assert!(!fragment.contains("alsa_output.test"));
    }

    #[test]
    fn saves_loads_and_applies_config() {
        let temp = TempDir::new().expect("tempdir");
        let (paths, store) = store_for(&temp);
        let config = config();

        store.save_config(&config).expect("save config");
        assert_eq!(store.load_config().expect("load config"), config);

        let report = store.apply(&config).expect("apply");
        assert_eq!(report.pipewire_fragment, paths.pipewire_clock_file());
        assert!(report.restart_recommended);
        assert!(paths.pipewire_clock_file().exists());
        assert!(paths.wireplumber_alsa_file().exists());
    }

    #[test]
    fn creates_missing_pipewire_and_wireplumber_directories() {
        let temp = TempDir::new().expect("tempdir");
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));

        // None of the conf.d directories exist yet.
        assert!(!paths.pipewire_conf_d.exists());
        assert!(!paths.wireplumber_conf_d.exists());

        let store = FileConfigStore::new(paths.clone());
        store.save_config(&config()).expect("save");

        // The save itself materialises the live fragment directories.
        assert!(paths.pipewire_conf_d.exists());
        assert!(paths.wireplumber_conf_d.exists());
        assert!(paths.pipewire_clock_file().exists());
        assert!(paths.wireplumber_alsa_file().exists());
    }

    #[test]
    fn loads_defaults_when_no_live_fragments_exist() {
        let temp = TempDir::new().expect("tempdir");
        let (_paths, store) = store_for(&temp);

        let loaded = store.load_config().expect("load");
        assert_eq!(loaded, StoredConfig::default());
    }

    #[test]
    fn saves_clock_and_device_rules_independently() {
        let temp = TempDir::new().expect("tempdir");
        let (_paths, store) = store_for(&temp);

        store.save_clock(&clock()).expect("save clock");
        store.save_device_rule(&device_rule()).expect("save rule");

        // Saving a second rule with its own overrides does not disturb the first.
        let other = DeviceRule {
            device_match: DeviceMatch::DeviceName {
                value: "alsa_card.other".to_owned(),
            },
            enabled: true,
            display_name: None,
            forced_format: Some(SampleFormat::S32LE),
            forced_rate: Some(192_000),
            allowed_rates: vec![48_000, 192_000],
        };
        store.save_device_rule(&other).expect("save other rule");

        let loaded = store.load_config().expect("load");
        assert_eq!(loaded.clock, clock());
        assert_eq!(loaded.device_rules.len(), 2);

        // Updating one rule in place keeps the others untouched.
        let mut updated = device_rule();
        updated.forced_rate = Some(48_000);
        updated.allowed_rates = vec![48_000];
        store.save_device_rule(&updated).expect("update rule");
        let loaded = store.load_config().expect("reload");
        assert_eq!(loaded.device_rules.len(), 2);
        assert_eq!(loaded.device_rules[0].forced_rate, Some(48_000));
    }

    #[test]
    fn deletes_individual_device_rules() {
        let temp = TempDir::new().expect("tempdir");
        let (_paths, store) = store_for(&temp);
        store.save_device_rule(&device_rule()).expect("save rule");

        let loaded = store.load_config().expect("load");
        assert_eq!(loaded.device_rules.len(), 1);

        store
            .delete_device_rule("alsa_output.test")
            .expect("delete rule");
        assert!(store.load_config().expect("reload").device_rules.is_empty());

        assert!(matches!(
            store.delete_device_rule("missing"),
            Err(ConfigError::DeviceRuleNotFound(key)) if key == "missing"
        ));
    }

    #[test]
    fn exports_and_imports_config() {
        let temp = TempDir::new().expect("tempdir");
        let (_paths, store) = store_for(&temp);
        let config = config();

        store.save_config(&config).expect("save config");
        let exported = store.export_config().expect("export");
        assert!(exported.contains("format_version"));

        let temp2 = TempDir::new().expect("tempdir");
        let (_paths2, store2) = store_for(&temp2);
        let imported = store2.import_config(&exported).expect("import config");

        assert_eq!(imported, config);
        assert_eq!(store2.load_config().expect("config"), config);
    }

    #[test]
    fn import_rejects_unsupported_version() {
        let temp = TempDir::new().expect("tempdir");
        let (_paths, store) = store_for(&temp);

        assert!(matches!(
            store.import_config("format_version = 99\n[config]\n"),
            Err(ConfigError::UnsupportedExportVersion(99))
        ));
    }

    #[test]
    fn preview_does_not_write_generated_files() {
        let temp = TempDir::new().expect("tempdir");
        let (paths, store) = store_for(&temp);

        let preview = store.preview(&config()).expect("preview");

        assert_eq!(preview.pipewire_clock_path, paths.pipewire_clock_file());
        assert!(
            preview
                .pipewire_clock_contents
                .contains("default.clock.rate")
        );
        assert!(!paths.pipewire_clock_file().exists());
        assert!(!paths.wireplumber_alsa_file().exists());
    }

    #[test]
    fn backup_and_restore_generated_files() {
        let temp = TempDir::new().expect("tempdir");
        let (paths, store) = store_for(&temp);

        store.apply(&config()).expect("apply");
        let backup = store.backup_current_generated_files().expect("backup");
        fs::write(paths.pipewire_clock_file(), "changed").expect("overwrite");

        assert!(
            store
                .list_backups()
                .expect("list backups")
                .contains(&backup)
        );
        store.restore_backup(&backup).expect("restore");
        let restored = fs::read_to_string(paths.pipewire_clock_file()).expect("read");
        assert!(restored.contains("default.clock.rate = 48000"));
    }

    #[test]
    fn runtime_cache_round_trips() {
        let temp = TempDir::new().expect("tempdir");
        let (_paths, store) = store_for(&temp);
        let cache = RuntimeCache {
            last_graph_rate: Some(48_000),
            last_force_rate: None,
            last_allowed_rates: vec![44_100, 48_000],
        };

        assert_eq!(store.load_runtime_cache().expect("empty cache"), None);
        store.save_runtime_cache(&cache).expect("save cache");

        assert_eq!(store.load_runtime_cache().expect("cache"), Some(cache));
    }

    #[test]
    fn detects_conflicts_outside_generated_files() {
        let temp = TempDir::new().expect("tempdir");
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        fs::create_dir_all(&paths.pipewire_conf_d).expect("mkdir");
        fs::write(
            paths.pipewire_conf_d.join("50-user.conf"),
            "context.properties = { default.clock.rate = 44100 }",
        )
        .expect("write");
        fs::write(paths.pipewire_clock_file(), "default.clock.rate = 48000").expect("write");

        let store = FileConfigStore::new(paths);
        let conflicts = store.detect_conflicts().expect("conflicts");

        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].key, "default.clock.rate");
    }

    #[test]
    fn restart_plan_uses_active_services_in_required_order() {
        let plan = RestartPlan::from_statuses(&[
            ServiceStatus {
                service: UserService::WirePlumber,
                state: ServiceState::Active,
            },
            ServiceStatus {
                service: UserService::PipeWirePulse,
                state: ServiceState::Inactive,
            },
            ServiceStatus {
                service: UserService::PipeWire,
                state: ServiceState::Active,
            },
        ]);

        assert_eq!(
            plan.services,
            vec![UserService::PipeWire, UserService::WirePlumber]
        );
        assert!(plan.warning.contains("streams may drop"));
    }
}
