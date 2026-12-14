//! Pure visual classification and presentation-only animation for diegetic
//! atmosphere, fire, vacuum breach, and power/conduit overlays.
//!
//! All systems in this module read `ShipInteriorGrid` and `SimClock` immutably
//! without mutating simulation state or embedding physics logic.

use crate::components::{ShipInteriorGrid, TileKind};
use crate::resources::SimClock;
use crate::ui::ship_view::{ShipVisualRoot, sanitize_unit_float};
use bevy::prelude::*;

/// Threshold below which a pressurized tile is treated as critical vacuum.
pub const VACUUM_O2_THRESHOLD_PCT: f32 = 1.0;

/// Threshold below which a pressurized tile displays a low-O2 warning overlay.
pub const LOW_O2_THRESHOLD_PCT: f32 = 50.0;

/// Threshold below which the O2 gauge fill switches from yellow warning to vermilion critical.
pub const CRITICAL_O2_THRESHOLD_PCT: f32 = 20.0;

/// Three outward venting chevron unit directions radiating from the breach epicenter.
pub const VENT_DIRECTIONS: [Vec2; 3] = [
    Vec2::new(1.0, 0.0),
    Vec2::new(-0.5, 0.866_025_4),
    Vec2::new(-0.5, -0.866_025_4),
];

/// Fixed staggered phases used when `SimClock.paused == true` so venting motion indicators
/// remain clearly legible as outward streams while paused.
pub const PAUSED_VENT_PHASES: [f32; 3] = [0.22, 0.55, 0.86];

/// Local center offset of the breach epicenter inside a `48x48` tile.
pub const BREACH_EPICENTER_OFFSET: Vec2 = Vec2::new(10.0, -10.0);

/// Local center offset of the fire glyph inside a `48x48` tile.
pub const FIRE_GLYPH_OFFSET: Vec2 = Vec2::new(13.0, 13.0);

/// Oxygen visual classification for a single `ShipTile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OxygenVisualTier {
    /// Structurally sealed tile (`HullWall`, `Hardpoint`) with no interior atmosphere.
    Sealed,
    /// Breathable atmosphere (`oxygen_pct >= 50.0`).
    Normal,
    /// Depleted oxygen (`1.0 < oxygen_pct < 50.0`).
    Low,
    /// Vacuum / unbreathable (`oxygen_pct <= 1.0`).
    Vacuum,
}

/// Active fire intensity tier for a burning tile (`fire_intensity > 0.0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireIntensityTier {
    None,
    /// `0.0 < fire_intensity <= 33.3` (1 intensity pip).
    Smoldering,
    /// `33.3 < fire_intensity <= 66.6` (2 intensity pips).
    Active,
    /// `fire_intensity > 66.6` (3 intensity pips).
    Inferno,
}

impl FireIntensityTier {
    /// Returns the number of visible fire intensity meter pips (`0..=3`).
    pub const fn pip_count(self) -> usize {
        match self {
            Self::None => 0,
            Self::Smoldering => 1,
            Self::Active => 2,
            Self::Inferno => 3,
        }
    }

    /// Base scale multiplier for the fire hazard glyph at this tier.
    pub const fn base_scale_multiplier(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Smoldering => 0.85,
            Self::Active => 1.0,
            Self::Inferno => 1.18,
        }
    }
}

/// Marker component for world-space diegetic overlay entities whose `Transform` is managed
/// independently of `ShipVisualRoot` (e.g., O2 bar fill, venting chevrons, fire glyphs).
#[derive(Component, Debug, Clone, Copy)]
pub struct TileOverlayVisual;

/// Presentation-only animation clock for diegetic hazard motion cues.
///
/// Advances only while `SimClock.paused == false` and freezes at a crisp legible pose
/// whenever `SimClock.paused == true`.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct DiegeticOverlayState {
    pub phase: f32,
}

/// Classifies a tile's oxygen state into `Sealed`, `Normal`, `Low`, or `Vacuum`.
pub fn classify_oxygen_tier(kind: TileKind, oxygen_pct: f32) -> OxygenVisualTier {
    let is_pressurized = matches!(
        kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Airlock
    );
    if !is_pressurized {
        return OxygenVisualTier::Sealed;
    }

    let pct = sanitize_unit_float(oxygen_pct / 100.0) * 100.0;
    if pct <= VACUUM_O2_THRESHOLD_PCT {
        OxygenVisualTier::Vacuum
    } else if pct < LOW_O2_THRESHOLD_PCT {
        OxygenVisualTier::Low
    } else {
        OxygenVisualTier::Normal
    }
}

/// Returns normalized oxygen fill `[0.0, 1.0]` for pressurized tiles (`0.0` for sealed tiles).
pub fn normalized_o2_fill(kind: TileKind, oxygen_pct: f32) -> f32 {
    if matches!(kind, TileKind::HullWall | TileKind::Hardpoint) {
        return 0.0;
    }
    sanitize_unit_float(oxygen_pct / 100.0)
}

/// Classifies `fire_intensity` into discrete intensity tiers for gauge pips and glyph scaling.
pub fn classify_fire_tier(fire_intensity: f32) -> FireIntensityTier {
    if !fire_intensity.is_finite() || fire_intensity <= 0.0 {
        return FireIntensityTier::None;
    }
    let clamped = fire_intensity.clamp(0.0, 100.0);
    if clamped <= 33.3 {
        FireIntensityTier::Smoldering
    } else if clamped <= 66.6 {
        FireIntensityTier::Active
    } else {
        FireIntensityTier::Inferno
    }
}

