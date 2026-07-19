//! The Diagnostics tab: validation warnings, foreign-config conflicts, the
//! service-restart control, and the backup list.

use super::section;
use crate::app::{App, Message};
use audioclock_core::validate::ValidationWarning;
use iced::widget::{button, column, container, row, text};
use iced::{Element, Length};

pub fn view(app: &App) -> Element<'_, Message> {
    column![services(app), validation(app), conflicts(app), backups(app),]
        .spacing(24)
        .into()
}

fn services(app: &App) -> Element<'_, Message> {
    let restart = button(text("Restart audio services"))
        .style(button::primary)
        .on_press(Message::RestartServices);
    let refresh = button(text("Rescan"))
        .style(button::secondary)
        .on_press(Message::RefreshDiagnostics);

    let _ = app; // reserved for future service-state display
    section(
        "Services",
        column![
            text(
                "Restarting reloads PipeWire, WirePlumber, and the PulseAudio \
                 bridge so saved device rules and resampler settings take effect."
            )
            .size(13),
            row![restart, refresh].spacing(12),
        ]
        .spacing(10),
    )
}

fn validation(app: &App) -> Element<'_, Message> {
    let mut list = column![].spacing(6);

    if let Some(err) = app.validation_error() {
        list = list.push(text(format!("✗ {err}")).size(14));
    }

    let warnings = app.warnings();
    if warnings.is_empty() && app.validation_error().is_none() {
        list = list.push(text("✓ Configuration is valid.").size(14));
    }
    for warning in &warnings {
        list = list.push(text(describe_warning(warning)).size(14));
    }

    section("Validation", list)
}

fn describe_warning(warning: &ValidationWarning) -> String {
    match warning {
        ValidationWarning::UncommonRate { field, rate } => {
            format!("⚠ Uncommon rate {rate} Hz in {field}")
        }
    }
}

fn conflicts(app: &App) -> Element<'_, Message> {
    if app.conflicts.is_empty() {
        return section(
            "Config conflicts",
            text("✓ No foreign config overrides Audioclock's keys.").size(14),
        );
    }

    let mut list = column![].spacing(8);
    for conflict in &app.conflicts {
        list = list.push(
            container(
                column![
                    text(format!("{} (line {})", conflict.key, conflict.line)).size(14),
                    text(conflict.path.display().to_string()).size(12),
                ]
                .spacing(2),
            )
            .padding(10)
            .width(Length::Fill)
            .style(super::panel_style),
        );
    }

    section(
        "Config conflicts",
        column![
            text(
                "These files are not owned by Audioclock but set keys it also \
                 manages. Depending on load order they may override it."
            )
            .size(13),
            list,
        ]
        .spacing(10),
    )
}

fn backups(app: &App) -> Element<'_, Message> {
    let body: Element<'_, Message> = if app.backups.is_empty() {
        text("No backups yet. One is made each time you save over existing files.")
            .size(13)
            .into()
    } else {
        let mut list = column![].spacing(4);
        for path in &app.backups {
            list = list.push(text(path.display().to_string()).size(12));
        }
        list.into()
    };
    section("Backups", body)
}
