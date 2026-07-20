//! The libcosmic application: state, messages, update logic, and the
//! subscription that bridges the PipeWire backend into iced's async runtime.
//!
//! The view rendering lives in [`crate::view`]; this module owns everything
//! that mutates state or talks to the outside world.
//!
//! We implement [`cosmic::Application`] rather than driving iced directly so the
//! app is a first-class COSMIC citizen: the header bar, the nav-bar sidebar, and
//! the light/dark theme plus accent colour are all provided and themed by
//! libcosmic, matching the rest of the desktop.

use crate::backend::{self, BackendEvent, Command, CommandSender, Snapshot};
use crate::system::{self, AlsaState, PersistOutcome};
use audioclock_core::model::{
    AppState, COMMON_RATES, DeviceMatch, DeviceRule, ResampleSettings, SampleFormat,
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
    Status,
    Clock,
    Devices,
    Resample,
    Diagnostics,
}

impl Tab {
    pub const ALL: [Tab; 5] = [
        Tab::Status,
        Tab::Clock,
        Tab::Devices,
        Tab::Resample,
        Tab::Diagnostics,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Status => "Status",
            Tab::Clock => "Graph Clock",
            Tab::Devices => "Devices",
            Tab::Resample => "Resampler",
            Tab::Diagnostics => "Diagnostics",
        }
    }

    /// A freedesktop symbolic icon name for the nav-bar entry.
    pub fn icon(self) -> &'static str {
        match self {
            Tab::Status => "emblem-synchronizing-symbolic",
            Tab::Clock => "preferences-system-time-symbolic",
            Tab::Devices => "audio-speakers-symbolic",
            Tab::Resample => "media-playlist-shuffle-symbolic",
            Tab::Diagnostics => "utilities-system-monitor-symbolic",
        }
    }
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
            RateChoice::Fixed(rate) => write!(f, "{} Hz", fmt_rate(*rate)),
        }
    }
}

/// Render a rate as e.g. `48 kHz` / `44.1 kHz` for compact display.
pub fn fmt_rate(rate: u32) -> String {
    if rate.is_multiple_of(1000) {
        format!("{} k", rate / 1000)
    } else {
        format!("{:.1} k", f64::from(rate) / 1000.0)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    // Backend lifecycle / live data.
    BackendReady(CommandSender),
    Backend(BackendEvent),
    AlsaLoaded(BTreeMap<u32, AlsaState>),
    Tick,

    // Clock editing.
    DefaultRateSelected(u32),
    AllowedRateToggled(u32, bool),
    ForceRateToggled(bool),
    ForceRateSelected(u32),
    DefaultQuantumSelected(u32),
    MinQuantumSelected(u32),
    MaxQuantumSelected(u32),
    ForceQuantumToggled(bool),
    ForceQuantumSelected(u32),
    ApplyClockLive,

    // Resample editing.
    ResampleQualityChanged(u8),

    // Device-rule editing.
    AddDevicePicked(String),
    AddDeviceRule,
    RemoveDeviceRule(usize),
    DeviceFormatSelected(usize, FormatChoice),
    DeviceRateSelected(usize, RateChoice),
    DeviceAllowedRateToggled(usize, u32, bool),

    // Persistence and services.
    Persist,
    Persisted(Result<PersistOutcome, String>),
    RestartServices,
    Restarted(Result<(), String>),
    Revert,

    // Diagnostics.
    RefreshDiagnostics,
    DiagnosticsLoaded(Vec<Conflict>, Vec<PathBuf>),
}

/// A short, user-facing status line shown in the header, with a severity so the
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
    /// The most recent live view of the graph, if the backend is connected.
    pub live: Option<Snapshot>,
    /// Actual ALSA hardware state, keyed by card index.
    pub alsa: BTreeMap<u32, AlsaState>,
    /// Handle for sending commands to the backend, once it is ready.
    pub backend: Option<CommandSender>,
    pub status: StatusLine,
    pub conflicts: Vec<Conflict>,
    pub backups: Vec<PathBuf>,
    /// Node name selected in the "add device rule" picker.
    pub add_device_pick: Option<String>,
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
    fn init(core: Core, _flags: ()) -> (Self, Task<Message>) {
        let saved = store::load().unwrap_or_default();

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
            tab: Tab::Status,
            edited: saved.clone(),
            saved,
            live: None,
            alsa: BTreeMap::new(),
            backend: None,
            status: StatusLine::info("Connecting to PipeWire…"),
            conflicts: Vec::new(),
            backups: Vec::new(),
            add_device_pick: None,
        };
        (app, diagnostics_task())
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
            if tab == Tab::Diagnostics {
                return diagnostics_task();
            }
        }
        Task::none()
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
            time::every(Duration::from_secs(3)).map(|_| Message::Tick),
        ])
    }

    #[allow(clippy::too_many_lines)] // one arm per message is clearer flat
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::BackendReady(sender) => {
                self.backend = Some(sender.clone());
                sender.send(Command::Refresh);
                self.status = StatusLine::info("Connected to PipeWire.");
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

            Message::DefaultRateSelected(rate) => {
                self.edited.clock.default_rate = rate;
                Task::none()
            }
            Message::AllowedRateToggled(rate, on) => {
                toggle_rate(&mut self.edited.clock.allowed_rates, rate, on);
                // Keep default/force within the allowed set.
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
                Task::none()
            }
            Message::ForceRateToggled(on) => {
                self.edited.clock.force_rate = on.then(|| {
                    self.edited
                        .clock
                        .allowed_rates
                        .first()
                        .copied()
                        .unwrap_or(self.edited.clock.default_rate)
                });
                Task::none()
            }
            Message::ForceRateSelected(rate) => {
                self.edited.clock.force_rate = Some(rate);
                Task::none()
            }
            Message::DefaultQuantumSelected(q) => {
                self.edited.clock.default_quantum = q;
                Task::none()
            }
            Message::MinQuantumSelected(q) => {
                self.edited.clock.min_quantum = q;
                Task::none()
            }
            Message::MaxQuantumSelected(q) => {
                self.edited.clock.max_quantum = q;
                Task::none()
            }
            Message::ForceQuantumToggled(on) => {
                self.edited.clock.force_quantum = on.then_some(self.edited.clock.default_quantum);
                Task::none()
            }
            Message::ForceQuantumSelected(q) => {
                self.edited.clock.force_quantum = Some(q);
                Task::none()
            }
            Message::ApplyClockLive => self.apply_clock_live(),

            Message::ResampleQualityChanged(quality) => {
                self.edited.resample = ResampleSettings { quality };
                Task::none()
            }

            Message::AddDevicePicked(node_name) => {
                self.add_device_pick = Some(node_name);
                Task::none()
            }
            Message::AddDeviceRule => {
                self.add_device_rule();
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
                        RateChoice::Fixed(rate) => Some(rate),
                    };
                }
                Task::none()
            }
            Message::DeviceAllowedRateToggled(index, rate, on) => {
                if let Some(rule) = self.edited.devices.get_mut(index) {
                    toggle_rate(&mut rule.allowed_rates, rate, on);
                }
                Task::none()
            }

            Message::Persist => self.persist(),
            Message::Persisted(Ok(outcome)) => {
                self.saved = self.edited.clone();
                self.status = StatusLine::success(describe_persist(&outcome));
                Task::none()
            }
            Message::Persisted(Err(err)) => {
                self.status = StatusLine::error(format!("Could not save: {err}"));
                Task::none()
            }
            Message::RestartServices => {
                self.status = StatusLine::info("Restarting audio services…");
                cosmic::task::future(async {
                    Message::Restarted(system::restart_services().map_err(|e| e.to_string()))
                })
            }
            Message::Restarted(Ok(())) => {
                self.status = StatusLine::success("Audio services restarted.");
                Task::none()
            }
            Message::Restarted(Err(err)) => {
                self.status = StatusLine::error(format!("Restart failed: {err}"));
                Task::none()
            }
            Message::Revert => {
                self.edited = self.saved.clone();
                self.status = StatusLine::info("Reverted to the saved configuration.");
                Task::none()
            }

            Message::RefreshDiagnostics => diagnostics_task(),
            Message::DiagnosticsLoaded(conflicts, backups) => {
                self.conflicts = conflicts;
                self.backups = backups;
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        crate::view::content(self)
    }
}

