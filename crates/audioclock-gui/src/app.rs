//! The libcosmic application: state, messages, update logic, and the
//! subscriptions that bridge the PipeWire backend and filesystem config watcher
//! into iced's async runtime.
//!
//! The view rendering lives in [`crate::view`]; this module owns everything
//! that mutates state or talks to the outside world.

use crate::backend::{self, BackendEvent, Command, CommandSender, Snapshot};
use crate::release::{self, LatestRelease, ReleaseStatus};
use crate::system::{self, AlsaState, PersistOutcome};
use crate::watcher::{self, WatcherEvent};
use audioclock_core::model::{
    AppState, COMMON_RATES, ClockSettings, DeviceMatch, DeviceRule, ResampleSettings, SampleFormat,
};
use audioclock_core::validate::{ValidationError, ValidationWarning, validate_app_state};
use audioclock_core::{conflict::Conflict, store};
use cosmic::iced::futures::{SinkExt, StreamExt};
use cosmic::iced::time::{self, Duration};
use cosmic::iced::{self, Subscription};
use cosmic::prelude::*;
use cosmic::widget::{icon, nav_bar};
use cosmic::{Core, executor};
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

/// libcosmic wraps our [`Message`] as `cosmic::Action<Message>` at the runtime
/// boundary; this alias keeps the `update`/`init` return types readable.
type Task<T> = cosmic::app::Task<T>;

/// The five top-level views, in sidebar order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Clock,
    Devices,
    System,
    About,
}

impl Tab {
    pub const ALL: [Tab; 5] = [
        Tab::Overview,
        Tab::Clock,
        Tab::Devices,
        Tab::System,
        Tab::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Clock => "Clock & Quality",
            Tab::Devices => "Devices",
            Tab::System => "System",
            Tab::About => "About",
        }
    }

    /// A freedesktop symbolic icon name for the nav-bar entry.
    pub fn icon(self) -> &'static str {
        match self {
            Tab::Overview => "audio-volume-high-symbolic",
            Tab::Clock => "preferences-system-time-symbolic",
            Tab::Devices => "audio-speakers-symbolic",
            Tab::System => "utilities-system-monitor-symbolic",
            Tab::About => "help-about-symbolic",
        }
    }
}

/// Curated one-click presets for common audio setups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockPreset {
    Balanced,
    LowLatency,
    HiResAdaptive,
    Studio96Fixed,
}

impl ClockPreset {
    pub const ALL: [ClockPreset; 4] = [
        ClockPreset::Balanced,
        ClockPreset::LowLatency,
        ClockPreset::HiResAdaptive,
        ClockPreset::Studio96Fixed,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::LowLatency => "Low Latency",
            Self::HiResAdaptive => "Hi-Res Adaptive",
            Self::Studio96Fixed => "Studio 96 kHz",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Balanced => "48 kHz adaptive · 1024 frames",
            Self::LowLatency => "48 kHz adaptive · 128 frames (~2.7 ms)",
            Self::HiResAdaptive => "44.1–384 kHz adaptive · 1024 frames",
            Self::Studio96Fixed => "96 kHz locked · 256 frames (~2.7 ms)",
        }
    }

    pub fn settings(self) -> ClockSettings {
        match self {
            Self::Balanced => ClockSettings::default(),
            Self::LowLatency => ClockSettings {
                default_rate: 48_000,
                allowed_rates: vec![44_100, 48_000, 96_000],
                force_rate: None,
                default_quantum: 128,
                min_quantum: 32,
                max_quantum: 1024,
                force_quantum: Some(128),
            },
            Self::HiResAdaptive => ClockSettings {
                default_rate: 48_000,
                allowed_rates: COMMON_RATES.to_vec(),
                force_rate: None,
                default_quantum: 1024,
                min_quantum: 64,
                max_quantum: 8192,
                force_quantum: None,
            },
            Self::Studio96Fixed => ClockSettings {
                default_rate: 96_000,
                allowed_rates: vec![48_000, 96_000],
                force_rate: Some(96_000),
                default_quantum: 256,
                min_quantum: 64,
                max_quantum: 2048,
                force_quantum: None,
            },
        }
    }
}

/// Live connection state of the PipeWire backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected { is_mock: bool },
    Reconnecting(String),
}

/// A pick-list choice for a forced sample format: "Auto" plus each forceable
/// format. Wrapping [`SampleFormat`] lets the list carry the "no override" case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatChoice {
    Auto,
    Fixed(SampleFormat),
}

impl FormatChoice {
    pub fn all() -> Vec<FormatChoice> {
        std::iter::once(FormatChoice::Auto)
            .chain(
                SampleFormat::FORCEABLE
                    .iter()
                    .cloned()
                    .map(FormatChoice::Fixed),
            )
            .collect()
    }
}

