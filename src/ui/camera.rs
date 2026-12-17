//! Seamless 2D space-to-interior zoom and pan camera controller.
//!
//! Operates in logical viewport pixels paired with `ScalingMode::WindowSize` so panning
//! and cursor-anchored zooming behave identically across HiDPI displays on Windows,
//! Linux, and macOS.

use crate::components::{ShipInteriorGrid, SpaceTransform};
use crate::ui::ship_view::resolve_ship_world_transform;
use crate::ui::tile_picker::{HudPointerBlockers, SelectedTileState};
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

/// Marker component for the primary 2D tactical/interior camera.
#[derive(Component, Debug, Clone, Copy)]
pub struct MainCamera;

/// High-level zoom band derived from `CameraRig::cutaway_alpha`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraZoomMode {
    InteriorCutaway,
    Transitioning,
    TacticalExterior,
}

/// Tunable bounds, presets, and smoothing parameters for the 2D cutaway camera.
#[derive(Resource, Debug, Clone)]
pub struct CameraConfig {
    pub min_scale: f32,
    pub max_scale: f32,
    pub default_scale: f32,
    pub interior_preset_scale: f32,
    pub tactical_preset_scale: f32,
    /// Scale at or below which the exterior hull roof is fully transparent (`alpha == 0.0`).
    pub cutaway_fade_start_scale: f32,
    /// Scale at or above which the exterior hull roof is fully opaque (`alpha == 1.0`).
    pub cutaway_fade_end_scale: f32,
    /// Base keyboard pan speed in world units/sec at `scale = 1.0`.
    pub keyboard_pan_speed: f32,
    /// Multiplicative zoom step per scroll line notch.
    pub scroll_zoom_step: f32,
    /// Keyboard zoom step per second when holding `=` / `-`.
    pub keyboard_zoom_rate: f32,
    pub zoom_smoothing: f32,
    pub pan_smoothing: f32,
    pub pan_half_extents: Vec2,
    /// Logical cursor travel threshold (in px) distinguishing a right-click micro-order from a pan drag.
    pub right_drag_deadzone_px: f32,
}

impl Default for CameraConfig {
    fn default() -> Self {
        Self {
            min_scale: 0.25,
            max_scale: 6.0,
            default_scale: 0.75,
            interior_preset_scale: 0.65,
            tactical_preset_scale: 2.6,
            cutaway_fade_start_scale: 0.85,
            cutaway_fade_end_scale: 1.85,
            keyboard_pan_speed: 650.0,
            scroll_zoom_step: 0.14,
            keyboard_zoom_rate: 1.35,
            zoom_smoothing: 12.0,
            pan_smoothing: 16.0,
            pan_half_extents: Vec2::new(4000.0, 4000.0),
            right_drag_deadzone_px: 6.0,
        }
    }
}

/// Authoritative presentation state for the smooth pan/zoom camera rig.
#[derive(Resource, Debug, Clone)]
pub struct CameraRig {
    pub target_position: Vec2,
    pub target_scale: f32,
    pub current_scale: f32,
    pub cutaway_alpha: f32,
    pub follow_ship: bool,
    pub last_followed_ship_pos: Option<Vec2>,
    pub last_drag_cursor_logical: Option<Vec2>,
    pub right_press_origin_logical: Option<Vec2>,
    pub right_drag_exceeded_deadzone: bool,
    pub right_button_was_down: bool,
    /// `true` for the single frame when `MouseButton::Right` is released without dragging beyond deadzone.
    pub right_click_released: bool,
    pub initialized: bool,
}

impl Default for CameraRig {
    fn default() -> Self {
        let cfg = CameraConfig::default();
        let alpha = compute_cutaway_alpha(
            cfg.default_scale,
            cfg.cutaway_fade_start_scale,
            cfg.cutaway_fade_end_scale,
        );
        Self {
            target_position: Vec2::ZERO,
            target_scale: cfg.default_scale,
            current_scale: cfg.default_scale,
            cutaway_alpha: alpha,
            follow_ship: true,
            last_followed_ship_pos: None,
            last_drag_cursor_logical: None,
            right_press_origin_logical: None,
            right_drag_exceeded_deadzone: false,
            right_button_was_down: false,
            right_click_released: false,
            initialized: false,
        }
    }
}

