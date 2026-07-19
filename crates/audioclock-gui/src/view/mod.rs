//! View rendering. Each tab lives in its own submodule; this module assembles
//! the persistent shell (sidebar, header) around the active tab's content.
//!
//! Views are pure functions of [`App`]: they read state and emit [`Message`]s,
//! never mutating anything.

mod clock;
mod devices;
mod diagnostics;
mod resample;
mod status;

use crate::app::{App, Message, StatusKind, Tab};
use iced::widget::{Row, Space, button, checkbox, column, container, row, scrollable, text};
use iced::{Alignment, Color, Element, Length, Theme};

/// The whole window: sidebar on the left, header + scrollable content on the
/// right.
pub fn root(app: &App) -> Element<'_, Message> {
    let content = match app.tab {
        Tab::Status => status::view(app),
        Tab::Clock => clock::view(app),
        Tab::Devices => devices::view(app),
        Tab::Resample => resample::view(app),
        Tab::Diagnostics => diagnostics::view(app),
    };

    let main = column![
        header(app),
        scrollable(container(content).padding(20).width(Length::Fill)).height(Length::Fill),
    ]
    .width(Length::Fill);

    row![sidebar(app), main].height(Length::Fill).into()
}

/// The left navigation column.
fn sidebar(app: &App) -> Element<'_, Message> {
    let mut items = column![text("Audioclock").size(22)].spacing(6).padding(16);
    for tab in Tab::ALL {
        items = items.push(nav_button(tab, tab == app.tab));
    }
    container(items)
        .width(Length::Fixed(190.0))
        .height(Length::Fill)
        .style(panel_style)
        .into()
}

fn nav_button(tab: Tab, active: bool) -> Element<'static, Message> {
    button(text(tab.label()))
        .width(Length::Fill)
        .style(if active {
            button::primary
        } else {
            button::text
        })
        .on_press(Message::Navigate(tab))
        .into()
}

/// The header: the status line plus global Save / Revert actions.
fn header(app: &App) -> Element<'_, Message> {
    let dirty = app.is_dirty();
    let status = text(app.status.text.clone()).style(status_style(app.status.kind));

    let dirty_marker: Element<'_, Message> = if dirty {
        text("● unsaved changes")
            .style(color_style(warning_color))
            .into()
    } else {
        Space::new().into()
    };

    let save = button(text("Save to disk"))
        .style(button::primary)
        .on_press_maybe(dirty.then_some(Message::Persist));
    let revert = button(text("Revert"))
        .style(button::secondary)
        .on_press_maybe(dirty.then_some(Message::Revert));

    container(
        row![
            column![status, dirty_marker].spacing(2).width(Length::Fill),
            revert,
            save,
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding(16)
    .width(Length::Fill)
    .style(panel_style)
    .into()
}

// --- shared building blocks used across tabs -------------------------------

/// A titled section with a rule under the heading.
pub(crate) fn section<'a>(
    title: &'a str,
    body: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![
        text(title).size(18),
        iced::widget::rule::horizontal(1),
        body.into(),
    ]
    .spacing(10)
    .into()
}

/// A labelled row: caption on the left, control on the right.
pub(crate) fn field<'a>(
    label: &'a str,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    row![text(label).width(Length::Fixed(210.0)), control.into()]
        .spacing(12)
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
    let mut wrap = Row::new().spacing(14);
    for &rate in COMMON_RATES {
        let checked = selected.contains(&rate);
        wrap = wrap.push(
            checkbox(checked)
                .label(format!("{}Hz", crate::app::fmt_rate(rate)))
                .on_toggle(move |on| on_toggle(rate, on)),
        );
    }
    wrap.wrap().into()
}

/// The warning colour is not part of the palette's `Pair` set, so pull it from
/// the base palette directly.
fn warning_color(theme: &Theme) -> Color {
    theme.extended_palette().warning.strong.color
}

fn status_style(kind: StatusKind) -> impl Fn(&Theme) -> text::Style + Copy {
    move |theme: &Theme| {
        let palette = theme.extended_palette();
        let color = match kind {
            StatusKind::Info => palette.background.strong.color,
            StatusKind::Success => palette.success.strong.color,
            StatusKind::Error => palette.danger.strong.color,
        };
        text::Style { color: Some(color) }
    }
}

fn color_style(pick: fn(&Theme) -> Color) -> impl Fn(&Theme) -> text::Style + Copy {
    move |theme: &Theme| text::Style {
        color: Some(pick(theme)),
    }
}

fn panel_style(theme: &Theme) -> container::Style {
    let palette = theme.extended_palette();
    container::Style {
        background: Some(palette.background.weak.color.into()),
        ..container::Style::default()
    }
}
