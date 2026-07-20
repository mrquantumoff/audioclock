//! View rendering. Each tab lives in its own submodule; libcosmic supplies the
//! window shell (header bar + nav-bar sidebar), so this module only assembles
//! the active tab's content plus the header actions and footer status line.
//!
//! Views are pure functions of [`App`]: they read state and emit [`Message`]s,
//! never mutating anything.

mod clock;
mod devices;
mod diagnostics;
mod resample;
mod status;

use crate::app::{App, Message, StatusKind, Tab};
use cosmic::iced::widget::text::Style as TextStyle;
use cosmic::iced::{Alignment, Color, Length};
use cosmic::prelude::*;
use cosmic::widget::{self, button, divider};

/// The active tab's content, wrapped in a padded scrollable. libcosmic frames
/// this with the header bar and nav-bar sidebar.
pub fn content(app: &App) -> Element<'_, Message> {
    let body = match app.tab {
        Tab::Status => status::view(app),
        Tab::Clock => clock::view(app),
        Tab::Devices => devices::view(app),
        Tab::Resample => resample::view(app),
        Tab::Diagnostics => diagnostics::view(app),
    };

    widget::scrollable(widget::container(body).padding(space().space_m))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Global Save / Revert actions for the end of the header bar.
pub fn header_end(app: &App) -> Vec<Element<'_, Message>> {
    let dirty = app.is_dirty();
    let revert = button::standard("Revert").on_press_maybe(dirty.then_some(Message::Revert));
    let save = button::suggested("Save to disk").on_press_maybe(dirty.then_some(Message::Persist));
    vec![revert.into(), save.into()]
}

/// The persistent status line shown along the bottom of the window.
pub fn footer(app: &App) -> Element<'_, Message> {
    let status = widget::text::body(app.status.text.clone())
        .class(status_text(app.status.kind))
        .width(Length::Fill);

    let mut row = widget::row::with_capacity(2)
        .push(status)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    if app.is_dirty() {
        row = row.push(
            widget::text::body("● unsaved changes")
                .class(cosmic::theme::Text::Custom(warning_text)),
        );
    }
    row.into()
}

// --- shared building blocks used across tabs -------------------------------

/// The COSMIC spacing tokens (a small, medium, etc. scale that matches the rest
/// of the desktop).
pub(crate) fn space() -> cosmic::cosmic_theme::Spacing {
    cosmic::theme::spacing()
}

/// A titled card: heading, a divider, then the body — the COSMIC "settings
/// group" look.
pub(crate) fn section<'a>(
    title: &'a str,
    body: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let space = space();
    let inner = widget::column::with_capacity(3)
        .push(widget::text::title4(title))
        .push(divider::horizontal::default())
        .push(body.into())
        .spacing(space.space_s);

    widget::container(inner)
        .padding(space.space_m)
        .width(Length::Fill)
        .class(cosmic::theme::Container::Card)
        .into()
}

/// A labelled row: caption on the left, control on the right.
pub(crate) fn field<'a>(
    label: &'a str,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    widget::row::with_children(vec![
        widget::text::body(label).width(Length::Fixed(210.0)).into(),
        control.into(),
    ])
    .spacing(space().space_xs)
    .align_y(Alignment::Center)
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
    widget::flex_row(boxes).spacing(space().space_s).into()
}

/// A subtly-tinted panel for individual device / conflict entries.
pub(crate) fn subtle_panel<'a>(body: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    widget::container(body)
        .padding(space().space_s)
        .width(Length::Fill)
        .class(cosmic::theme::Container::List)
        .into()
}

fn warning_text(theme: &cosmic::Theme) -> TextStyle {
    TextStyle {
        color: Some(srgba_to_color(theme.cosmic().warning_color())),
        ..TextStyle::default()
    }
}

fn status_text(kind: StatusKind) -> cosmic::theme::Text {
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

/// Convert a `cosmic-theme` colour into an iced [`Color`].
fn srgba_to_color(srgba: cosmic::cosmic_theme::palette::Srgba) -> Color {
    Color::from_rgba(srgba.red, srgba.green, srgba.blue, srgba.alpha)
}
