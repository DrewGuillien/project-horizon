use bevy::prelude::*;
use bevy::window::{PresentMode, PrimaryWindow, WindowResizeConstraints, WindowResolution};
use project_horizon::{
    resources::{DisplayMode, PlayerSettings, load_player_settings, save_player_settings},
    systems::SimPlugin,
    ui::UiPlugin,
};

/// Builds the primary window configuration with safe resize bounds and `PresentMode::AutoVsync`
/// fallback behavior (mitigating strict `Fifo` selection issues during surface reconfiguration).
fn primary_window_config(display_mode: DisplayMode) -> Window {
    Window {
        title: "Project Horizon".into(),
        mode: display_mode.to_window_mode(),
        present_mode: PresentMode::AutoVsync,
        resolution: WindowResolution::new(1280, 720),
        resize_constraints: WindowResizeConstraints {
            min_width: 640.0,
            min_height: 360.0,
            ..default()
        },
        resizable: true,
        ..default()
    }
}

/// Returns the next `WindowMode` when toggling fullscreen (`F11`).
#[cfg(test)]
fn toggled_window_mode(current: bevy::window::WindowMode) -> bevy::window::WindowMode {
    DisplayMode::from_window_mode(current)
        .toggled()
        .to_window_mode()
}

/// Toggles the primary window between borderless fullscreen and windowed mode on `F11`
/// and persists the updated preference.
fn toggle_fullscreen_hotkey_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut settings: ResMut<PlayerSettings>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    if !keys.just_pressed(KeyCode::F11) {
        return;
    }
    settings.display_mode = settings.display_mode.toggled();
    let next_mode = settings.display_mode.to_window_mode();
    for mut window in &mut windows {
        window.mode = next_mode;
    }
    save_player_settings(&settings);
}

/// Builds the `WindowPlugin` configured with [`primary_window_config`].
fn window_plugin_config(display_mode: DisplayMode) -> WindowPlugin {
    WindowPlugin {
        primary_window: Some(primary_window_config(display_mode)),
        ..default()
    }
}

/// Returns `true` when Linux should fall back from native Wayland to X11/XWayland.
///
/// Under Bevy `0.20.1` (`winit 0.30.13` + `sctk-adwaita 0.10.1`), native Wayland exhibits
/// leftover client-side decoration border subsurfaces on maximize (e.g. `microsoft/wslg#1521`)
/// and `ERROR_SURFACE_LOST_KHR` present-mode panics in `bevy_render` on edge resize.
/// When `DISPLAY` and `libxkbcommon-x11` are both available, preferring X11 avoids both defects
/// unless the user opts back into native Wayland with `PROJECT_HORIZON_WAYLAND=1`.
#[cfg(any(target_os = "linux", test))]
fn should_prefer_x11_backend(
    wayland_display: Option<&str>,
    wayland_socket: Option<&str>,
    x11_display: Option<&str>,
    force_wayland: Option<&str>,
    has_xkbcommon_x11: bool,
) -> bool {
    let opted_in_wayland = matches!(force_wayland, Some("1" | "true" | "TRUE" | "yes" | "YES"));
    if opted_in_wayland || !has_xkbcommon_x11 {
        return false;
    }
    let has_wayland = wayland_display.is_some_and(|v| !v.is_empty())
        || wayland_socket.is_some_and(|v| !v.is_empty());
    let has_x11 = x11_display.is_some_and(|v| !v.is_empty());
    has_wayland && has_x11
}

/// Checks whether `libxkbcommon-x11` (required by `winit`'s X11 backend via `xkbcommon-dl`)
/// is present in `LD_LIBRARY_PATH` or standard Linux multiarch library directories.
#[cfg(target_os = "linux")]
fn has_xkbcommon_x11() -> bool {
    const CANDIDATE_NAMES: &[&str] = &["libxkbcommon-x11.so.0", "libxkbcommon-x11.so"];
    const DEFAULT_DIRS: &[&str] = &[
        "/lib",
        "/usr/lib",
        "/usr/local/lib",
        "/lib64",
        "/usr/lib64",
        "/lib/x86_64-linux-gnu",
        "/usr/lib/x86_64-linux-gnu",
        "/lib/aarch64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
    ];

    let ld_dirs = std::env::var_os("LD_LIBRARY_PATH")
        .into_iter()
        .flat_map(|val| std::env::split_paths(&val).collect::<Vec<_>>());
    let all_dirs = ld_dirs.chain(DEFAULT_DIRS.iter().map(std::path::PathBuf::from));

    for dir in all_dirs {
        for name in CANDIDATE_NAMES {
            if dir.join(name).exists() {
                return true;
            }
        }
    }
    false
}

