//! GUI state model for Audioclock.

use audioclock_config::{
    ApplyReport, BackupId, ConfigConflict, ConfigPaths, ConfigStore, FileConfigStore,
    GeneratedConfigPreview, RestartPlan, RuntimeCache, ServiceController, ServiceStatus,
    SystemctlUserServiceController,
};
use audioclock_core::{ClockConfig, Profile};
use audioclock_pipewire::{AudioBackend, AudioSnapshot, ConnectionState, GraphClockState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Overview,
    Devices,
    Streams,
    Clock,
    Profiles,
    Diagnostics,
    Settings,
}

impl Screen {
    pub const ALL: [Self; 7] = [
        Self::Overview,
        Self::Devices,
        Self::Streams,
        Self::Clock,
        Self::Profiles,
        Self::Diagnostics,
        Self::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Devices => "Devices",
            Self::Streams => "Streams",
            Self::Clock => "Clock",
            Self::Profiles => "Profiles",
            Self::Diagnostics => "Diagnostics",
            Self::Settings => "Settings",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppState {
    pub active_screen: Screen,
    pub snapshot: AudioSnapshot,
    pub draft_clock: ClockConfig,
    pub profiles: Vec<Profile>,
    pub selected_profile_id: Option<String>,
    pub generated_preview: Option<GeneratedConfigPreview>,
    pub conflicts: Vec<ConfigConflict>,
    pub backups: Vec<BackupId>,
    pub service_statuses: Vec<ServiceStatus>,
    pub restart_plan: Option<RestartPlan>,
    pub pending_restart: bool,
    pub last_apply_report: Option<ApplyReport>,
    pub progress: Option<String>,
    pub error: Option<String>,
    pub last_export: Option<String>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            active_screen: Screen::Overview,
            snapshot: AudioSnapshot::disconnected(),
            draft_clock: ClockConfig::default(),
            profiles: Vec::new(),
            selected_profile_id: None,
            generated_preview: None,
            conflicts: Vec::new(),
            backups: Vec::new(),
            service_statuses: Vec::new(),
            restart_plan: None,
            pending_restart: false,
            last_apply_report: None,
            progress: None,
            error: None,
            last_export: None,
        }
    }
}

impl AppState {
    pub fn load_from_disk() -> Self {
        let mut state = Self::default();
        let mut errors = Vec::new();

        match ConfigPaths::discover() {
            Ok(paths) => {
                let store = FileConfigStore::new(paths);
                match store.load_profiles() {
                    Ok(profiles) => state.profiles = profiles,
                    Err(error) => errors.push(format!("profiles: {error}")),
                }
                match store.detect_conflicts() {
                    Ok(conflicts) => state.conflicts = conflicts,
                    Err(error) => errors.push(format!("conflicts: {error}")),
                }
                match store.list_backups() {
                    Ok(backups) => state.backups = backups,
                    Err(error) => errors.push(format!("backups: {error}")),
                }
                match store.load_runtime_cache() {
                    Ok(Some(cache)) => {
                        state.selected_profile_id = cache.active_profile_id;
                    }
                    Ok(None) => {}
                    Err(error) => errors.push(format!("runtime cache: {error}")),
                }
            }
            Err(error) => errors.push(format!("config paths: {error}")),
        }

        match SystemctlUserServiceController.service_statuses() {
            Ok(statuses) => {
                state.restart_plan = Some(RestartPlan::from_statuses(&statuses));
                state.service_statuses = statuses;
            }
            Err(error) => errors.push(format!("services: {error}")),
        }

        if !errors.is_empty() {
            state.error = Some(errors.join("; "));
        }

        state
    }

    pub fn status_strip(&self) -> StatusStrip {
        StatusStrip {
            pipewire_connected: self.snapshot.connection == ConnectionState::Connected,
            wireplumber_detected: self.snapshot.clients.iter().any(|client| {
                client
                    .name
                    .as_deref()
                    .is_some_and(|name| name.contains("WirePlumber"))
            }),
            graph_rate: self.snapshot.graph.active_rate,
            force_rate: self.snapshot.graph.force_rate,
        }
    }

