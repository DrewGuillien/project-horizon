//! Low-clutter procedural starfield and spatial reference coordinate grid backdrop.
//!
//! Renders behind all ship layers (`Z < 0.0`) so semi-Newtonian ship translation,
//! drift, and rotation remain immediately legible across all camera zoom levels.

use crate::ui::camera::{CameraRig, MainCamera};
use crate::ui::ship_view::ShipRenderAssets;
use bevy::prelude::*;

/// World-space distance between minor spatial reference grid lines (5 tiles = 240 units).
pub const BACKDROP_GRID_SPACING: f32 = 240.0;

/// Interval (in grid cells) for slightly brighter major reference lines.
pub const BACKDROP_MAJOR_INTERVAL: i32 = 4;

/// Half-count of grid lines spawned per axis (`2 * 24 + 1 = 49` lines per axis).
pub const BACKDROP_GRID_HALF_LINES: i32 = 24;

/// World-space wrap span for deterministic procedural starfield points.
pub const BACKDROP_STAR_SPAN: f32 = 8600.0;

/// Total deterministic procedural stars maintained in the backdrop pool.
pub const BACKDROP_STAR_COUNT: usize = 160;

const Z_BACKDROP_STARS: f32 = -10.0;
const Z_BACKDROP_GRID: f32 = -9.0;

/// Axis orientation for a spatial reference grid line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridAxis {
    Vertical,
    Horizontal,
}

/// Pure deterministic star specification inside `[-span/2, +span/2)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropStarSpec {
    pub base_pos: Vec2,
    pub parallax: f32,
    pub base_size: f32,
    pub is_diamond: bool,
    pub color: Color,
}

/// Marker component for the procedural space backdrop root entity.
#[derive(Component, Debug, Clone, Copy)]
pub struct BackdropRoot;

/// Marker component for a single reusable spatial reference grid line.
#[derive(Component, Debug, Clone, Copy)]
pub struct BackdropGridLine {
    pub axis: GridAxis,
    pub offset_index: i32,
}

/// Marker component for a single reusable procedural starfield point.
#[derive(Component, Debug, Clone, Copy)]
pub struct BackdropStar {
    pub base_pos: Vec2,
    pub parallax: f32,
    pub base_size: f32,
}

/// Snaps `cam_pos` to the nearest integer multiple of `spacing` for jitter-free grid scrolling.
pub fn snap_grid_origin(cam_pos: Vec2, spacing: f32) -> Vec2 {
    if !cam_pos.is_finite() || !spacing.is_finite() || spacing <= 0.0 {
        return Vec2::ZERO;
    }
    Vec2::new(
        (cam_pos.x / spacing).round() * spacing,
        (cam_pos.y / spacing).round() * spacing,
    )
}

