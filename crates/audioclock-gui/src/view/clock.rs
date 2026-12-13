//! The Clock & Quality tab: presets, live PipeWire sync toggle, graph-wide
//! sample rate, buffer size with real-time latency calculation in milliseconds,
//! and stream resampler quality.

use super::{BadgeTone, badge, page_header, rate_checkboxes, space};
use crate::app::{App, ClockPreset, Message, fmt_latency, fmt_rate};
use audioclock_core::model::{COMMON_QUANTA, ClockSettings, ResampleSettings};
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget::{self, button, settings};

pub fn view(app: &App) -> Element<'_, Message> {
    let space = space();
    let clock = &app.edited.clock;
    let effective_rate = app.edited_effective_rate();

    widget::column::with_children(vec![
        page_header(
            "Clock & Quality",
            "Configure sample rates, buffer latency, and stream resampling. Clock settings can apply live to PipeWire without restarting.",
        ),
        live_sync_card(app),
        presets_section(app),
        sample_rate_section(clock),
        buffer_section(clock, effective_rate),
        resampler_section(app),
    ])
    .spacing(space.space_m)
    .width(Length::Fill)
    .into()
}

/// Top control card showing live PipeWire clock readout, instant-apply toggle,
/// and manual Apply / Sync actions.
fn live_sync_card(app: &App) -> Element<'_, Message> {
    let space = space();
    let live_summary = match &app.live {
        Some(live) => {
            let rate = live
                .settings
                .effective_rate()
                .map_or_else(|| "?".to_owned(), |r| format!("{}Hz", fmt_rate(r)));
            let quantum = live.settings.effective_quantum();
            let q_text = match (live.settings.effective_rate(), quantum) {
                (Some(r), Some(q)) => format!("{q} frames ({})", fmt_latency(r, q)),
                (None, Some(q)) => format!("{q} frames"),
                _ => "?".to_owned(),
            };
            format!("Live PipeWire graph: {rate} · {q_text}")
        }
        None => "Not connected to PipeWire — edits will be saved for next startup.".to_owned(),
    };

    let (sync_badge_label, sync_badge_tone) = if app.live.is_none() {
        ("Offline", BadgeTone::Neutral)
    } else if app.clock_differs_from_live() {
        ("Out of sync", BadgeTone::Warning)
    } else {
        ("In sync", BadgeTone::Success)
    };

    let mut actions = widget::row::with_capacity(2)
        .spacing(space.space_xs)
        .align_y(Alignment::Center);

    if app.clock_differs_from_live() {
        actions = actions
            .push(button::standard("Load from Live").on_press(Message::SyncClockFromLive))
            .push(
                button::suggested("Apply Live Now")
                    .on_press_maybe(app.backend.is_some().then_some(Message::ApplyClockLive)),
            );
    } else if !app.auto_apply_live {
        actions = actions.push(
            button::standard("Apply Live Now")
                .on_press_maybe(app.backend.is_some().then_some(Message::ApplyClockLive)),
        );
    }

    let status_row = widget::row::with_children(vec![
        badge(sync_badge_label, sync_badge_tone),
        widget::text::body(live_summary).width(Length::Fill).into(),
        actions.into(),
    ])
    .spacing(space.space_s)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    settings::section()
        .add(status_row)
        .add(
            settings::item::builder("Apply clock changes live")
                .description(
                    "Push valid sample rate and buffer changes to PipeWire immediately. Use Save Changes (top-right) to keep them across reboots.",
                )
                .toggler(app.auto_apply_live, Message::AutoApplyLiveToggled),
        )
        .into()
}