impl fmt::Display for FormatChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatChoice::Auto => f.write_str("Auto (follow stream)"),
            FormatChoice::Fixed(format) => write!(f, "{format} ({}-bit)", bits(format)),
        }
    }
}

fn bits(format: &SampleFormat) -> String {
    format
        .bit_depth()
        .map_or_else(|| "?".to_owned(), |b| b.to_string())
}

/// A pick-list choice for a forced rate: "Auto" plus each common rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateChoice {
    Auto,
    Fixed(u32),
}

impl RateChoice {
    pub fn all() -> Vec<RateChoice> {
        std::iter::once(RateChoice::Auto)
            .chain(COMMON_RATES.iter().copied().map(RateChoice::Fixed))
            .collect()
    }
}

impl fmt::Display for RateChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RateChoice::Auto => f.write_str("Auto (follow graph)"),
            RateChoice::Fixed(rate) => write!(f, "{}Hz", fmt_rate(*rate)),
        }
    }
}

/// Render a rate as e.g. `48 k` / `44.1 k` for compact display (`{}Hz` -> `48 kHz`).
pub fn fmt_rate(rate: u32) -> String {
    if rate.is_multiple_of(1000) {
        format!("{} k", rate / 1000)
    } else {
        format!("{:.1} k", f64::from(rate) / 1000.0)
    }
}

/// Format latency in milliseconds cleanly (`0.33 ms`, `2.7 ms`, `21.3 ms`).
pub fn fmt_latency(rate: u32, quantum: u32) -> String {
    let ms = backend::latency_ms(rate, quantum);
    if ms < 1.0 {
        format!("{ms:.2} ms")
    } else {
        format!("{ms:.1} ms")
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    // Navigation & window shell.
    OpenTab(Tab),
    ConfigureDevice(String),
    ToggleNavBar,

    // Backend lifecycle / live data.
    BackendReady(CommandSender),
    Backend(BackendEvent),
    AlsaLoaded(BTreeMap<u32, AlsaState>),
    Tick,

    // Real-time filesystem watcher.
    Watcher(WatcherEvent),
    ExternalConfigLoaded(Result<Option<AppState>, String>),
    AcceptExternalConfig,
    DismissExternalConfig,

    // Clock & resampler editing.
    ApplyClockPreset(ClockPreset),
    DefaultRateSelected(u32),
    AllowedRateToggled(u32, bool),
    ForceRateToggled(bool),
    ForceRateSelected(u32),
    DefaultQuantumSelected(u32),
    MinQuantumSelected(u32),
    MaxQuantumSelected(u32),
    ForceQuantumToggled(bool),
    ForceQuantumSelected(u32),
    AutoApplyLiveToggled(bool),
    ApplyClockLive,
    SyncClockFromLive,
    ResampleQualityChanged(u8),
    ResetResampleQuality,

    // Device-rule editing.
    AddDeviceRuleFor(String),
    RemoveDeviceRule(usize),
    DeviceFormatSelected(usize, FormatChoice),
    DeviceRateSelected(usize, RateChoice),
    DeviceAllowedRateToggled(usize, u32, bool),
    DeviceDisableSuspendToggled(usize, bool),

    // Persistence and services.
    Persist,
    Persisted {
        saved_state: AppState,
        result: Result<PersistOutcome, String>,
        requires_restart: bool,
    },
    RestartServices,
    Restarted(Result<(), String>),
    DismissRestartBanner,
    Revert,

    // System & diagnostics.
    RefreshDiagnostics,
    DiagnosticsLoaded(Vec<Conflict>, Vec<PathBuf>),
    ToggleConfigPreview,

    // About & updates.
    CheckLatestRelease,
    LatestReleaseLoaded(Result<Option<LatestRelease>, String>),
    OpenUrl(String),
}

/// A short, user-facing status line shown in the footer, with a severity so the
/// view can colour it.
#[derive(Debug, Clone)]
pub struct StatusLine {
    pub text: String,
    pub kind: StatusKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Success,
    Error,
}

impl StatusLine {
    fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: StatusKind::Info,
        }
    }
    fn success(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: StatusKind::Success,
        }
    }
    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: StatusKind::Error,
        }
    }
}

