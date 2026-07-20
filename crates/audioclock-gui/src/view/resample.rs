//! The Resampler tab: a single `resample.quality` slider (0–14).

use super::{section, space};
use crate::app::{App, Message};
use audioclock_core::model::ResampleSettings;
use cosmic::prelude::*;
use cosmic::widget;

pub fn view(app: &App) -> Element<'_, Message> {
    let quality = app.edited.resample.quality;

    let slider = widget::slider(
        0..=ResampleSettings::MAX_QUALITY,
        quality,
        Message::ResampleQualityChanged,
    )
    .width(cosmic::iced::Length::Fixed(320.0));

    let description = match quality {
        0..=2 => "Lowest quality, least CPU. Audible artefacts on resampling.",
        3..=5 => "PipeWire's default. Good balance for everyday use.",
        6..=9 => "High quality. Cleaner resampling at some CPU cost.",
        _ => "Maximum quality. Transparent resampling, highest CPU cost.",
    };

    let body = widget::column::with_children(vec![
        widget::row::with_children(vec![
            slider.into(),
            widget::text::body(format!("{quality} / {}", ResampleSettings::MAX_QUALITY)).into(),
        ])
        .spacing(space().space_s)
        .align_y(cosmic::iced::Alignment::Center)
        .into(),
        widget::text::body(description).into(),
        widget::text::caption(
            "Applies to stream resampling for clients and the PulseAudio bridge. \
             Save to disk and restart services to apply.",
        )
        .into(),
    ])
    .spacing(space().space_s);

    section("Resampler quality", body)
}