/// Curated one-click presets for common audio workflows.
fn presets_section(app: &App) -> Element<'_, Message> {
    let space = space();
    let active = app.active_preset();

    let make_button = |preset: ClockPreset| -> Element<'_, Message> {
        let is_active = active == Some(preset);
        let title_row = if is_active {
            widget::row::with_children(vec![
                widget::text::heading(preset.title())
                    .width(Length::Fill)
                    .into(),
                widget::text::caption("✓ Active").into(),
            ])
            .spacing(space.space_xs)
            .align_y(Alignment::Center)
            .width(Length::Fill)
        } else {
            widget::row::with_children(vec![
                widget::text::heading(preset.title())
                    .width(Length::Fill)
                    .into(),
            ])
            .spacing(space.space_xs)
            .width(Length::Fill)
        };

        let inner = widget::column::with_children(vec![
            title_row.into(),
            widget::text::caption(preset.summary()).into(),
        ])
        .spacing(space.space_xxxs)
        .width(Length::Fill);

        let btn = button::custom(inner)
            .padding([space.space_xs, space.space_s])
            .width(Length::FillPortion(1))
            .on_press(Message::ApplyClockPreset(preset));

        if is_active {
            btn.class(cosmic::theme::Button::Suggested).into()
        } else {
            btn.class(cosmic::theme::Button::Standard).into()
        }
    };

    let row_1 = widget::row::with_children(vec![
        make_button(ClockPreset::Balanced),
        make_button(ClockPreset::LowLatency),
    ])
    .spacing(space.space_s)
    .width(Length::Fill);

    let row_2 = widget::row::with_children(vec![
        make_button(ClockPreset::HiResAdaptive),
        make_button(ClockPreset::Studio96Fixed),
    ])
    .spacing(space.space_s)
    .width(Length::Fill);

    widget::column::with_children(vec![
        widget::text::heading("Quick Presets").into(),
        row_1.into(),
        row_2.into(),
    ])
    .spacing(space.space_xs)
    .width(Length::Fill)
    .into()
}

/// Sample rate settings section.
fn sample_rate_section(clock: &ClockSettings) -> Element<'_, Message> {
    let mut allowed_sorted = clock.allowed_rates.clone();
    allowed_sorted.sort_unstable();

    let default_rate = dropdown_u32(
        &allowed_sorted,
        Some(clock.default_rate),
        |r| format!("{}Hz", fmt_rate(r)),
        Message::DefaultRateSelected,
    );

    let mut sec = settings::section()
        .title("Sample Rate")
        .add(
            settings::item::builder("Allowed rates")
                .description(
                    "PipeWire automatically switches between checked rates to match your music or video without resampling.",
                )
                .flex_control(rate_checkboxes(
                    &clock.allowed_rates,
                    Message::AllowedRateToggled,
                )),
        )
        .add(
            settings::item::builder("Default (idle) rate")
                .description("Used when no stream requests a specific sample rate.")
                .control(default_rate),
        )
        .add(
            settings::item::builder("Lock to a fixed sample rate")
                .description(
                    "Keep the graph pinned at one rate. Streams at other rates will be resampled.",
                )
                .toggler(clock.force_rate.is_some(), Message::ForceRateToggled),
        );

    if clock.force_rate.is_some() {
        let locked_pick = dropdown_u32(
            &allowed_sorted,
            clock.force_rate,
            |r| format!("{}Hz", fmt_rate(r)),
            Message::ForceRateSelected,
        );
        sec = sec.add(
            settings::item::builder("Locked rate")
                .description("Every stream will run through this graph sample rate.")
                .control(locked_pick),
        );
    }

    sec.into()
}

