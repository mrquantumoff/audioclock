//! Icon theme selection outside COSMIC.
//!
//! libcosmic looks icons up in the theme named by the COSMIC toolkit config
//! (`Cosmic` by default). On other desktops that theme is usually not
//! installed, so lookups fall through to `hicolor`, which has none of the
//! symbolic icons the sidebar uses. When the COSMIC theme is missing we pick
//! the desktop's current icon theme instead, then Adwaita, then Breeze.

use std::path::PathBuf;
use std::process::Command;

/// Themes tried, in order, after the desktop's own theme.
const FALLBACK_THEMES: [&str; 2] = ["Adwaita", "breeze"];

/// The icon theme to force, or `None` when libcosmic's configured theme is
/// installed and should be left in charge (so it keeps following live
/// COSMIC config changes).
pub fn fallback_theme() -> Option<String> {
    let configured = cosmic::icon_theme::default();
    if is_installed(&configured) {
        return None;
    }

    let theme = current_desktop_theme()
        .into_iter()
        .chain(FALLBACK_THEMES.iter().map(|t| (*t).to_owned()))
        .find(|t| is_installed(t))?;
    tracing::info!("icon theme {configured:?} not installed; using {theme:?}");
    Some(theme)
}

/// Whether libcosmic's built-in `nav_bar_toggle` icons exist in the active
/// icon theme (which is normally only true on COSMIC).
pub fn has_native_nav_toggle_icons() -> bool {
    cosmic::widget::icon::from_name("navbar-open-symbolic")
        .path()
        .is_some()
        && cosmic::widget::icon::from_name("navbar-closed-symbolic")
            .path()
            .is_some()
}

/// Whether an icon theme with this name exists in any XDG icon directory.
fn is_installed(theme: &str) -> bool {
    !theme.is_empty()
        && icon_dirs()
            .iter()
            .any(|dir| dir.join(theme).join("index.theme").is_file())
}

/// Icon theme base directories, per the freedesktop icon theme spec.
fn icon_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".icons"));
    }
    if let Some(base) = directories::BaseDirs::new() {
        dirs.push(base.data_dir().join("icons"));
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    dirs.extend(
        data_dirs
            .split(':')
            .filter(|d| !d.is_empty())
            .map(|d| PathBuf::from(d).join("icons")),
    );
    dirs
}

/// Candidate names for the desktop's configured icon theme, most specific
/// first: KDE's `kdeglobals`, GNOME's gsettings, then GTK `settings.ini`.
fn current_desktop_theme() -> Vec<String> {
    let mut themes = Vec::new();
    let Some(base) = directories::BaseDirs::new() else {
        return themes;
    };
    let config = base.config_dir();

    let kde = ini_value(&config.join("kdeglobals"), "Icons", "Theme");
    let gnome = gsettings_icon_theme();
    let gtk = ["gtk-4.0", "gtk-3.0"].into_iter().find_map(|d| {
        ini_value(
            &config.join(d).join("settings.ini"),
            "Settings",
            "gtk-icon-theme-name",
        )
    });

    let on_kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("KDE"));
    if on_kde {
        themes.extend(kde.clone());
    }
    themes.extend(gnome);
    themes.extend(gtk);
    if !on_kde {
        themes.extend(kde);
    }
    themes
}

fn gsettings_icon_theme() -> Option<String> {
    let output = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "icon-theme"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let value = String::from_utf8(output.stdout).ok()?;
    let value = value.trim().trim_matches('\'');
    (!value.is_empty()).then(|| value.to_owned())
}

/// Read `key` from `[section]` of a simple INI-style file.
fn ini_value(path: &std::path::Path, section: &str, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_section = false;
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_section = name == section;
        } else if in_section
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            let v = v.trim();
            return (!v.is_empty()).then(|| v.to_owned());
        }
    }
    None
}
