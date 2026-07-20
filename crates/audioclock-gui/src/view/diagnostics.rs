//! The Diagnostics tab: validation warnings, foreign-config conflicts, the
//! service-restart control, and the backup list.

use super::{section, space, subtle_panel};
use crate::app::{App, Message};
use audioclock_core::validate::ValidationWarning;
use cosmic::prelude::*;
use cosmic::widget;

pub fn view(app: &App) -> Element<'_, Message> {
    widget::column::with_children(vec![
        services(app),
        validation(app),
        conflicts(app),
        backups(app),
    ])
    .spacing(space().space_l)
    .into()
}

fn services(app: &App) -> Element<'_, Message> {
    let _ = app; // reserved for future service-state display
    let restart =
        widget::button::suggested("Restart audio services").on_press(Message::RestartServices);
    let refresh = widget::button::standard("Rescan").on_press(Message::RefreshDiagnostics);

    section(
        "Services",
        widget::column::with_children(vec![
            widget::text::body(
                "Restarting reloads PipeWire, WirePlumber, and the PulseAudio \
                 bridge so saved device rules and resampler settings take effect.",
            )
            .into(),
            widget::row::with_children(vec![restart.into(), refresh.into()])
                .spacing(space().space_s)
                .into(),
        ])
        .spacing(space().space_s),
    )
}

fn validation(app: &App) -> Element<'_, Message> {
    let mut lines: Vec<Element<'_, Message>> = Vec::new();

    if let Some(err) = app.validation_error() {
        lines.push(widget::text::body(format!("✗ {err}")).into());
    }

    let warnings = app.warnings();
    if warnings.is_empty() && app.validation_error().is_none() {
        lines.push(widget::text::body("✓ Configuration is valid.").into());
    }
    for warning in &warnings {
        lines.push(widget::text::body(describe_warning(warning)).into());
    }

    section(
        "Validation",
        widget::column::with_children(lines).spacing(space().space_xxs),
    )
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
            widget::text::body("✓ No foreign config overrides Audioclock's keys."),
        );
    }

    let cards: Vec<Element<'_, Message>> = app
        .conflicts
        .iter()
        .map(|conflict| {
            subtle_panel(
                widget::column::with_children(vec![
                    widget::text::body(format!("{} (line {})", conflict.key, conflict.line)).into(),
                    widget::text::caption(conflict.path.display().to_string()).into(),
                ])
                .spacing(space().space_xxxs),
            )
        })
        .collect();

    section(
        "Config conflicts",
        widget::column::with_children(vec![
            widget::text::body(
                "These files are not owned by Audioclock but set keys it also \
                 manages. Depending on load order they may override it.",
            )
            .into(),
            widget::column::with_children(cards)
                .spacing(space().space_s)
                .into(),
        ])
        .spacing(space().space_s),
    )
}

fn backups(app: &App) -> Element<'_, Message> {
    let body: Element<'_, Message> = if app.backups.is_empty() {
        widget::text::caption("No backups yet. One is made each time you save over existing files.")
            .into()
    } else {
        let lines: Vec<Element<'_, Message>> = app
            .backups
            .iter()
            .map(|path| widget::text::caption(path.display().to_string()).into())
            .collect();
        widget::column::with_children(lines)
            .spacing(space().space_xxxs)
            .into()
    };
    section("Backups", body)
}