/// Buffer size (quantum) section with real-time millisecond latency calculation.
fn buffer_section(clock: &ClockSettings, effective_rate: u32) -> Element<'_, Message> {
    let active_q = clock.force_quantum.unwrap_or(clock.default_quantum);
    let latency_header = format!(
        "Buffer Size & Latency — {} @ {}Hz",
        fmt_latency(effective_rate, active_q),
        fmt_rate(effective_rate)
    );

    let fmt_q = move |q: u32| format!("{q} frames ({})", fmt_latency(effective_rate, q));

    let mut sec = settings::section()
        .title(latency_header)
        .add(
            settings::item::builder("Default buffer size")
                .description(
                    "Smaller buffers reduce audio delay for gaming and recording; larger buffers prevent crackles and dropouts.",
                )
                .control(dropdown_u32(
                    COMMON_QUANTA,
                    Some(clock.default_quantum),
                    fmt_q,
                    Message::DefaultQuantumSelected,
                )),
        )
        .add(
            settings::item::builder("Minimum buffer size")
                .description("Lowest latency an application is allowed to request.")
                .control(dropdown_u32(
                    COMMON_QUANTA,
                    Some(clock.min_quantum),
                    fmt_q,
                    Message::MinQuantumSelected,
                )),
        )
        .add(
            settings::item::builder("Maximum buffer size")
                .description("Largest buffer allowed for power-saving playback.")
                .control(dropdown_u32(
                    COMMON_QUANTA,
                    Some(clock.max_quantum),
                    fmt_q,
                    Message::MaxQuantumSelected,
                )),
        )
        .add(
            settings::item::builder("Lock to a fixed buffer size")
                .description(
                    "Prevent PipeWire from changing the buffer size dynamically between apps.",
                )
                .toggler(clock.force_quantum.is_some(), Message::ForceQuantumToggled),
        );

    if clock.force_quantum.is_some() {
        sec = sec.add(
            settings::item::builder("Locked buffer size")
                .description("Fixed quantum used for all audio streams.")
                .control(dropdown_u32(
                    COMMON_QUANTA,
                    clock.force_quantum,
                    fmt_q,
                    Message::ForceQuantumSelected,
                )),
        );
    }

    sec.into()
}

/// Stream resampler quality section (merged here so all audio quality controls
/// live in one cohesive place).
fn resampler_section(app: &App) -> Element<'_, Message> {
    let space = space();
    let quality = app.edited.resample.quality;
    let default_quality = ResampleSettings::default().quality;

    let (tier_label, tier_tone, tier_desc) = match quality {
        0..=2 => (
            "Draft",
            BadgeTone::Warning,
            "Lowest CPU usage, but resampling may introduce audible artifacts.",
        ),
        3..=5 => (
            "Balanced",
            BadgeTone::Success,
            "PipeWire's default range. Good balance of clarity and CPU usage.",
        ),
        6..=9 => (
            "High",
            BadgeTone::Accent,
            "Cleaner frequency response when converting sample rates, with modest CPU cost.",
        ),
        _ => (
            "Maximum",
            BadgeTone::Accent,
            "Transparent resampling quality with the highest CPU cost.",
        ),
    };

    let slider = widget::slider(
        0..=ResampleSettings::MAX_QUALITY,
        quality,
        Message::ResampleQualityChanged,
    )
    .width(Length::Fixed(240.0));

    let mut controls = widget::row::with_capacity(4)
        .push(slider)
        .push(widget::text::heading(format!(
            "{quality} / {}",
            ResampleSettings::MAX_QUALITY
        )))
        .push(badge(tier_label, tier_tone))
        .spacing(space.space_s)
        .align_y(Alignment::Center);

    if quality != default_quality {
        controls = controls.push(button::standard("Reset").on_press(Message::ResetResampleQuality));
    }

    settings::section()
        .title("Stream Resampler")
        .add(
            settings::item::builder("Resampler quality")
                .description(format!(
                    "{tier_desc} Applies to PipeWire clients and PulseAudio apps after saving and restarting services."
                ))
                .flex_control(controls),
        )
        .into()
}

/// A COSMIC dropdown over a set of `u32` values with custom labels, mapping the
/// selected index back to the value the message expects.
fn dropdown_u32(
    values: &[u32],
    selected: Option<u32>,
    label: impl Fn(u32) -> String,
    on_select: impl Fn(u32) -> Message + Send + Sync + 'static,
) -> Element<'static, Message> {
    let labels: Vec<String> = values.iter().map(|v| label(*v)).collect();
    let idx = selected.and_then(|s| values.iter().position(|v| *v == s));
    let values = values.to_vec();
    widget::dropdown(labels, idx, move |i| on_select(values[i])).into()
}