/// Returns `true` when pointer travel between `origin` and `current` meets or exceeds `deadzone_px`.
pub fn exceeds_drag_deadzone(origin: Vec2, current: Vec2, deadzone_px: f32) -> bool {
    if !origin.is_finite() || !current.is_finite() {
        return false;
    }
    let threshold = if deadzone_px.is_finite() {
        deadzone_px.max(0.0)
    } else {
        0.0
    };
    origin.distance(current) >= threshold
}

impl CameraRig {
    /// Returns the active zoom mode classification based on `cutaway_alpha`.
    pub fn zoom_mode(&self) -> CameraZoomMode {
        camera_zoom_mode(self.cutaway_alpha)
    }

    /// Toggles `follow_ship`, snapping `target_position` to `ship_pos` when enabled
    /// or clearing `last_followed_ship_pos` when disabled.
    pub fn toggle_follow_ship(&mut self, ship_pos: Option<Vec2>) {
        self.follow_ship = !self.follow_ship;
        if self.follow_ship {
            let pos = ship_pos.unwrap_or(Vec2::ZERO);
            self.target_position = pos;
            self.last_followed_ship_pos = Some(pos);
        } else {
            self.last_followed_ship_pos = None;
        }
    }
}

/// Clamps orthographic zoom scale safely within `[min_scale, max_scale]`, guarding non-finite input.
pub fn clamp_zoom_scale(scale: f32, min_scale: f32, max_scale: f32) -> f32 {
    let lo = min_scale.max(0.01);
    let hi = max_scale.max(lo);
    if !scale.is_finite() {
        return lo;
    }
    scale.clamp(lo, hi)
}

/// Clamps camera pan target safely inside `[-half_extents, +half_extents]`.
pub fn clamp_pan_target(pos: Vec2, half_extents: Vec2) -> Vec2 {
    let hx = half_extents.x.abs();
    let hy = half_extents.y.abs();
    let x = if pos.x.is_finite() {
        pos.x.clamp(-hx, hx)
    } else {
        0.0
    };
    let y = if pos.y.is_finite() {
        pos.y.clamp(-hy, hy)
    } else {
        0.0
    };
    Vec2::new(x, y)
}