/// Returns normalized fire intensity `[0.0, 1.0]`.
pub fn normalized_fire_intensity(fire_intensity: f32) -> f32 {
    if !fire_intensity.is_finite() || fire_intensity <= 0.0 {
        return 0.0;
    }
    (fire_intensity / 100.0).clamp(0.0, 1.0)
}

/// Computes `(local_xy, rotation, scale)` for a single venting motion chevron radiating
/// outward from `tile_center + BREACH_EPICENTER_OFFSET` along `dir`.
///
/// Ensures scale is always strictly positive and clearly legible even when `paused == true`.
pub fn venting_chevron_pose(
    tile_center: Vec2,
    dir: Vec2,
    index: usize,
    anim_phase: f32,
    breach_severity: f32,
    paused: bool,
) -> (Vec2, Quat, Vec3) {
    let safe_dir = dir.try_normalize().unwrap_or(Vec2::X);
    let safe_phase = if anim_phase.is_finite() {
        anim_phase
    } else {
        0.0
    };
    let p = if paused {
        PAUSED_VENT_PHASES[index % PAUSED_VENT_PHASES.len()]
    } else {
        (safe_phase + (index as f32) / (VENT_DIRECTIONS.len() as f32)).rem_euclid(1.0)
    };

    let severity_boost = if breach_severity.is_finite() && breach_severity > 0.0 {
        (0.9 + breach_severity.min(2.0) * 0.15).clamp(0.9, 1.2)
    } else {
        1.0
    };

    let radius = 5.5 + p * 7.5;
    let pos = tile_center + BREACH_EPICENTER_OFFSET + safe_dir * radius;
    let rot = Quat::from_rotation_z(safe_dir.y.atan2(safe_dir.x));

    // Keep scale >= 0.72 throughout the cycle so paused and moving frames stay crisp.
    let pulse = 0.75 + 0.35 * (1.0 - (p - 0.5).abs() * 2.0).clamp(0.0, 1.0);
    let scale = Vec3::new(
        7.5 * pulse * severity_boost,
        6.0 * pulse * severity_boost,
        1.0,
    );
    (pos, rot, scale)
}

/// Computes the scale of the fire hazard glyph (`fire_badge`) and core (`fire_core`).
///
/// Holds a steady, legible base scale while `paused == true` and pulses subtly while unpaused.
pub fn fire_glyph_scales(tier: FireIntensityTier, anim_phase: f32, paused: bool) -> (Vec3, Vec3) {
    let base_mult = tier.base_scale_multiplier().max(0.85);
    let flicker = if paused || !anim_phase.is_finite() {
        1.0
    } else {
        let wave = (anim_phase * std::f32::consts::TAU).sin();
        1.0 + 0.10 * wave
    };
    let outer = Vec3::new(13.0 * base_mult * flicker, 15.5 * base_mult * flicker, 1.0);
    let inner = Vec3::new(6.5 * base_mult * flicker, 8.0 * base_mult * flicker, 1.0);
    (outer, inner)
}

/// Presentation-only `Update` system driving venting motion chevrons and active fire glyph
/// legibility across both running and `SimClock.paused == true` states.
pub fn animate_diegetic_overlays_system(
    time: Res<Time>,
    clock: Option<Res<SimClock>>,
    mut anim_state: ResMut<DiegeticOverlayState>,
    visual_roots: Query<&ShipVisualRoot>,
    grids: Query<&ShipInteriorGrid>,
    mut overlay_transforms: Query<&mut Transform, With<TileOverlayVisual>>,
) {
    let paused = clock.as_ref().is_some_and(|c| c.paused);
    if !paused {
        let dt = time.delta_secs();
        if dt.is_finite() && dt > 0.0 {
            anim_state.phase = (anim_state.phase + dt * 1.35).rem_euclid(1.0);
        }
    }

    let phase = anim_state.phase;
    for visual_root in &visual_roots {
        let Ok(grid) = grids.get(visual_root.ship_entity) else {
            continue;
        };
        for (tile, slot) in grid.tiles.iter().zip(visual_root.tile_slots.iter()) {
            if tile.breach_severity > 0.0 {
                for (i, &chevron_entity) in slot.breach_vent_chevrons.iter().enumerate() {
                    let dir = VENT_DIRECTIONS[i % VENT_DIRECTIONS.len()];
                    let (xy, rot, scale) = venting_chevron_pose(
                        slot.center,
                        dir,
                        i,
                        phase,
                        tile.breach_severity,
                        paused,
                    );
                    if let Ok(mut transform) = overlay_transforms.get_mut(chevron_entity) {
                        transform.translation.x = xy.x;
                        transform.translation.y = xy.y;
                        transform.rotation = rot;
                        transform.scale = scale;
                    }
                }
            }

            if tile.fire_intensity > 0.0 {
                let tier = classify_fire_tier(tile.fire_intensity);
                let (outer_scale, inner_scale) = fire_glyph_scales(tier, phase, paused);
                if let Ok(mut transform) = overlay_transforms.get_mut(slot.fire_badge) {
                    transform.scale = outer_scale;
                }
                if let Some(core_entity) = slot.fire_core
                    && let Ok(mut transform) = overlay_transforms.get_mut(core_entity)
                {
                    transform.scale = inner_scale;
                }
            }
        }
    }
}