    pub fn reduce(&mut self, message: Message) {
        match message {
            Message::Navigate(screen) => self.active_screen = screen,
            Message::SnapshotUpdated(snapshot) => {
                self.snapshot = snapshot;
                self.error = None;
            }
            Message::SetDefaultRate(rate) => self.draft_clock.default_rate = rate,
            Message::ToggleAllowedRate(rate) => {
                toggle_rate(&mut self.draft_clock.allowed_rates, rate);
            }
            Message::SetForceRate(rate) => self.draft_clock.force_rate = rate,
            Message::ProfilesLoaded(profiles) => self.profiles = profiles,
            Message::ProfileSaved(profile) => upsert_profile(&mut self.profiles, profile),
            Message::ProfileDeleted(id) => {
                self.profiles.retain(|profile| profile.id != id);
                if self.selected_profile_id.as_deref() == Some(id.as_str()) {
                    self.selected_profile_id = None;
                    self.generated_preview = None;
                }
            }
            Message::SelectProfile(id) => self.selected_profile_id = Some(id),
            Message::PreviewUpdated(preview) => self.generated_preview = Some(preview),
            Message::ConflictsUpdated(conflicts) => self.conflicts = conflicts,
            Message::BackupsLoaded(backups) => self.backups = backups,
            Message::ProfileExported(exported) => self.last_export = Some(exported),
            Message::ServiceStatusesUpdated(statuses) => {
                self.restart_plan = Some(RestartPlan::from_statuses(&statuses));
                self.service_statuses = statuses;
            }
            Message::PreviewSelectedProfile
            | Message::ExportSelectedProfile
            | Message::ApplySelectedProfile
            | Message::RefreshDiagnostics
            | Message::RestartServices
            | Message::RefreshSnapshot => {}
            Message::ApplyStarted => {
                self.progress = Some("Applying profile".to_owned());
                self.error = None;
            }
            Message::ApplyReportReady(report) => {
                self.last_apply_report = Some(report);
            }
            Message::ApplyFinished {
                restart_recommended,
            } => {
                self.progress = None;
                self.pending_restart = restart_recommended;
            }
            Message::RestartStarted => {
                self.progress = Some("Restarting audio services".to_owned());
                self.error = None;
            }
            Message::RestartFinished => {
                self.progress = None;
                self.pending_restart = false;
                self.restart_plan = None;
            }
            Message::Error(message) => {
                self.progress = None;
                self.error = Some(message);
            }
            Message::DismissError => self.error = None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusStrip {
    pub pipewire_connected: bool,
    pub wireplumber_detected: bool,
    pub graph_rate: Option<u32>,
    pub force_rate: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Navigate(Screen),
    SnapshotUpdated(AudioSnapshot),
    SetDefaultRate(u32),
    ToggleAllowedRate(u32),
    SetForceRate(Option<u32>),
    ProfilesLoaded(Vec<Profile>),
    ProfileSaved(Profile),
    ProfileDeleted(String),
    SelectProfile(String),
    PreviewUpdated(GeneratedConfigPreview),
    ConflictsUpdated(Vec<ConfigConflict>),
    BackupsLoaded(Vec<BackupId>),
    ProfileExported(String),
    ServiceStatusesUpdated(Vec<ServiceStatus>),
    PreviewSelectedProfile,
    ExportSelectedProfile,
    ApplySelectedProfile,
    RefreshDiagnostics,
    RestartServices,
    RefreshSnapshot,
    ApplyStarted,
    ApplyFinished { restart_recommended: bool },
    ApplyReportReady(ApplyReport),
    RestartStarted,
    RestartFinished,
    Error(String),
    DismissError,
}

fn toggle_rate(rates: &mut Vec<u32>, rate: u32) {
    if let Some(index) = rates.iter().position(|candidate| *candidate == rate) {
        rates.remove(index);
    } else {
        rates.push(rate);
        rates.sort_unstable();
    }
}

fn upsert_profile(profiles: &mut Vec<Profile>, profile: Profile) {
    if let Some(existing) = profiles
        .iter_mut()
        .find(|candidate| candidate.id == profile.id)
    {
        *existing = profile;
    } else {
        profiles.push(profile);
    }
}

pub fn empty_connected_snapshot() -> AudioSnapshot {
    AudioSnapshot {
        connection: ConnectionState::Connected,
        graph: GraphClockState {
            active_rate: Some(48_000),
            default_rate: Some(48_000),
            allowed_rates: vec![44_100, 48_000],
            force_rate: None,
        },
        devices: Vec::new(),
        streams: Vec::new(),
        clients: Vec::new(),
        warnings: Vec::new(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppAction {
    PreviewSelectedProfile,
    ExportSelectedProfile,
    ApplySelectedProfile,
    RefreshDiagnostics,
    RestartServices,
}

pub fn handle_app_action<C, B, S>(
    state: &AppState,
    store: &C,
    backend: &B,
    services: &S,
    action: AppAction,
) -> std::result::Result<Vec<Message>, String>
where
    C: ConfigStore,
    B: AudioBackend,
    S: ServiceController,
{
    match action {
        AppAction::PreviewSelectedProfile => {
            let profile = selected_profile(state)?;
            Ok(vec![Message::PreviewUpdated(
                store
                    .preview_profile(&profile)
                    .map_err(|error| error.to_string())?,
            )])
        }
        AppAction::ExportSelectedProfile => {
            let profile_id = selected_profile_id(state)?;
            Ok(vec![Message::ProfileExported(
                store
                    .export_profile(profile_id)
                    .map_err(|error| error.to_string())?,
            )])
        }
        AppAction::ApplySelectedProfile => apply_selected_profile(state, store, backend),
        AppAction::RefreshDiagnostics => refresh_diagnostics(store, services),
        AppAction::RestartServices => {
            let plan = state
                .restart_plan
                .clone()
                .unwrap_or_else(|| RestartPlan::from_statuses(&state.service_statuses));
            services.restart(&plan).map_err(|error| error.to_string())?;
            let mut messages = vec![Message::RestartFinished];
            messages.extend(refresh_diagnostics(store, services)?);
            Ok(messages)
        }
    }
}

fn apply_selected_profile<C, B>(
    state: &AppState,
    store: &C,
    backend: &B,
) -> std::result::Result<Vec<Message>, String>
where
    C: ConfigStore,
    B: AudioBackend,
{
    let profile = selected_profile(state)?;
    backend
        .set_allowed_rates_runtime(&profile.clock.allowed_rates)
        .map_err(|error| error.to_string())?;
    backend
        .set_force_rate(profile.clock.force_rate)
        .map_err(|error| error.to_string())?;

    let report = store
        .apply_profile(&profile)
        .map_err(|error| error.to_string())?;
    let backups = store.list_backups().map_err(|error| error.to_string())?;
    let conflicts = store
        .detect_conflicts()
        .map_err(|error| error.to_string())?;
    store
        .save_runtime_cache(&RuntimeCache {
            active_profile_id: Some(profile.id.clone()),
            last_graph_rate: backend.snapshot().graph.active_rate,
            last_force_rate: profile.clock.force_rate,
            last_allowed_rates: profile.clock.allowed_rates.clone(),
        })
        .map_err(|error| error.to_string())?;

    Ok(vec![
        Message::ApplyReportReady(report.clone()),
        Message::ApplyFinished {
            restart_recommended: report.restart_recommended,
        },
        Message::BackupsLoaded(backups),
        Message::ConflictsUpdated(conflicts),
        Message::SnapshotUpdated(backend.snapshot()),
    ])
}

fn refresh_diagnostics<C, S>(store: &C, services: &S) -> std::result::Result<Vec<Message>, String>
where
    C: ConfigStore,
    S: ServiceController,
{
    Ok(vec![
        Message::ConflictsUpdated(
            store
                .detect_conflicts()
                .map_err(|error| error.to_string())?,
        ),
        Message::BackupsLoaded(store.list_backups().map_err(|error| error.to_string())?),
        Message::ServiceStatusesUpdated(
            services
                .service_statuses()
                .map_err(|error| error.to_string())?,
        ),
    ])
}

fn selected_profile_id(state: &AppState) -> std::result::Result<&str, String> {
    state
        .selected_profile_id
        .as_deref()
        .ok_or_else(|| "no profile is selected".to_owned())
}

fn selected_profile(state: &AppState) -> std::result::Result<Profile, String> {
    let id = selected_profile_id(state)?;
    state
        .profiles
        .iter()
        .find(|profile| profile.id == id)
        .cloned()
        .ok_or_else(|| format!("profile {id} was not loaded"))
}

pub mod iced_shell {
    use crate::{AppAction, AppState, Message, Screen, handle_app_action};
    use audioclock_config::{ConfigPaths, FileConfigStore, SystemctlUserServiceController};
    use audioclock_pipewire::real::PipeWireBackend;
    use audioclock_pipewire::{AudioBackend, Direction, HardwareFormatInfo, NodeFormatInfo};
    use iced::border::Radius;
    use iced::widget::text::IntoFragment;
    use iced::widget::{button, column, container, row, rule, scrollable, space, text};
    use iced::{Border, Color, Element, Font, Length, Pixels, Subscription, Task, Theme};
    use std::sync::OnceLock;

    const SIDEBAR_WIDTH: f32 = 200.0;
    const CARD_RADIUS: f32 = 8.0;
    const CONTENT_SPACING: f32 = 16.0;

    pub fn run() -> iced::Result {
        iced::application(boot, update, view)
            .title("Audioclock")
            .theme(|_: &AppState| Theme::TokyoNight)
            .font(include_bytes!("../assets/FiraSans-Regular.ttf").as_slice())
            .default_font(Font::with_name("Fira Sans"))
            .subscription(subscription)
            .antialiasing(true)
            .run()
    }

    fn boot() -> (AppState, Task<Message>) {
        let mut state = AppState::load_from_disk();
        match default_backend() {
            Ok(backend) => state.reduce(Message::SnapshotUpdated(backend.snapshot())),
            Err(error) => state.reduce(Message::Error(error)),
        }
        (state, Task::none())
    }

    fn subscription(_state: &AppState) -> Subscription<Message> {
        iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::RefreshSnapshot)
    }

    fn update(state: &mut AppState, message: Message) -> Task<Message> {
        let action = match message {
            Message::PreviewSelectedProfile => Some(AppAction::PreviewSelectedProfile),
            Message::ExportSelectedProfile => Some(AppAction::ExportSelectedProfile),
            Message::ApplySelectedProfile => Some(AppAction::ApplySelectedProfile),
            Message::RefreshDiagnostics => Some(AppAction::RefreshDiagnostics),
            Message::RestartServices => Some(AppAction::RestartServices),
            Message::RefreshSnapshot => {
                match default_backend() {
                    Ok(backend) => state.reduce(Message::SnapshotUpdated(backend.snapshot())),
                    Err(error) => state.reduce(Message::Error(error)),
                }
                None
            }
            other => {
                state.reduce(other);
                None
            }
        };

        if let Some(action) = action {
            let starting_message = match action {
                AppAction::ApplySelectedProfile => Some(Message::ApplyStarted),
                AppAction::RestartServices => Some(Message::RestartStarted),
                _ => None,
            };
            if let Some(message) = starting_message {
                state.reduce(message);
            }

            match run_default_action(state, action) {
                Ok(messages) => {
                    for message in messages {
                        state.reduce(message);
                    }
                }
                Err(error) => state.reduce(Message::Error(error)),
            }
        }
        Task::none()
    }

    fn run_default_action(
        state: &AppState,
        action: AppAction,
    ) -> std::result::Result<Vec<Message>, String> {
        let paths = ConfigPaths::discover().map_err(|error| error.to_string())?;
        let store = FileConfigStore::new(paths);
        let backend = default_backend()?;
        let services = SystemctlUserServiceController;
        handle_app_action(state, &store, backend, &services, action)
    }

    fn default_backend() -> std::result::Result<&'static PipeWireBackend, String> {
        static BACKEND: OnceLock<std::result::Result<PipeWireBackend, String>> = OnceLock::new();

        match BACKEND.get_or_init(|| PipeWireBackend::connect().map_err(|error| error.to_string()))
        {
            Ok(backend) => Ok(backend),
            Err(error) => Err(error.clone()),
        }
    }

    fn view(state: &AppState) -> Element<'_, Message> {
        let sidebar = view_sidebar(state);
        let main = view_main(state);

        container(
            row![sidebar, main]
                .spacing(0)
                .height(Length::Fill)
                .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_sidebar(state: &AppState) -> Element<'_, Message> {
        let title = text("Audioclock")
            .size(Pixels(20.0))
            .font(Font {
                weight: iced::font::Weight::Bold,
                ..Font::with_name("Fira Sans")
            })
            .color(Color::from_rgb(0.85, 0.85, 0.95));

        let nav_buttons = Screen::ALL
            .into_iter()
            .fold(column!().spacing(4), |col, screen| {
                let is_active = screen == state.active_screen;
                let label = screen.label();

                let btn = button(
                    text(label)
                        .size(Pixels(15.0))
                        .color(if is_active {
                            Color::WHITE
                        } else {
                            Color::from_rgb(0.65, 0.65, 0.75)
                        })
                        .font(Font {
                            weight: if is_active {
                                iced::font::Weight::Semibold
                            } else {
                                iced::font::Weight::Normal
                            },
                            ..Font::with_name("Fira Sans")
                        }),
                )
                .on_press(Message::Navigate(screen))
                .style(move |theme: &Theme, status| {
                    let palette = theme.extended_palette();
                    let base = button::Style {
                        background: Some(
                            if is_active {
                                palette.primary.base.color
                            } else {
                                Color::TRANSPARENT
                            }
                            .into(),
                        ),
                        text_color: if is_active {
                            Color::WHITE
                        } else {
                            palette.background.base.text
                        },
                        border: Border {
                            radius: Radius::new(6.0),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    };
                    match status {
                        button::Status::Hovered if !is_active => button::Style {
                            background: Some(palette.background.weak.color.into()),
                            ..base
                        },
                        button::Status::Pressed if !is_active => button::Style {
                            background: Some(palette.background.strong.color.into()),
                            ..base
                        },
                        _ => base,
                    }
                })
                .width(Length::Fill)
                .padding([8, 12]);

                col.push(btn)
            });

        let sidebar_content = column![title, rule::horizontal(1), nav_buttons]
            .spacing(12)
            .padding([20, 16]);

        container(sidebar_content)
            .width(Length::Fixed(SIDEBAR_WIDTH))
            .height(Length::Fill)
            .style(|theme: &Theme| {
                let palette = theme.extended_palette();
                container::Style::default()
                    .background(palette.background.weak.color)
                    .border(Border {
                        color: palette.background.strong.color,
                        width: 1.0,
                        radius: Radius::default(),
                    })
            })
            .into()
    }

    fn view_main(state: &AppState) -> Element<'_, Message> {
        let status_strip = view_status_strip(state);
        let error_banner = view_error_banner(state);
        let progress_banner = view_progress_banner(state);
        let heading = text(state.active_screen.label())
            .size(Pixels(26.0))
            .font(Font {
                weight: iced::font::Weight::Bold,
                ..Font::with_name("Fira Sans")
            });

        let mut content = column![status_strip].spacing(CONTENT_SPACING);

        if let Some(banner) = error_banner {
            content = content.push(banner);
        }
        if let Some(banner) = progress_banner {
            content = content.push(banner);
        }

        content = content.push(heading);
        content = content.push(rule::horizontal(1));
        content = content.push(screen_body(state));

        container(scrollable(content.padding([20, 24])).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_status_strip(state: &AppState) -> Element<'_, Message> {
        let status = state.status_strip();

        let pw_color = if status.pipewire_connected {
            Color::from_rgb(0.3, 0.85, 0.4)
        } else {
            Color::from_rgb(0.9, 0.3, 0.3)
        };
        let wp_color = if status.wireplumber_detected {
            Color::from_rgb(0.3, 0.85, 0.4)
        } else {
            Color::from_rgb(0.7, 0.7, 0.3)
        };

        let pw_label = status_indicator("PipeWire", pw_color);
        let wp_label = status_indicator("WirePlumber", wp_color);
        let graph_label = status_value("Graph", format_rate_value(status.graph_rate));
        let force_label = status_value("Force", format_rate_value(status.force_rate));

        let strip = row![
            pw_label,
            separator(),
            wp_label,
            separator(),
            graph_label,
            separator(),
            force_label
        ]
        .spacing(12)
        .align_y(iced::Alignment::Center);

        container(strip)
            .width(Length::Fill)
            .padding([10, 16])
            .style(|theme: &Theme| {
                let palette = theme.extended_palette();
                container::Style::default()
                    .background(palette.background.weak.color)
                    .border(Border {
                        color: palette.background.strong.color,
                        width: 1.0,
                        radius: Radius::new(CARD_RADIUS),
                    })
            })
            .into()
    }

    fn status_indicator(label: &'static str, color: Color) -> Element<'static, Message> {
        let dot = container(text("").size(Pixels(10.0)))
            .width(Pixels(10.0))
            .height(Pixels(10.0))
            .style(move |_: &Theme| {
                container::Style::default()
                    .background(color)
                    .border(Border {
                        radius: Radius::new(5.0),
                        ..Border::default()
                    })
            });

        row![dot, text(label).size(Pixels(13.0))]
            .spacing(6)
            .align_y(iced::Alignment::Center)
            .into()
    }

    fn status_value(label: &'static str, value: String) -> Element<'static, Message> {
        row![
            text(label)
                .size(Pixels(13.0))
                .color(Color::from_rgb(0.6, 0.6, 0.7)),
            text(value).size(Pixels(13.0)),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center)
        .into()
    }

    fn separator() -> Element<'static, Message> {
        container(text("").size(Pixels(1.0)))
            .width(Pixels(1.0))
            .height(Pixels(16.0))
            .style(|theme: &Theme| {
                let palette = theme.extended_palette();
                container::Style::default().background(palette.background.strong.color)
            })
            .into()
    }

    fn view_error_banner(state: &AppState) -> Option<Element<'_, Message>> {
        let error = state.error.as_ref()?;

        let content = row![
            text("Error")
                .size(Pixels(14.0))
                .font(Font {
                    weight: iced::font::Weight::Bold,
                    ..Font::with_name("Fira Sans")
                })
                .color(Color::from_rgb(1.0, 0.4, 0.4)),
            text(error.as_str())
                .size(Pixels(14.0))
                .color(Color::from_rgb(1.0, 0.7, 0.7)),
            space::horizontal(),
            button(text("Dismiss").size(Pixels(13.0)))
                .on_press(Message::DismissError)
                .style(button::text)
                .padding([4, 8]),
        ]
        .spacing(12)
        .align_y(iced::Alignment::Center);

        Some(
            container(content)
                .width(Length::Fill)
                .padding([10, 16])
                .style(|_: &Theme| {
                    container::Style::default()
                        .background(Color::from_rgb(0.25, 0.08, 0.08))
                        .border(Border {
                            color: Color::from_rgb(0.5, 0.15, 0.15),
                            width: 1.0,
                            radius: Radius::new(CARD_RADIUS),
                        })
                })
                .into(),
        )
    }

    fn view_progress_banner(state: &AppState) -> Option<Element<'_, Message>> {
        let progress = state.progress.as_ref()?;

        let content = row![
            text("Working...")
                .size(Pixels(14.0))
                .font(Font {
                    weight: iced::font::Weight::Bold,
                    ..Font::with_name("Fira Sans")
                })
                .color(Color::from_rgb(0.4, 0.8, 1.0)),
            text(progress.as_str())
                .size(Pixels(14.0))
                .color(Color::from_rgb(0.7, 0.85, 1.0)),
        ]
        .spacing(12)
        .align_y(iced::Alignment::Center);

        Some(
            container(content)
                .width(Length::Fill)
                .padding([10, 16])
                .style(|_: &Theme| {
                    container::Style::default()
                        .background(Color::from_rgb(0.08, 0.12, 0.25))
                        .border(Border {
                            color: Color::from_rgb(0.15, 0.25, 0.5),
                            width: 1.0,
                            radius: Radius::new(CARD_RADIUS),
                        })
                })
                .into(),
        )
    }

    fn screen_body(state: &AppState) -> Element<'_, Message> {
        match state.active_screen {
            Screen::Overview => overview(state),
            Screen::Devices => devices(state),
            Screen::Streams => streams(state),
            Screen::Clock => clock(state),
            Screen::Profiles => profiles(state),
            Screen::Diagnostics => diagnostics(state),
            Screen::Settings => settings(state),
        }
    }

    fn card<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
        container(content)
            .width(Length::Fill)
            .padding(16)
            .style(|theme: &Theme| {
                let palette = theme.extended_palette();
                container::Style::default()
                    .background(palette.background.weak.color)
                    .border(Border {
                        color: palette.background.strong.color,
                        width: 1.0,
                        radius: Radius::new(CARD_RADIUS),
                    })
            })
            .into()
    }

    fn overview(state: &AppState) -> Element<'_, Message> {
        let metrics_row = row![
            metric_card("Devices", state.snapshot.devices.len()),
            metric_card("Streams", state.snapshot.streams.len()),
            metric_card("Clients", state.snapshot.clients.len()),
        ]
        .spacing(12);

        let mut content = column![metrics_row].spacing(12);

        let rates_card = card(
            column![
                subheading("Clock"),
                kv_row(
                    "Active graph",
                    format_rate_value(state.snapshot.graph.active_rate)
                ),
                kv_row(
                    "Forced graph",
                    format_rate_value(state.snapshot.graph.force_rate)
                ),
            ]
            .spacing(6),
        );
        content = content.push(rates_card);

        if !state.snapshot.warnings.is_empty() {
            let warnings = state
                .snapshot
                .warnings
                .iter()
                .fold(column!().spacing(4), |col, w| {
                    col.push(
                        text(format!("  {w}"))
                            .size(Pixels(14.0))
                            .color(Color::from_rgb(1.0, 0.8, 0.3)),
                    )
                });
            content = content.push(card(
                column![
                    text("Warnings")
                        .size(Pixels(15.0))
                        .font(Font {
                            weight: iced::font::Weight::Bold,
                            ..Font::with_name("Fira Sans")
                        })
                        .color(Color::from_rgb(1.0, 0.8, 0.3)),
                    warnings,
                ]
                .spacing(8),
            ));
        }

        content.into()
    }

    fn metric_card(label: &'static str, value: usize) -> Element<'static, Message> {
        card(
            column![
                text(label)
                    .size(Pixels(13.0))
                    .color(Color::from_rgb(0.6, 0.6, 0.7)),
                text(value.to_string()).size(Pixels(32.0)).font(Font {
                    weight: iced::font::Weight::Bold,
                    ..Font::with_name("Fira Sans")
                }),
            ]
            .spacing(4),
        )
    }

    fn kv_row(label: &'static str, value: String) -> Element<'static, Message> {
        row![
            text(label)
                .size(Pixels(14.0))
                .color(Color::from_rgb(0.6, 0.6, 0.7))
                .width(Length::Fixed(140.0)),
            text(value).size(Pixels(14.0)),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center)
        .into()
    }

    fn devices(state: &AppState) -> Element<'_, Message> {
        if state.snapshot.devices.is_empty() {
            return card(
                text("No devices discovered")
                    .size(Pixels(15.0))
                    .color(Color::from_rgb(0.6, 0.6, 0.7)),
            );
        }

        state
            .snapshot
            .devices
            .iter()
            .fold(column!().spacing(10), |content, device| {
                content.push(card(
                    column![
                        text(&device.display_name).size(Pixels(17.0)).font(Font {
                            weight: iced::font::Weight::Semibold,
                            ..Font::with_name("Fira Sans")
                        }),
                        rule::horizontal(1),
                        kv_row("Key", device.id.stable_key.clone()),
                        kv_row("Direction", direction_label(device.direction).to_owned()),
                        kv_row("PipeWire format", node_format_label(&device.active_format),),
                        kv_row(
                            "Hardware format",
                            hardware_format_label(&device.hardware_format),
                        ),
                    ]
                    .spacing(6),
                ))
            })
            .into()
    }

    fn streams(state: &AppState) -> Element<'_, Message> {
        if state.snapshot.streams.is_empty() {
            return card(
                text("No app streams discovered")
                    .size(Pixels(15.0))
                    .color(Color::from_rgb(0.6, 0.6, 0.7)),
            );
        }

        state
            .snapshot
            .streams
            .iter()
            .fold(column!().spacing(10), |content, stream| {
                let name = stream
                    .application_name
                    .as_deref()
                    .unwrap_or(&stream.node_name);
                content.push(card(
                    column![
                        text(name).size(Pixels(17.0)).font(Font {
                            weight: iced::font::Weight::Semibold,
                            ..Font::with_name("Fira Sans")
                        }),
                        rule::horizontal(1),
                        kv_row("Node", stream.node_name.clone()),
                        kv_row("PID", optional_u32(stream.pid)),
                        kv_row("Direction", direction_label(stream.direction).to_owned()),
                        kv_row("Format", node_format_label(&stream.format)),
                        kv_row(
                            "Target",
                            stream
                                .target
                                .as_ref()
                                .map_or("unknown".to_owned(), |t| t.stable_key.clone()),
                        ),
                    ]
                    .spacing(6),
                ))
            })
            .into()
    }

    fn clock(state: &AppState) -> Element<'_, Message> {
        let allowed = if state.draft_clock.allowed_rates.is_empty() {
            "none".to_owned()
        } else {
            state
                .draft_clock
                .allowed_rates
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };

        card(
            column![
                subheading("Draft Clock Configuration"),
                kv_row(
                    "Default rate",
                    format!("{} Hz", state.draft_clock.default_rate),
                ),
                kv_row("Allowed rates", allowed),
                kv_row(
                    "Force rate",
                    format_rate_value(state.draft_clock.force_rate)
                ),
                rule::horizontal(1),
                subheading("Runtime"),
                kv_row(
                    "Graph rate",
                    format_rate_value(state.snapshot.graph.active_rate),
                ),
                kv_row(
                    "Default rate",
                    format_rate_value(state.snapshot.graph.default_rate),
                ),
            ]
            .spacing(8),
        )
    }

