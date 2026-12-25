//! Custom tactical game pointer supporting both hardware (`CursorIcon::Custom`) and
//! software (`ImageNode` UI overlay) rendering modes.
//!
//! - [`CursorMode::Hardware`] (default) submits the custom RGBA pointer to the OS/compositor
//!   cursor plane for zero-stutter refresh independent of game frame rate and VSync.
//! - [`CursorMode::Software`] draws a 2× supersampled UI overlay above all HUD panels
//!   (`GlobalZIndex(i32::MAX)`), useful as a fallback on compositors or remote sessions (e.g.
//!   fullscreen WSLg/RDP) that drop the hardware cursor plane.

pub use crate::resources::CursorMode;
use bevy::asset::RenderAssetUsages;
use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::ui::FocusPolicy;
use bevy::window::{CursorIcon, CursorOptions, CustomCursor, CustomCursorImage, PrimaryWindow};

/// Logical display width/height of the custom pointer in UI pixels.
pub const CUSTOM_CURSOR_DISPLAY_SIZE_PX: f32 = 32.0;

/// Backing texture width/height for [`CursorMode::Hardware`] (1:1 pixel mapping in `winit`).
pub const CUSTOM_HARDWARE_CURSOR_TEXTURE_SIZE: u32 = 32;

/// Backing texture width/height for [`CursorMode::Software`] (2× supersampled for HiDPI).
pub const CUSTOM_CURSOR_TEXTURE_SIZE: u32 = 64;

/// Offset in logical pixels from the texture top-left corner to the exact click hotspot tip.
pub const CUSTOM_CURSOR_HOTSPOT_PX: Vec2 = Vec2::new(1.0, 1.0);

/// Pre-built procedural texture handles for hardware and software custom cursor modes.
#[derive(Resource, Debug, Clone)]
pub struct CustomCursorAssets {
    pub hardware_handle: Handle<Image>,
    pub software_handle: Handle<Image>,
}

/// Marker component for the top-most software cursor UI image node.
#[derive(Component, Debug, Clone, Copy)]
pub struct CustomCursorRoot;

// Normalized polygon vertices in `[0.0, 32.0]` logical pointer coordinates.
const OUTLINE_POLY: &[Vec2] = &[
    Vec2::new(1.0, 1.0),  // Sharp tip (matches CUSTOM_CURSOR_HOTSPOT_PX)
    Vec2::new(1.0, 23.0), // Left spine
    Vec2::new(7.5, 17.5), // Inner notch
    Vec2::new(12.0, 26.0),
    Vec2::new(15.5, 24.5),
    Vec2::new(11.0, 16.0), // Tail join
    Vec2::new(19.0, 16.0), // Right wing
];

// Slightly inset body polygon inside the dark contrast outline.
const BODY_POLY: &[Vec2] = &[
    Vec2::new(2.6, 4.0),
    Vec2::new(2.6, 19.6),
    Vec2::new(7.9, 15.2),
    Vec2::new(12.5, 23.8),
    Vec2::new(13.6, 23.3),
    Vec2::new(8.9, 14.5),
    Vec2::new(15.4, 14.5),
];

// Okabe-Ito sky-blue (#56B4E9) tactical accent chevron inside the pointer head.
const ACCENT_POLY: &[Vec2] = &[
    Vec2::new(4.3, 8.6),
    Vec2::new(4.3, 15.2),
    Vec2::new(7.4, 12.6),
    Vec2::new(10.6, 12.6),
];

/// Returns the top-left logical UI position placing `hotspot_px` directly over `cursor_logical`.
pub fn cursor_node_position(cursor_logical: Vec2, hotspot_px: Vec2) -> Vec2 {
    if !cursor_logical.is_finite() {
        return Vec2::ZERO;
    }
    let hx = if hotspot_px.x.is_finite() {
        hotspot_px.x
    } else {
        0.0
    };
    let hy = if hotspot_px.y.is_finite() {
        hotspot_px.y
    } else {
        0.0
    };
    cursor_logical - Vec2::new(hx, hy)
}

/// Builds a [`CustomCursor`] image icon pointing to `handle` with the canonical hotspot.
pub fn hardware_custom_cursor_icon(handle: Handle<Image>) -> CursorIcon {
    CursorIcon::Custom(CustomCursor::Image(CustomCursorImage {
        handle,
        hotspot: (
            CUSTOM_CURSOR_HOTSPOT_PX.x.round().max(0.0) as u16,
            CUSTOM_CURSOR_HOTSPOT_PX.y.round().max(0.0) as u16,
        ),
        ..default()
    }))
}

