//! User-level Audioclock profile storage and generated audio config fragments.

use audioclock_core::{DeviceMatch, DeviceRule, Profile, SampleFormat, validate_clock};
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
    #[error("invalid profile: {0}")]
    InvalidProfile(#[from] audioclock_core::ValidationError),
    #[error("unsupported forced format {0}")]
    UnsupportedForcedFormat(SampleFormat),
    #[error("profile {0} was not found")]
    ProfileNotFound(String),
    #[error("profile {0} already exists")]
    DuplicateProfile(String),
    #[error("backup {0} was not found")]
    BackupNotFound(String),
    #[error("unsupported profile export format version {0}")]
    UnsupportedExportVersion(u32),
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
    pub app_config: PathBuf,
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
            app_config: dirs.config_dir().to_path_buf(),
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
            app_config: config_home.join("audioclock"),
            app_state: state_home.into().join("audioclock"),
            pipewire_conf_d: config_home.join("pipewire").join("pipewire.conf.d"),
            wireplumber_conf_d: config_home.join("wireplumber").join("wireplumber.conf.d"),
        }
    }

    pub fn profile_file(&self) -> PathBuf {
        self.app_config.join("config.toml")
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StoredConfig {
    #[serde(default)]
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCache {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_graph_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_force_rate: Option<u32>,
    #[serde(default)]
    pub last_allowed_rates: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileExport {
    pub format_version: u32,
    pub profile: Profile,
}

impl ProfileExport {
    pub const CURRENT_FORMAT_VERSION: u32 = 1;

    pub fn new(profile: Profile) -> Self {
        Self {
            format_version: Self::CURRENT_FORMAT_VERSION,
            profile,
        }
    }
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
    fn load_profiles(&self) -> Result<Vec<Profile>>;
    fn save_profile(&self, profile: &Profile) -> Result<()>;
    fn delete_profile(&self, profile_id: &str) -> Result<()>;
    fn duplicate_profile(&self, profile_id: &str, new_id: &str, new_name: &str) -> Result<Profile>;
    fn set_profile_enabled(&self, profile_id: &str, enabled: bool) -> Result<()>;
    fn export_profile(&self, profile_id: &str) -> Result<String>;
    fn import_profile(&self, input: &str, overwrite: bool) -> Result<Profile>;
    fn preview_profile(&self, profile: &Profile) -> Result<GeneratedConfigPreview>;
    fn apply_profile(&self, profile: &Profile) -> Result<ApplyReport>;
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
            &["audio.format", "audio.rate"],
            &mut conflicts,
        )?;
        Ok(conflicts)
    }

    fn load_config(&self) -> Result<StoredConfig> {
        let path = self.paths.profile_file();
        if !path.exists() {
            return Ok(StoredConfig::default());
        }
        let input = read_to_string(&path)?;
        Ok(toml::from_str(&input)?)
    }

    fn save_config(&self, config: &StoredConfig) -> Result<()> {
        write_toml_atomic(&self.paths.profile_file(), config)
    }
}

impl ConfigStore for FileConfigStore {
    fn load_profiles(&self) -> Result<Vec<Profile>> {
        Ok(self.load_config()?.profiles)
    }

    fn save_profile(&self, profile: &Profile) -> Result<()> {
        profile.validate()?;
        let mut config = self.load_config()?;
        if let Some(existing) = config
            .profiles
            .iter_mut()
            .find(|candidate| candidate.id == profile.id)
        {
            *existing = profile.clone();
        } else {
            config.profiles.push(profile.clone());
        }
        self.save_config(&config)
    }

    fn delete_profile(&self, profile_id: &str) -> Result<()> {
        let mut config = self.load_config()?;
        let original_len = config.profiles.len();
        config.profiles.retain(|profile| profile.id != profile_id);
        if config.profiles.len() == original_len {
            return Err(ConfigError::ProfileNotFound(profile_id.to_owned()));
        }
        self.save_config(&config)
    }

    fn duplicate_profile(&self, profile_id: &str, new_id: &str, new_name: &str) -> Result<Profile> {
        let mut config = self.load_config()?;
        if config.profiles.iter().any(|profile| profile.id == new_id) {
            return Err(ConfigError::DuplicateProfile(new_id.to_owned()));
        }
        let mut profile = config
            .profiles
            .iter()
            .find(|candidate| candidate.id == profile_id)
            .cloned()
            .ok_or_else(|| ConfigError::ProfileNotFound(profile_id.to_owned()))?;
        new_id.clone_into(&mut profile.id);
        new_name.clone_into(&mut profile.name);
        profile.enabled = false;
        profile.validate()?;
        config.profiles.push(profile.clone());
        self.save_config(&config)?;
        Ok(profile)
    }

    fn set_profile_enabled(&self, profile_id: &str, enabled: bool) -> Result<()> {
        let mut config = self.load_config()?;
        let Some(profile) = config
            .profiles
            .iter_mut()
            .find(|candidate| candidate.id == profile_id)
        else {
            return Err(ConfigError::ProfileNotFound(profile_id.to_owned()));
        };
        profile.enabled = enabled;
        self.save_config(&config)
    }

    fn export_profile(&self, profile_id: &str) -> Result<String> {
        let profile = self
            .load_profiles()?
            .into_iter()
            .find(|candidate| candidate.id == profile_id)
            .ok_or_else(|| ConfigError::ProfileNotFound(profile_id.to_owned()))?;
        Ok(toml::to_string_pretty(&ProfileExport::new(profile))?)
    }

    fn import_profile(&self, input: &str, overwrite: bool) -> Result<Profile> {
        let export: ProfileExport = toml::from_str(input)?;
        if export.format_version != ProfileExport::CURRENT_FORMAT_VERSION {
            return Err(ConfigError::UnsupportedExportVersion(export.format_version));
        }
        let profile = export.profile;
        profile.validate()?;

        let mut config = self.load_config()?;
        if let Some(existing) = config
            .profiles
            .iter_mut()
            .find(|candidate| candidate.id == profile.id)
        {
            if !overwrite {
                return Err(ConfigError::DuplicateProfile(profile.id));
            }
            *existing = profile.clone();
        } else {
            config.profiles.push(profile.clone());
        }
        self.save_config(&config)?;
        Ok(profile)
    }

    fn preview_profile(&self, profile: &Profile) -> Result<GeneratedConfigPreview> {
        Ok(GeneratedConfigPreview {
            pipewire_clock_path: self.paths.pipewire_clock_file(),
            pipewire_clock_contents: generate_pipewire_clock_fragment(profile)?,
            wireplumber_alsa_path: self.paths.wireplumber_alsa_file(),
            wireplumber_alsa_contents: generate_wireplumber_alsa_fragment(profile)?,
        })
    }

    fn apply_profile(&self, profile: &Profile) -> Result<ApplyReport> {
        profile.validate()?;
        let backup = self.backup_current_generated_files()?;

        let preview = self.preview_profile(profile)?;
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
            restart_recommended: !profile.device_rules.is_empty(),
        })
    }

    fn backup_current_generated_files(&self) -> Result<BackupId> {
        let id = BackupId(timestamp_id());
        let dest = self.paths.backup_dir().join(&id.0);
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

pub fn generate_pipewire_clock_fragment(profile: &Profile) -> Result<String> {
    validate_clock(&profile.clock)?;
    let rates = profile
        .clock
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
        profile.clock.default_rate, rates
    ))
}