    #[allow(clippy::too_many_lines)]
    fn profiles(state: &AppState) -> Element<'_, Message> {
        let toolbar = card(
            row![
                button(text("Preview").size(Pixels(14.0)))
                    .on_press(Message::PreviewSelectedProfile)
                    .style(button::secondary)
                    .padding([6, 16]),
                button(text("Export").size(Pixels(14.0)))
                    .on_press(Message::ExportSelectedProfile)
                    .style(button::secondary)
                    .padding([6, 16]),
                button(text("Apply").size(Pixels(14.0)))
                    .on_press(Message::ApplySelectedProfile)
                    .style(button::primary)
                    .padding([6, 16]),
            ]
            .spacing(8),
        );

        let mut content = column![toolbar].spacing(12);

        if state.profiles.is_empty() {
            content = content.push(card(
                text("No saved profiles")
                    .size(Pixels(15.0))
                    .color(Color::from_rgb(0.6, 0.6, 0.7)),
            ));
        }

        for profile in &state.profiles {
            let is_selected = state.selected_profile_id.as_deref() == Some(profile.id.as_str());
            let profile_card = card(
                row![
                    column![
                        text(&profile.name).size(Pixels(16.0)).font(Font {
                            weight: iced::font::Weight::Semibold,
                            ..Font::with_name("Fira Sans")
                        }),
                        text(format!("{} device rules", profile.device_rules.len()))
                            .size(Pixels(13.0))
                            .color(Color::from_rgb(0.6, 0.6, 0.7)),
                    ]
                    .spacing(2)
                    .width(Length::FillPortion(3)),
                    container(
                        text(if profile.enabled {
                            "enabled"
                        } else {
                            "disabled"
                        })
                        .size(Pixels(13.0))
                        .color(if profile.enabled {
                            Color::from_rgb(0.3, 0.85, 0.4)
                        } else {
                            Color::from_rgb(0.7, 0.7, 0.3)
                        }),
                    )
                    .width(Length::FillPortion(1))
                    .align_x(iced::alignment::Horizontal::Right),
                    container(
                        button(text("Select").size(Pixels(13.0)))
                            .on_press(Message::SelectProfile(profile.id.clone()))
                            .style(if is_selected {
                                button::primary
                            } else {
                                button::secondary
                            })
                            .padding([4, 12]),
                    )
                    .width(Length::Shrink)
                    .align_x(iced::alignment::Horizontal::Right),
                ]
                .spacing(12)
                .align_y(iced::Alignment::Center),
            );
            content = content.push(profile_card);
        }