/// The whole application state.
pub struct App {
    /// libcosmic's shared application state (theme, window, header bar…).
    core: Core,
    /// The nav-bar sidebar model; each entry carries its [`Tab`] as data.
    nav: nav_bar::Model,
    /// The active tab, mirrored from the nav model for the view functions.
    pub tab: Tab,
    /// The configuration being edited in the UI.
    pub edited: AppState,
    /// The last-persisted configuration, for the "unsaved changes" indicator.
    pub saved: AppState,
    /// If `config.toml` changed externally while the user had unsaved UI edits,
    /// hold the new disk state here until the user chooses Reload or Keep.
    pub pending_external_config: Option<AppState>,
    /// If an external edit left `config.toml` unparseable, surface it cleanly.
    pub external_config_error: Option<String>,
    /// When true, valid graph-clock changes push to PipeWire immediately.
    pub auto_apply_live: bool,
    /// Whether saved changes include device rules or resampler settings that
    /// require restarting audio services to take effect.
    pub needs_restart: bool,
    /// True while a `systemctl --user restart` call is in flight.
    pub restarting: bool,
    /// Live PipeWire connection status.
    pub connection: ConnectionState,
    /// The most recent live view of the graph, if the backend is connected.
    pub live: Option<Snapshot>,
    /// Actual ALSA hardware state, keyed by card index.
    pub alsa: BTreeMap<u32, AlsaState>,
    /// Handle for sending commands to the backend, once it is ready.
    pub backend: Option<CommandSender>,
    pub status: StatusLine,
    pub conflicts: Vec<Conflict>,
    pub backups: Vec<PathBuf>,
    /// Path to `config.toml`, shown in System view.
    pub config_path: Option<PathBuf>,
    /// Whether the generated drop-in preview is expanded in System view.
    pub show_config_preview: bool,
    /// Whether COSMIC's built-in `navbar-*-symbolic` icons are installed.
    has_native_nav_toggle: bool,
    /// State of the GitHub latest-release check shown in About.
    pub release_status: ReleaseStatus,
}

impl cosmic::Application for App {
    type Executor = executor::Default;
    type Flags = ();
    type Message = Message;

    const APP_ID: &'static str = "dev.mrquantumoff.Audioclock";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    /// Boot the app: load persisted config (or defaults), build the sidebar, and
    /// kick off the first diagnostics scan.
    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        core.set_header_title("Audioclock".to_owned());

        let has_native_nav_toggle = crate::icons::has_native_nav_toggle_icons();

        let (saved, initial_error) = match store::load() {
            Ok(state) => (state, None),
            Err(err) => (AppState::default(), Some(err.to_string())),
        };

        let mut nav = nav_bar::Model::default();
        for tab in Tab::ALL {
            nav.insert()
                .text(tab.label())
                .icon(icon::from_name(tab.icon()))
                .data(tab);
        }
        nav.activate_position(0);

