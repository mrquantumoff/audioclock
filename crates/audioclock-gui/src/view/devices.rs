//! The Devices tab: per-device WirePlumber rules forcing bit depth, rate, and
//! allowed rates. Detected hardware is shown with friendly names and live ALSA
//! status so users never have to decipher raw `alsa_output.*` strings first.

use super::{
    BadgeTone, badge, page_header, rate_checkboxes, section, space, subtle_panel,
    warning_text_class,
};
use crate::app::{App, FormatChoice, Message, RateChoice, fmt_rate};
use crate::backend::DeviceInfo;
use audioclock_core::model::DeviceRule;
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget::{self, button, settings};

pub fn view(app: &App) -> Element<'_, Message> {
    let space = space();
    widget::column::with_children(vec![
        page_header(
            "Devices",
            "Override bit depth (sample format) and sample rates for specific ALSA devices via WirePlumber. Save changes and restart audio services to apply.",
        ),
        detected_devices(app),
        configured_rules(app),
    ])
    .spacing(space.space_m)
    .width(Length::Fill)
    .into()
}

/// Live detected PipeWire devices with one-click "Add Rule" buttons.
fn detected_devices(app: &App) -> Element<'_, Message> {
    let Some(live) = &app.live else {
        return section(
            "Detected Audio Devices",
            widget::text::body(
                "Not connected to PipeWire. Existing saved rules below can still be edited offline.",
            ),
        );
    };

    if live.devices.is_empty() {
        return section(
            "Detected Audio Devices",
            widget::text::body("No audio devices detected on the PipeWire graph."),
        );
    }

    let mut sec = settings::section().title("Detected Audio Devices");
    for device in &live.devices {
        sec = sec.add(detected_device_row(app, device));
    }
    sec.into()
}

fn detected_device_row<'a>(app: &'a App, device: &'a DeviceInfo) -> Element<'a, Message> {
    let space = space();
    let has_rule = app.rule_for_node(&device.node_name).is_some();

    let hw_badge = match device.alsa_card.and_then(|c| app.alsa.get(&c)) {
        Some(alsa) if alsa.is_open() => {
            let rate = alsa
                .rate
                .map_or_else(|| "?".to_owned(), |r| format!("{}Hz", fmt_rate(r)));
            let format = alsa
                .format
                .as_ref()
                .map_or_else(|| "?".to_owned(), ToString::to_string);
            badge(format!("● {rate} · {format}"), BadgeTone::Success)
        }
        _ => badge("Idle", BadgeTone::Neutral),
    };

    let dir_tone = if device.is_output() {
        BadgeTone::Accent
    } else {
        BadgeTone::Neutral
    };

    let info = widget::column::with_children(vec![
        widget::text::body(device.description.as_str()).into(),
        widget::row::with_children(vec![badge(device.direction_label(), dir_tone), hw_badge])
            .spacing(space.space_xs)
            .align_y(Alignment::Center)
            .into(),
        widget::text::caption(device.node_name.as_str()).into(),
    ])
    .spacing(space.space_xxs)
    .width(Length::Fill);

    let trailing: Element<'a, Message> = if has_rule {
        badge("Rule added ✓", BadgeTone::Success)
    } else {
        button::suggested("Add Rule")
            .on_press(Message::AddDeviceRuleFor(device.node_name.clone()))
            .into()
    };

    widget::row::with_children(vec![info.into(), trailing])
        .spacing(space.space_s)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

fn configured_rules(app: &App) -> Element<'_, Message> {
    if app.edited.devices.is_empty() {
        return section(
            "Device Rules",
            widget::text::body(
                "No per-device rules configured yet. Pick any detected device above to override its bit depth or sample rate.",
            ),
        );
    }

    let cards: Vec<Element<'_, Message>> = app
        .edited
        .devices
        .iter()
        .enumerate()
        .map(|(i, rule)| rule_card(app, i, rule))
        .collect();

    widget::column::with_children(vec![
        widget::text::heading(format!("Device Rules ({})", app.edited.devices.len())).into(),
        widget::column::with_children(cards)
            .spacing(space().space_m)
            .width(Length::Fill)
            .into(),
    ])
    .spacing(space().space_xs)
    .width(Length::Fill)
    .into()
}