/// Wraps `base` smoothly around `cam_coord` within `[cam_coord - span/2, cam_coord + span/2)`.
pub fn wrap_backdrop_coord(base: f32, cam_coord: f32, span: f32) -> f32 {
    if !base.is_finite() || !cam_coord.is_finite() || !span.is_finite() || span <= 0.0 {
        return 0.0;
    }
    let half = span * 0.5;
    (base - cam_coord + half).rem_euclid(span) - half + cam_coord
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[inline]
fn hash_unit_f32(seed: u64) -> f32 {
    let bits = splitmix64(seed) >> 40;
    (bits as f32) / ((1_u64 << 24) as f32)
}

/// Deterministically generates visual parameters for star `index` without runtime RNG state.
pub fn deterministic_star_spec(index: usize, span: f32) -> BackdropStarSpec {
    let s = (index as u64).wrapping_add(1);
    let rx = hash_unit_f32(s.wrapping_mul(0x517c_c1b7_2722_0a95)) - 0.5;
    let ry = hash_unit_f32(s.wrapping_mul(0x9e37_79b9_7f4a_7c15)) - 0.5;
    let tier = hash_unit_f32(s.wrapping_mul(0xbf58_476d_1ce4_e5b9));
    let tint = hash_unit_f32(s.wrapping_mul(0x94d0_49bb_1331_11eb));

    let (parallax, base_size, alpha) = if tier > 0.78 {
        (1.0_f32, 5.5, 0.52)
    } else if tier > 0.40 {
        (0.88_f32, 3.8, 0.36)
    } else {
        (0.72_f32, 2.5, 0.22)
    };

    let color = if tint > 0.80 {
        Color::srgba(0.55, 0.78, 0.94, alpha)
    } else if tint < 0.16 {
        Color::srgba(0.92, 0.80, 0.52, alpha)
    } else {
        Color::srgba(0.76, 0.83, 0.92, alpha)
    };

    BackdropStarSpec {
        base_pos: Vec2::new(rx * span, ry * span),
        parallax,
        base_size,
        is_diamond: tier > 0.78,
        color,
    }
}

/// Spawns (once) and continuously wraps the procedural starfield and coordinate reference grid
/// around the active `MainCamera` position and orthographic zoom scale.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_space_backdrop_system(
    mut commands: Commands,
    assets: Res<ShipRenderAssets>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    rig: Res<CameraRig>,
    cameras: Query<&Transform, With<MainCamera>>,
    roots: Query<Entity, With<BackdropRoot>>,
    mut grid_lines: Query<(&BackdropGridLine, &mut Transform), Without<MainCamera>>,
    mut stars: Query<
        (&BackdropStar, &mut Transform),
        (Without<BackdropGridLine>, Without<MainCamera>),
    >,
) {
    if roots.is_empty() {
        spawn_backdrop_pool(&mut commands, &assets, &mut materials);
        return;
    }

    let cam_pos = cameras
        .iter()
        .next()
        .map(|tf| tf.translation.truncate())
        .unwrap_or(rig.target_position);
    let scale = rig.current_scale.clamp(0.25, 6.0);
    let snapped = snap_grid_origin(cam_pos, BACKDROP_GRID_SPACING);
    let line_span = (BACKDROP_GRID_HALF_LINES as f32 * 2.0 + 2.0) * BACKDROP_GRID_SPACING;
    let minor_thickness = (1.1 * scale).clamp(0.9, 5.5);

    for (line, mut tf) in &mut grid_lines {
        let world_coord = match line.axis {
            GridAxis::Vertical => snapped.x + line.offset_index as f32 * BACKDROP_GRID_SPACING,
            GridAxis::Horizontal => snapped.y + line.offset_index as f32 * BACKDROP_GRID_SPACING,
        };
        let cell_idx = (world_coord / BACKDROP_GRID_SPACING).round() as i32;
        let is_major = cell_idx.rem_euclid(BACKDROP_MAJOR_INTERVAL) == 0;
        let thickness = if is_major {
            minor_thickness * 1.75
        } else {
            minor_thickness
        };

        match line.axis {
            GridAxis::Vertical => {
                tf.translation = Vec3::new(
                    world_coord,
                    snapped.y,
                    if is_major {
                        Z_BACKDROP_GRID + 0.1
                    } else {
                        Z_BACKDROP_GRID
                    },
                );
                tf.scale = Vec3::new(thickness, line_span, 1.0);
            }
            GridAxis::Horizontal => {
                tf.translation = Vec3::new(
                    snapped.x,
                    world_coord,
                    if is_major {
                        Z_BACKDROP_GRID + 0.1
                    } else {
                        Z_BACKDROP_GRID
                    },
                );
                tf.scale = Vec3::new(line_span, thickness, 1.0);
            }
        }
    }

    let star_scale = scale.clamp(0.6, 2.4);
    for (star, mut tf) in &mut stars {
        let cam_eff = cam_pos * star.parallax;
        let wx = wrap_backdrop_coord(star.base_pos.x, cam_eff.x, BACKDROP_STAR_SPAN)
            + cam_pos.x * (1.0 - star.parallax);
        let wy = wrap_backdrop_coord(star.base_pos.y, cam_eff.y, BACKDROP_STAR_SPAN)
            + cam_pos.y * (1.0 - star.parallax);
        tf.translation = Vec3::new(wx, wy, Z_BACKDROP_STARS);
        let s = star.base_size * star_scale;
        tf.scale = Vec3::new(s, s, 1.0);
    }
}

fn spawn_backdrop_pool(
    commands: &mut Commands,
    assets: &ShipRenderAssets,
    materials: &mut Assets<ColorMaterial>,
) {
    let grid_mat = materials.add(ColorMaterial::from_color(Color::srgba(
        0.22, 0.31, 0.44, 0.16,
    )));
    let star_mats = [
        materials.add(ColorMaterial::from_color(Color::srgba(
            0.76, 0.83, 0.92, 0.24,
        ))),
        materials.add(ColorMaterial::from_color(Color::srgba(
            0.55, 0.78, 0.94, 0.40,
        ))),
        materials.add(ColorMaterial::from_color(Color::srgba(
            0.92, 0.80, 0.52, 0.48,
        ))),
    ];

    commands
        .spawn((BackdropRoot, Transform::default(), Visibility::default()))
        .with_children(|parent| {
            for axis in [GridAxis::Vertical, GridAxis::Horizontal] {
                for offset_index in -BACKDROP_GRID_HALF_LINES..=BACKDROP_GRID_HALF_LINES {
                    parent.spawn((
                        BackdropGridLine { axis, offset_index },
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(grid_mat.clone()),
                        Transform::from_xyz(0.0, 0.0, Z_BACKDROP_GRID),
                    ));
                }
            }

            for idx in 0..BACKDROP_STAR_COUNT {
                let spec = deterministic_star_spec(idx, BACKDROP_STAR_SPAN);
                let mesh = if spec.is_diamond {
                    assets.rhombus.clone()
                } else {
                    assets.unit_square.clone()
                };
                let mat = if spec.parallax >= 0.99 {
                    if spec.is_diamond && idx % 5 == 0 {
                        star_mats[2].clone()
                    } else {
                        star_mats[1].clone()
                    }
                } else {
                    star_mats[0].clone()
                };
                parent.spawn((
                    BackdropStar {
                        base_pos: spec.base_pos,
                        parallax: spec.parallax,
                        base_size: spec.base_size,
                    },
                    Mesh2d(mesh),
                    MeshMaterial2d(mat),
                    Transform::from_xyz(spec.base_pos.x, spec.base_pos.y, Z_BACKDROP_STARS)
                        .with_scale(Vec3::new(spec.base_size, spec.base_size, 1.0)),
                ));
            }
        });
}
