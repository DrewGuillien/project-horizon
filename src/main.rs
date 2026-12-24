use bevy::prelude::*;
use bevy::window::{PresentMode, WindowResizeConstraints, WindowResolution};
use project_horizon::{systems::SimPlugin, ui::UiPlugin};

/// Builds the primary window configuration with safe resize bounds and `PresentMode::AutoVsync`
/// fallback behavior (mitigating strict `Fifo` selection issues during surface reconfiguration).
fn primary_window_config() -> Window {
    Window {
        title: "Project Horizon".into(),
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

/// Builds the `WindowPlugin` configured with [`primary_window_config`].
fn window_plugin_config() -> WindowPlugin {
    WindowPlugin {
        primary_window: Some(primary_window_config()),
        ..default()
    }
}

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(window_plugin_config()))
        .add_plugins((SimPlugin, UiPlugin))
        .run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_window_config_uses_safe_resizable_defaults() {
        let window = primary_window_config();
        assert_eq!(window.title, "Project Horizon");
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
    fn window_plugin_config_sets_primary_window() {
        let plugin = window_plugin_config();
        let primary = plugin
            .primary_window
            .expect("primary_window should be configured");
        assert_eq!(primary.present_mode, PresentMode::AutoVsync);
        assert!(primary.resizable);
    }
}