/// Maps camera orthographic `scale` smoothly to exterior hull roof alpha (`0.0..=1.0`)
/// using a Hermite `smoothstep` curve between `fade_start` and `fade_end`.
pub fn compute_cutaway_alpha(scale: f32, fade_start: f32, fade_end: f32) -> f32 {
    if !scale.is_finite() {
        return 0.0;
    }
    if fade_end <= fade_start {
        return if scale >= fade_end { 1.0 } else { 0.0 };
    }
    let t = ((scale - fade_start) / (fade_end - fade_start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Classifies the zoom band from `cutaway_alpha`.
pub fn camera_zoom_mode(cutaway_alpha: f32) -> CameraZoomMode {
    if cutaway_alpha <= 0.01 {
        CameraZoomMode::InteriorCutaway
    } else if cutaway_alpha >= 0.99 {
        CameraZoomMode::TacticalExterior
    } else {
        CameraZoomMode::Transitioning
    }
}

/// Normalizes OS-specific `MouseWheel` scroll units into consistent logical scroll lines,
/// accounting for HiDPI `scale_factor` on `Pixel`-unit trackpads.
pub fn normalize_scroll_lines(unit: MouseScrollUnit, y: f32, scale_factor: f32) -> f32 {
    if !y.is_finite() {
        return 0.0;
    }
    let raw_lines = match unit {
        MouseScrollUnit::Line => y,
        MouseScrollUnit::Pixel => y / (48.0 * scale_factor.max(1.0)),
    };
    raw_lines.clamp(-4.0, 4.0)
}

/// Applies logarithmic scroll zoom so zooming in and out feels symmetric at any scale.
pub fn apply_scroll_zoom(
    current_target: f32,
    scroll_lines: f32,
    step: f32,
    min_scale: f32,
    max_scale: f32,
) -> f32 {
    if !scroll_lines.is_finite() || scroll_lines == 0.0 {
        return clamp_zoom_scale(current_target, min_scale, max_scale);
    }
    let factor = (-scroll_lines * step).exp();
    clamp_zoom_scale(current_target * factor, min_scale, max_scale)
}

/// Converts a logical cursor drag delta `(current - previous)` in window coordinates
/// into a world-space camera translation delta.
pub fn logical_drag_delta_to_world(delta_logical: Vec2, current_scale: f32) -> Vec2 {
    // Window cursor +Y is down while world +Y is up; dragging right moves world right (camera left).
    Vec2::new(
        -delta_logical.x * current_scale,
        delta_logical.y * current_scale,
    )
}

/// Computes the world-space pan offset needed to keep the world point under `cursor_logical`
/// anchored when zooming from `old_scale` to `new_scale`.
pub fn cursor_zoom_pan_offset(
    cursor_logical: Vec2,
    viewport_logical_size: Vec2,
    old_scale: f32,
    new_scale: f32,
) -> Vec2 {
    if viewport_logical_size.x <= 0.0 || viewport_logical_size.y <= 0.0 {
        return Vec2::ZERO;
    }
    let offset_from_center = Vec2::new(
        cursor_logical.x - viewport_logical_size.x * 0.5,
        viewport_logical_size.y * 0.5 - cursor_logical.y,
    );
    offset_from_center * (old_scale - new_scale)
}

/// Computes a framerate-independent exponential smoothing factor in `[0.0, 1.0]`.
pub fn smooth_step_factor(rate: f32, dt_secs: f32) -> f32 {
    if rate <= 0.0 || dt_secs <= 0.0 || !dt_secs.is_finite() {
        return 0.0;
    }
    (1.0 - (-rate * dt_secs).exp()).clamp(0.0, 1.0)
}

/// Spawns the primary `Camera2d` with `MainCamera` if one does not already exist.
pub fn spawn_main_camera_system(
    mut commands: Commands,
    existing: Query<(), With<MainCamera>>,
    config: Res<CameraConfig>,
    mut rig: ResMut<CameraRig>,
) {
    if !existing.is_empty() {
        return;
    }

    let initial_scale = clamp_zoom_scale(config.default_scale, config.min_scale, config.max_scale);
    rig.target_scale = initial_scale;
    rig.current_scale = initial_scale;
    rig.cutaway_alpha = compute_cutaway_alpha(
        initial_scale,
        config.cutaway_fade_start_scale,
        config.cutaway_fade_end_scale,
    );
    rig.initialized = true;

    let mut ortho = OrthographicProjection::default_2d();
    ortho.scale = initial_scale;

    commands.spawn((
        MainCamera,
        Camera2d,
        Projection::Orthographic(ortho),
        Transform::from_xyz(0.0, 0.0, 100.0),
    ));
}

/// Reads keyboard, mouse drag, and scroll-wheel input to update `CameraRig` targets.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn camera_input_system(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut wheel_messages: MessageReader<MouseWheel>,
    windows: Query<&Window, With<PrimaryWindow>>,
    ship_transforms: Query<
        (Option<&SpaceTransform>, Option<&Transform>),
        (With<ShipInteriorGrid>, Without<MainCamera>),
    >,
    hud_blockers: HudPointerBlockers,
    selected_tile: Option<Res<SelectedTileState>>,
    config: Res<CameraConfig>,
    mut rig: ResMut<CameraRig>,
) {
    let dt = time.delta_secs();
    rig.right_click_released = false;

    let active_ship_pos = ship_transforms
        .iter()
        .next()
        .map(|(st, bt)| resolve_ship_world_transform(st, bt).translation.truncate());

    if rig.follow_ship {
        if let Some(ship_pos) = active_ship_pos {
            if let Some(prev) = rig.last_followed_ship_pos {
                rig.target_position += ship_pos - prev;
            }
            rig.last_followed_ship_pos = Some(ship_pos);
        }
    } else {
        rig.last_followed_ship_pos = None;
    }

    // 1. Keyboard WASD / Arrow panning (scaled by current zoom so pan speed feels consistent).
    let mut pan_dir = Vec2::ZERO;
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) {
        pan_dir.y += 1.0;
    }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) {
        pan_dir.y -= 1.0;
    }
    if keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft) {
        pan_dir.x -= 1.0;
    }
    if keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight) {
        pan_dir.x += 1.0;
    }
    if pan_dir != Vec2::ZERO {
        let dir = pan_dir.normalize();
        let pan_delta = dir * config.keyboard_pan_speed * rig.current_scale * dt;
        rig.target_position += pan_delta;
    }

    // 2. Quick zoom preset toggle (Z), camera-follow toggle (F), and recenter on ship (C / Home).
    if keys.just_pressed(KeyCode::KeyZ) {
        let midpoint = 0.5 * (config.interior_preset_scale + config.tactical_preset_scale);
        rig.target_scale = if rig.target_scale > midpoint {
            config.interior_preset_scale
        } else {
            config.tactical_preset_scale
        };
    }

    let _ = &selected_tile;
    #[cfg(feature = "dev-tools")]
    let dev_tile_active = selected_tile
        .as_deref()
        .is_some_and(|s| s.selected.or(s.hovered).is_some());
    #[cfg(not(feature = "dev-tools"))]
    let dev_tile_active = false;

    if keys.just_pressed(KeyCode::KeyF) && !dev_tile_active {
        rig.toggle_follow_ship(active_ship_pos);
    }

    if keys.just_pressed(KeyCode::KeyC) || keys.just_pressed(KeyCode::Home) {
        let ship_pos = active_ship_pos.unwrap_or(Vec2::ZERO);
        rig.target_position = ship_pos;
        if rig.follow_ship {
            rig.last_followed_ship_pos = Some(ship_pos);
        }
    }

    // 3. Keyboard zoom (+/-).
    let mut key_zoom_dir = 0.0_f32;
    if keys.pressed(KeyCode::Equal) || keys.pressed(KeyCode::NumpadAdd) {
        key_zoom_dir += 1.0;
    }
    if keys.pressed(KeyCode::Minus) || keys.pressed(KeyCode::NumpadSubtract) {
        key_zoom_dir -= 1.0;
    }
    if key_zoom_dir != 0.0 {
        let factor = (-key_zoom_dir * config.keyboard_zoom_rate * dt).exp();
        rig.target_scale = clamp_zoom_scale(
            rig.target_scale * factor,
            config.min_scale,
            config.max_scale,
        );
    }

    // 4. Primary window HiDPI-safe mouse drag pan and cursor-anchored wheel zoom.
    let Ok(window) = windows.single() else {
        wheel_messages.clear();
        rig.last_drag_cursor_logical = None;
        rig.right_press_origin_logical = None;
        rig.right_drag_exceeded_deadzone = false;
        rig.target_position = clamp_pan_target(rig.target_position, config.pan_half_extents);
        return;
    };

    let scale_factor = window.resolution.scale_factor();
    let cursor_logical = window.cursor_position();
    let viewport_logical = Vec2::new(window.width(), window.height());

    let pointer_blocked_by_hud = hud_blockers.is_blocked();

    let right_down = mouse_buttons.pressed(MouseButton::Right);
    let single_frame_right_click = !right_down
        && !rig.right_button_was_down
        && mouse_buttons.just_pressed(MouseButton::Right)
        && mouse_buttons.just_released(MouseButton::Right);

    if (right_down && !rig.right_button_was_down) || single_frame_right_click {
        if pointer_blocked_by_hud {
            rig.right_press_origin_logical = None;
            rig.right_drag_exceeded_deadzone = false;
        } else {
            rig.right_press_origin_logical = cursor_logical;
            rig.right_drag_exceeded_deadzone = false;
        }
        rig.right_button_was_down = right_down;
    }

    if right_down
        && !rig.right_drag_exceeded_deadzone
        && let (Some(origin), Some(cur)) = (rig.right_press_origin_logical, cursor_logical)
        && exceeds_drag_deadzone(origin, cur, config.right_drag_deadzone_px)
    {
        rig.right_drag_exceeded_deadzone = true;
        if rig.last_drag_cursor_logical.is_none() {
            rig.last_drag_cursor_logical = Some(origin);
        }
    }

    let middle_dragging = mouse_buttons.pressed(MouseButton::Middle);
    let right_dragging = right_down && rig.right_drag_exceeded_deadzone;

    if middle_dragging || right_dragging {
        if let Some(current_cursor) = cursor_logical {
            if let Some(prev_cursor) = rig.last_drag_cursor_logical {
                let delta_logical = current_cursor - prev_cursor;
                let world_delta = logical_drag_delta_to_world(delta_logical, rig.current_scale);
                rig.target_position += world_delta;
            }
            rig.last_drag_cursor_logical = Some(current_cursor);
        }
    } else if !right_down {
        rig.last_drag_cursor_logical = None;
    }

    if (!right_down && rig.right_button_was_down) || single_frame_right_click {
        if let (Some(origin), Some(cur)) = (rig.right_press_origin_logical, cursor_logical)
            && exceeds_drag_deadzone(origin, cur, config.right_drag_deadzone_px)
        {
            rig.right_drag_exceeded_deadzone = true;
        }
        rig.right_click_released =
            rig.right_press_origin_logical.is_some() && !rig.right_drag_exceeded_deadzone;
        rig.right_press_origin_logical = None;
        rig.right_drag_exceeded_deadzone = false;
        rig.right_button_was_down = false;
        if !mouse_buttons.pressed(MouseButton::Middle) {
            rig.last_drag_cursor_logical = None;
        }
    }

    let mut total_scroll_lines = 0.0_f32;
    for msg in wheel_messages.read() {
        total_scroll_lines += normalize_scroll_lines(msg.unit, msg.y, scale_factor);
    }
    if total_scroll_lines != 0.0 {
        let old_target = rig.target_scale;
        let new_target = apply_scroll_zoom(
            old_target,
            total_scroll_lines,
            config.scroll_zoom_step,
            config.min_scale,
            config.max_scale,
        );
        if let Some(cursor) = cursor_logical {
            rig.target_position +=
                cursor_zoom_pan_offset(cursor, viewport_logical, old_target, new_target);
        }
        rig.target_scale = new_target;
    }

    rig.target_scale = clamp_zoom_scale(rig.target_scale, config.min_scale, config.max_scale);
    rig.target_position = clamp_pan_target(rig.target_position, config.pan_half_extents);
}

