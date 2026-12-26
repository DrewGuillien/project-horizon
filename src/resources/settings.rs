//! Persistent player display and input preferences stored in an OS-standard user config file.
//!
//! Preferences are kept separate from save-game slots and serialized as human-readable RON with
//! `#[serde(default)]` so future options remain backward-compatible. Missing or corrupt files
//! gracefully fall back to safe defaults without panicking.

use bevy::prelude::Resource;
use bevy::window::{MonitorSelection, WindowMode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Subdirectory name under the OS config directory.
pub const SETTINGS_APP_DIR: &str = "project_horizon";

/// Filename for persisted player preferences.
pub const SETTINGS_FILE_NAME: &str = "settings.ron";

/// Preferred window presentation mode persisted across sessions.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DisplayMode {
    #[default]
    BorderlessFullscreen,
    Windowed,
}

impl DisplayMode {
    /// Converts this preference into Bevy's [`WindowMode`].
    pub const fn to_window_mode(self) -> WindowMode {
        match self {
            Self::BorderlessFullscreen => {
                WindowMode::BorderlessFullscreen(MonitorSelection::Current)
            }
            Self::Windowed => WindowMode::Windowed,
        }
    }

    /// Classifies a Bevy [`WindowMode`] into the corresponding [`DisplayMode`] preference.
    pub const fn from_window_mode(mode: WindowMode) -> Self {
        match mode {
            WindowMode::Windowed => Self::Windowed,
            WindowMode::BorderlessFullscreen(_) | WindowMode::Fullscreen(_, _) => {
                Self::BorderlessFullscreen
            }
        }
    }

    /// Toggles between borderless fullscreen and windowed mode.
    pub const fn toggled(self) -> Self {
        match self {
            Self::BorderlessFullscreen => Self::Windowed,
            Self::Windowed => Self::BorderlessFullscreen,
        }
    }

    /// Short UI label for the Settings menu.
    pub const fn label(self) -> &'static str {
        match self {
            Self::BorderlessFullscreen => "Borderless Fullscreen",
            Self::Windowed => "Windowed",
        }
    }
}

/// Selects whether the custom game pointer uses the OS hardware cursor plane or the UI overlay.
#[derive(Resource, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorMode {
    #[default]
    Hardware,
    Software,
}

impl CursorMode {
    /// Toggles between hardware and software cursor rendering.
    pub const fn toggled(self) -> Self {
        match self {
            Self::Hardware => Self::Software,
            Self::Software => Self::Hardware,
        }
    }

    /// Short UI label for the Settings menu.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hardware => "Hardware (OS)",
            Self::Software => "Software (Overlay)",
        }
    }
}

/// Returns the default [`CursorMode`] for the current environment when no saved setting exists.
///
/// WSLg can hide the hardware cursor plane in fullscreen sessions, so WSL defaults to
/// [`CursorMode::Software`] while native Windows/macOS/Linux default to [`CursorMode::Hardware`].
pub const fn default_cursor_mode_for_env(is_wsl: bool) -> CursorMode {
    if is_wsl {
        CursorMode::Software
    } else {
        CursorMode::Hardware
    }
}

/// Best-effort detection for Windows Subsystem for Linux (WSLg).
pub fn is_wsl_environment() -> bool {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WSL_DISTRO_NAME").is_some()
            || std::env::var_os("WSL_INTEROP").is_some()
        {
            return true;
        }
        if let Ok(osrelease) = fs::read_to_string("/proc/sys/kernel/osrelease") {
            return osrelease.to_ascii_lowercase().contains("microsoft");
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Persisted player preferences resource (separate from save-game state).
#[derive(Resource, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(default)]
pub struct PlayerSettings {
    pub display_mode: DisplayMode,
    pub cursor_mode: CursorMode,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            display_mode: DisplayMode::BorderlessFullscreen,
            cursor_mode: default_cursor_mode_for_env(false),
        }
    }
}

impl PlayerSettings {
    /// Returns platform-aware defaults for first-time launches before a settings file exists.
    pub fn default_for_env() -> Self {
        Self {
            display_mode: DisplayMode::BorderlessFullscreen,
            cursor_mode: default_cursor_mode_for_env(is_wsl_environment()),
        }
    }
}

/// Pure path resolver deriving the OS-standard preferences file path from environment variables.
pub fn settings_path_from_env(
    os: &str,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
    appdata: Option<&str>,
    localappdata: Option<&str>,
) -> Option<PathBuf> {
    let base = match os {
        "windows" => appdata
            .filter(|v| !v.is_empty())
            .or_else(|| localappdata.filter(|v| !v.is_empty()))
            .map(PathBuf::from),
        "macos" => home
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join("Library").join("Application Support")),
        _ => xdg_config_home
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                home.filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".config"))
            }),
    }?;
    Some(base.join(SETTINGS_APP_DIR).join(SETTINGS_FILE_NAME))
}

/// Resolves the OS-standard path for `settings.ron` on the current platform.
pub fn resolve_settings_path() -> Option<PathBuf> {
    let xdg = std::env::var("XDG_CONFIG_HOME").ok();
    let home = std::env::var("HOME").ok();
    let appdata = std::env::var("APPDATA").ok();
    let localappdata = std::env::var("LOCALAPPDATA").ok();
    settings_path_from_env(
        std::env::consts::OS,
        xdg.as_deref(),
        home.as_deref(),
        appdata.as_deref(),
        localappdata.as_deref(),
    )
}