        let app = App {
            core,
            nav,
            tab: Tab::Overview,
            edited: saved.clone(),
            saved,
            pending_external_config: None,
            external_config_error: initial_error,
            auto_apply_live: true,
            needs_restart: false,
            restarting: false,
            connection: ConnectionState::Connecting,
            live: None,
            alsa: BTreeMap::new(),
            backend: None,
            status: StatusLine::info("Connecting to PipeWire…"),
            conflicts: Vec::new(),
            backups: Vec::new(),
            config_path: store::config_path().ok(),
            show_config_preview: false,
            has_native_nav_toggle,
            release_status: ReleaseStatus::Idle,
        };
        (app, diagnostics_task())
    }

    /// Use COSMIC's native header toggle only when its icons exist; on other
    /// desktops we provide a visible toggle button in [`Self::header_start`].
    fn nav_bar_enabled(&self) -> bool {
        self.has_native_nav_toggle
    }

    /// Hand the nav-bar sidebar to libcosmic so it renders and manages it.
    fn nav_model(&self) -> Option<&nav_bar::Model> {
        Some(&self.nav)
    }

    /// A sidebar entry was clicked: activate it and switch tabs.
    fn on_nav_select(&mut self, id: nav_bar::Id) -> Task<Message> {
        self.nav.activate(id);
        if let Some(&tab) = self.nav.active_data::<Tab>() {
            self.tab = tab;
            if tab == Tab::System {
                return diagnostics_task();
            }
            if tab == Tab::About && matches!(self.release_status, ReleaseStatus::Idle) {
                self.release_status = ReleaseStatus::Checking;
                return check_latest_release_task();
            }
        }
        Task::none()
    }

    /// Sidebar toggle button at the start of the header bar (outside COSMIC).
    fn header_start(&self) -> Vec<Element<'_, Message>> {
        crate::view::header_start(self)
    }

    /// The global Save / Revert actions, placed at the end of the header bar.
    fn header_end(&self) -> Vec<Element<'_, Message>> {
        crate::view::header_end(self)
    }

    /// The persistent status line, shown across the bottom of the window.
    fn footer(&self) -> Option<Element<'_, Message>> {
        Some(crate::view::footer(self))
    }

    /// Stop the backend thread cleanly as the window closes.
    fn on_app_exit(&mut self) -> Option<Message> {
        if let Some(backend) = &self.backend {
            backend.send(Command::Terminate);
        }
        None
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(backend_worker),
            watcher::subscription().map(Message::Watcher),
            time::every(Duration::from_secs(2)).map(|_| Message::Tick),
            iced::event::listen_with(|event, status, _| {
                if status != iced::event::Status::Ignored {
                    return None;
                }
                let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key, modifiers, ..
                }) = event
                else {
                    return None;
                };
                let is_ctrl_b = modifiers.command()
                    && !modifiers.alt()
                    && !modifiers.shift()
                    && matches!(key.as_ref(), iced::keyboard::Key::Character("b" | "B"));
                let is_f9 = modifiers.is_empty()
                    && key == iced::keyboard::Key::Named(iced::keyboard::key::Named::F9);
                (is_ctrl_b || is_f9).then_some(Message::ToggleNavBar)
            }),
        ])
    }

    #[allow(clippy::too_many_lines)] // one arm per message is clearer flat
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenTab(tab) => self.select_tab(tab),
            Message::ConfigureDevice(node_name) => {
                self.ensure_device_rule(&node_name);
                self.select_tab(Tab::Devices)
            }
            Message::ToggleNavBar => {
                self.core.nav_bar_toggle();
                Task::none()
            }

            Message::BackendReady(sender) => {
                self.backend = Some(sender.clone());
                sender.send(Command::Refresh);
                Task::none()
            }
            Message::Backend(BackendEvent::Connected { is_mock }) => {
                self.connection = ConnectionState::Connected { is_mock };
                self.status = StatusLine::info(if is_mock {
                    "Connected to mock backend (no PipeWire)."
                } else {
                    "Connected to PipeWire."
                });
                Task::none()
            }
            Message::Backend(BackendEvent::Disconnected(reason)) => {
                self.live = None;
                self.connection = ConnectionState::Reconnecting(reason.clone());
                let status = if reason.contains("Reconnecting") {
                    reason
                } else {
                    format!("{reason} Reconnecting…")
                };
                self.status = StatusLine::info(status);
                Task::none()
            }
            Message::Backend(BackendEvent::Snapshot(snapshot)) => {
                let cards: Vec<u32> = snapshot
                    .devices
                    .iter()
                    .filter_map(|d| d.alsa_card)
                    .collect();
                self.live = Some(snapshot);
                alsa_task(cards)
            }
            Message::Backend(BackendEvent::Error(err)) => {
                self.status = StatusLine::error(err);
                Task::none()
            }
            Message::AlsaLoaded(states) => {
                self.alsa = states;
                Task::none()
            }
            Message::Tick => {
                if let Some(snapshot) = &self.live {
                    let cards: Vec<u32> = snapshot
                        .devices
                        .iter()
                        .filter_map(|d| d.alsa_card)
                        .collect();
                    return alsa_task(cards);
                }
                Task::none()
            }

            Message::Watcher(WatcherEvent::ConfigChanged) => reload_config_task(),
            Message::Watcher(WatcherEvent::DiagnosticsChanged) => diagnostics_task(),
            Message::ExternalConfigLoaded(Ok(None)) => {
                // File was removed or temporarily unlinked by an editor; do not wipe state.
                self.external_config_error = None;
                Task::none()
            }
            Message::ExternalConfigLoaded(Ok(Some(loaded))) => {
                self.external_config_error = None;
                if loaded == self.saved {
                    self.pending_external_config = None;
                    return Task::none();
                }

                if !self.is_dirty() {
                    let clock_changed = loaded.clock != self.edited.clock;
                    self.saved = loaded.clone();
                    self.edited = loaded;
                    self.pending_external_config = None;
                    if clock_changed
                        && self.auto_apply_live
                        && self.validation_error().is_none()
                        && self.push_clock_live_silent()
                    {
                        self.status = StatusLine::success(
                            "Reloaded config.toml and applied clock live to PipeWire.",
                        );
                    } else {
                        self.status = StatusLine::info("Reloaded changes from config.toml.");
                    }
                    return diagnostics_task();
                }

                self.pending_external_config = Some(loaded);
                self.status =
                    StatusLine::info("config.toml changed on disk while you have unsaved edits.");
                Task::none()
            }
            Message::ExternalConfigLoaded(Err(err)) => {
                self.external_config_error = Some(err);
                Task::none()
            }
            Message::AcceptExternalConfig => {
                if let Some(external) = self.pending_external_config.take() {
                    let clock_changed = external.clock != self.edited.clock;
                    self.saved = external.clone();
                    self.edited = external;
                    if clock_changed && self.auto_apply_live && self.validation_error().is_none() {
                        self.push_clock_live_silent();
                    }
                    self.status = StatusLine::info("Reloaded config.toml from disk.");
                }
                Task::none()
            }
            Message::DismissExternalConfig => {
                if let Some(external) = self.pending_external_config.take() {
                    self.saved = external;
                }
                self.status = StatusLine::info("Kept your in-app edits.");
                Task::none()
            }

            Message::ApplyClockPreset(preset) => {
                self.edited.clock = preset.settings();
                self.after_clock_edit(format!("Selected {} preset.", preset.title()));
                Task::none()
            }
            Message::DefaultRateSelected(rate) => {
                self.edited.clock.default_rate = rate;
                self.after_clock_edit(format!("Default rate set to {}Hz.", fmt_rate(rate)));
                Task::none()
            }
            Message::AllowedRateToggled(rate, on) => {
                if !on && self.edited.clock.allowed_rates.len() <= 1 {
                    self.status =
                        StatusLine::info("At least one allowed rate must remain enabled.");
                    return Task::none();
                }
                toggle_rate(&mut self.edited.clock.allowed_rates, rate, on);
                let allowed = &self.edited.clock.allowed_rates;
                if !allowed.contains(&self.edited.clock.default_rate)
                    && let Some(first) = allowed.first().copied()
                {
                    self.edited.clock.default_rate = first;
                }
                if let Some(force) = self.edited.clock.force_rate
                    && !self.edited.clock.allowed_rates.contains(&force)
                {
                    self.edited.clock.force_rate = None;
                }
                self.after_clock_edit("Updated allowed sample rates.");
                Task::none()
            }
            Message::ForceRateToggled(on) => {
                self.edited.clock.force_rate = on.then_some(self.edited.clock.default_rate);
                self.after_clock_edit(if on {
                    "Locked graph sample rate."
                } else {
                    "Sample rate set to adaptive."
                });
                Task::none()
            }
            Message::ForceRateSelected(rate) => {
                self.edited.clock.force_rate = Some(rate);
                self.after_clock_edit(format!("Locked sample rate to {}Hz.", fmt_rate(rate)));
                Task::none()
            }
            Message::DefaultQuantumSelected(q) => {
                self.edited.clock.default_quantum = q;
                if q < self.edited.clock.min_quantum {
                    self.edited.clock.min_quantum = q;
                }
                if q > self.edited.clock.max_quantum {
                    self.edited.clock.max_quantum = q;
                }
                self.after_clock_edit(format!("Default buffer set to {q} frames."));
                Task::none()
            }
            Message::MinQuantumSelected(q) => {
                self.edited.clock.min_quantum = q;
                if self.edited.clock.max_quantum < q {
                    self.edited.clock.max_quantum = q;
                }
                if self.edited.clock.default_quantum < q {
                    self.edited.clock.default_quantum = q;
                }
                self.after_clock_edit(format!("Minimum buffer set to {q} frames."));
                Task::none()
            }
            Message::MaxQuantumSelected(q) => {
                self.edited.clock.max_quantum = q;
                if self.edited.clock.min_quantum > q {
                    self.edited.clock.min_quantum = q;
                }
                if self.edited.clock.default_quantum > q {
                    self.edited.clock.default_quantum = q;
                }
                self.after_clock_edit(format!("Maximum buffer set to {q} frames."));
                Task::none()
            }
            Message::ForceQuantumToggled(on) => {
                self.edited.clock.force_quantum = on.then_some(self.edited.clock.default_quantum);
                self.after_clock_edit(if on {
                    "Locked buffer size."
                } else {
                    "Buffer size set to adaptive."
                });
                Task::none()
            }
            Message::ForceQuantumSelected(q) => {
                self.edited.clock.force_quantum = Some(q);
                self.after_clock_edit(format!("Locked buffer size to {q} frames."));
                Task::none()
            }
            Message::AutoApplyLiveToggled(on) => {
                self.auto_apply_live = on;
                if on
                    && self.clock_differs_from_live()
                    && self.validation_error().is_none()
                    && self.push_clock_live_silent()
                {
                    self.status = StatusLine::success("Live sync enabled and applied to PipeWire.");
                } else {
                    self.status = StatusLine::info(if on {
                        "Clock edits will apply live to PipeWire automatically."
                    } else {
                        "Manual mode: click “Apply Live” to push clock changes."
                    });
                }
                Task::none()
            }
            Message::ApplyClockLive => self.apply_clock_live(),
            Message::SyncClockFromLive => {
                if let Some(live) = &self.live {
                    self.edited.clock = live.settings.to_clock_settings(&self.edited.clock);
                    self.status =
                        StatusLine::info("Loaded current live PipeWire clock into editor.");
                }
                Task::none()
            }

            Message::ResampleQualityChanged(quality) => {
                self.edited.resample = ResampleSettings { quality };
                Task::none()
            }
            Message::ResetResampleQuality => {
                self.edited.resample = ResampleSettings::default();
                self.status = StatusLine::info("Reset resampler quality to PipeWire default (4).");
                Task::none()
            }

            Message::AddDeviceRuleFor(node_name) => {
                self.ensure_device_rule(&node_name);
                Task::none()
            }
            Message::RemoveDeviceRule(index) => {
                if index < self.edited.devices.len() {
                    self.edited.devices.remove(index);
                }
                Task::none()
            }
            Message::DeviceFormatSelected(index, choice) => {
                if let Some(rule) = self.edited.devices.get_mut(index) {
                    rule.forced_format = match choice {
                        FormatChoice::Auto => None,
                        FormatChoice::Fixed(format) => Some(format),
                    };
                }
                Task::none()
            }
            Message::DeviceRateSelected(index, choice) => {
                if let Some(rule) = self.edited.devices.get_mut(index) {
                    rule.forced_rate = match choice {
                        RateChoice::Auto => None,
                        RateChoice::Fixed(rate) => {
                            if !rule.allowed_rates.is_empty() && !rule.allowed_rates.contains(&rate)
                            {
                                toggle_rate(&mut rule.allowed_rates, rate, true);
                            }
                            Some(rate)
                        }
                    };
                }
                Task::none()
            }
            Message::DeviceAllowedRateToggled(index, rate, on) => {
                if let Some(rule) = self.edited.devices.get_mut(index) {
                    toggle_rate(&mut rule.allowed_rates, rate, on);
                    if !rule.allowed_rates.is_empty()
                        && let Some(forced) = rule.forced_rate
                        && !rule.allowed_rates.contains(&forced)
                    {
                        rule.forced_rate = None;
                    }
                }
                Task::none()
            }
            Message::DeviceDisableSuspendToggled(index, on) => {
                if let Some(rule) = self.edited.devices.get_mut(index) {
                    rule.disable_suspend = on;
                }
                Task::none()
            }

            Message::Persist => self.persist(),
            Message::Persisted {
                saved_state,
                result: Ok(outcome),
                requires_restart,
            } => {
                self.saved = saved_state;
                self.pending_external_config = None;
                self.external_config_error = None;
                if requires_restart {
                    self.needs_restart = true;
                }
                // If auto-apply is enabled and live graph still differs, sync it too.
                if self.auto_apply_live && self.clock_differs_from_live() {
                    self.push_clock_live_silent();
                }
                self.status = StatusLine::success(describe_persist(&outcome, requires_restart));
                diagnostics_task()
            }
            Message::Persisted {
                result: Err(err), ..
            } => {
                self.status = StatusLine::error(format!("Could not save: {err}"));
                Task::none()
            }
            Message::RestartServices => {
                self.restarting = true;
                self.status = StatusLine::info("Restarting PipeWire & WirePlumber…");
                cosmic::task::future(async {
                    Message::Restarted(system::restart_services().map_err(|e| e.to_string()))
                })
            }
            Message::Restarted(Ok(())) => {
                self.restarting = false;
                self.needs_restart = false;
                if let Some(backend) = &self.backend {
                    backend.send(Command::Reconnect);
                }
                self.status = StatusLine::success("Audio services restarted and reconnecting.");
                diagnostics_task()
            }
            Message::Restarted(Err(err)) => {
                self.restarting = false;
                self.status = StatusLine::error(format!("Restart failed: {err}"));
                Task::none()
            }
            Message::DismissRestartBanner => {
                self.needs_restart = false;
                Task::none()
            }
            Message::Revert => {
                let clock_changed = self.edited.clock != self.saved.clock;
                self.edited = self.saved.clone();
                if clock_changed && self.auto_apply_live && self.validation_error().is_none() {
                    self.push_clock_live_silent();
                }
                self.status = StatusLine::info("Reverted to the saved configuration.");
                Task::none()
            }

            Message::RefreshDiagnostics => diagnostics_task(),
            Message::DiagnosticsLoaded(conflicts, backups) => {
                self.conflicts = conflicts;
                self.backups = backups;
                Task::none()
            }
            Message::ToggleConfigPreview => {
                self.show_config_preview = !self.show_config_preview;
                Task::none()
            }

            Message::CheckLatestRelease => {
                if matches!(self.release_status, ReleaseStatus::Checking) {
                    return Task::none();
                }
                self.release_status = ReleaseStatus::Checking;
                check_latest_release_task()
            }
            Message::LatestReleaseLoaded(Ok(Some(release))) => {
                self.release_status = ReleaseStatus::Checked(release);
                Task::none()
            }
            Message::LatestReleaseLoaded(Ok(None)) => {
                self.release_status = ReleaseStatus::NoReleases;
                Task::none()
            }
            Message::LatestReleaseLoaded(Err(err)) => {
                self.release_status = ReleaseStatus::Error(err);
                Task::none()
            }
            Message::OpenUrl(url) => {
                if let Err(err) = release::open_url(&url) {
                    self.status = StatusLine::error(err);
                }
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        // Match libcosmic's condensed behavior when using our custom nav toggle.
        if !self.has_native_nav_toggle && self.core.is_condensed() && self.core.nav_bar_active() {
            return cosmic::widget::space().into();
        }
        crate::view::content(self)
    }
}

