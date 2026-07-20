//! The Devices tab: per-device WirePlumber rules forcing bit depth, rate, and
//! allowed rates. These apply on service restart, not live.

use super::{field, rate_checkboxes, section, space, subtle_panel};
use crate::app::{App, FormatChoice, Message, RateChoice};
use audioclock_core::model::DeviceRule;
use cosmic::prelude::*;
use cosmic::widget;

pub fn view(app: &App) -> Element<'_, Message> {
    widget::column::with_children(vec![add_device(app), rules(app), note()])
        .spacing(space().space_l)
        .into()
}

/// The picker for turning a detected device into a new rule.
fn add_device(app: &App) -> Element<'_, Message> {
    let detected: Vec<String> = app
        .live
        .as_ref()
        .map(|s| s.devices.iter().map(|d| d.node_name.clone()).collect())
        .unwrap_or_default();

    let body: Element<'_, Message> = if detected.is_empty() {
        widget::text::caption(
            "No devices detected to add. (Connect to PipeWire, or edit config.toml directly.)",
        )
        .into()
    } else {
        let selected = app
            .add_device_pick
            .as_ref()
            .and_then(|p| detected.iter().position(|d| d == p));
        let values = detected.clone();
        let picker = widget::dropdown(detected, selected, move |i| {
            Message::AddDevicePicked(values[i].clone())
        });

        widget::row::with_children(vec![
            picker.into(),
            widget::button::suggested("Add rule")
                .on_press_maybe(
                    app.add_device_pick
                        .is_some()
                        .then_some(Message::AddDeviceRule),
                )
                .into(),
        ])
        .spacing(space().space_s)
        .align_y(cosmic::iced::Alignment::Center)
        .into()
    };

    section("Add a device rule", body)
}

fn rules(app: &App) -> Element<'_, Message> {
    if app.edited.devices.is_empty() {
        return section("Device rules", widget::text::body("No device rules yet."));
    }
    let cards: Vec<Element<'_, Message>> = app
        .edited
        .devices
        .iter()
        .enumerate()
        .map(|(i, rule)| rule_card(i, rule))
        .collect();
    section(
        "Device rules",
        widget::column::with_children(cards).spacing(space().space_s),
    )
}

fn rule_card(index: usize, rule: &DeviceRule) -> Element<'_, Message> {
    let title = rule
        .display_name
        .clone()
        .unwrap_or_else(|| rule.device_match.value().to_owned());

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
            widget::text::body(title).into(),
            widget::text::caption(rule.device_match.value().to_owned()).into(),
        ])
        .spacing(space().space_xxxs)
        .width(cosmic::iced::Length::Fill)
        .into(),
        widget::button::destructive("Remove")
            .on_press(Message::RemoveDeviceRule(index))
            .into(),
    ])
    .align_y(cosmic::iced::Alignment::Center);

    subtle_panel(
        widget::column::with_children(vec![
            header.into(),
            field("Forced bit depth", format_pick),
            field("Forced rate", rate_pick),
            field("Allowed rates", allowed),
        ])
        .spacing(space().space_s),
    )
}

fn note() -> Element<'static, Message> {
    widget::text::caption(
        "Device rules are WirePlumber ALSA rules. Save to disk, then restart \
         services (Diagnostics tab) for them to take effect — they cannot be \
         applied to the running graph live.",
    )
    .into()
}
