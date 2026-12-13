//! View rendering. Each tab lives in its own submodule; libcosmic supplies the
//! window shell (header bar + nav-bar sidebar), so this module assembles the
//! global live notification banners, the active tab's content, header actions,
//! and the footer status bar.
//!
//! Views are pure functions of [`App`]: they read state and emit [`Message`]s,
//! never mutating anything.

mod about;
mod clock;
mod devices;
mod overview;
mod system;

use crate::app::{App, ConnectionState, Message, StatusKind, Tab};
use cosmic::iced::widget::text::{Style as TextStyle, Wrapping};
use cosmic::iced::{Alignment, Background, Border, Color, Length};
use cosmic::prelude::*;
use cosmic::widget::{self, button, divider};

/// Maximum content width so settings rows remain readable on ultrawide displays.
const MAX_CONTENT_WIDTH: f32 = 960.0;

/// The active tab's content plus any active global banners (external config
/// changes, validation errors, restart prompts), wrapped in a padded scrollable.
pub fn content(app: &App) -> Element<'_, Message> {
    let space = space();
    let mut column = widget::column::with_capacity(6).spacing(space.space_m);

    for banner_el in global_banners(app) {
        column = column.push(banner_el);
    }

    let body = match app.tab {
        Tab::Overview => overview::view(app),
        Tab::Clock => clock::view(app),
        Tab::Devices => devices::view(app),
        Tab::System => system::view(app),
        Tab::About => about::view(app),
    };
    column = column.push(body);

    let centered = widget::container(column.width(Length::Fill).max_width(MAX_CONTENT_WIDTH))
        .padding(space.space_m)
        .width(Length::Fill)
        .center_x(Length::Fill);

    widget::scrollable(centered)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Global top banners for situations the user should notice immediately no
/// matter which tab they are viewing.
fn global_banners(app: &App) -> Vec<Element<'_, Message>> {
    let mut banners = Vec::new();

    if let Some(err) = &app.external_config_error {
        banners.push(banner(
            BannerTone::Error,
            "Could not parse config.toml",
            format!("An external edit made config.toml invalid ({err}). Fix the file or save from Audioclock to overwrite it."),
            vec![],
        ));
    }

    if app.pending_external_config.is_some() {
        banners.push(banner(
            BannerTone::Warning,
            "config.toml changed on disk",
            "Another program modified config.toml while you have unsaved edits here.",
            vec![
                button::suggested("Reload from disk")
                    .on_press(Message::AcceptExternalConfig)
                    .into(),
                button::standard("Keep my edits")
                    .on_press(Message::DismissExternalConfig)
                    .into(),
            ],
        ));
    }

    if let Some(err) = app.validation_error() {
        banners.push(banner(
            BannerTone::Error,
            "Configuration needs attention",
            err.to_string(),
            vec![],
        ));
    }

    if app.needs_restart {
        let label = if app.restarting {
            "Restarting…"
        } else {
            "Restart Audio Services"
        };
        banners.push(banner(
            BannerTone::Accent,
            "Restart needed to apply saved changes",
            "Device rules and resampler quality are loaded by PipeWire and WirePlumber on startup.",
            vec![
                button::suggested(label)
                    .on_press_maybe((!app.restarting).then_some(Message::RestartServices))
                    .into(),
                button::standard("Later")
                    .on_press(Message::DismissRestartBanner)
                    .into(),
            ],
        ));
    }

    if let ConnectionState::Reconnecting(reason) = &app.connection {
        banners.push(banner(
            BannerTone::Warning,
            "Reconnecting to PipeWire…",
            format!("{reason} Editing and saving config still work offline."),
            vec![],
        ));
    }

    banners
}

const SIDEBAR_OPEN_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="#232323" fill-rule="evenodd" d="M3 2C1.895 2 1 2.895 1 4v8c0 1.105.895 2 2 2h10c1.105 0 2-.895 2-2V4c0-1.105-.895-2-2-2H3zm4 1.5h6c.276 0 .5.224.5.5v8c0 .276-.224.5-.5.5H7v-9z"/></svg>"##;
const SIDEBAR_CLOSED_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="#232323" fill-rule="evenodd" d="M3 2C1.895 2 1 2.895 1 4v8c0 1.105.895 2 2 2h10c1.105 0 2-.895 2-2V4c0-1.105-.895-2-2-2H3zm0 1.5h2.5v9H3c-.276 0-.5-.224-.5-.5V4c0-.276.224-.5.5-.5zm4 0h6c.276 0 .5.224.5.5v8c0 .276-.224.5-.5.5H7v-9z"/></svg>"##;