/// Smoothly interpolates `MainCamera` position and orthographic scale toward `CameraRig` targets.
pub fn camera_apply_system(
    time: Res<Time>,
    config: Res<CameraConfig>,
    mut rig: ResMut<CameraRig>,
    mut cameras: Query<(&mut Transform, &mut Projection), With<MainCamera>>,
) {
    let dt = time.delta_secs();
    let pan_t = smooth_step_factor(config.pan_smoothing, dt);
    let zoom_t = smooth_step_factor(config.zoom_smoothing, dt);

    for (mut transform, mut projection) in &mut cameras {
        let current_xy = transform.translation.truncate();
        let next_xy = if !rig.initialized || pan_t >= 1.0 {
            rig.target_position
        } else {
            current_xy.lerp(rig.target_position, pan_t)
        };
        transform.translation.x = next_xy.x;
        transform.translation.y = next_xy.y;

        if let Projection::Orthographic(ortho) = projection.as_mut() {
            let next_scale = if !rig.initialized || zoom_t >= 1.0 {
                rig.target_scale
            } else {
                // Interpolate in log-space for visually uniform zoom speed across scales.
                let log_cur = ortho.scale.max(0.01).ln();
                let log_tgt = rig.target_scale.max(0.01).ln();
                (log_cur + (log_tgt - log_cur) * zoom_t).exp()
            };
            let clamped = clamp_zoom_scale(next_scale, config.min_scale, config.max_scale);
            ortho.scale = clamped;
            rig.current_scale = clamped;
            rig.cutaway_alpha = compute_cutaway_alpha(
                clamped,
                config.cutaway_fade_start_scale,
                config.cutaway_fade_end_scale,
            );
        }
    }

    rig.initialized = true;
}
