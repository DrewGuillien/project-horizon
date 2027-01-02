//! Deterministic `FixedUpdate` tile atmosphere (multi-gas diffusion & vacuum venting)
//! and fire cellular automata for `ShipInteriorGrid`.

use crate::components::{DEEP_SCAR_GAS_LEAK_RATE_PER_LEVEL, ShipInteriorGrid, ShipTile, TileKind};
use crate::resources::{DataRegistry, GasDef, SimClock};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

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
    /// Persistent slow atmospheric leak rate (% total gas / s) per unit `deep_scar_level`.
    #[serde(default = "default_scar_gas_leak_rate")]
    pub scar_gas_leak_rate_per_level: f32,
    /// Minimum `fire_intensity` that accumulates Deep Scar structural stress.
    #[serde(default = "default_scar_fire_min_intensity")]
    pub scar_fire_min_intensity: f32,
    /// Deep Scar stress accumulated per second at `fire_intensity == 100.0`.
    #[serde(default = "default_scar_fire_stress_rate")]
    pub scar_fire_stress_rate_per_sec: f32,
    /// Minimum `breach_severity` that accumulates Deep Scar structural stress.
    #[serde(default = "default_scar_breach_min_severity")]
    pub scar_breach_min_severity: f32,
    /// Deep Scar stress accumulated per second at `breach_severity == 1.0`.
    #[serde(default = "default_scar_breach_stress_rate")]
    pub scar_breach_stress_rate_per_sec: f32,
}

fn default_scar_gas_leak_rate() -> f32 {
    DEEP_SCAR_GAS_LEAK_RATE_PER_LEVEL
}

fn default_scar_fire_min_intensity() -> f32 {
    60.0
}

fn default_scar_fire_stress_rate() -> f32 {
    0.25
}

fn default_scar_breach_min_severity() -> f32 {
    0.5
}