/// Generates a deterministic RGBA8 texture (`size * size * 4` bytes) for the custom pointer
/// using `4×4` subpixel supersampling for smooth anti-aliased edges over dark or bright surfaces.
pub fn build_custom_cursor_rgba(size: u32) -> Vec<u8> {
    let dim = size.max(1) as usize;
    let mut rgba = vec![0_u8; dim * dim * 4];
    let inv_size = CUSTOM_CURSOR_DISPLAY_SIZE_PX / (dim as f32);

    // Colors in sRGB bytes: dark navy outline, cool ice-white body, Okabe-Ito sky-blue accent.
    const OUTLINE_COLOR: [f32; 3] = [8.0 / 255.0, 13.0 / 255.0, 21.0 / 255.0];
    const BODY_COLOR: [f32; 3] = [239.0 / 255.0, 245.0 / 255.0, 251.0 / 255.0];
    const ACCENT_COLOR: [f32; 3] = [86.0 / 255.0, 180.0 / 255.0, 233.0 / 255.0];

    const SUBSAMPLES: usize = 4;
    let sample_weight = 1.0 / ((SUBSAMPLES * SUBSAMPLES) as f32);

    for py in 0..dim {
        for px in 0..dim {
            let mut accum_r = 0.0_f32;
            let mut accum_g = 0.0_f32;
            let mut accum_b = 0.0_f32;
            let mut accum_a = 0.0_f32;

            for sy in 0..SUBSAMPLES {
                let fy = (py as f32 + (sy as f32 + 0.5) / SUBSAMPLES as f32) * inv_size;
                for sx in 0..SUBSAMPLES {
                    let fx = (px as f32 + (sx as f32 + 0.5) / SUBSAMPLES as f32) * inv_size;
                    let pt = Vec2::new(fx, fy);

                    let color = if point_in_polygon(pt, ACCENT_POLY) {
                        Some(ACCENT_COLOR)
                    } else if point_in_polygon(pt, BODY_POLY) {
                        Some(BODY_COLOR)
                    } else if point_in_polygon(pt, OUTLINE_POLY) {
                        Some(OUTLINE_COLOR)
                    } else {
                        None
                    };

                    if let Some([r, g, b]) = color {
                        accum_r += r * sample_weight;
                        accum_g += g * sample_weight;
                        accum_b += b * sample_weight;
                        accum_a += sample_weight;
                    }
                }
            }

            if accum_a > 0.0 {
                // Convert back from premultiplied sum to straight RGBA for alpha blending.
                let idx = (py * dim + px) * 4;
                rgba[idx] = ((accum_r / accum_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba[idx + 1] = ((accum_g / accum_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba[idx + 2] = ((accum_b / accum_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba[idx + 3] = (accum_a.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }

    rgba
}

fn point_in_polygon(pt: Vec2, polygon: &[Vec2]) -> bool {
    let mut inside = false;
    let count = polygon.len();
    if count < 3 {
        return false;
    }
    let mut j = count - 1;
    for i in 0..count {
        let a = polygon[i];
        let b = polygon[j];
        let crosses_y = (a.y > pt.y) != (b.y > pt.y);
        if crosses_y {
            let intersect_x = (b.x - a.x) * (pt.y - a.y) / (b.y - a.y) + a.x;
            if pt.x < intersect_x {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Spawns the procedural custom cursor assets and non-blocking software overlay node on `Startup`.
pub fn spawn_custom_cursor_system(
    mut commands: Commands,
    existing: Query<(), With<CustomCursorRoot>>,
    images: Option<ResMut<Assets<Image>>>,
) {
    if !existing.is_empty() {
        return;
    }
    let Some(mut images) = images else {
        return;
    };

    let hardware_image = Image::new(
        Extent3d {
            width: CUSTOM_HARDWARE_CURSOR_TEXTURE_SIZE,
            height: CUSTOM_HARDWARE_CURSOR_TEXTURE_SIZE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        build_custom_cursor_rgba(CUSTOM_HARDWARE_CURSOR_TEXTURE_SIZE),
        TextureFormat::Rgba8UnormSrgb,
        // `bevy_winit` reads CPU RGBA pixels from `Assets<Image>` to create the OS cursor.
        RenderAssetUsages::MAIN_WORLD,
    );
    let software_image = Image::new(
        Extent3d {
            width: CUSTOM_CURSOR_TEXTURE_SIZE,
            height: CUSTOM_CURSOR_TEXTURE_SIZE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        build_custom_cursor_rgba(CUSTOM_CURSOR_TEXTURE_SIZE),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );

    let hardware_handle = images.add(hardware_image);
    let software_handle = images.add(software_image);

    commands.insert_resource(CustomCursorAssets {
        hardware_handle,
        software_handle: software_handle.clone(),
    });

    commands.spawn((
        CustomCursorRoot,
        ImageNode::new(software_handle),
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            width: Val::Px(CUSTOM_CURSOR_DISPLAY_SIZE_PX),
            height: Val::Px(CUSTOM_CURSOR_DISPLAY_SIZE_PX),
            ..default()
        },
        GlobalZIndex(i32::MAX),
        Pickable::IGNORE,
        FocusPolicy::Pass,
        Visibility::Hidden,
    ));
}

/// Synchronizes the active [`CursorMode`] (`Hardware` vs `Software`) with the primary window.
#[allow(clippy::type_complexity)]
pub fn sync_custom_cursor_system(
    mut commands: Commands,
    mode: Res<CursorMode>,
    cursor_assets: Option<Res<CustomCursorAssets>>,
    mut windows: Query<
        (
            Entity,
            &Window,
            Option<&mut CursorOptions>,
            Option<&CursorIcon>,
        ),
        With<PrimaryWindow>,
    >,
    mut cursors: Query<(&mut Node, &mut Visibility), With<CustomCursorRoot>>,
    mut last_applied_mode: Local<Option<CursorMode>>,
) {
    let Ok((window_entity, window, cursor_opts, existing_icon)) = windows.single_mut() else {
        for (_, mut visibility) in &mut cursors {
            *visibility = Visibility::Hidden;
        }
        return;
    };

    match *mode {
        CursorMode::Hardware => {
            if let Some(mut opts) = cursor_opts
                && !opts.visible
            {
                opts.visible = true;
            }

            let needs_icon_update = *last_applied_mode != Some(CursorMode::Hardware)
                || !matches!(existing_icon, Some(CursorIcon::Custom(_)));
            if needs_icon_update && let Some(assets) = cursor_assets {
                commands
                    .entity(window_entity)
                    .insert(hardware_custom_cursor_icon(assets.hardware_handle.clone()));
                *last_applied_mode = Some(CursorMode::Hardware);
            }

            for (_, mut visibility) in &mut cursors {
                *visibility = Visibility::Hidden;
            }
        }
        CursorMode::Software => {
            if let Some(mut opts) = cursor_opts
                && opts.visible
            {
                opts.visible = false;
            }
            *last_applied_mode = Some(CursorMode::Software);

            let cursor_pos = window.cursor_position().filter(|pos| pos.is_finite());
            for (mut node, mut visibility) in &mut cursors {
                match cursor_pos {
                    Some(pos) => {
                        let top_left = cursor_node_position(pos, CUSTOM_CURSOR_HOTSPOT_PX);
                        node.left = Val::Px(top_left.x);
                        node.top = Val::Px(top_left.y);
                        *visibility = Visibility::Inherited;
                    }
                    None => {
                        *visibility = Visibility::Hidden;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_cursor_textures_have_expected_size_and_accent() {
        for size in [
            CUSTOM_HARDWARE_CURSOR_TEXTURE_SIZE,
            CUSTOM_CURSOR_TEXTURE_SIZE,
        ] {
            let rgba = build_custom_cursor_rgba(size);
            assert_eq!(rgba.len(), (size * size * 4) as usize);

            // Background corner far from the arrow stays transparent.
            let bottom_right = ((size - 1) * size + (size - 1)) as usize * 4;
            assert_eq!(rgba[bottom_right + 3], 0);

            // Pointer contains opaque pixels and the sky-blue tactical accent.
            let (pixels, _) = rgba.as_chunks::<4>();
            assert!(pixels.iter().any(|px| px[3] == 255));
            let has_accent = pixels.iter().any(|px| {
                let (r, g, b, a) = (px[0] as u16, px[1] as u16, px[2] as u16, px[3]);
                a > 200 && b > r + 60 && g > r + 30
            });
            assert!(has_accent, "cursor texture should contain sky-blue accent");
        }
    }

    #[test]
    fn cursor_mode_defaults_to_hardware_and_hotspot_matches_tip() {
        assert_eq!(CursorMode::default(), CursorMode::Hardware);
        let icon = hardware_custom_cursor_icon(Handle::default());
        assert_eq!(
            icon,
            CursorIcon::Custom(CustomCursor::Image(CustomCursorImage {
                handle: Handle::default(),
                hotspot: (1, 1),
                ..default()
            }))
        );
    }

    #[test]
    fn cursor_node_position_applies_hotspot_and_guards_non_finite_input() {
        assert_eq!(
            cursor_node_position(Vec2::new(100.0, 200.0), Vec2::new(1.0, 1.0)),
            Vec2::new(99.0, 199.0)
        );
        assert_eq!(
            cursor_node_position(Vec2::new(f32::NAN, 200.0), Vec2::new(1.0, 1.0)),
            Vec2::ZERO
        );
    }
}