pub fn generate_wireplumber_alsa_fragment(profile: &Profile) -> Result<String> {
    profile.validate()?;
    let mut output =
        String::from("# Generated by Audioclock. Do not edit by hand.\nmonitor.alsa.rules = [\n");

    for rule in &profile.device_rules {
        if rule.forced_format.is_none() && rule.forced_rate.is_none() {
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

fn write_toml_atomic(path: &Path, value: &StoredConfig) -> Result<()> {
    let encoded = toml::to_string_pretty(value)?;
    write_atomic(path, &encoded)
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

    fn profile() -> Profile {
        Profile {
            id: "main".to_owned(),
            name: "Main".to_owned(),
            clock: ClockConfig {
                default_rate: 48_000,
                allowed_rates: vec![44_100, 48_000, 96_000, 192_000],
                force_rate: Some(48_000),
            },
            device_rules: vec![DeviceRule {
                device_match: DeviceMatch::NodeName {
                    value: "alsa_output.test".to_owned(),
                },
                display_name: Some("Test Output".to_owned()),
                forced_format: Some(SampleFormat::S24_3LE),
                forced_rate: Some(96_000),
            }],
            enabled: true,
        }
    }

    #[test]
    fn generates_pipewire_clock_fragment() {
        let fragment = generate_pipewire_clock_fragment(&profile()).expect("fragment");

        assert!(fragment.contains("default.clock.rate = 48000"));
        assert!(fragment.contains("default.clock.allowed-rates = [ 44100 48000 96000 192000 ]"));
    }

    #[test]
    fn generates_wireplumber_alsa_fragment() {
        let fragment = generate_wireplumber_alsa_fragment(&profile()).expect("fragment");

        assert!(fragment.contains("node.name = \"alsa_output.test\""));
        assert!(fragment.contains("audio.format = \"S24_3LE\""));
        assert!(fragment.contains("audio.rate = 96000"));
    }

    #[test]
    fn saves_loads_and_applies_profile() {
        let temp = TempDir::new().expect("tempdir");
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        let store = FileConfigStore::new(paths.clone());
        let profile = profile();

        store.save_profile(&profile).expect("save profile");
        assert_eq!(
            store.load_profiles().expect("load profiles"),
            vec![profile.clone()]
        );

        let report = store.apply_profile(&profile).expect("apply");
        assert_eq!(report.pipewire_fragment, paths.pipewire_clock_file());
        assert!(paths.pipewire_clock_file().exists());
        assert!(paths.wireplumber_alsa_file().exists());
    }

    #[test]
    fn exports_and_imports_profile() {
        let temp = TempDir::new().expect("tempdir");
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        let store = FileConfigStore::new(paths);
        let profile = profile();

        store.save_profile(&profile).expect("save profile");
        let exported = store.export_profile("main").expect("export");
        store.delete_profile("main").expect("delete");
        let imported = store
            .import_profile(&exported, false)
            .expect("import exported profile");

        assert_eq!(imported, profile);
        assert_eq!(store.load_profiles().expect("profiles"), vec![profile]);
    }

    #[test]
    fn import_rejects_duplicate_without_overwrite() {
        let temp = TempDir::new().expect("tempdir");
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        let store = FileConfigStore::new(paths);
        let profile = profile();

        store.save_profile(&profile).expect("save profile");
        let exported = store.export_profile("main").expect("export");

        assert!(matches!(
            store.import_profile(&exported, false),
            Err(ConfigError::DuplicateProfile(id)) if id == "main"
        ));
    }

    #[test]
    fn duplicates_and_disables_profile_copy() {
        let temp = TempDir::new().expect("tempdir");
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        let store = FileConfigStore::new(paths);
        let profile = profile();

        store.save_profile(&profile).expect("save profile");
        let copy = store
            .duplicate_profile("main", "main-copy", "Main Copy")
            .expect("duplicate");

        assert_eq!(copy.id, "main-copy");
        assert_eq!(copy.name, "Main Copy");
        assert!(!copy.enabled);

        store
            .set_profile_enabled("main-copy", true)
            .expect("enable copy");
        let profiles = store.load_profiles().expect("profiles");
        assert!(
            profiles
                .iter()
                .any(|candidate| candidate.id == "main-copy" && candidate.enabled)
        );
    }

    #[test]
    fn preview_does_not_write_generated_files() {
        let temp = TempDir::new().expect("tempdir");
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        let store = FileConfigStore::new(paths.clone());

        let preview = store.preview_profile(&profile()).expect("preview");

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
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        let store = FileConfigStore::new(paths.clone());
        let profile = profile();

        store.apply_profile(&profile).expect("apply");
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
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        let store = FileConfigStore::new(paths);
        let cache = RuntimeCache {
            active_profile_id: Some("main".to_owned()),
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