/// Clears Wayland selection variables before `EventLoop` creation so `winit 0.30` selects X11
/// (`WINIT_UNIX_BACKEND` was removed in `winit 0.29`).
#[cfg(target_os = "linux")]
fn prefer_x11_on_wayland() {
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let wayland_socket = std::env::var("WAYLAND_SOCKET").ok();
    let x11_display = std::env::var("DISPLAY").ok();
    let force_wayland = std::env::var("PROJECT_HORIZON_WAYLAND").ok();
    let xkb_x11 = has_xkbcommon_x11();

    if should_prefer_x11_backend(
        wayland_display.as_deref(),
        wayland_socket.as_deref(),
        x11_display.as_deref(),
        force_wayland.as_deref(),
        xkb_x11,
    ) {
        // SAFETY: Called at the very start of `main()` before `App::new()` spawns any threads.
        unsafe {
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::remove_var("WAYLAND_SOCKET");
        }
    } else if !xkb_x11
        && x11_display.as_deref().is_some_and(|v| !v.is_empty())
        && (wayland_display.as_deref().is_some_and(|v| !v.is_empty())
            || wayland_socket.as_deref().is_some_and(|v| !v.is_empty()))
    {
        eprintln!(
            "Note: libxkbcommon-x11.so.0 not found; keeping Wayland backend. \
             Install `libxkbcommon-x11-0` (e.g. `sudo apt install libxkbcommon-x11-0`) \
             to enable the X11/XWayland workaround for Wayland resize/maximize artifacts."
        );
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    prefer_x11_on_wayland();

    let player_settings = load_player_settings();
    let initial_display_mode = player_settings.display_mode;
    let initial_cursor_mode = player_settings.cursor_mode;

    App::new()
        .insert_resource(player_settings)
        .insert_resource(initial_cursor_mode)
        .add_plugins(DefaultPlugins.set(window_plugin_config(initial_display_mode)))
        .add_plugins((SimPlugin, UiPlugin))
        .add_systems(Update, toggle_fullscreen_hotkey_system)
        .run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::window::{MonitorSelection, WindowMode};

    #[test]
    fn primary_window_config_uses_safe_resizable_defaults() {
        let window = primary_window_config(DisplayMode::BorderlessFullscreen);
        assert_eq!(window.title, "Project Horizon");
        assert_eq!(
            window.mode,
            WindowMode::BorderlessFullscreen(MonitorSelection::Current)
        );
        assert_eq!(window.present_mode, PresentMode::AutoVsync);
        assert!(window.resizable);
        assert_eq!(window.resolution.physical_width(), 1280);
        assert_eq!(window.resolution.physical_height(), 720);
        assert!(window.resize_constraints.min_width > 0.0);
        assert!(window.resize_constraints.min_height > 0.0);
        assert!(window.resize_constraints.min_width <= window.resolution.physical_width() as f32);
        assert!(window.resize_constraints.min_height <= window.resolution.physical_height() as f32);
    }

    #[test]
    fn toggled_window_mode_switches_between_borderless_and_windowed() {
        assert_eq!(
            toggled_window_mode(WindowMode::BorderlessFullscreen(MonitorSelection::Current)),
            WindowMode::Windowed
        );
        assert_eq!(
            toggled_window_mode(WindowMode::BorderlessFullscreen(MonitorSelection::Primary)),
            WindowMode::Windowed
        );
        assert_eq!(
            toggled_window_mode(WindowMode::Windowed),
            WindowMode::BorderlessFullscreen(MonitorSelection::Current)
        );
    }

    #[test]
    fn window_plugin_config_sets_primary_window() {
        let plugin = window_plugin_config(DisplayMode::Windowed);
        let primary = plugin
            .primary_window
            .expect("primary_window should be configured");
        assert_eq!(primary.mode, WindowMode::Windowed);
        assert_eq!(primary.present_mode, PresentMode::AutoVsync);
        assert!(primary.resizable);
    }

    #[test]
    fn prefer_x11_when_wayland_and_display_are_both_set() {
        assert!(should_prefer_x11_backend(
            Some("wayland-0"),
            None,
            Some(":0"),
            None,
            true
        ));
        assert!(should_prefer_x11_backend(
            None,
            Some("4"),
            Some(":0"),
            Some("0"),
            true
        ));
        assert!(should_prefer_x11_backend(
            Some("wayland-0"),
            None,
            Some(":0"),
            Some(""),
            true
        ));
    }

    #[test]
    fn keep_wayland_when_display_or_xkb_is_missing_or_opted_in() {
        assert!(!should_prefer_x11_backend(
            Some("wayland-0"),
            None,
            None,
            None,
            true
        ));
        assert!(!should_prefer_x11_backend(
            Some("wayland-0"),
            None,
            Some(""),
            None,
            true
        ));
        assert!(!should_prefer_x11_backend(
            None,
            None,
            Some(":0"),
            None,
            true
        ));
        assert!(!should_prefer_x11_backend(
            Some("wayland-0"),
            None,
            Some(":0"),
            None,
            false
        ));
        for opt_in in ["1", "true", "TRUE", "yes", "YES"] {
            assert!(!should_prefer_x11_backend(
                Some("wayland-0"),
                None,
                Some(":0"),
                Some(opt_in),
                true
            ));
        }
    }
}