fn rule_card<'a>(app: &'a App, index: usize, rule: &'a DeviceRule) -> Element<'a, Message> {
    let space = space();
    let live_device = app.live.as_ref().and_then(|s| {
        s.devices
            .iter()
            .find(|d| d.node_name == rule.device_match.value())
    });

    let title = live_device
        .map(|d| d.description.clone())
        .or_else(|| rule.display_name.clone())
        .unwrap_or_else(|| rule.device_match.value().to_owned());

    let conn_badge = match live_device {
        Some(dev) => match dev.alsa_card.and_then(|c| app.alsa.get(&c)) {
            Some(alsa) if alsa.is_open() => {
                let rate = alsa
                    .rate
                    .map_or_else(|| "?".to_owned(), |r| format!("{}Hz", fmt_rate(r)));
                let fmt = alsa
                    .format
                    .as_ref()
                    .map_or_else(|| "?".to_owned(), ToString::to_string);
                badge(format!("● Active · {rate} · {fmt}"), BadgeTone::Success)
            }
            _ => badge("Connected · Idle", BadgeTone::Neutral),
        },
        None => badge("Offline / Disconnected", BadgeTone::Warning),
    };

    let format_choice = match &rule.forced_format {
        Some(format) => FormatChoice::Fixed(format.clone()),
        None => FormatChoice::Auto,
    };
    let format_choices = FormatChoice::all();
    let format_labels: Vec<String> = format_choices.iter().map(ToString::to_string).collect();
    let format_idx = format_choices.iter().position(|c| *c == format_choice);
    let format_pick = widget::dropdown(format_labels, format_idx, move |i| {
        Message::DeviceFormatSelected(index, format_choices[i].clone())
    });

    let rate_choice = match rule.forced_rate {
        Some(rate) => RateChoice::Fixed(rate),
        None => RateChoice::Auto,
    };
    let rate_choices = RateChoice::all();
    let rate_labels: Vec<String> = rate_choices.iter().map(ToString::to_string).collect();
    let rate_idx = rate_choices.iter().position(|c| *c == rate_choice);
    let rate_pick = widget::dropdown(rate_labels, rate_idx, move |i| {
        Message::DeviceRateSelected(index, rate_choices[i])
    });

    let allowed = rate_checkboxes(&rule.allowed_rates, move |rate, on| {
        Message::DeviceAllowedRateToggled(index, rate, on)
    });

    let header = widget::row::with_children(vec![
        widget::column::with_children(vec![
            widget::text::heading(title).into(),
            conn_badge,
            widget::text::caption(format!(
                "{} = {}",
                rule.device_match.property_key(),
                rule.device_match.value()
            ))
            .into(),
        ])
        .spacing(space.space_xxs)
        .width(Length::Fill)
        .into(),
        button::destructive("Remove")
            .on_press(Message::RemoveDeviceRule(index))
            .into(),
    ])
    .spacing(space.space_s)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut sec = settings::section()
        .add(header)
        .add(
            settings::item::builder("Forced bit depth (format)")
                .description("Pin the PCM sample format sent to this ALSA device.")
                .control(format_pick),
        )
        .add(
            settings::item::builder("Forced sample rate")
                .description("Pin this device to a single sample rate regardless of the graph.")
                .control(rate_pick),
        )
        .add(
            settings::item::builder("Allowed sample rates")
                .description(
                    "Restrict which rates this device may run at. Leave all unchecked to follow the graph.",
                )
                .flex_control(allowed),
        )
        .add(
            settings::item::builder("Keep device awake")
                .description(
                    "Never suspend this device when idle. Fixes pops, clicks, or slow wakeups on some USB DACs; keeps the device powered.",
                )
                .toggler(rule.disable_suspend, move |on| {
                    Message::DeviceDisableSuspendToggled(index, on)
                }),
        );

    if !rule.has_overrides() {
        sec = sec.add(subtle_panel(
            widget::text::caption(
                "No overrides selected yet — this rule will not be written to WirePlumber until you choose a bit depth, rate, allowed rate list, or keep it awake.",
            )
            .class(warning_text_class()),
        ));
    }

    sec.into()
}
