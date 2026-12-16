//! The Overview tab: a clear, real-time dashboard of the PipeWire audio graph,
//! calculated latency, resampler/health summary, and connected devices with
//! live ALSA hardware readouts and one-click configuration shortcuts.

use super::{BadgeTone, BannerTone, badge, banner, page_header, section, space, subtle_panel};
use crate::app::{App, Message, Tab, fmt_latency, fmt_rate};
use crate::backend::{DeviceInfo, LiveSettings};
use audioclock_core::model::ResampleSettings;
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget::{self, button};

pub fn view(app: &App) -> Element<'_, Message> {
    let space = space();
    let mut children = vec![
        page_header(
            "Overview",
            "Live view of your PipeWire audio clock, latency, and connected audio hardware.",
        ),
        metrics_strip(app),
    ];

    if app.clock_differs_from_live() {
        children.push(banner(
            BannerTone::Accent,
            "Live graph differs from your configuration",
            "PipeWire is currently running different clock settings than what is in your editor.",
            vec![
                button::suggested("Apply Editor Live")
                    .on_press_maybe(app.backend.is_some().then_some(Message::ApplyClockLive))
                    .into(),
                button::standard("Load from Live")
                    .on_press(Message::SyncClockFromLive)
                    .into(),
            ],
        ));
    }

    children.push(devices_section(app));

    widget::column::with_children(children)
        .spacing(space.space_m)
        .width(Length::Fill)
        .into()
}

/// Four high-signal summary cards across the top of Overview.
fn metrics_strip(app: &App) -> Element<'_, Message> {
    let settings = app.live.as_ref().map(|s| &s.settings);

    let effective_rate = settings.and_then(LiveSettings::effective_rate);
    let forced_rate = settings.and_then(LiveSettings::forced_rate);
    let rate_value =
        effective_rate.map_or_else(|| "—".to_owned(), |r| format!("{}Hz", fmt_rate(r)));
    let (rate_badge, rate_tone) = match (effective_rate, forced_rate) {
        (None, _) => ("Waiting", BadgeTone::Neutral),
        (_, Some(_)) => ("Locked", BadgeTone::Accent),
        (_, None) => ("Adaptive", BadgeTone::Success),
    };
    let rate_sub = settings.and_then(LiveSettings::allowed_rates).map_or_else(
        || "Follows active streams".to_owned(),
        |rates| format!("{} allowed rates", rates.len()),
    );

    let effective_quantum = settings.and_then(LiveSettings::effective_quantum);
    let forced_quantum = settings.and_then(LiveSettings::forced_quantum);
    let latency_value = match (effective_rate, effective_quantum) {
        (Some(rate), Some(q)) => fmt_latency(rate, q),
        _ => "—".to_owned(),
    };
    let (q_badge, q_tone) = match (effective_quantum, forced_quantum) {
        (None, _) => ("Waiting", BadgeTone::Neutral),
        (_, Some(_)) => ("Locked", BadgeTone::Accent),
        (_, None) => ("Adaptive", BadgeTone::Success),
    };
    let latency_sub = effective_quantum.map_or_else(
        || "Buffer size unknown".to_owned(),
        |q| format!("{q} frames"),
    );

    let quality = app.edited.resample.quality;
    let resample_tier = match quality {
        0..=2 => "Draft",
        3..=5 => "Balanced",
        6..=9 => "High",
        _ => "Maximum",
    };

    let (health_value, health_sub, health_badge, health_tone) = if app.validation_error().is_some()
    {
        (
            "Invalid",
            "Fix config error before saving".to_owned(),
            "Action needed",
            BadgeTone::Error,
        )
    } else if !app.conflicts.is_empty() {
        (
            "Conflicts",
            format!("{} foreign file override(s)", app.conflicts.len()),
            "Check System",
            BadgeTone::Warning,
        )
    } else if !app.warnings().is_empty() {
        (
            "Warnings",
            format!("{} advisory note(s)", app.warnings().len()),
            "Review",
            BadgeTone::Warning,
        )
    } else {
        (
            "Healthy",
            "No conflicts or errors".to_owned(),
            "OK",
            BadgeTone::Success,
        )
    };

    let rate_card = metric_card(
        "Sample Rate",
        rate_value,
        rate_sub,
        rate_badge,
        rate_tone,
        Some(("Edit", Message::OpenTab(Tab::Clock))),
    );
    let latency_card = metric_card(
        "Buffer Latency",
        latency_value,
        latency_sub,
        q_badge,
        q_tone,
        Some(("Edit", Message::OpenTab(Tab::Clock))),
    );
    let resample_card = metric_card(
        "Resampler",
        format!("{quality} / {}", ResampleSettings::MAX_QUALITY),
        format!("{resample_tier} quality"),
        if quality == ResampleSettings::default().quality {
            "Default"
        } else {
            "Custom"
        },
        if quality == ResampleSettings::default().quality {
            BadgeTone::Neutral
        } else {
            BadgeTone::Accent
        },
        Some(("Tune", Message::OpenTab(Tab::Clock))),
    );
    let health_card = metric_card(
        "System Health",
        health_value.to_owned(),
        health_sub,
        health_badge,
        health_tone,
        Some(("Inspect", Message::OpenTab(Tab::System))),
    );

    let space = space();
    let top_row = widget::row::with_children(vec![rate_card, latency_card])
        .spacing(space.space_s)
        .width(Length::Fill);
    let bottom_row = widget::row::with_children(vec![resample_card, health_card])
        .spacing(space.space_s)
        .width(Length::Fill);

    widget::column::with_children(vec![top_row.into(), bottom_row.into()])
        .spacing(space.space_s)
        .width(Length::Fill)
        .into()
}