/// Loads [`PlayerSettings`] from `path`, falling back to `default_for_env()` if missing or invalid.
pub fn load_player_settings_from_path(path: &Path) -> PlayerSettings {
    let Ok(contents) = fs::read_to_string(path) else {
        return PlayerSettings::default_for_env();
    };
    ron::from_str::<PlayerSettings>(&contents).unwrap_or_else(|err| {
        bevy::log::warn!(
            "Failed to parse player settings at {}: {err}. Using defaults.",
            path.display()
        );
        PlayerSettings::default_for_env()
    })
}

/// Atomically persists [`PlayerSettings`] as pretty RON at `path` (write temp file, then rename).
pub fn save_player_settings_to_path(path: &Path, settings: &PlayerSettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            format!(
                "failed to create settings directory {}: {err}",
                parent.display()
            )
        })?;
    }
    let encoded = ron::ser::to_string_pretty(settings, ron::ser::PrettyConfig::default())
        .map_err(|err| format!("failed to serialize settings: {err}"))?;
    let tmp_path = path.with_extension("ron.tmp");
    fs::write(&tmp_path, encoded).map_err(|err| {
        format!(
            "failed to write temp settings file {}: {err}",
            tmp_path.display()
        )
    })?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to replace settings file {}: {err}",
            path.display()
        ));
    }
    Ok(())
}

/// Loads persisted [`PlayerSettings`] from the OS-standard config path (or env defaults).
pub fn load_player_settings() -> PlayerSettings {
    match resolve_settings_path() {
        Some(path) => load_player_settings_from_path(&path),
        None => PlayerSettings::default_for_env(),
    }
}

/// Saves [`PlayerSettings`] to the OS-standard config path, logging a warning on failure.
pub fn save_player_settings(settings: &PlayerSettings) {
    let Some(path) = resolve_settings_path() else {
        bevy::log::warn!("Could not resolve OS config directory; player settings not saved.");
        return;
    };
    if let Err(err) = save_player_settings_to_path(&path, settings) {
        bevy::log::warn!("Could not save player settings: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_path_follows_os_conventions() {
        assert_eq!(
            settings_path_from_env("linux", Some("/cfg"), Some("/home/u"), None, None),
            Some(PathBuf::from("/cfg/project_horizon/settings.ron"))
        );
        assert_eq!(
            settings_path_from_env("linux", Some(""), Some("/home/u"), None, None),
            Some(PathBuf::from(
                "/home/u/.config/project_horizon/settings.ron"
            ))
        );
        assert_eq!(
            settings_path_from_env("macos", None, Some("/Users/u"), None, None),
            Some(PathBuf::from(
                "/Users/u/Library/Application Support/project_horizon/settings.ron"
            ))
        );
        assert_eq!(
            settings_path_from_env("windows", None, None, Some("C:/AppData"), Some("C:/Local")),
            Some(PathBuf::from("C:/AppData/project_horizon/settings.ron"))
        );
        assert_eq!(
            settings_path_from_env("windows", None, None, None, Some("C:/Local")),
            Some(PathBuf::from("C:/Local/project_horizon/settings.ron"))
        );
        assert_eq!(
            settings_path_from_env("linux", None, None, None, None),
            None
        );
    }

    #[test]
    fn default_cursor_mode_uses_software_only_on_wsl() {
        assert_eq!(default_cursor_mode_for_env(true), CursorMode::Software);
        assert_eq!(default_cursor_mode_for_env(false), CursorMode::Hardware);
    }

    #[test]
    fn settings_round_trip_and_missing_or_corrupt_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "project_horizon_settings_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("settings.ron");

        // Missing file falls back safely.
        assert_eq!(
            load_player_settings_from_path(&path),
            PlayerSettings::default_for_env()
        );

        let expected = PlayerSettings {
            display_mode: DisplayMode::Windowed,
            cursor_mode: CursorMode::Software,
        };
        save_player_settings_to_path(&path, &expected).expect("save settings");
        assert_eq!(load_player_settings_from_path(&path), expected);

        // Corrupt file falls back safely without panicking.
        fs::write(&path, "not valid ron (((").expect("write corrupt settings");
        assert_eq!(
            load_player_settings_from_path(&path),
            PlayerSettings::default_for_env()
        );

        // Partial RON fills missing fields via #[serde(default)].
        fs::write(&path, "(display_mode: Windowed)").expect("write partial settings");
        let loaded = load_player_settings_from_path(&path);
        assert_eq!(loaded.display_mode, DisplayMode::Windowed);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn display_and_cursor_modes_toggle_cleanly() {
        assert_eq!(
            DisplayMode::BorderlessFullscreen.toggled(),
            DisplayMode::Windowed
        );
        assert_eq!(
            DisplayMode::Windowed.toggled(),
            DisplayMode::BorderlessFullscreen
        );
        assert_eq!(
            DisplayMode::from_window_mode(DisplayMode::BorderlessFullscreen.to_window_mode()),
            DisplayMode::BorderlessFullscreen
        );
        assert_eq!(
            DisplayMode::from_window_mode(DisplayMode::Windowed.to_window_mode()),
            DisplayMode::Windowed
        );
        assert_eq!(CursorMode::Hardware.toggled(), CursorMode::Software);
        assert_eq!(CursorMode::Software.toggled(), CursorMode::Hardware);
    }
}