/// Visible sidebar toggle button for the start of the header bar on desktops
/// where libcosmic's built-in `navbar-*-symbolic` icons are not installed.
pub fn header_start(app: &App) -> Vec<Element<'_, Message>> {
    if app.has_native_nav_toggle() {
        return Vec::new();
    }

    let active = app.is_nav_bar_active();
    let tip = if active {
        "Hide sidebar (Ctrl+B)"
    } else {
        "Show sidebar (Ctrl+B)"
    };
    let svg_bytes = if active {
        SIDEBAR_OPEN_SVG
    } else {
        SIDEBAR_CLOSED_SVG
    };

    let btn = button::icon(widget::icon::from_svg_bytes(svg_bytes).symbolic(true))
        .icon_size(16)
        .padding([8, 12])
        .selected(active)
        .class(cosmic::theme::Button::NavToggle)
        .on_press(Message::ToggleNavBar);

    vec![
        widget::tooltip(
            btn,
            widget::text::body(tip),
            widget::tooltip::Position::Bottom,
        )
        .into(),
    ]
}

/// Global Save / Revert actions for the end of the header bar.
pub fn header_end(app: &App) -> Vec<Element<'_, Message>> {
    let dirty = app.is_dirty();
    let valid = app.validation_error().is_none();

    let mut actions = Vec::with_capacity(3);
    if dirty {
        actions.push(button::standard("Revert").on_press(Message::Revert).into());
    }

    let save_label = if dirty { "Save Changes" } else { "Saved" };
    let save =
        button::suggested(save_label).on_press_maybe((dirty && valid).then_some(Message::Persist));
    actions.push(save.into());

    actions
}

/// The persistent status bar shown along the bottom of the window.
pub fn footer(app: &App) -> Element<'_, Message> {
    let space = space();

    let (conn_label, conn_tone) = match &app.connection {
        ConnectionState::Connecting => ("Connecting…", BadgeTone::Neutral),
        ConnectionState::Connected { is_mock: false } => ("● PipeWire live", BadgeTone::Success),
        ConnectionState::Connected { is_mock: true } => ("● Mock backend", BadgeTone::Accent),
        ConnectionState::Reconnecting(_) => ("○ Reconnecting…", BadgeTone::Warning),
    };

    let status = widget::text::caption(app.status.text.clone())
        .class(status_text(app.status.kind))
        .width(Length::Fill);

    let mut row = widget::row::with_capacity(5)
        .push(badge(conn_label, conn_tone))
        .push(status)
        .spacing(space.space_s)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    if !app.conflicts.is_empty() {
        let label = if app.conflicts.len() == 1 {
            "1 config conflict".to_owned()
        } else {
            format!("{} config conflicts", app.conflicts.len())
        };
        row = row.push(button::text(label).on_press(Message::OpenTab(Tab::System)));
    }

    if app.is_dirty() {
        row = row.push(badge("● Unsaved changes", BadgeTone::Warning));
    }

    widget::container(row)
        .padding([space.space_xxs, space.space_s])
        .width(Length::Fill)
        .into()
}

// --- shared building blocks used across tabs -------------------------------

/// The COSMIC spacing tokens (a small, medium, etc. scale that matches the rest
/// of the desktop).
pub(crate) fn space() -> cosmic::cosmic_theme::Spacing {
    cosmic::theme::spacing()
}

/// Page title + plain-English subtitle shown at the top of each view.
pub(crate) fn page_header<'a>(title: &'a str, subtitle: &'a str) -> Element<'a, Message> {
    widget::column::with_capacity(2)
        .push(widget::text::title2(title))
        .push(widget::text::body(subtitle))
        .spacing(space().space_xxxs)
        .width(Length::Fill)
        .into()
}

/// A titled card: heading, optional subtitle, a divider, then the body.
pub(crate) fn section<'a>(
    title: &'a str,
    body: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let space = space();
    let inner = widget::column::with_capacity(3)
        .push(widget::text::title4(title))
        .push(divider::horizontal::default())
        .push(body.into())
        .spacing(space.space_s)
        .width(Length::Fill);

    widget::container(inner)
        .padding(space.space_m)
        .width(Length::Fill)
        .class(cosmic::theme::Container::Card)
        .into()
}

/// A subtly-tinted panel for individual device / conflict / preview entries.
pub(crate) fn subtle_panel<'a>(body: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    widget::container(body)
        .padding(space().space_s)
        .width(Length::Fill)
        .class(cosmic::theme::Container::List)
        .into()
}

/// A wrapping set of rate checkboxes over the common rates, reflecting which
/// are in `selected`. `on_toggle(rate, checked)` builds the message.
pub(crate) fn rate_checkboxes<'a>(
    selected: &[u32],
    on_toggle: impl Fn(u32, bool) -> Message + Copy + 'a,
) -> Element<'a, Message> {
    use audioclock_core::model::COMMON_RATES;
    let boxes: Vec<Element<'a, Message>> = COMMON_RATES
        .iter()
        .map(|&rate| {
            let checked = selected.contains(&rate);
            widget::checkbox(checked)
                .label(format!("{}Hz", crate::app::fmt_rate(rate)))
                .on_toggle(move |on| on_toggle(rate, on))
                .into()
        })
        .collect();
    widget::flex_row(boxes)
        .column_spacing(space().space_s)
        .row_spacing(space().space_xs)
        .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BadgeTone {
    Neutral,
    Accent,
    Success,
    Warning,
    Error,
}

