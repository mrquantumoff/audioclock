//! The Status tab: a read-only, live view of the graph clock and every audio
//! device, including the *actual* ALSA hardware format when a stream is open.

use super::{field, section};
use crate::app::{App, Message, fmt_rate};
use crate::backend::{DeviceInfo, LiveSettings};
use iced::widget::{column, container, row, text};
use iced::{Element, Length};

pub fn view(app: &App) -> Element<'_, Message> {
    let Some(live) = &app.live else {
        return text("Waiting for PipeWire… (config editing still works offline)")
            .size(16)
            .into();
    };

    column![graph_clock(app), devices(app, &live.devices)]
        .spacing(24)
        .into()
}

fn graph_clock(app: &App) -> Element<'_, Message> {
    let settings = app.live.as_ref().map(|s| &s.settings);
    let rate = settings
        .and_then(LiveSettings::current_rate)
        .map_or_else(|| "unknown".to_owned(), |r| format!("{}Hz", fmt_rate(r)));
    let forced_rate = settings.and_then(LiveSettings::forced_rate);
    let quantum = settings
        .and_then(LiveSettings::current_quantum)
        .map_or_else(|| "unknown".to_owned(), |q| q.to_string());
    let forced_quantum = settings.and_then(LiveSettings::forced_quantum);

    let force_note = |forced: Option<u32>| match forced {
        Some(v) => text(format!("forced to {v}")).size(13),
        None => text("adaptive").size(13),
    };

    section(
        "Live graph clock",
        column![
            field(
                "Current rate",
                row![text(rate), force_note(forced_rate)].spacing(10)
            ),
            field(
                "Current buffer (quantum)",
                row![text(quantum), force_note(forced_quantum)].spacing(10)
            ),
        ]
        .spacing(8),
    )
}

fn devices<'a>(app: &'a App, devices: &'a [DeviceInfo]) -> Element<'a, Message> {
    if devices.is_empty() {
        return section("Devices", text("No audio devices detected."));
    }

    let mut list = column![].spacing(10);
    for device in devices {
        list = list.push(device_card(app, device));
    }
    section("Devices", list)
}

fn device_card<'a>(app: &'a App, device: &'a DeviceInfo) -> Element<'a, Message> {
    // The ground-truth hardware line: only present when the card is open.
    let hw_line: Element<'a, Message> = match device.alsa_card.and_then(|c| app.alsa.get(&c)) {
        Some(alsa) if alsa.is_open() => {
            let rate = alsa
                .rate
                .map_or_else(|| "?".to_owned(), |r| format!("{}Hz", fmt_rate(r)));
            let format = alsa
                .format
                .as_ref()
                .map_or_else(|| "?".to_owned(), ToString::to_string);
            text(format!("running at {rate}, {format}")).size(13).into()
        }
        _ => text("idle (no stream open)").size(13).into(),
    };

    container(
        column![
            text(&device.description).size(16),
            text(&device.node_name).size(12),
            row![text(device.media_class.clone()).size(13), hw_line].spacing(16),
        ]
        .spacing(3),
    )
    .padding(12)
    .width(Length::Fill)
    .style(super::panel_style)
    .into()
}
