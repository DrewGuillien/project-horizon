//! Deterministic `FixedUpdate` tile atmosphere (O2 diffusion & vacuum venting)
//! and fire cellular automata for `ShipInteriorGrid`.

use crate::components::{ShipInteriorGrid, ShipTile, TileKind};
use crate::resources::SimClock;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Configurable physical constants for ship interior atmosphere and fire simulation.
#[derive(Resource, Serialize, Deserialize, Debug, Clone)]
pub struct AtmosphereFireConfig {
    /// Maximum simulated seconds per cellular-automaton substep to preserve stability.
    pub max_substep_secs: f32,
    /// Oxygen diffusion rate between orthogonally adjacent unsealed tiles (1/s).
    pub o2_diffusion_rate_per_sec: f32,
    /// Proportional vacuum drain rate per unit `breach_severity` (1/s).
    pub breach_vent_proportional_rate: f32,
    /// Base linear vacuum drain rate per unit `breach_severity` (% O2 / s).
    pub breach_vent_base_rate: f32,
    /// Minimum local `oxygen_pct` required to sustain combustion.
    pub fire_combustion_min_o2_pct: f32,
    /// Minimum `fire_intensity` required before fire spreads to adjacent unsealed tiles.
    pub fire_spread_threshold: f32,
    /// Fire intensity growth rate at 100% oxygen (intensity / s).
    pub fire_growth_rate_per_sec: f32,
    /// Oxygen consumed per second at `fire_intensity = 100.0` (% O2 / s).
    pub fire_o2_consumption_at_max: f32,
    /// Fire intensity transmitted per second from a 100-intensity neighbor (intensity / s).
    pub fire_spread_rate_per_sec: f32,
    /// Decay rate of fire intensity when below combustion oxygen threshold (intensity / s).
    pub fire_extinguish_rate_per_sec: f32,
}

impl Default for AtmosphereFireConfig {
    fn default() -> Self {
        Self {
            max_substep_secs: 1.0 / 32.0,
            o2_diffusion_rate_per_sec: 4.0,
            breach_vent_proportional_rate: 6.0,
            breach_vent_base_rate: 12.0,
            fire_combustion_min_o2_pct: 15.0,
            fire_spread_threshold: 25.0,
            fire_growth_rate_per_sec: 16.0,
            fire_o2_consumption_at_max: 15.0,
            fire_spread_rate_per_sec: 16.0,
            fire_extinguish_rate_per_sec: 45.0,
        }
    }
}

/// Returns `true` if a tile allows atmosphere and fire to pass through it.
///
/// `HullWall` and `Hardpoint` are sealed structural tiles.
/// `BulkheadDoor` and `Airlock` are permeable only when `door_open == true`.
#[inline]
pub fn is_tile_permeable(tile: &ShipTile) -> bool {
    match tile.kind {
        TileKind::Floor | TileKind::Corridor => true,
        TileKind::BulkheadDoor | TileKind::Airlock => tile.door_open,
        TileKind::HullWall | TileKind::Hardpoint => false,
    }
}

#[inline]
fn is_structural_sealed(kind: TileKind) -> bool {
    matches!(kind, TileKind::HullWall | TileKind::Hardpoint)
}

