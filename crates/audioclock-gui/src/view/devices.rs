//! The Devices tab: per-device WirePlumber rules forcing bit depth, rate, and
//! allowed rates. These apply on service restart, not live.

use super::{field, rate_checkboxes, section};
use crate::app::{App, FormatChoice, Message, RateChoice};
use audioclock_core::model::DeviceRule;
use iced::widget::{button, column, container, pick_list, row, text};
use iced::{Element, Length};

pub fn view(app: &App) -> Element<'_, Message> {
    column![add_device(app), rules(app), note()]
        .spacing(24)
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
        text("No devices detected to add. (Connect to PipeWire, or edit config.toml directly.)")
            .size(13)
            .into()
    } else {
        row![
            pick_list(
                detected,
                app.add_device_pick.clone(),
                Message::AddDevicePicked
            )
            .placeholder("Choose a device…"),
            button(text("Add rule"))
                .style(button::primary)
                .on_press_maybe(
                    app.add_device_pick
                        .is_some()
                        .then_some(Message::AddDeviceRule)
                ),
        ]
        .spacing(12)
        .into()
    };

    section("Add a device rule", body)
}

fn rules(app: &App) -> Element<'_, Message> {
    if app.edited.devices.is_empty() {
        return section("Device rules", text("No device rules yet."));
    }
    let mut list = column![].spacing(12);
    for (index, rule) in app.edited.devices.iter().enumerate() {
        list = list.push(rule_card(index, rule));
    }
    section("Device rules", list)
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
    let rate_choice = match rule.forced_rate {
        Some(rate) => RateChoice::Fixed(rate),
        None => RateChoice::Auto,
    };

    let format_pick = pick_list(FormatChoice::all(), Some(format_choice), move |c| {
        Message::DeviceFormatSelected(index, c)
    });
    let rate_pick = pick_list(RateChoice::all(), Some(rate_choice), move |c| {
        Message::DeviceRateSelected(index, c)
    });
    let allowed = rate_checkboxes(&rule.allowed_rates, move |rate, on| {
        Message::DeviceAllowedRateToggled(index, rate, on)
    });

    let header = row![
        column![
            text(title).size(16),
            text(rule.device_match.value().to_owned()).size(12),
        ]
        .spacing(2)
        .width(Length::Fill),
        button(text("Remove"))
            .style(button::danger)
            .on_press(Message::RemoveDeviceRule(index)),
    ]
    .align_y(iced::Alignment::Center);

    container(
        column![
            header,
            field("Forced bit depth", format_pick),
            field("Forced rate", rate_pick),
            field("Allowed rates", allowed),
        ]
        .spacing(10),
    )
    .padding(12)
    .width(Length::Fill)
    .style(super::panel_style)
    .into()
}

fn note() -> Element<'static, Message> {
    text(
        "Device rules are WirePlumber ALSA rules. Save to disk, then restart \
         services (Diagnostics tab) for them to take effect — they cannot be \
         applied to the running graph live.",
    )
    .size(13)
    .into()
}
