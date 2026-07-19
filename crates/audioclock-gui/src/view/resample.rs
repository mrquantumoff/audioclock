//! The Resampler tab: a single `resample.quality` slider (0–14).

use super::section;
use crate::app::{App, Message};
use audioclock_core::model::ResampleSettings;
use iced::widget::{column, row, slider, text};
use iced::{Element, Length};

pub fn view(app: &App) -> Element<'_, Message> {
    let quality = app.edited.resample.quality;

    let slider = slider(
        0..=ResampleSettings::MAX_QUALITY,
        quality,
        Message::ResampleQualityChanged,
    )
    .width(Length::Fixed(320.0));

    let description = match quality {
        0..=2 => "Lowest quality, least CPU. Audible artefacts on resampling.",
        3..=5 => "PipeWire's default. Good balance for everyday use.",
        6..=9 => "High quality. Cleaner resampling at some CPU cost.",
        _ => "Maximum quality. Transparent resampling, highest CPU cost.",
    };

    let body = column![
        row![
            slider,
            text(format!("{quality} / {}", ResampleSettings::MAX_QUALITY))
        ]
        .spacing(16)
        .align_y(iced::Alignment::Center),
        text(description).size(14),
        text(
            "Applies to stream resampling for clients and the PulseAudio bridge. \
             Save to disk and restart services to apply."
        )
        .size(13),
    ]
    .spacing(12);

    section("Resampler quality", body)
}