#[inline]
pub(crate) fn sanitize_pct(val: f32) -> f32 {
    if val.is_finite() {
        val.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

#[inline]
pub(crate) fn sanitize_nonneg(val: f32) -> f32 {
    if val.is_finite() { val.max(0.0) } else { 0.0 }
}

/// Invokes `f(n_idx)` for each in-bounds orthogonal neighbor of `(x, y)`.
pub(crate) fn for_each_cardinal_neighbor(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    mut f: impl FnMut(usize),
) {
    if x > 0 {
        f(y * width + (x - 1));
    }
    if x + 1 < width {
        f(y * width + (x + 1));
    }
    if y > 0 {
        f((y - 1) * width + x);
    }
    if y + 1 < height {
        f((y + 1) * width + x);
    }
}

/// Computes the deterministic substep count and per-substep delta time for `FixedUpdate`.
pub(crate) fn compute_sim_substeps(
    time: &Time<Fixed>,
    clock: &SimClock,
    config: &AtmosphereFireConfig,
) -> Option<(u32, f32)> {
    let scale = clock.effective_scale();
    let base_dt = time.delta_secs_f64();
    if !scale.is_finite() || !base_dt.is_finite() || scale <= 0.0 || base_dt <= 0.0 {
        return None;
    }

    // Substep by the 1x timestep (capped at max_substep_secs) so 1x, 4x, and 16x
    // execute identical cellular-automaton steps with zero Euler drift or instability.
    let max_substep = f64::from(config.max_substep_secs).max(1e-4);
    let sub_per_base = ((base_dt / max_substep).ceil() as u32).clamp(1, 256);
    let scale_steps = if !clock.paused && f64::from(clock.speed_multiplier) == scale {
        u32::from(clock.speed_multiplier)
    } else {
        (scale.ceil() as u32).clamp(1, 256)
    };
    let total_steps = scale_steps.saturating_mul(sub_per_base).max(1);
    let step_dt = (base_dt * scale / f64::from(total_steps)) as f32;
    if !step_dt.is_finite() || step_dt <= 0.0 {
        return None;
    }
    Some((total_steps, step_dt))
}

/// `FixedUpdate` system advancing atmosphere diffusion, vacuum venting, and fire cellular
/// automata across all `ShipInteriorGrid` entities, scaled by `SimClock::effective_scale()`.
pub fn atmosphere_and_fire_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    config: Res<AtmosphereFireConfig>,
    mut grids: Query<&mut ShipInteriorGrid>,
) {
    let Some((total_steps, step_dt)) = compute_sim_substeps(&time, &clock, &config) else {
        return;
    };

    for mut grid in &mut grids {
        for _ in 0..total_steps {
            step_atmosphere_and_fire(&mut grid, step_dt, &config);
        }
    }
}

/// Validates `grid` dimensions (`width > 0`, `height > 0`, non-overflowing area,
/// and `tiles.len() == width * height`) and returns `(width, height)` as `usize`.
pub(crate) fn valid_grid_dimensions(grid: &ShipInteriorGrid) -> Option<(usize, usize)> {
    let width = usize::from(grid.width);
    let height = usize::from(grid.height);
    let expected_len = width.checked_mul(height)?;
    if expected_len == 0 || grid.tiles.len() != expected_len {
        return None;
    }
    Some((width, height))
}

/// Advances one deterministic cellular-automaton substep of `dt_secs` on `grid`.
pub fn step_atmosphere_and_fire(
    grid: &mut ShipInteriorGrid,
    dt_secs: f32,
    config: &AtmosphereFireConfig,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }

    let Some((width, height)) = valid_grid_dimensions(grid) else {
        return;
    };

    let permeable: Vec<bool> = grid.tiles.iter().map(is_tile_permeable).collect();

    diffuse_oxygen(grid, width, height, &permeable, dt_secs, config);
    vent_breaches(grid, width, height, &permeable, dt_secs, config);
    step_fire(grid, width, height, &permeable, dt_secs, config);
}

fn diffuse_oxygen(
    grid: &mut ShipInteriorGrid,
    width: usize,
    height: usize,
    permeable: &[bool],
    dt_secs: f32,
    config: &AtmosphereFireConfig,
) {
    let prev_o2: Vec<f32> = grid
        .tiles
        .iter()
        .map(|t| sanitize_pct(t.oxygen_pct))
        .collect();
    let mut delta_o2 = vec![0.0_f32; prev_o2.len()];

    // Cap per-edge coefficient below 0.25 so 4-neighbor explicit diffusion remains monotonic.
    let diff_coeff = (sanitize_nonneg(config.o2_diffusion_rate_per_sec) * dt_secs).min(0.24);
    for y in 0..height {
        for x in 0..width {
            let idx = y * width + x;
            if !permeable[idx] {
                continue;
            }
            for_each_cardinal_neighbor(x, y, width, height, |n_idx| {
                if permeable[n_idx] {
                    delta_o2[idx] += diff_coeff * (prev_o2[n_idx] - prev_o2[idx]);
                }
            });
        }
    }

    for (idx, tile) in grid.tiles.iter_mut().enumerate() {
        if permeable[idx] {
            tile.oxygen_pct = sanitize_pct(prev_o2[idx] + delta_o2[idx]);
        } else if is_structural_sealed(tile.kind) {
            tile.oxygen_pct = 0.0;
        } else {
            tile.oxygen_pct = prev_o2[idx];
        }
    }
}