impl App {
    /// Whether the edited config differs from what is on disk.
    pub fn is_dirty(&self) -> bool {
        self.edited != self.saved
    }

    /// Current validation warnings (empty when the config is also invalid).
    pub fn warnings(&self) -> Vec<ValidationWarning> {
        validate_app_state(&self.edited).unwrap_or_default()
    }

    /// Current validation error, if the edited config is invalid.
    pub fn validation_error(&self) -> Option<ValidationError> {
        validate_app_state(&self.edited).err()
    }

    /// Push the edited graph clock onto the live `settings` metadata.
    fn apply_clock_live(&mut self) -> Task<Message> {
        if let Some(err) = self.validation_error() {
            self.status = StatusLine::error(format!("Invalid clock: {err}"));
            return Task::none();
        }
        let Some(backend) = &self.backend else {
            self.status = StatusLine::error("Not connected to PipeWire.");
            return Task::none();
        };
        backend.send(Command::SetSettings(live_clock_pairs(&self.edited)));
        self.status = StatusLine::success("Applied to the running graph.");
        Task::none()
    }

    /// Add a device rule for the currently-picked detected device, ignoring
    /// duplicates.
    fn add_device_rule(&mut self) {
        let Some(node_name) = self.add_device_pick.clone() else {
            return;
        };
        let already = self
            .edited
            .devices
            .iter()
            .any(|r| r.device_match.value() == node_name);
        if already {
            self.status = StatusLine::info("A rule for that device already exists.");
            return;
        }
        let display_name = self
            .live
            .as_ref()
            .and_then(|s| s.devices.iter().find(|d| d.node_name == node_name))
            .map(|d| d.description.clone());
        let mut rule = DeviceRule::new(DeviceMatch::NodeName { value: node_name });
        rule.display_name = display_name;
        self.edited.devices.push(rule);
    }

    /// Validate and write every fragment to disk.
    fn persist(&mut self) -> Task<Message> {
        if let Some(err) = self.validation_error() {
            self.status = StatusLine::error(format!("Cannot save: {err}"));
            return Task::none();
        }
        let state = self.edited.clone();
        cosmic::task::future(async move {
            Message::Persisted(system::apply_persistent(&state).map_err(|e| e.to_string()))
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

fn describe_persist(outcome: &PersistOutcome) -> String {
    let mut parts = vec![format!("Saved {} file(s)", outcome.written.len())];
    if !outcome.removed.is_empty() {
        parts.push(format!("removed {}", outcome.removed.len()));
    }
    parts.push("restart services to apply".to_owned());
    parts.join("; ")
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
