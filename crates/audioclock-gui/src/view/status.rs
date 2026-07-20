//! The Status tab: a read-only, live view of the graph clock and every audio
//! device, including the *actual* ALSA hardware format when a stream is open.

use super::{field, section, space, subtle_panel};
use crate::app::{App, Message, fmt_rate};
use crate::backend::{DeviceInfo, LiveSettings};
use cosmic::prelude::*;
use cosmic::widget;

pub fn view(app: &App) -> Element<'_, Message> {
    let Some(live) = &app.live else {
        return widget::text::body("Waiting for PipeWire… (config editing still works offline)")
            .into();
    };

    widget::column::with_children(vec![graph_clock(app), devices(app, &live.devices)])
        .spacing(space().space_l)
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

    section(
        "Live graph clock",
        widget::column::with_children(vec![
            field("Current rate", value_row(rate, force_note(forced_rate))),
            field(
                "Current buffer (quantum)",
                value_row(quantum, force_note(forced_quantum)),
            ),
        ])
        .spacing(space().space_xs),
    )
}

fn force_note<'a>(forced: Option<u32>) -> Element<'a, Message> {
    match forced {
        Some(v) => widget::text::caption(format!("forced to {v}")).into(),
        None => widget::text::caption("adaptive").into(),
    }
}

fn value_row(text: String, note: Element<'_, Message>) -> Element<'_, Message> {
    widget::row::with_children(vec![widget::text::body(text).into(), note])
        .spacing(space().space_xs)
        .into()
}

fn devices<'a>(app: &'a App, devices: &'a [DeviceInfo]) -> Element<'a, Message> {
    if devices.is_empty() {
        return section("Devices", widget::text::body("No audio devices detected."));
    }

    let cards: Vec<Element<'a, Message>> = devices.iter().map(|d| device_card(app, d)).collect();
    section(
        "Devices",
        widget::column::with_children(cards).spacing(space().space_s),
    )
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
            widget::text::caption(format!("running at {rate}, {format}")).into()
        }
        _ => widget::text::caption("idle (no stream open)").into(),
    };

    subtle_panel(
        widget::column::with_children(vec![
            widget::text::body(device.description.as_str()).into(),
            widget::text::caption(device.node_name.as_str()).into(),
            widget::row::with_children(vec![
                widget::text::caption(device.media_class.as_str()).into(),
                hw_line,
            ])
            .spacing(space().space_s)
            .into(),
        ])
        .spacing(space().space_xxxs),
    )
}
