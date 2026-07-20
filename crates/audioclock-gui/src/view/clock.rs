//! The Graph Clock tab: edit the graph-wide rate, allowed rates, and buffer
//! size, then apply live (instant) and/or save to disk.

use super::{field, rate_checkboxes, section, space};
use crate::app::{App, Message, fmt_rate};
use audioclock_core::model::{COMMON_QUANTA, ClockSettings};
use cosmic::prelude::*;
use cosmic::widget;

pub fn view(app: &App) -> Element<'_, Message> {
    let clock = &app.edited.clock;
    let mut allowed_sorted = clock.allowed_rates.clone();
    allowed_sorted.sort_unstable();

    let default_rate = dropdown_u32(
        &allowed_sorted,
        Some(clock.default_rate),
        |r| format!("{}Hz", fmt_rate(r)),
        Message::DefaultRateSelected,
    );

    let force_rate_toggle = widget::toggler(clock.force_rate.is_some())
        .label("Force the graph to a fixed rate".to_string())
        .spacing(space().space_xs)
        .on_toggle(Message::ForceRateToggled);
    let force_rate_pick: Element<'_, Message> = if clock.force_rate.is_some() {
        dropdown_u32(
            &allowed_sorted,
            clock.force_rate,
            |r| format!("{}Hz", fmt_rate(r)),
            Message::ForceRateSelected,
        )
    } else {
        widget::text::caption("adaptive within allowed rates").into()
    };

    let clock_section = section(
        "Sample rate",
        widget::column::with_children(vec![
            field(
                "Allowed rates",
                rate_checkboxes(&clock.allowed_rates, Message::AllowedRateToggled),
            ),
            field("Default rate", default_rate),
            field(
                "Force rate",
                widget::row::with_children(vec![force_rate_toggle.into(), force_rate_pick])
                    .spacing(space().space_s)
                    .align_y(cosmic::iced::Alignment::Center),
            ),
        ])
        .spacing(space().space_s),
    );

    let apply = widget::button::suggested("Apply to running graph now")
        .on_press_maybe(app.backend.is_some().then_some(Message::ApplyClockLive));

    let hint = widget::text::caption(
        "“Apply now” changes the live graph instantly via PipeWire metadata. \
         “Save to disk” (top-right) makes it persist across reboots.",
    );

    widget::column::with_children(vec![
        clock_section,
        quantum_section(clock),
        apply.into(),
        hint.into(),
    ])
    .spacing(space().space_l)
    .into()
}

/// The buffer-size (quantum) editing card: default/min/max plus a force toggle.
fn quantum_section(clock: &ClockSettings) -> Element<'_, Message> {
    let quantum = COMMON_QUANTA;
    let force_toggle = widget::toggler(clock.force_quantum.is_some())
        .label("Force a fixed buffer size".to_string())
        .spacing(space().space_xs)
        .on_toggle(Message::ForceQuantumToggled);
    let force_pick: Element<'_, Message> = if clock.force_quantum.is_some() {
        dropdown_u32(
            quantum,
            clock.force_quantum,
            |q| format!("{q} frames"),
            Message::ForceQuantumSelected,
        )
    } else {
        widget::text::caption("adaptive within min/max").into()
    };

    section(
        "Buffer size (quantum)",
        widget::column::with_children(vec![
            field(
                "Default quantum",
                dropdown_u32(
                    quantum,
                    Some(clock.default_quantum),
                    |q| format!("{q} frames"),
                    Message::DefaultQuantumSelected,
                ),
            ),
            field(
                "Min quantum",
                dropdown_u32(
                    quantum,
                    Some(clock.min_quantum),
                    |q| format!("{q} frames"),
                    Message::MinQuantumSelected,
                ),
            ),
            field(
                "Max quantum",
                dropdown_u32(
                    quantum,
                    Some(clock.max_quantum),
                    |q| format!("{q} frames"),
                    Message::MaxQuantumSelected,
                ),
            ),
            field(
                "Force quantum",
                widget::row::with_children(vec![force_toggle.into(), force_pick])
                    .spacing(space().space_s)
                    .align_y(cosmic::iced::Alignment::Center),
            ),
        ])
        .spacing(space().space_s),
    )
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