fn default_scar_breach_stress_rate() -> f32 {
    0.20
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
            scar_gas_leak_rate_per_level: default_scar_gas_leak_rate(),
            scar_fire_min_intensity: default_scar_fire_min_intensity(),
            scar_fire_stress_rate_per_sec: default_scar_fire_stress_rate(),
            scar_breach_min_severity: default_scar_breach_min_severity(),
            scar_breach_stress_rate_per_sec: default_scar_breach_stress_rate(),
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

/// Snap threshold below which vacuum-vented gas concentrations are cleared to exact `0.0`.
pub(crate) const VENT_ZERO_EPSILON: f32 = 1e-6;

/// Snap threshold below which extinguishing fire intensities are cleared to exact `0.0`.
pub(crate) const FIRE_ZERO_EPSILON: f32 = 1e-4;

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

/// Retains only finite positive gas concentrations clamped to `[0.0, 100.0]`.
pub(crate) fn sanitize_gas_map(gases: &mut HashMap<String, f32>) {
    gases.retain(|_, val| {
        if val.is_finite() && *val > 0.0 {
            *val = val.clamp(0.0, 100.0);
            true
        } else {
            false
        }
    });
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
pub(crate) fn compute_substeps(
    base_dt: f64,
    clock: &SimClock,
    max_substep_secs: f32,
) -> Option<(u32, f32)> {
    let scale = clock.effective_scale();
    if !scale.is_finite() || !base_dt.is_finite() || scale <= 0.0 || base_dt <= 0.0 {
        return None;
    }

    // Substep by the 1x timestep (capped at max_substep_secs) so 1x, 4x, and 16x
    // execute identical deterministic steps with zero Euler drift or instability.
    let max_substep = f64::from(max_substep_secs).max(1e-4);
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

/// Computes the deterministic substep count and per-substep delta time for `FixedUpdate`.
pub(crate) fn compute_sim_substeps(
    time: &Time<Fixed>,
    clock: &SimClock,
    config: &AtmosphereFireConfig,
) -> Option<(u32, f32)> {
    compute_substeps(time.delta_secs_f64(), clock, config.max_substep_secs)
}

/// `FixedUpdate` system advancing atmosphere diffusion, vacuum venting, and fire cellular
/// automata across all `ShipInteriorGrid` entities, scaled by `SimClock::effective_scale()`.
pub fn atmosphere_and_fire_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    config: Res<AtmosphereFireConfig>,
    registry: Option<Res<DataRegistry>>,
    mut grids: Query<&mut ShipInteriorGrid>,
) {
    let Some((total_steps, step_dt)) = compute_sim_substeps(&time, &clock, &config) else {
        return;
    };
    let gas_defs = registry.as_deref().map(|r| &r.gases);

    for mut grid in &mut grids {
        for _ in 0..total_steps {
            step_atmosphere_and_fire(&mut grid, step_dt, &config, gas_defs);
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
    gas_defs: Option<&HashMap<String, GasDef>>,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }

    let Some((width, height)) = valid_grid_dimensions(grid) else {
        return;
    };

    let permeable: Vec<bool> = grid.tiles.iter().map(is_tile_permeable).collect();

    diffuse_gases(grid, width, height, &permeable, dt_secs, config, gas_defs);
    vent_breaches(grid, width, height, &permeable, dt_secs, config);
    vent_deep_scar_leaks(grid, dt_secs, config);
    step_fire(grid, width, height, &permeable, dt_secs, config, gas_defs);
    step_deep_scar_stress(grid, dt_secs, config);
}

fn sanitize_tile_gases(tile: &mut ShipTile) {
    if is_structural_sealed(tile.kind) {
        tile.gases.clear();
        return;
    }
    sanitize_gas_map(&mut tile.gases);
}

fn collect_sorted_gas_ids(grid: &ShipInteriorGrid) -> Vec<String> {
    let mut ids = BTreeSet::new();
    for tile in &grid.tiles {
        for gas_id in tile.gases.keys() {
            ids.insert(gas_id.clone());
        }
    }
    ids.into_iter().collect()
}

fn diffuse_gases(
    grid: &mut ShipInteriorGrid,
    width: usize,
    height: usize,
    permeable: &[bool],
    dt_secs: f32,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
) {
    for tile in &mut grid.tiles {
        sanitize_tile_gases(tile);
    }

    let sorted_gas_ids = collect_sorted_gas_ids(grid);
    let base_rate = sanitize_nonneg(config.o2_diffusion_rate_per_sec);

    for gas_id in sorted_gas_ids {
        let rate_mult = gas_defs
            .and_then(|defs| defs.get(gas_id.as_str()))
            .map_or(1.0, |def| sanitize_nonneg(def.diffusion_rate_mult));
        // Cap per-edge coefficient below 0.25 so 4-neighbor explicit diffusion remains monotonic.
        let diff_coeff = (base_rate * rate_mult * dt_secs).min(0.24);
        if diff_coeff <= 0.0 {
            continue;
        }

        let prev: Vec<f32> = grid.tiles.iter().map(|t| t.gas_pct(&gas_id)).collect();
        let mut delta = vec![0.0_f32; prev.len()];

        for y in 0..height {
            for x in 0..width {
                let idx = y * width + x;
                if !permeable[idx] {
                    continue;
                }
                for_each_cardinal_neighbor(x, y, width, height, |n_idx| {
                    if permeable[n_idx] {
                        delta[idx] += diff_coeff * (prev[n_idx] - prev[idx]);
                    }
                });
            }
        }

        for (idx, tile) in grid.tiles.iter_mut().enumerate() {
            if permeable[idx] {
                tile.set_gas_pct(&gas_id, sanitize_pct(prev[idx] + delta[idx]));
            }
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
                let tile = &mut grid.tiles[idx];
                let mut gas_ids: Vec<String> = tile.gases.keys().cloned().collect();
                gas_ids.sort();
                let total_gas: f32 = gas_ids.iter().map(|id| tile.gas_pct(id)).sum();
                if total_gas > 0.0 {
                    let total_drain =
                        (total_gas * prop_rate + base_rate) * effective_breach * dt_secs;
                    let remaining_ratio = ((total_gas - total_drain) / total_gas).clamp(0.0, 1.0);
                    for gas_id in gas_ids {
                        let current = tile.gas_pct(&gas_id);
                        tile.set_gas_pct(&gas_id, sanitize_pct(current * remaining_ratio));
                    }
                }
            }
        }
    }
}

#[inline]
pub(crate) fn gas_supports_combustion(
    gas_id: &str,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> bool {
    match gas_defs {
        Some(defs) => defs.get(gas_id).is_some_and(|def| def.supports_combustion),
        None => gas_id == "oxygen",
    }
}

/// Returns the total concentration (`%`) of all gases on `tile` that support combustion,
/// summing in deterministic sorted key order (falling back to `"oxygen"` when `gas_defs` is `None`).
pub(crate) fn tile_oxidizer_pct(
    tile: &ShipTile,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> f32 {
    let mut entries: Vec<(&str, f32)> = tile
        .gases
        .keys()
        .filter(|gas_id| gas_supports_combustion(gas_id, gas_defs))
        .filter_map(|gas_id| {
            let pct = tile.gas_pct(gas_id);
            (pct > 0.0).then_some((gas_id.as_str(), pct))
        })
        .collect();
    entries.sort_by_key(|(gas_id, _)| *gas_id);
    entries.into_iter().map(|(_, pct)| pct).sum()
}

fn consume_combustible_gases(
    tile: &mut ShipTile,
    entries: &[(String, f32)],
    oxidizer_total: f32,
    total_consumed: f32,
) {
    if entries.len() == 1 {
        let (gas_id, pct) = &entries[0];
        tile.set_gas_pct(gas_id, sanitize_pct(*pct - total_consumed));
    } else if oxidizer_total > 0.0 {
        for (gas_id, pct) in entries {
            let share = total_consumed * (*pct / oxidizer_total);
            tile.set_gas_pct(gas_id, sanitize_pct(*pct - share));
        }
    }
}

/// Collects all positive combustible gas entries from `gases` sorted deterministically by gas ID,
/// along with their summed concentration (`%`).
pub(crate) fn collect_combustible_gases(
    gases: &HashMap<String, f32>,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> (Vec<(String, f32)>, f32) {
    let mut entries: Vec<(String, f32)> = gases
        .iter()
        .filter(|(gas_id, _)| gas_supports_combustion(gas_id, gas_defs))
        .filter_map(|(gas_id, &raw_pct)| {
            let pct = sanitize_pct(raw_pct);
            (pct > 0.0).then(|| (gas_id.clone(), pct))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let total: f32 = entries.iter().map(|(_, pct)| *pct).sum();
    (entries, total)
}

fn step_fire(
    grid: &mut ShipInteriorGrid,
    width: usize,
    height: usize,
    permeable: &[bool],
    dt_secs: f32,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
) {
    let mut post_vent_oxidizer = Vec::with_capacity(grid.tiles.len());
    let mut combustible_entries = Vec::with_capacity(grid.tiles.len());

    for tile in &grid.tiles {
        let (entries, total) = collect_combustible_gases(&tile.gases, gas_defs);
        post_vent_oxidizer.push(total);
        combustible_entries.push(entries);
    }

    let prev_fire: Vec<f32> = grid
        .tiles
        .iter()
        .map(|t| sanitize_pct(t.fire_intensity))
        .collect();
    let mut next_fire = prev_fire.clone();

    let min_oxidizer = sanitize_pct(config.fire_combustion_min_o2_pct);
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

        let oxidizer = post_vent_oxidizer[idx];
        if oxidizer >= min_oxidizer {
            let total_consumed = o2_consumption * (fire / 100.0) * dt_secs;
            consume_combustible_gases(
                &mut grid.tiles[idx],
                &combustible_entries[idx],
                oxidizer,
                total_consumed,
            );

            let growth = growth_rate * (oxidizer.min(100.0) / 100.0) * dt_secs;
            next_fire[idx] = sanitize_pct(fire + growth);
        } else {
            let decayed = (fire - extinguish_rate * dt_secs).max(0.0);
            next_fire[idx] = if decayed < FIRE_ZERO_EPSILON {
                0.0
            } else {
                decayed
            };
        }
    }

    for y in 0..height {
        for x in 0..width {
            let idx = y * width + x;
            if !permeable[idx]
                || prev_fire[idx] < spread_threshold
                || post_vent_oxidizer[idx] < min_oxidizer
            {
                continue;
            }
            let spread = spread_rate * (prev_fire[idx] / 100.0) * dt_secs;
            for_each_cardinal_neighbor(x, y, width, height, |n_idx| {
                if permeable[n_idx] && post_vent_oxidizer[n_idx] >= min_oxidizer {
                    next_fire[n_idx] = sanitize_pct(next_fire[n_idx] + spread);
                }
            });
        }
    }

    for (idx, tile) in grid.tiles.iter_mut().enumerate() {
        tile.fire_intensity = next_fire[idx];
    }
}

fn vent_deep_scar_leaks(grid: &mut ShipInteriorGrid, dt_secs: f32, config: &AtmosphereFireConfig) {
    let rate_per_level = sanitize_nonneg(config.scar_gas_leak_rate_per_level);
    if rate_per_level <= 0.0 {
        return;
    }
    for tile in &mut grid.tiles {
        if is_structural_sealed(tile.kind) {
            continue;
        }
        let scar_level = tile.clamped_deep_scar_level();
        if scar_level == 0 {
            continue;
        }
        let mut gas_ids: Vec<String> = tile.gases.keys().cloned().collect();
        if gas_ids.is_empty() {
            continue;
        }
        gas_ids.sort();
        let total_gas: f32 = gas_ids.iter().map(|id| tile.gas_pct(id)).sum();
        if total_gas <= 0.0 {
            continue;
        }
        let total_drain = rate_per_level * f32::from(scar_level) * dt_secs;
        let remaining_ratio = ((total_gas - total_drain) / total_gas).clamp(0.0, 1.0);
        for gas_id in gas_ids {
            let current = tile.gas_pct(&gas_id);
            let next = current * remaining_ratio;
            tile.set_gas_pct(
                &gas_id,
                if next < VENT_ZERO_EPSILON {
                    0.0
                } else {
                    sanitize_pct(next)
                },
            );
        }
    }
}

fn step_deep_scar_stress(grid: &mut ShipInteriorGrid, dt_secs: f32, config: &AtmosphereFireConfig) {
    let min_fire = sanitize_pct(config.scar_fire_min_intensity);
    let fire_rate = sanitize_nonneg(config.scar_fire_stress_rate_per_sec);
    let min_breach = sanitize_nonneg(config.scar_breach_min_severity).min(1.0);
    let breach_rate = sanitize_nonneg(config.scar_breach_stress_rate_per_sec);

    for tile in &mut grid.tiles {
        let mut stress_delta = 0.0_f32;
        if !is_structural_sealed(tile.kind) && fire_rate > 0.0 {
            let fire = sanitize_pct(tile.fire_intensity);
            if fire >= min_fire && fire > 0.0 {
                stress_delta += fire_rate * (fire / 100.0) * dt_secs;
            }
        }
        if breach_rate > 0.0 {
            let breach = sanitize_nonneg(tile.breach_severity).min(1.0);
            if breach >= min_breach && breach > 0.0 {
                stress_delta += breach_rate * breach * dt_secs;
            }
        }
        if stress_delta > 0.0 {
            tile.add_scar_stress(stress_delta);
        }
    }
}