        if let Some(selected) = &state.selected_profile_id {
            content = content.push(card(
                column![
                    kv_row("Selected", selected.clone()),
                    state.generated_preview.as_ref().map(|preview| kv_row(
                        "Preview",
                        format!(
                            "{} + {}",
                            preview.pipewire_clock_path.display(),
                            preview.wireplumber_alsa_path.display()
                        ),
                    )),
                    state
                        .last_export
                        .as_ref()
                        .map(|export| kv_row("Export", format!("{} bytes", export.len()),)),
                    state.last_apply_report.as_ref().map(|report| kv_row(
                        "Applied",
                        format!(
                            "{} + {}",
                            report.pipewire_fragment.display(),
                            report.wireplumber_fragment.display()
                        ),
                    )),
                ]
                .spacing(6),
            ));
        }

        content.into()
    }

    fn diagnostics(state: &AppState) -> Element<'_, Message> {
        let toolbar = card(
            row![
                button(text("Refresh").size(Pixels(14.0)))
                    .on_press(Message::RefreshDiagnostics)
                    .style(button::secondary)
                    .padding([6, 16]),
                button(text("Restart services").size(Pixels(14.0)))
                    .on_press(Message::RestartServices)
                    .style(button::warning)
                    .padding([6, 16]),
            ]
            .spacing(8),
        );

        let summary = card(
            column![
                subheading("Summary"),
                kv_row("Backups", state.backups.len().to_string()),
                kv_row("Conflicts", state.conflicts.len().to_string()),
            ]
            .spacing(6),
        );

        let mut content = column![toolbar, summary].spacing(12);

        if !state.conflicts.is_empty() {
            let conflict_items =
                state
                    .conflicts
                    .iter()
                    .fold(column!().spacing(4), |col, conflict| {
                        col.push(
                            text(format!("  {} in {}", conflict.key, conflict.path.display()))
                                .size(Pixels(14.0))
                                .color(Color::from_rgb(1.0, 0.5, 0.3)),
                        )
                    });
            content = content.push(card(
                column![
                    text("Conflicts")
                        .size(Pixels(15.0))
                        .font(Font {
                            weight: iced::font::Weight::Bold,
                            ..Font::with_name("Fira Sans")
                        })
                        .color(Color::from_rgb(1.0, 0.5, 0.3)),
                    conflict_items,
                ]
                .spacing(8),
            ));
        }

        if !state.service_statuses.is_empty() {
            let service_items =
                state
                    .service_statuses
                    .iter()
                    .fold(column!().spacing(4), |col, status| {
                        let state_color = match status.state {
                            audioclock_config::ServiceState::Active => {
                                Color::from_rgb(0.3, 0.85, 0.4)
                            }
                            audioclock_config::ServiceState::Inactive => {
                                Color::from_rgb(0.7, 0.7, 0.3)
                            }
                            _ => Color::from_rgb(0.6, 0.6, 0.7),
                        };
                        col.push(
                            row![
                                text(status.service.systemd_unit())
                                    .size(Pixels(14.0))
                                    .width(Length::Fixed(180.0)),
                                text(format!("{:?}", status.state))
                                    .size(Pixels(14.0))
                                    .color(state_color),
                            ]
                            .spacing(8),
                        )
                    });
            content = content.push(card(
                column![subheading("Services"), service_items,].spacing(8),
            ));
        }

        if let Some(plan) = &state.restart_plan {
            content = content.push(card(
                column![
                    subheading("Restart Plan"),
                    kv_row("Services", format!("{} to restart", plan.services.len())),
                    text(plan.warning)
                        .size(Pixels(13.0))
                        .color(Color::from_rgb(0.7, 0.7, 0.3)),
                ]
                .spacing(6),
            ));
        }

        content.into()
    }

    fn settings(state: &AppState) -> Element<'_, Message> {
        card(
            column![
                subheading("Application"),
                kv_row(
                    "Pending restart",
                    if state.pending_restart {
                        "yes".to_owned()
                    } else {
                        "no".to_owned()
                    },
                ),
                kv_row("Saved profiles", state.profiles.len().to_string()),
                kv_row("Known backups", state.backups.len().to_string()),
            ]
            .spacing(8),
        )
    }

    fn subheading<'a>(content: impl IntoFragment<'a>) -> iced::widget::Text<'a> {
        text(content).size(Pixels(16.0)).font(Font {
            weight: iced::font::Weight::Semibold,
            ..Font::with_name("Fira Sans")
        })
    }

    fn format_rate_value(rate: Option<u32>) -> String {
        rate.map_or_else(|| "unknown".to_owned(), |rate| format!("{rate} Hz"))
    }

    fn optional_u32(value: Option<u32>) -> String {
        value.map_or_else(|| "unknown".to_owned(), |value| value.to_string())
    }

    fn direction_label(direction: Direction) -> &'static str {
        match direction {
            Direction::Input => "input",
            Direction::Output => "output",
            Direction::Unknown => "unknown",
        }
    }

    fn node_format_label(format: &NodeFormatInfo) -> String {
        match format {
            NodeFormatInfo::Known(format) => audio_format_label(format),
            NodeFormatInfo::Idle => "idle".to_owned(),
            NodeFormatInfo::Unknown => "unknown".to_owned(),
            NodeFormatInfo::Unsupported(reason) => format!("unsupported: {reason}"),
            NodeFormatInfo::PermissionDenied => "permission denied".to_owned(),
        }
    }

    fn hardware_format_label(format: &HardwareFormatInfo) -> String {
        match format {
            HardwareFormatInfo::Confirmed(format) => audio_format_label(format),
            HardwareFormatInfo::Idle => "idle".to_owned(),
            HardwareFormatInfo::Unavailable(reason) => format!("unavailable: {reason}"),
            HardwareFormatInfo::PermissionDenied => "permission denied".to_owned(),
        }
    }

    fn audio_format_label(format: &audioclock_core::AudioFormat) -> String {
        let rate = format
            .rate
            .map_or_else(|| "?".to_owned(), |rate| rate.to_string());
        let channels = format
            .channels
            .map_or_else(|| "?".to_owned(), |channels| channels.to_string());
        format!("{} / {rate} Hz / {channels} ch", format.sample_format)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioclock_config::{
        ConfigPaths, FileConfigStore, RestartPlan, ServiceController, ServiceState, ServiceStatus,
        UserService,
    };
    use audioclock_core::{DeviceMatch, DeviceRule, SampleFormat};
    use audioclock_pipewire::MemoryBackend;
    use pretty_assertions::{assert_eq, assert_ne};
    use std::path::PathBuf;
    use tempfile::TempDir;

    #[derive(Debug, Clone)]
    struct FakeServices {
        statuses: Vec<ServiceStatus>,
    }

    impl ServiceController for FakeServices {
        fn service_statuses(&self) -> audioclock_config::Result<Vec<ServiceStatus>> {
            Ok(self.statuses.clone())
        }

        fn restart(&self, _plan: &RestartPlan) -> audioclock_config::Result<()> {
            Ok(())
        }
    }

    fn profile(id: &str) -> Profile {
        Profile {
            id: id.to_owned(),
            name: "Profile".to_owned(),
            clock: ClockConfig::default(),
            device_rules: vec![DeviceRule {
                device_match: DeviceMatch::NodeName {
                    value: "alsa_output.test".to_owned(),
                },
                display_name: None,
                forced_format: Some(SampleFormat::S16LE),
                forced_rate: None,
            }],
            enabled: true,
        }
    }

    fn temp_store() -> (TempDir, FileConfigStore) {
        let temp = TempDir::new().expect("tempdir");
        let paths = ConfigPaths::for_base(temp.path().join("config"), temp.path().join("state"));
        (temp, FileConfigStore::new(paths))
    }

    fn selected_state(profile: Profile) -> AppState {
        AppState {
            profiles: vec![profile],
            selected_profile_id: Some("main".to_owned()),
            snapshot: empty_connected_snapshot(),
            ..AppState::default()
        }
    }

    fn fake_services() -> FakeServices {
        FakeServices {
            statuses: vec![
                ServiceStatus {
                    service: UserService::PipeWire,
                    state: ServiceState::Active,
                },
                ServiceStatus {
                    service: UserService::WirePlumber,
                    state: ServiceState::Active,
                },
            ],
        }
    }

    #[test]
    fn reducer_navigates_between_screens() {
        let mut state = AppState::default();

        state.reduce(Message::Navigate(Screen::Clock));

        assert_eq!(state.active_screen, Screen::Clock);
    }

    #[test]
    fn reducer_toggles_allowed_rates_in_sorted_order() {
        let mut state = AppState::default();

        state.reduce(Message::ToggleAllowedRate(88_200));
        state.reduce(Message::ToggleAllowedRate(44_100));

        assert_eq!(
            state.draft_clock.allowed_rates,
            vec![48_000, 88_200, 96_000, 192_000]
        );
    }

    #[test]
    fn reducer_tracks_apply_progress_and_restart() {
        let mut state = AppState::default();

        state.reduce(Message::ApplyStarted);
        assert_eq!(state.progress, Some("Applying profile".to_owned()));

        state.reduce(Message::ApplyFinished {
            restart_recommended: true,
        });
        assert_eq!(state.progress, None);
        assert!(state.pending_restart);
    }

    #[test]
    fn reducer_upserts_and_deletes_profiles() {
        let mut state = AppState::default();

        state.reduce(Message::ProfileSaved(profile("main")));
        state.reduce(Message::ProfileSaved(Profile {
            name: "Renamed".to_owned(),
            ..profile("main")
        }));

        assert_eq!(state.profiles.len(), 1);
        assert_eq!(state.profiles[0].name, "Renamed");

        state.reduce(Message::SelectProfile("main".to_owned()));
        state.reduce(Message::PreviewUpdated(GeneratedConfigPreview {
            pipewire_clock_path: PathBuf::from("clock.conf"),
            pipewire_clock_contents: "clock".to_owned(),
            wireplumber_alsa_path: PathBuf::from("alsa.conf"),
            wireplumber_alsa_contents: "alsa".to_owned(),
        }));
        state.reduce(Message::ProfileDeleted("main".to_owned()));

        assert!(state.profiles.is_empty());
        assert_eq!(state.selected_profile_id, None);
        assert_eq!(state.generated_preview, None);
    }

    #[test]
    fn reducer_tracks_diagnostics_and_backups() {
        let mut state = AppState::default();
        let conflict = ConfigConflict {
            path: PathBuf::from("50-user.conf"),
            key: "default.clock.rate".to_owned(),
        };

        state.reduce(Message::ConflictsUpdated(vec![conflict.clone()]));
        state.reduce(Message::BackupsLoaded(vec![BackupId(
            "backup-1".to_owned(),
        )]));
        state.reduce(Message::ProfileExported("format_version = 1".to_owned()));

        assert_eq!(state.conflicts, vec![conflict]);
        assert_eq!(state.backups, vec![BackupId("backup-1".to_owned())]);
        assert_eq!(state.last_export, Some("format_version = 1".to_owned()));
    }

    #[test]
    fn reducer_builds_restart_plan_from_service_statuses() {
        let mut state = AppState::default();

        state.reduce(Message::ServiceStatusesUpdated(vec![
            ServiceStatus {
                service: UserService::PipeWire,
                state: ServiceState::Active,
            },
            ServiceStatus {
                service: UserService::PipeWirePulse,
                state: ServiceState::Inactive,
            },
            ServiceStatus {
                service: UserService::WirePlumber,
                state: ServiceState::Active,
            },
        ]));

        assert_eq!(
            state.restart_plan.as_ref().map(|plan| &plan.services),
            Some(&vec![UserService::PipeWire, UserService::WirePlumber])
        );

        state.pending_restart = true;
        state.reduce(Message::RestartStarted);
        assert_eq!(state.progress, Some("Restarting audio services".to_owned()));
        state.reduce(Message::RestartFinished);
        assert_eq!(state.progress, None);
        assert!(!state.pending_restart);
        assert_eq!(state.restart_plan, None);
    }

    #[test]
    fn status_strip_reflects_snapshot() {
        let mut state = AppState::default();
        state.reduce(Message::SnapshotUpdated(empty_connected_snapshot()));

        assert_eq!(
            state.status_strip(),
            StatusStrip {
                pipewire_connected: true,
                wireplumber_detected: false,
                graph_rate: Some(48_000),
                force_rate: None,
            }
        );
    }

    #[test]
    fn action_previews_and_exports_selected_profile() {
        let (_temp, store) = temp_store();
        let profile = profile("main");
        store.save_profile(&profile).expect("save");
        let state = selected_state(profile);
        let backend = MemoryBackend::new(state.snapshot.clone());
        let services = fake_services();

        let preview = handle_app_action(
            &state,
            &store,
            &backend,
            &services,
            AppAction::PreviewSelectedProfile,
        )
        .expect("preview");
        assert!(matches!(preview.as_slice(), [Message::PreviewUpdated(_)]));

        let export = handle_app_action(
            &state,
            &store,
            &backend,
            &services,
            AppAction::ExportSelectedProfile,
        )
        .expect("export");
        assert!(
            matches!(export.as_slice(), [Message::ProfileExported(text)] if text.contains("format_version"))
        );
    }

    #[test]
    fn action_applies_profile_to_runtime_and_generated_files() {
        let (_temp, store) = temp_store();
        let mut profile = profile("main");
        profile.clock.force_rate = Some(44_100);
        store.save_profile(&profile).expect("save");
        let state = selected_state(profile);
        let backend = MemoryBackend::new(state.snapshot.clone());
        let services = fake_services();

        let messages = handle_app_action(
            &state,
            &store,
            &backend,
            &services,
            AppAction::ApplySelectedProfile,
        )
        .expect("apply");

        assert!(messages.iter().any(|message| matches!(
            message,
            Message::ApplyFinished {
                restart_recommended: true
            }
        )));
        assert_eq!(backend.snapshot().graph.force_rate, Some(44_100));
        assert!(store.paths().pipewire_clock_file().exists());
        assert!(store.paths().wireplumber_alsa_file().exists());
        assert_ne!(store.load_runtime_cache().expect("cache"), None);
    }

    #[test]
    fn action_refreshes_and_restarts_services() {
        let (_temp, store) = temp_store();
        let state = AppState {
            restart_plan: Some(RestartPlan::from_statuses(&fake_services().statuses)),
            ..AppState::default()
        };
        let backend = MemoryBackend::new(state.snapshot.clone());
        let services = fake_services();

        let refresh = handle_app_action(
            &state,
            &store,
            &backend,
            &services,
            AppAction::RefreshDiagnostics,
        )
        .expect("refresh");
        assert_eq!(refresh.len(), 3);

        let restart = handle_app_action(
            &state,
            &store,
            &backend,
            &services,
            AppAction::RestartServices,
        )
        .expect("restart");
        assert!(
            restart
                .iter()
                .any(|message| matches!(message, Message::RestartFinished))
        );
    }
}
