//! Audioclock: a desktop UI for managing PipeWire/WirePlumber audio quality.
//!
//! Built on libcosmic so it looks and behaves natively inside the COSMIC
//! desktop: it follows the system light/dark theme and accent colour, uses the
//! COSMIC header bar, and presents its pages through the COSMIC nav-bar sidebar.

mod app;
mod backend;
mod icons;
mod release;
mod system;
mod view;
mod watcher;

use app::App;
use cosmic::iced::Size;

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,audioclock_gui=info".into()),
        )
        .init();

    let mut settings = cosmic::app::Settings::default().size(Size::new(1120.0, 760.0));
    if let Some(theme) = icons::fallback_theme() {
        settings = settings.default_icon_theme(theme);
    }
    cosmic::app::run::<App>(settings, ())
}
