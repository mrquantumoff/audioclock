//! The About tab: installed app version, live GitHub latest release check,
//! release notes summary, and project/shortcut info.

use super::{BadgeTone, badge, page_header, space, status_text, subtle_panel};
use crate::app::{App, Message, StatusKind};
use crate::release::{
    CURRENT_VERSION, RELEASES_URL, REPO_URL, ReleaseStatus, VersionComparison, compare_versions,
    format_release_date,
};
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget::{self, button, settings};
use std::sync::LazyLock;

const APP_ICON_SVG: &[u8] = include_bytes!("../../../../packaging/dev.mrquantumoff.audioclock.svg");
static APP_ICON_HANDLE: LazyLock<widget::svg::Handle> =
    LazyLock::new(|| widget::svg::Handle::from_memory(APP_ICON_SVG));
const MAX_NOTES_LINES: usize = 12;
const MAX_NOTES_CHARS: usize = 800;

pub fn view(app: &App) -> Element<'_, Message> {
    let space = space();
    widget::column::with_children(vec![
        page_header(
            "About",
            "Version information, latest GitHub release status, and project links.",
        ),
        hero_card(),
        updates_section(app),
        project_section(),
    ])
    .spacing(space.space_m)
    .width(Length::Fill)
    .into()
}

fn hero_card() -> Element<'static, Message> {
    let space = space();

    let icon = widget::svg(APP_ICON_HANDLE.clone())
        .width(Length::Fixed(64.0))
        .height(Length::Fixed(64.0));

    let title_row = widget::row::with_children(vec![
        widget::text::title3("Audioclock").into(),
        badge(format!("v{CURRENT_VERSION}"), BadgeTone::Accent),
    ])
    .spacing(space.space_xs)
    .align_y(Alignment::Center);

    let details = widget::column::with_children(vec![
        title_row.into(),
        widget::text::body(
            "Inspect and manage PipeWire and WirePlumber audio clock and format settings.",
        )
        .into(),
        widget::text::caption("By MrQuantumOFF · MIT License").into(),
    ])
    .spacing(space.space_xxs)
    .width(Length::Fill);

    let row = widget::row::with_children(vec![icon.into(), details.into()])
        .spacing(space.space_m)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    widget::container(row)
        .padding(space.space_m)
        .width(Length::Fill)
        .class(cosmic::theme::Container::Card)
        .into()
}

fn updates_section(app: &App) -> Element<'_, Message> {
    let space = space();
    let is_checking = matches!(app.release_status, ReleaseStatus::Checking);

    let (status_desc, status_badge, release_url, notes) = match &app.release_status {
        ReleaseStatus::Idle => (
            "Check GitHub to see if a newer release is available.".to_owned(),
            badge("Not checked", BadgeTone::Neutral),
            None,
            None,
        ),
        ReleaseStatus::Checking => (
            "Querying GitHub releases…".to_owned(),
            badge("Checking…", BadgeTone::Neutral),
            None,
            None,
        ),
        ReleaseStatus::NoReleases => (
            "No published GitHub releases found yet.".to_owned(),
            badge("None", BadgeTone::Neutral),
            Some(RELEASES_URL.to_owned()),
            None,
        ),
        ReleaseStatus::Error(err) => (
            err.clone(),
            badge("Check failed", BadgeTone::Error),
            None,
            None,
        ),
        ReleaseStatus::Checked(rel) => {
            let cmp = compare_versions(CURRENT_VERSION, &rel.tag_name);
            let (badge_label, badge_tone, prefix) = match cmp {
                VersionComparison::UpToDate => (
                    "Up to date ✓",
                    BadgeTone::Success,
                    "You are running the latest release",
                ),
                VersionComparison::UpdateAvailable => (
                    "Update available",
                    BadgeTone::Warning,
                    "A newer release is available",
                ),
                VersionComparison::AheadOfRelease => (
                    "Ahead of release",
                    BadgeTone::Accent,
                    "Running a newer/development build than",
                ),
                VersionComparison::Unknown => {
                    ("Release found", BadgeTone::Neutral, "Latest published tag")
                }
            };

            let display_tag = rel
                .name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty() && *name != rel.tag_name)
                .map_or_else(
                    || rel.tag_name.clone(),
                    |name| format!("{} ({name})", rel.tag_name),
                );
            let date_part = rel
                .published_at
                .as_deref()
                .map(format_release_date)
                .filter(|d| !d.is_empty())
                .map_or_else(String::new, |d| format!(" · released {d}"));

            let desc = format!("{prefix}: {display_tag}{date_part}");
            let notes = rel
                .body
                .as_deref()
                .map(str::trim)
                .filter(|b| !b.is_empty())
                .map(truncate_notes);

            (
                desc,
                badge(badge_label, badge_tone),
                Some(rel.html_url.clone()),
                notes,
            )
        }
    };

    let mut controls = widget::row::with_capacity(3)
        .push(status_badge)
        .spacing(space.space_xs)
        .align_y(Alignment::Center);

    if let Some(url) = release_url {
        controls = controls.push(button::standard("Open Release").on_press(Message::OpenUrl(url)));
    }

    let check_label = if is_checking {
        "Checking…"
    } else {
        "Check for Updates"
    };
    controls = controls.push(
        button::suggested(check_label)
            .on_press_maybe((!is_checking).then_some(Message::CheckLatestRelease)),
    );

    let mut sec = settings::section()
        .title("Version & Updates")
        .add(
            settings::item::builder("Installed version")
                .description("Compiled package version of this Audioclock build.")
                .control(widget::text::heading(format!("v{CURRENT_VERSION}"))),
        )
        .add(
            settings::item::builder("Latest GitHub release")
                .description(status_desc)
                .flex_control(controls),
        );

    if let Some((snippet, truncated)) = notes {
        let mut col = widget::column::with_capacity(3)
            .push(widget::text::heading("Release Notes"))
            .push(widget::text::body(snippet))
            .spacing(space.space_xxs)
            .width(Length::Fill);

        if truncated {
            col = col.push(
                widget::text::caption(
                    "Notes truncated — click “Open Release” to view full details.",
                )
                .class(status_text(StatusKind::Info)),
            );
        }

        sec = sec.add(subtle_panel(col));
    }

    sec.into()
}

fn project_section() -> Element<'static, Message> {
    settings::section()
        .title("Project & Shortcuts")
        .add(
            settings::item::builder("Source repository")
                .description(REPO_URL)
                .control(
                    button::standard("Open GitHub").on_press(Message::OpenUrl(REPO_URL.to_owned())),
                ),
        )
        .add(
            settings::item::builder("All releases")
                .description(RELEASES_URL)
                .control(
                    button::standard("All Releases")
                        .on_press(Message::OpenUrl(RELEASES_URL.to_owned())),
                ),
        )
        .add(
            settings::item::builder("Toggle sidebar")
                .description("Hide or show the left navigation sidebar at any time.")
                .control(widget::text::caption("Ctrl+B or F9")),
        )
        .into()
}

fn truncate_notes(raw: &str) -> (String, bool) {
    let lines: Vec<&str> = raw.lines().collect();
    let (joined, mut truncated) = if lines.len() <= MAX_NOTES_LINES {
        (raw.to_owned(), false)
    } else {
        (lines[..MAX_NOTES_LINES].join("\n"), true)
    };
    if joined.chars().count() > MAX_NOTES_CHARS {
        let clipped: String = joined.chars().take(MAX_NOTES_CHARS).collect();
        truncated = true;
        (format!("{clipped}…"), truncated)
    } else {
        (joined, truncated)
    }
}