impl App {
    /// Whether the navigation sidebar is currently expanded/visible.
    pub fn is_nav_bar_active(&self) -> bool {
        self.core.nav_bar_active()
    }

    /// Whether libcosmic's built-in header-bar nav toggle is active.
    pub fn has_native_nav_toggle(&self) -> bool {
        self.has_native_nav_toggle
    }

    /// Switch to `tab` and keep the COSMIC nav bar synchronized.
    fn select_tab(&mut self, tab: Tab) -> Task<Message> {
        self.tab = tab;
        if let Some(pos) = Tab::ALL.iter().position(|t| *t == tab) {
            self.nav.activate_position(pos as u16);
        }
        if self.core.is_condensed() {
            self.core.nav_bar_set_toggled(false);
        }
        if tab == Tab::System {
            return diagnostics_task();
        }
        if tab == Tab::About && matches!(self.release_status, ReleaseStatus::Idle) {
            self.release_status = ReleaseStatus::Checking;
            return check_latest_release_task();
        }
        Task::none()
    }

    /// Whether the edited config differs from what is on disk.
    pub fn is_dirty(&self) -> bool {
        self.edited != self.saved
    }

    /// Whether the live PipeWire graph differs from the edited clock settings.
    pub fn clock_differs_from_live(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| !live.settings.matches_clock(&self.edited.clock))
    }

    /// The preset matching the current edited clock settings, if any.
    pub fn active_preset(&self) -> Option<ClockPreset> {
        ClockPreset::ALL
            .into_iter()
            .find(|preset| preset.settings() == self.edited.clock)
    }

    /// Effective rate used for calculating latency previews in the Clock editor.
    pub fn edited_effective_rate(&self) -> u32 {
        self.edited
            .clock
            .force_rate
            .unwrap_or(self.edited.clock.default_rate)
    }

    /// Current validation warnings (empty when the config is also invalid).
    pub fn warnings(&self) -> Vec<ValidationWarning> {
        validate_app_state(&self.edited).unwrap_or_default()
    }

    /// Current validation error, if the edited config is invalid.
    pub fn validation_error(&self) -> Option<ValidationError> {
        validate_app_state(&self.edited).err()
    }

    /// Look up the rule matching a PipeWire `node.name`, if any.
    pub fn rule_for_node(&self, node_name: &str) -> Option<&DeviceRule> {
        self.edited
            .devices
            .iter()
            .find(|r| r.device_match.value() == node_name)
    }

    /// After any clock mutation, push to PipeWire automatically when live sync
    /// is enabled and the clock config is valid.
    fn after_clock_edit(&mut self, message: impl Into<String>) {
        let msg = message.into();
        if self.auto_apply_live
            && self.backend.is_some()
            && matches!(self.connection, ConnectionState::Connected { .. })
            && self.validation_error().is_none()
        {
            self.push_clock_live_silent();
            self.status = StatusLine::success(format!("{msg} Applied live."));
        } else {
            self.status = StatusLine::info(msg);
        }
    }

    /// Send edited clock metadata directly to PipeWire without changing status.
    /// Returns `true` if connected and the command was sent.
    fn push_clock_live_silent(&self) -> bool {
        if !matches!(self.connection, ConnectionState::Connected { .. }) {
            return false;
        }
        if let Some(backend) = &self.backend {
            backend.send(Command::SetSettings(live_clock_pairs(&self.edited)));
            true
        } else {
            false
        }
    }

    /// Push the edited graph clock onto the live `settings` metadata.
    fn apply_clock_live(&mut self) -> Task<Message> {
        if let Some(err) = self.validation_error() {
            self.status = StatusLine::error(format!("Invalid clock: {err}"));
            return Task::none();
        }
        if !self.push_clock_live_silent() {
            self.status = StatusLine::error("Not connected to PipeWire.");
            return Task::none();
        }
        self.status = StatusLine::success("Applied clock settings live to PipeWire.");
        Task::none()
    }

    /// Ensure a device rule exists for `node_name`, creating one if absent.
    fn ensure_device_rule(&mut self, node_name: &str) {
        let already = self
            .edited
            .devices
            .iter()
            .any(|r| r.device_match.value() == node_name);
        if already {
            return;
        }
        let display_name = self
            .live
            .as_ref()
            .and_then(|s| s.devices.iter().find(|d| d.node_name == node_name))
            .map(|d| d.description.clone());
        let mut rule = DeviceRule::new(DeviceMatch::NodeName {
            value: node_name.to_owned(),
        });
        rule.display_name = display_name;
        self.edited.devices.push(rule);
    }

    /// Validate and write every fragment to disk.
    fn persist(&mut self) -> Task<Message> {
        if let Some(err) = self.validation_error() {
            self.status = StatusLine::error(format!("Cannot save: {err}"));
            return Task::none();
        }
        let requires_restart = self.edited.devices != self.saved.devices
            || self.edited.resample != self.saved.resample;
        let state = self.edited.clone();
        cosmic::task::future(async move {
            let result = system::apply_persistent(&state).map_err(|e| e.to_string());
            Message::Persisted {
                saved_state: state,
                result,
                requires_restart,
            }
        })
    }
}