fn metric_card<'a>(
    label: &'a str,
    value: String,
    subtitle: String,
    tag: &'a str,
    tag_tone: BadgeTone,
    action: Option<(&'a str, Message)>,
) -> Element<'a, Message> {
    let space = space();

    let header = widget::row::with_children(vec![
        widget::text::caption(label).width(Length::Fill).into(),
        badge(tag, tag_tone),
    ])
    .spacing(space.space_xs)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut footer_row = widget::row::with_capacity(2)
        .push(widget::text::caption(subtitle).width(Length::Fill))
        .spacing(space.space_xs)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    if let Some((btn_label, msg)) = action {
        footer_row = footer_row.push(button::text(btn_label).on_press(msg));
    }

    let content = widget::column::with_children(vec![
        header.into(),
        widget::text::title2(value).into(),
        footer_row.into(),
    ])
    .spacing(space.space_xs)
    .width(Length::Fill);

    widget::container(content)
        .padding(space.space_m)
        .width(Length::FillPortion(1))
        .class(cosmic::theme::Container::Card)
        .into()
}

fn devices_section(app: &App) -> Element<'_, Message> {
    let Some(live) = &app.live else {
        return section(
            "Connected Audio Devices",
            widget::text::body(
                "Waiting for PipeWire… (you can still edit saved config in other tabs)",
            ),
        );
    };

    if live.devices.is_empty() {
        return section(
            "Connected Audio Devices",
            widget::text::body("No audio devices detected on the PipeWire graph."),
        );
    }

    let cards: Vec<Element<'_, Message>> = live
        .devices
        .iter()
        .map(|device| device_card(app, device))
        .collect();

    section(
        "Connected Audio Devices",
        widget::column::with_children(cards)
            .spacing(space().space_s)
            .width(Length::Fill),
    )
}

fn device_card<'a>(app: &'a App, device: &'a DeviceInfo) -> Element<'a, Message> {
    let space = space();

    let direction_tone = if device.is_output() {
        BadgeTone::Accent
    } else {
        BadgeTone::Neutral
    };

    // Actual ALSA hardware readout from /proc/asound/card<N>.
    let hw_badge = match device.alsa_card.and_then(|c| app.alsa.get(&c)) {
        Some(alsa) if alsa.is_open() => {
            let rate = alsa
                .rate
                .map_or_else(|| "?".to_owned(), |r| format!("{}Hz", fmt_rate(r)));
            let format = alsa
                .format
                .as_ref()
                .map_or_else(|| "?".to_owned(), ToString::to_string);
            badge(format!("● Active · {rate} · {format}"), BadgeTone::Success)
        }
        _ => badge("Idle", BadgeTone::Neutral),
    };

    let rule_badge: Option<Element<'a, Message>> = app
        .rule_for_node(&device.node_name)
        .filter(|r| r.has_overrides())
        .map(|rule| {
            let mut parts = Vec::new();
            if let Some(fmt) = &rule.forced_format {
                parts.push(fmt.to_string());
            }
            if let Some(rate) = rule.forced_rate {
                parts.push(format!("{}Hz", fmt_rate(rate)));
            }
            if !rule.allowed_rates.is_empty() {
                parts.push(format!("{} rates", rule.allowed_rates.len()));
            }
            if rule.disable_suspend {
                parts.push("awake".to_owned());
            }
            badge(format!("Rule: {}", parts.join(" · ")), BadgeTone::Accent)
        });

    let mut tags = widget::row::with_capacity(4)
        .push(badge(device.direction_label(), direction_tone))
        .push(hw_badge)
        .spacing(space.space_xs)
        .align_y(Alignment::Center);

    if let Some(rb) = rule_badge {
        tags = tags.push(rb);
    }

    let info_col = widget::column::with_children(vec![
        widget::text::heading(device.description.as_str()).into(),
        tags.into(),
        widget::text::caption(device.node_name.as_str()).into(),
    ])
    .spacing(space.space_xxs)
    .width(Length::Fill);

    let has_rule = app.rule_for_node(&device.node_name).is_some();
    let action_label = if has_rule { "Edit Rule" } else { "Configure" };
    let action =
        button::standard(action_label).on_press(Message::ConfigureDevice(device.node_name.clone()));

    subtle_panel(
        widget::row::with_children(vec![info_col.into(), action.into()])
            .spacing(space.space_s)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
}
