//! The System tab: audio service management, live-watched validation & foreign
//! config conflicts, live generated drop-in config preview, and backups.

use super::{
    BadgeTone, badge, page_header, section, space, status_text, subtle_panel, warning_text_class,
};
use crate::app::{App, ConnectionState, Message, StatusKind};
use audioclock_core::fragment;
use audioclock_core::validate::ValidationWarning;
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget::{self, button, settings};

pub fn view(app: &App) -> Element<'_, Message> {
    let space = space();
    widget::column::with_children(vec![
        page_header(
            "System & Diagnostics",
            "Restart PipeWire and WirePlumber, watch for conflicting config files in real time, and inspect generated drop-ins.",
        ),
        services_section(app),
        health_section(app),
        config_files_section(app),
        backups_section(app),
    ])
    .spacing(space.space_m)
    .width(Length::Fill)
    .into()
}

fn services_section(app: &App) -> Element<'_, Message> {
    let space = space();

    let (conn_label, conn_tone) = match &app.connection {
        ConnectionState::Connecting => ("Connecting…", BadgeTone::Neutral),
        ConnectionState::Connected { is_mock: false } => {
            ("Connected to PipeWire", BadgeTone::Success)
        }
        ConnectionState::Connected { is_mock: true } => ("Mock backend active", BadgeTone::Accent),
        ConnectionState::Reconnecting(_) => ("Reconnecting…", BadgeTone::Warning),
    };

    let restart_label = if app.restarting {
        "Restarting Services…"
    } else {
        "Restart Audio Services"
    };
    let restart = button::suggested(restart_label)
        .on_press_maybe((!app.restarting).then_some(Message::RestartServices));
    let rescan = button::standard("Rescan Now").on_press(Message::RefreshDiagnostics);

    settings::section()
        .title("Audio Services")
        .add(
            settings::item::builder("PipeWire connection")
                .description("Audioclock automatically reconnects whenever PipeWire restarts.")
                .control(badge(conn_label, conn_tone)),
        )
        .add(
            settings::item::builder("Reload PipeWire & WirePlumber")
                .description(
                    "Restarts wireplumber, pipewire, and pipewire-pulse user services so saved device rules and resampler settings take effect.",
                )
                .control(
                    widget::row::with_children(vec![restart.into(), rescan.into()])
                        .spacing(space.space_xs)
                        .align_y(Alignment::Center),
                ),
        )
        .into()
}

fn health_section(app: &App) -> Element<'_, Message> {
    let space = space();

    let mut validation_lines: Vec<Element<'_, Message>> = Vec::new();
    if let Some(err) = app.validation_error() {
        validation_lines.push(
            widget::text::body(format!("✗ {err}"))
                .class(status_text(StatusKind::Error))
                .into(),
        );
    }
    let warnings = app.warnings();
    if warnings.is_empty() && app.validation_error().is_none() {
        validation_lines.push(
            widget::text::body("✓ Configuration is valid.")
                .class(status_text(StatusKind::Success))
                .into(),
        );
    }
    for warning in &warnings {
        validation_lines.push(
            widget::text::body(describe_warning(warning))
                .class(warning_text_class())
                .into(),
        );
    }

    let conflict_body: Element<'_, Message> = if app.conflicts.is_empty() {
        widget::text::body("✓ No foreign config files override Audioclock's settings.")
            .class(status_text(StatusKind::Success))
            .into()
    } else {
        let cards: Vec<Element<'_, Message>> = app
            .conflicts
            .iter()
            .map(|conflict| {
                subtle_panel(
                    widget::column::with_children(vec![
                        widget::row::with_children(vec![
                            widget::text::heading(conflict.key.as_str())
                                .width(Length::Fill)
                                .into(),
                            badge(format!("line {}", conflict.line), BadgeTone::Warning),
                        ])
                        .spacing(space.space_xs)
                        .align_y(Alignment::Center)
                        .width(Length::Fill)
                        .into(),
                        widget::text::caption(conflict.path.display().to_string()).into(),
                    ])
                    .spacing(space.space_xxxs)
                    .width(Length::Fill),
                )
            })
            .collect();

        widget::column::with_children(vec![
            widget::text::caption(
                "These files are not owned by Audioclock but set keys it also manages. PipeWire merges drop-ins alphabetically, so higher-numbered files can override Audioclock. This list updates live when files change.",
            )
            .into(),
            widget::column::with_children(cards)
                .spacing(space.space_xs)
                .width(Length::Fill)
                .into(),
        ])
        .spacing(space.space_xs)
        .width(Length::Fill)
        .into()
    };

    section(
        "Configuration Health",
        widget::column::with_children(vec![
            widget::column::with_children(validation_lines)
                .spacing(space.space_xxs)
                .width(Length::Fill)
                .into(),
            conflict_body,
        ])
        .spacing(space.space_s)
        .width(Length::Fill),
    )
}

fn describe_warning(warning: &ValidationWarning) -> String {
    match warning {
        ValidationWarning::UncommonRate { field, rate } => {
            format!("⚠ Uncommon sample rate {rate} Hz in {field}")
        }
    }
}

/// Shows the watched `config.toml` path and a live preview of the PipeWire and
/// WirePlumber drop-ins Audioclock generates from the current editor state.
fn config_files_section(app: &App) -> Element<'_, Message> {
    let space = space();
    let config_path = app.config_path.as_ref().map_or_else(
        || "~/.config/audioclock/config.toml".to_owned(),
        |p| p.display().to_string(),
    );

    let toggle_label = if app.show_config_preview {
        "Hide Preview"
    } else {
        "Preview Drop-ins"
    };

    let mut sec = settings::section()
        .title("Managed Config Files (Watched Live)")
        .add(
            settings::item::builder("Audioclock config")
                .description(format!(
                    "{config_path} — edits to this file on disk automatically update Audioclock in real time."
                ))
                .control(badge("Live watched", BadgeTone::Success)),
        )
        .add(
            settings::item::builder("Generated PipeWire / WirePlumber drop-ins")
                .description("Inspect the exact drop-in config files Audioclock will write on Save.")
                .control(button::standard(toggle_label).on_press(Message::ToggleConfigPreview)),
        );

    if app.show_config_preview {
        let fragments = fragment::all_fragments(&app.edited);
        for frag in fragments {
            sec = sec.add(subtle_panel(
                widget::column::with_children(vec![
                    widget::text::heading(frag.relative_path).into(),
                    widget::text::monotext(frag.contents).into(),
                ])
                .spacing(space.space_xxs)
                .width(Length::Fill),
            ));
        }
    }

    sec.into()
}

fn backups_section(app: &App) -> Element<'_, Message> {
    let body: Element<'_, Message> = if app.backups.is_empty() {
        widget::text::caption(
            "No backups yet. Whenever Audioclock replaces an existing drop-in file, the previous copy is backed up automatically.",
        )
        .into()
    } else {
        let lines: Vec<Element<'_, Message>> = app
            .backups
            .iter()
            .take(12)
            .map(|path| widget::text::caption(path.display().to_string()).into())
            .collect();
        widget::column::with_children(lines)
            .spacing(space().space_xxxs)
            .width(Length::Fill)
            .into()
    };
    section("Backups", body)
}