/// A compact rounded pill badge for statuses (`Output`, `Active`, `Locked`, etc.).
pub(crate) fn badge<'a>(label: impl Into<String>, tone: BadgeTone) -> Element<'a, Message> {
    let label = label.into();
    widget::container(
        widget::text::caption(label)
            .wrapping(Wrapping::None)
            .class(badge_text_class(tone)),
    )
    .padding([3, 9])
    .class(cosmic::theme::Container::custom(move |theme| {
        badge_container_style(theme, tone)
    }))
    .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BannerTone {
    Accent,
    Warning,
    Error,
}

/// A prominent, readable callout banner with title, explanation, and optional buttons.
pub(crate) fn banner<'a>(
    tone: BannerTone,
    title: impl Into<String>,
    body: impl Into<String>,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let space = space();
    let text_col = widget::column::with_capacity(2)
        .push(widget::text::heading(title.into()))
        .push(widget::text::body(body.into()))
        .spacing(space.space_xxxs)
        .width(Length::Fill);

    let mut row = widget::row::with_capacity(2)
        .push(text_col)
        .spacing(space.space_m)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    if !actions.is_empty() {
        row = row.push(
            widget::row::with_children(actions)
                .spacing(space.space_xs)
                .align_y(Alignment::Center),
        );
    }

    widget::container(row)
        .padding(space.space_s)
        .width(Length::Fill)
        .class(cosmic::theme::Container::custom(move |theme| {
            banner_container_style(theme, tone)
        }))
        .into()
}

fn badge_text_class(tone: BadgeTone) -> cosmic::theme::Text {
    match tone {
        BadgeTone::Neutral => cosmic::theme::Text::Default,
        BadgeTone::Accent => cosmic::theme::Text::Accent,
        BadgeTone::Success => cosmic::theme::Text::Custom(|theme| TextStyle {
            color: Some(srgba_to_color(theme.cosmic().success_color())),
            ..TextStyle::default()
        }),
        BadgeTone::Warning => cosmic::theme::Text::Custom(|theme| TextStyle {
            color: Some(srgba_to_color(theme.cosmic().warning_color())),
            ..TextStyle::default()
        }),
        BadgeTone::Error => cosmic::theme::Text::Custom(|theme| TextStyle {
            color: Some(srgba_to_color(theme.cosmic().destructive_color())),
            ..TextStyle::default()
        }),
    }
}

fn badge_container_style(theme: &cosmic::Theme, tone: BadgeTone) -> widget::container::Style {
    let cosmic = theme.cosmic();
    let tint = match tone {
        BadgeTone::Neutral => srgba_to_color(cosmic.palette.neutral_5),
        BadgeTone::Accent => srgba_to_color(cosmic.accent_color()),
        BadgeTone::Success => srgba_to_color(cosmic.success_color()),
        BadgeTone::Warning => srgba_to_color(cosmic.warning_color()),
        BadgeTone::Error => srgba_to_color(cosmic.destructive_color()),
    };
    widget::container::Style {
        background: Some(Background::Color(Color { a: 0.16, ..tint })),
        border: Border {
            color: Color { a: 0.35, ..tint },
            width: 1.0,
            radius: cosmic.corner_radii.radius_xl.into(),
        },
        ..widget::container::Style::default()
    }
}

fn banner_container_style(theme: &cosmic::Theme, tone: BannerTone) -> widget::container::Style {
    let cosmic = theme.cosmic();
    let tint = match tone {
        BannerTone::Accent => srgba_to_color(cosmic.accent_color()),
        BannerTone::Warning => srgba_to_color(cosmic.warning_color()),
        BannerTone::Error => srgba_to_color(cosmic.destructive_color()),
    };
    widget::container::Style {
        background: Some(Background::Color(Color { a: 0.12, ..tint })),
        border: Border {
            color: Color { a: 0.45, ..tint },
            width: 1.0,
            radius: cosmic.corner_radii.radius_s.into(),
        },
        ..widget::container::Style::default()
    }
}

pub(crate) fn status_text(kind: StatusKind) -> cosmic::theme::Text {
    match kind {
        StatusKind::Info => cosmic::theme::Text::Default,
        StatusKind::Success => cosmic::theme::Text::Custom(|theme| TextStyle {
            color: Some(srgba_to_color(theme.cosmic().success_color())),
            ..TextStyle::default()
        }),
        StatusKind::Error => cosmic::theme::Text::Custom(|theme| TextStyle {
            color: Some(srgba_to_color(theme.cosmic().destructive_color())),
            ..TextStyle::default()
        }),
    }
}

pub(crate) fn warning_text_class() -> cosmic::theme::Text {
    cosmic::theme::Text::Custom(|theme| TextStyle {
        color: Some(srgba_to_color(theme.cosmic().warning_color())),
        ..TextStyle::default()
    })
}

/// Convert a `cosmic-theme` colour into an iced [`Color`].
fn srgba_to_color(srgba: cosmic::cosmic_theme::palette::Srgba) -> Color {
    Color::from_rgba(srgba.red, srgba.green, srgba.blue, srgba.alpha)
}