fn vent_breaches(
    grid: &mut ShipInteriorGrid,
    width: usize,
    height: usize,
    permeable: &[bool],
    dt_secs: f32,
    config: &AtmosphereFireConfig,
) {
    let breaches: Vec<f32> = grid
        .tiles
        .iter()
        .map(|t| sanitize_nonneg(t.breach_severity))
        .collect();
    let prop_rate = sanitize_nonneg(config.breach_vent_proportional_rate);
    let base_rate = sanitize_nonneg(config.breach_vent_base_rate);

    for y in 0..height {
        for x in 0..width {
            let idx = y * width + x;
            if is_structural_sealed(grid.tiles[idx].kind) {
                continue;
            }

            let mut effective_breach = breaches[idx];
            if permeable[idx] {
                for_each_cardinal_neighbor(x, y, width, height, |n_idx| {
                    if is_structural_sealed(grid.tiles[n_idx].kind) && breaches[n_idx] > 0.0 {
                        effective_breach = effective_breach.max(breaches[n_idx]);
                    }
                });
            }

            if effective_breach > 0.0 {
                let current_o2 = grid.tiles[idx].oxygen_pct;
                let drain = (current_o2 * prop_rate + base_rate) * effective_breach * dt_secs;
                grid.tiles[idx].oxygen_pct = sanitize_pct(current_o2 - drain);
            }
        }
    }
}

fn step_fire(
    grid: &mut ShipInteriorGrid,
    width: usize,
    height: usize,
    permeable: &[bool],
    dt_secs: f32,
    config: &AtmosphereFireConfig,
) {
    let post_vent_o2: Vec<f32> = grid
        .tiles
        .iter()
        .map(|t| sanitize_pct(t.oxygen_pct))
        .collect();
    let prev_fire: Vec<f32> = grid
        .tiles
        .iter()
        .map(|t| sanitize_pct(t.fire_intensity))
        .collect();

    let mut next_o2 = post_vent_o2.clone();
    let mut next_fire = prev_fire.clone();

    let min_o2 = sanitize_pct(config.fire_combustion_min_o2_pct);
    let spread_threshold = sanitize_pct(config.fire_spread_threshold);
    let o2_consumption = sanitize_nonneg(config.fire_o2_consumption_at_max);
    let growth_rate = sanitize_nonneg(config.fire_growth_rate_per_sec);
    let spread_rate = sanitize_nonneg(config.fire_spread_rate_per_sec);
    let extinguish_rate = sanitize_nonneg(config.fire_extinguish_rate_per_sec);

    for idx in 0..grid.tiles.len() {
        if is_structural_sealed(grid.tiles[idx].kind) {
            next_fire[idx] = 0.0;
            continue;
        }

        let fire = prev_fire[idx];
        if fire <= 0.0 {
            continue;
        }

        let o2 = post_vent_o2[idx];
        if o2 >= min_o2 {
            let consumed = o2_consumption * (fire / 100.0) * dt_secs;
            next_o2[idx] = sanitize_pct(o2 - consumed);

            let growth = growth_rate * (o2 / 100.0) * dt_secs;
            next_fire[idx] = sanitize_pct(fire + growth);
        } else {
            let decayed = (fire - extinguish_rate * dt_secs).max(0.0);
            next_fire[idx] = if decayed < 1e-4 { 0.0 } else { decayed };
        }
    }

    for y in 0..height {
        for x in 0..width {
            let idx = y * width + x;
            if !permeable[idx] || prev_fire[idx] < spread_threshold || post_vent_o2[idx] < min_o2 {
                continue;
            }
            let spread = spread_rate * (prev_fire[idx] / 100.0) * dt_secs;
            for_each_cardinal_neighbor(x, y, width, height, |n_idx| {
                if permeable[n_idx] && post_vent_o2[n_idx] >= min_o2 {
                    next_fire[n_idx] = sanitize_pct(next_fire[n_idx] + spread);
                }
            });
        }
    }

    for (idx, tile) in grid.tiles.iter_mut().enumerate() {
        tile.oxygen_pct = next_o2[idx];
        tile.fire_intensity = next_fire[idx];
    }
}