/// Build the `settings`-metadata key/value pairs for a live clock apply.
///
/// `None` values clear a key; forcing off must actively clear `clock.force-*`
/// (set to 0) or a previously-forced value would linger.
fn live_clock_pairs(state: &AppState) -> Vec<(String, Option<String>)> {
    let clock = &state.clock;
    let allowed = clock
        .allowed_rates
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    vec![
        (
            "clock.rate".to_owned(),
            Some(clock.default_rate.to_string()),
        ),
        (
            "clock.allowed-rates".to_owned(),
            Some(format!("[ {allowed} ]")),
        ),
        (
            "clock.force-rate".to_owned(),
            Some(clock.force_rate.unwrap_or(0).to_string()),
        ),
        (
            "clock.quantum".to_owned(),
            Some(clock.default_quantum.to_string()),
        ),
        (
            "clock.min-quantum".to_owned(),
            Some(clock.min_quantum.to_string()),
        ),
        (
            "clock.max-quantum".to_owned(),
            Some(clock.max_quantum.to_string()),
        ),
        (
            "clock.force-quantum".to_owned(),
            Some(clock.force_quantum.unwrap_or(0).to_string()),
        ),
    ]
}

/// Add or remove `rate` from a rate list, keeping it sorted and unique.
fn toggle_rate(rates: &mut Vec<u32>, rate: u32, on: bool) {
    if on {
        if !rates.contains(&rate) {
            rates.push(rate);
            rates.sort_unstable();
        }
    } else {
        rates.retain(|r| *r != rate);
    }
}

