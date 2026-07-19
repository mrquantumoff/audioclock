//! The Graph Clock tab: edit the graph-wide rate, allowed rates, and buffer
//! size, then apply live (instant) and/or save to disk.

use super::{field, rate_checkboxes, section};
use crate::app::{App, Message};
use audioclock_core::model::COMMON_QUANTA;
use iced::Element;
use iced::widget::{button, checkbox, column, pick_list, row, text};

pub fn view(app: &App) -> Element<'_, Message> {
    let clock = &app.edited.clock;
    let mut allowed_sorted = clock.allowed_rates.clone();
    allowed_sorted.sort_unstable();

    let default_rate = pick_list(
        allowed_sorted.clone(),
        Some(clock.default_rate),
        Message::DefaultRateSelected,
    );

    let force_rate_toggle = checkbox(clock.force_rate.is_some())
        .label("Force the graph to a fixed rate")
        .on_toggle(Message::ForceRateToggled);
    let force_rate_pick: Element<'_, Message> = if clock.force_rate.is_some() {
        pick_list(allowed_sorted, clock.force_rate, Message::ForceRateSelected).into()
    } else {
        text("adaptive within allowed rates").size(13).into()
    };

    let clock_section = section(
        "Sample rate",
        column![
            field(
                "Allowed rates",
                rate_checkboxes(&clock.allowed_rates, Message::AllowedRateToggled)
            ),
            field("Default rate", default_rate),
            field(
                "Force rate",
                row![force_rate_toggle, force_rate_pick].spacing(12)
            ),
        ]
        .spacing(12),
    );

    let quantum = COMMON_QUANTA.to_vec();
    let force_quantum_toggle = checkbox(clock.force_quantum.is_some())
        .label("Force a fixed buffer size")
        .on_toggle(Message::ForceQuantumToggled);
    let force_quantum_pick: Element<'_, Message> = if clock.force_quantum.is_some() {
        pick_list(
            quantum.clone(),
            clock.force_quantum,
            Message::ForceQuantumSelected,
        )
        .into()
    } else {
        text("adaptive within min/max").size(13).into()
    };

    let quantum_section = section(
        "Buffer size (quantum)",
        column![
            field(
                "Default quantum",
                pick_list(
                    quantum.clone(),
                    Some(clock.default_quantum),
                    Message::DefaultQuantumSelected
                )
            ),
            field(
                "Min quantum",
                pick_list(
                    quantum.clone(),
                    Some(clock.min_quantum),
                    Message::MinQuantumSelected
                )
            ),
            field(
                "Max quantum",
                pick_list(
                    quantum,
                    Some(clock.max_quantum),
                    Message::MaxQuantumSelected
                )
            ),
            field(
                "Force quantum",
                row![force_quantum_toggle, force_quantum_pick].spacing(12)
            ),
        ]
        .spacing(12),
    );

    let apply = button(text("Apply to running graph now"))
        .style(button::success)
        .on_press_maybe(app.backend.is_some().then_some(Message::ApplyClockLive));

    let hint = text(
        "“Apply now” changes the live graph instantly via PipeWire metadata. \
         “Save to disk” (top-right) makes it persist across reboots.",
    )
    .size(13);

    column![
        clock_section,
        quantum_section,
        row![apply].spacing(12),
        hint,
    ]
    .spacing(24)
    .into()
}