fn describe_persist(outcome: &PersistOutcome, requires_restart: bool) -> String {
    let mut parts = vec![format!("Saved {} config file(s)", outcome.written.len())];
    if !outcome.removed.is_empty() {
        parts.push(format!("removed {}", outcome.removed.len()));
    }
    if requires_restart {
        parts.push("restart audio services to apply device/resampler changes".to_owned());
    } else {
        parts.push("changes will persist across reboots".to_owned());
    }
    parts.join(" · ")
}

fn reload_config_task() -> Task<Message> {
    cosmic::task::future(async {
        let res = match store::config_path() {
            Ok(path) if path.exists() => {
                store::load_from(&path).map(Some).map_err(|e| e.to_string())
            }
            Ok(_) => Ok(None),
            Err(err) => Err(err.to_string()),
        };
        Message::ExternalConfigLoaded(res)
    })
}

fn diagnostics_task() -> Task<Message> {
    cosmic::task::future(async {
        let conflicts = system::scan_conflicts().unwrap_or_default();
        let backups = system::list_backups().unwrap_or_default();
        Message::DiagnosticsLoaded(conflicts, backups)
    })
}

fn alsa_task(cards: Vec<u32>) -> Task<Message> {
    cosmic::task::future(async move {
        Message::AlsaLoaded(
            cards
                .into_iter()
                .map(|card| (card, system::read_alsa_state(card)))
                .collect::<BTreeMap<_, _>>(),
        )
    })
}

fn check_latest_release_task() -> Task<Message> {
    cosmic::task::future(async {
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("audioclock-release-check".to_owned())
            .spawn(move || {
                let _ = tx.send(release::fetch_latest_release());
            });
        if let Err(err) = spawned {
            return Message::LatestReleaseLoaded(Err(format!(
                "Could not start update check thread: {err}"
            )));
        }
        match rx.await {
            Ok(result) => Message::LatestReleaseLoaded(result),
            Err(_) => Message::LatestReleaseLoaded(Err(
                "Update check interrupted before finishing.".to_owned(),
            )),
        }
    })
}

/// The subscription worker: spawns the backend on its own thread and forwards
/// its events into iced as [`Message`]s, first handing the app the command
/// sender via [`Message::BackendReady`].
fn backend_worker() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(
        100,
        |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let (event_tx, mut event_rx) =
                iced::futures::channel::mpsc::unbounded::<BackendEvent>();
            let sender = backend::spawn(event_tx);
            if output.send(Message::BackendReady(sender)).await.is_err() {
                return;
            }
            while let Some(event) = event_rx.next().await {
                if output.send(Message::Backend(event)).await.is_err() {
                    break;
                }
            }
        },
    )
}
