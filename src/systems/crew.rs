//! Deterministic crew A* pathfinding, exertion-scaled O2 consumption,
//! hazard health damage, and repair/firefighting order execution.

use crate::components::{
    BASE_CREW_MAX_HEALTH, CrewExertion, CrewLocation, CrewMember, CrewOrder, CrewStatModifiers,
    GridPos, MAX_CREW_STAT_MULT, MIN_CREW_NONNEG_MULT, MIN_CREW_POSITIVE_MULT, PersistentId,
    ShipInteriorGrid, ShipTile, Submodule, TileKind,
};
use crate::resources::{DataRegistry, SimClock, SpeciesDef};
use crate::systems::atmosphere::{
    AtmosphereFireConfig, compute_sim_substeps, sanitize_nonneg, sanitize_pct,
    step_atmosphere_and_fire, valid_grid_dimensions,
};
use crate::systems::power::step_life_support;
use crate::systems::space_physics::{
    is_mannable_station, is_submodule_powered_and_intact, is_tile_on_submodule,
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

/// Configurable parameters for crew simulation (O2 drain, hazards, movement, and work rates).
#[derive(Resource, Serialize, Deserialize, Debug, Clone)]
pub struct CrewSimConfig {
    /// Walking speed across interior tiles (tiles / s).
    pub move_tiles_per_sec: f32,
    /// Oxygen consumed per second (% O2 / s) when `CrewExertion::Idle`.
    pub idle_o2_drain_per_sec: f32,
    /// Oxygen consumed per second (% O2 / s) when `CrewExertion::Moving`.
    pub moving_o2_drain_per_sec: f32,
    /// Oxygen consumed per second (% O2 / s) when `CrewExertion::Working`.
    pub working_o2_drain_per_sec: f32,
    /// Oxygen consumed per second (% O2 / s) when `CrewExertion::FightingFire`.
    pub fighting_fire_o2_drain_per_sec: f32,
    /// Local `oxygen_pct` below which a tile is considered hypoxic/vacuum hazard.
    pub low_o2_threshold_pct: f32,
    /// Crew health damage per second at 0% O2 (scaled linearly below `low_o2_threshold_pct`).
    pub hypoxia_damage_per_sec: f32,
    /// Crew health damage per second at `fire_intensity == 100.0`.
    pub fire_damage_at_max_per_sec: f32,
    /// `breach_severity` repaired per second during `CrewOrder::RepairTile`.
    pub breach_repair_rate_per_sec: f32,
    /// Progress rate (1 / seconds_needed) for restoring a severed conduit (`conduit_intact = true`).
    pub conduit_repair_rate_per_sec: f32,
    /// Structural `integrity` points restored per second during `CrewOrder::RepairTile`
    /// (capped at `ShipTile::effective_max_integrity()`).
    #[serde(default = "default_integrity_repair_rate")]
    pub integrity_repair_rate_per_sec: f32,
    /// `fire_intensity` suppressed per second during `CrewOrder::FightFire`.
    pub fire_fight_rate_per_sec: f32,
    /// Extra A* traversal cost added to hazardous (vacuum/fire) tiles when `allow_hazards == true`.
    pub hazard_path_penalty: u32,
    /// Optional trait ID -> Phase 1 stat modifier table (empty until `traits.ron` lands).
    #[serde(default)]
    pub trait_modifiers: HashMap<String, CrewStatModifiers>,
}

fn default_integrity_repair_rate() -> f32 {
    15.0
}

impl Default for CrewSimConfig {
    fn default() -> Self {
        Self {
            move_tiles_per_sec: 2.0,
            idle_o2_drain_per_sec: 1.0,
            moving_o2_drain_per_sec: 1.8,
            working_o2_drain_per_sec: 2.5,
            fighting_fire_o2_drain_per_sec: 3.5,
            low_o2_threshold_pct: 20.0,
            hypoxia_damage_per_sec: 8.0,
            fire_damage_at_max_per_sec: 15.0,
            breach_repair_rate_per_sec: 0.5,
            conduit_repair_rate_per_sec: 0.5,
            integrity_repair_rate_per_sec: default_integrity_repair_rate(),
            fire_fight_rate_per_sec: 75.0,
            hazard_path_penalty: 50,
            trait_modifiers: HashMap::new(),
        }
    }
}

/// Computes effective Phase 1 `CrewStatModifiers` multiplicatively
/// (`species baseline × active trait multipliers`) and clamps every field to safe bounds.
pub fn compute_effective_crew_modifiers(
    species_modifiers: CrewStatModifiers,
    trait_modifiers: &[CrewStatModifiers],
) -> CrewStatModifiers {
    let sanitize_factor = |val: f32| {
        if val.is_finite() { val.max(0.0) } else { 1.0 }
    };
    let combine_field = |base: f32, extract: fn(&CrewStatModifiers) -> f32, min: f32| -> f32 {
        let mut product = sanitize_factor(base);
        for tr in trait_modifiers {
            product *= sanitize_factor(extract(tr));
        }
        if product.is_finite() {
            product.clamp(min, MAX_CREW_STAT_MULT)
        } else {
            MAX_CREW_STAT_MULT
        }
    };

    CrewStatModifiers {
        move_speed_mult: combine_field(
            species_modifiers.move_speed_mult,
            |m| m.move_speed_mult,
            MIN_CREW_POSITIVE_MULT,
        ),
        gas_consumption_mult: combine_field(
            species_modifiers.gas_consumption_mult,
            |m| m.gas_consumption_mult,
            MIN_CREW_NONNEG_MULT,
        ),
        work_rate_mult: combine_field(
            species_modifiers.work_rate_mult,
            |m| m.work_rate_mult,
            MIN_CREW_POSITIVE_MULT,
        ),
        firefighting_rate_mult: combine_field(
            species_modifiers.firefighting_rate_mult,
            |m| m.firefighting_rate_mult,
            MIN_CREW_POSITIVE_MULT,
        ),
        hazard_damage_mult: combine_field(
            species_modifiers.hazard_damage_mult,
            |m| m.hazard_damage_mult,
            MIN_CREW_NONNEG_MULT,
        ),
        max_health_mult: combine_field(
            species_modifiers.max_health_mult,
            |m| m.max_health_mult,
            MIN_CREW_POSITIVE_MULT,
        ),
    }
}

/// Resolves effective `CrewStatModifiers` for a species and active trait list.
pub fn resolve_crew_modifiers(
    species: Option<&SpeciesDef>,
    traits: &[String],
    trait_catalog: &HashMap<String, CrewStatModifiers>,
) -> CrewStatModifiers {
    let base = species.map_or_else(CrewStatModifiers::default, |s| s.modifiers);
    if traits.is_empty() || trait_catalog.is_empty() {
        return base.clamped();
    }
    let active_traits: Vec<CrewStatModifiers> = traits
        .iter()
        .filter_map(|id| trait_catalog.get(id).copied())
        .collect();
    compute_effective_crew_modifiers(base, &active_traits)
}

/// Computes the effective maximum health for a `CrewMember` given optional `SpeciesDef` and `CrewStatModifiers`.
pub fn effective_crew_max_health(
    member: &CrewMember,
    species: Option<&SpeciesDef>,
    modifiers: CrewStatModifiers,
) -> f32 {
    let mods = modifiers.clamped();
    let preserve_existing_max =
        species.is_none() && (mods.max_health_mult - 1.0).abs() <= f32::EPSILON;
    let base = if preserve_existing_max && member.max_health.is_finite() && member.max_health > 0.0
    {
        member.max_health
    } else {
        BASE_CREW_MAX_HEALTH
    };
    (base * mods.max_health_mult).max(1.0)
}

/// Returns `true` if a crew member can walk onto `tile`.
///
/// `HullWall`, `Hardpoint`, and closed `BulkheadDoor`/`Airlock` tiles are impassable.
#[inline]
pub fn is_tile_walkable(tile: &ShipTile) -> bool {
    match tile.kind {
        TileKind::Floor | TileKind::Corridor => true,
        TileKind::BulkheadDoor | TileKind::Airlock => tile.door_open,
        TileKind::HullWall | TileKind::Hardpoint => false,
    }
}

/// Returns the baseline breathable gas drain rate (%/s) for `exertion`.
#[inline]
pub(crate) fn exertion_o2_drain_rate(exertion: CrewExertion, config: &CrewSimConfig) -> f32 {
    match exertion {
        CrewExertion::Idle => config.idle_o2_drain_per_sec,
        CrewExertion::Moving => config.moving_o2_drain_per_sec,
        CrewExertion::Working => config.working_o2_drain_per_sec,
        CrewExertion::FightingFire => config.fighting_fire_o2_drain_per_sec,
    }
}

/// Returns `(gas_id, min_safe_pct)` for the active species (defaulting to `"oxygen"`).
#[inline]
pub(crate) fn species_breathable_gas<'a>(
    species: Option<&'a SpeciesDef>,
    config: &CrewSimConfig,
) -> Option<(&'a str, f32)> {
    match species {
        Some(spec) => spec
            .breathable_gas
            .as_ref()
            .map(|b| (b.gas_id.as_str(), b.min_safe_pct)),
        None => Some(("oxygen", config.low_o2_threshold_pct)),
    }
}

/// Returns the clamped `[0.0, 100.0]` percentage of `gas_id` in `gases` (`0.0` if absent/non-finite).
#[inline]
fn map_gas_pct(gases: &HashMap<String, f32>, gas_id: &str) -> f32 {
    gases
        .get(gas_id)
        .copied()
        .filter(|v| v.is_finite())
        .map_or(0.0, |v| v.clamp(0.0, 100.0))
}

/// Returns `true` if `gases` violates breathable minimums, exceeds toxic maximums, or contains
/// non-finite entries for any monitored gas of `species`.
pub(crate) fn is_gas_mix_hazardous_for_species(
    gases: &HashMap<String, f32>,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> bool {
    let has_nonfinite_gas = |gas_id: &str| gases.get(gas_id).is_some_and(|v| !v.is_finite());

    if let Some(spec) = species {
        if let Some(breathable) = &spec.breathable_gas
            && (has_nonfinite_gas(&breathable.gas_id)
                || map_gas_pct(gases, &breathable.gas_id) < sanitize_pct(breathable.min_safe_pct))
        {
            return true;
        }
        for toxic in &spec.toxic_gases {
            if has_nonfinite_gas(&toxic.gas_id)
                || map_gas_pct(gases, &toxic.gas_id) > sanitize_pct(toxic.max_safe_pct)
            {
                return true;
            }
        }
        false
    } else {
        has_nonfinite_gas("oxygen") || map_gas_pct(gases, "oxygen") < config.low_o2_threshold_pct
    }
}

/// Sums toxic gas health damage per second from `gases` in deterministic sorted gas-ID order.
pub(crate) fn toxic_gas_damage_per_sec(
    gases: &HashMap<String, f32>,
    species: Option<&SpeciesDef>,
) -> f32 {
    let Some(spec) = species else {
        return 0.0;
    };
    let mut toxic_refs: Vec<_> = spec.toxic_gases.iter().collect();
    toxic_refs.sort_by(|a, b| a.gas_id.cmp(&b.gas_id));
    let mut total = 0.0_f32;
    for toxic in toxic_refs {
        let max_safe = sanitize_pct(toxic.max_safe_pct);
        let current_pct = sanitize_pct(map_gas_pct(gases, &toxic.gas_id));
        if current_pct > max_safe && max_safe < 100.0 {
            let excess_ratio = ((current_pct - max_safe) / (100.0 - max_safe)).clamp(0.0, 1.0);
            total += sanitize_nonneg(toxic.damage_per_sec) * excess_ratio;
        }
    }
    total
}

/// Returns `true` if `tile` poses fire, hypoxia, or toxic gas hazards for `species`
/// (falling back to `config.low_o2_threshold_pct` on `"oxygen"` when `species` is `None`).
#[inline]
pub fn is_tile_hazardous_for_species(
    tile: &ShipTile,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> bool {
    let fire_unsafe = !tile.fire_intensity.is_finite() || tile.fire_intensity > 0.0;
    if fire_unsafe {
        return true;
    }
    is_gas_mix_hazardous_for_species(&tile.gases, config, species)
}

/// Returns `true` if `tile` has active fire or oxygen below `config.low_o2_threshold_pct`.
#[inline]
pub fn is_tile_hazardous(tile: &ShipTile, config: &CrewSimConfig) -> bool {
    is_tile_hazardous_for_species(tile, config, None)
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct OpenNode {
    f_cost: u32,
    h_cost: u32,
    y: u16,
    x: u16,
}

impl Ord for OpenNode {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap with deterministic tie-breaking by (f_cost, h_cost, y, x).
        other
            .f_cost
            .cmp(&self.f_cost)
            .then_with(|| other.h_cost.cmp(&self.h_cost))
            .then_with(|| other.y.cmp(&self.y))
            .then_with(|| other.x.cmp(&self.x))
    }
}

impl PartialOrd for OpenNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline]
pub(crate) fn manhattan_distance(a: GridPos, b: GridPos) -> u32 {
    u32::from(a.x().abs_diff(b.x())) + u32::from(a.y().abs_diff(b.y()))
}

fn find_crew_path_with_cost(
    grid: &ShipInteriorGrid,
    start: GridPos,
    goal: GridPos,
    allow_hazards: bool,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> Option<(Vec<GridPos>, u32)> {
    let (width, height) = valid_grid_dimensions(grid)?;
    let start_idx = grid.index(start.x(), start.y())?;
    let goal_idx = grid.index(goal.x(), goal.y())?;

    let goal_tile = &grid.tiles[goal_idx];
    if !is_tile_walkable(goal_tile) {
        return None;
    }
    if !allow_hazards && is_tile_hazardous_for_species(goal_tile, config, species) {
        return None;
    }

    if start == goal {
        return Some((Vec::new(), 0));
    }

    let total_tiles = width * height;
    let mut g_score = vec![u32::MAX; total_tiles];
    let mut came_from = vec![usize::MAX; total_tiles];
    let mut closed = vec![false; total_tiles];
    let mut open = BinaryHeap::new();

    g_score[start_idx] = 0;
    open.push(OpenNode {
        f_cost: manhattan_distance(start, goal),
        h_cost: manhattan_distance(start, goal),
        y: start.y(),
        x: start.x(),
    });

    while let Some(current) = open.pop() {
        let cx = usize::from(current.x);
        let cy = usize::from(current.y);
        let cur_idx = cy * width + cx;

        if closed[cur_idx] {
            continue;
        }
        if cur_idx == goal_idx {
            let mut path = Vec::new();
            let mut trace = goal_idx;
            while trace != start_idx {
                let tx = (trace % width) as u16;
                let ty = (trace / width) as u16;
                path.push(GridPos(tx, ty));
                trace = came_from[trace];
                if trace == usize::MAX {
                    return None;
                }
            }
            path.reverse();
            return Some((path, g_score[goal_idx]));
        }

        closed[cur_idx] = true;
        let cur_g = g_score[cur_idx];

        let neighbors: [(Option<usize>, Option<usize>); 4] = [
            (Some(cx), cy.checked_sub(1)),
            (cx.checked_add(1).filter(|&nx| nx < width), Some(cy)),
            (Some(cx), cy.checked_add(1).filter(|&ny| ny < height)),
            (cx.checked_sub(1), Some(cy)),
        ];

        for (nx_opt, ny_opt) in neighbors {
            let (Some(nx), Some(ny)) = (nx_opt, ny_opt) else {
                continue;
            };
            let n_idx = ny * width + nx;
            if closed[n_idx] {
                continue;
            }
            let n_tile = &grid.tiles[n_idx];
            if !is_tile_walkable(n_tile) {
                continue;
            }
            let hazardous = is_tile_hazardous_for_species(n_tile, config, species);
            if !allow_hazards && hazardous {
                continue;
            }

            let step_cost = if hazardous {
                1_u32.saturating_add(config.hazard_path_penalty)
            } else {
                1
            };
            let tentative_g = cur_g.saturating_add(step_cost);
            if tentative_g < g_score[n_idx] {
                g_score[n_idx] = tentative_g;
                came_from[n_idx] = cur_idx;
                let n_pos = GridPos(nx as u16, ny as u16);
                let h = manhattan_distance(n_pos, goal);
                open.push(OpenNode {
                    f_cost: tentative_g.saturating_add(h),
                    h_cost: h,
                    y: n_pos.y(),
                    x: n_pos.x(),
                });
            }
        }
    }

    None
}

/// Deterministic A* pathfinder on `ShipInteriorGrid` aware of `SpeciesDef` hazards.
pub fn find_crew_path_for_species(
    grid: &ShipInteriorGrid,
    start: GridPos,
    goal: GridPos,
    allow_hazards: bool,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> Option<Vec<GridPos>> {
    find_crew_path_with_cost(grid, start, goal, allow_hazards, config, species)
        .map(|(path, _)| path)
}

/// Deterministic A* pathfinder on `ShipInteriorGrid`.
///
/// Routes orthogonally around `HullWall`, `Hardpoint`, and closed `BulkheadDoor`/`Airlock` tiles.
/// Avoids vacuum (`oxygen_pct < low_o2_threshold_pct`) and fire (`fire_intensity > 0.0`) tiles
/// strictly when `allow_hazards == false`, and strongly prefers safe detours when `allow_hazards == true`.
/// Returns the step sequence excluding `start` and including `goal`, or `None` if unreachable.
pub fn find_crew_path(
    grid: &ShipInteriorGrid,
    start: GridPos,
    goal: GridPos,
    allow_hazards: bool,
    config: &CrewSimConfig,
) -> Option<Vec<GridPos>> {
    find_crew_path_for_species(grid, start, goal, allow_hazards, config, None)
}

fn reset_to_idle(member: &mut CrewMember, loc: &mut CrewLocation, exertion: &mut CrewExertion) {
    member.current_order = CrewOrder::FollowDepartmentStance;
    loc.path.clear();
    loc.move_progress = 0.0;
    loc.work_progress = 0.0;
    *exertion = CrewExertion::Idle;
}

/// Species-aware variant of `find_path_to_work_target`.
pub fn find_path_to_work_target_for_species(
    grid: &ShipInteriorGrid,
    start: GridPos,
    target: GridPos,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> Option<Vec<GridPos>> {
    let target_tile = grid.get(target.x(), target.y())?;
    if is_tile_walkable(target_tile) {
        return find_crew_path_for_species(grid, start, target, true, config, species);
    }

    let (width, height) = valid_grid_dimensions(grid)?;
    let tx = usize::from(target.x());
    let ty = usize::from(target.y());
    let candidates = [
        (Some(tx), ty.checked_sub(1)),
        (tx.checked_add(1).filter(|&nx| nx < width), Some(ty)),
        (Some(tx), ty.checked_add(1).filter(|&ny| ny < height)),
        (tx.checked_sub(1), Some(ty)),
    ];

    let mut best: Option<(u32, GridPos, Vec<GridPos>)> = None;
    for (nx_opt, ny_opt) in candidates {
        let (Some(nx), Some(ny)) = (nx_opt, ny_opt) else {
            continue;
        };
        let goal = GridPos(nx as u16, ny as u16);
        let Some((path, cost)) = find_crew_path_with_cost(grid, start, goal, true, config, species)
        else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some((best_cost, best_goal, _)) => {
                (cost, goal.y(), goal.x()) < (*best_cost, best_goal.y(), best_goal.x())
            }
        };
        if replace {
            best = Some((cost, goal, path));
        }
    }
    best.map(|(_, _, path)| path)
}

/// Finds a deterministic A* path to `target` if walkable, or to the best adjacent walkable tile
/// (ordered by `(cost, goal.y, goal.x)`) when `target` is unwalkable (e.g., breached `HullWall`).
pub fn find_path_to_work_target(
    grid: &ShipInteriorGrid,
    start: GridPos,
    target: GridPos,
    config: &CrewSimConfig,
) -> Option<Vec<GridPos>> {
    find_path_to_work_target_for_species(grid, start, target, config, None)
}

/// Species-aware variant of `compute_crew_order_path`.
pub fn compute_crew_order_path_for_species(
    grid: &ShipInteriorGrid,
    start: GridPos,
    order: &CrewOrder,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> Option<Vec<GridPos>> {
    match *order {
        CrewOrder::FollowDepartmentStance
        | CrewOrder::TreatPatient(_)
        | CrewOrder::ManStation(_) => Some(Vec::new()),
        CrewOrder::MoveToTile { x, y } => {
            grid.get(x, y)?;
            let target = GridPos(x, y);
            if start == target {
                Some(Vec::new())
            } else {
                find_crew_path_for_species(grid, start, target, true, config, species)
            }
        }
        CrewOrder::RepairTile { x, y } | CrewOrder::FightFire { x, y } => {
            let tile = grid.get(x, y)?;
            let target = GridPos(x, y);
            if start == target
                || (!is_tile_walkable(tile) && manhattan_distance(start, target) == 1)
            {
                Some(Vec::new())
            } else {
                find_path_to_work_target_for_species(grid, start, target, config, species)
            }
        }
    }
}

/// Resolves the best walkable tile within `sub`'s footprint and the A* path from `start` to it.
pub fn resolve_station_target_tile_for_species(
    grid: &ShipInteriorGrid,
    start: GridPos,
    sub: &Submodule,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> Option<(GridPos, Vec<GridPos>)> {
    valid_grid_dimensions(grid)?;
    if is_tile_on_submodule(grid, sub, start) {
        return Some((start, Vec::new()));
    }

    let end_x = sub
        .grid_pos
        .x()
        .saturating_add(sub.footprint.width)
        .min(grid.width);
    let end_y = sub
        .grid_pos
        .y()
        .saturating_add(sub.footprint.height)
        .min(grid.height);

    let mut best: Option<(u32, GridPos, Vec<GridPos>)> = None;
    for ty in sub.grid_pos.y()..end_y {
        for tx in sub.grid_pos.x()..end_x {
            let candidate = GridPos(tx, ty);
            if !grid.get(tx, ty).is_some_and(is_tile_walkable) {
                continue;
            }
            let Some((path, cost)) =
                find_crew_path_with_cost(grid, start, candidate, true, config, species)
            else {
                continue;
            };
            let replace = match &best {
                None => true,
                Some((best_cost, best_goal, _)) => {
                    (cost, candidate.y(), candidate.x())
                        < (*best_cost, best_goal.y(), best_goal.x())
                }
            };
            if replace {
                best = Some((cost, candidate, path));
            }
        }
    }

    best.map(|(_, goal, path)| (goal, path))
}

/// Computes the deterministic A* path for a `CrewOrder` from `start` on `grid`.
///
/// Returns `Some(Vec::new())` when already in position or for non-movement orders,
/// or `None` if the target tile is invalid or unreachable.
pub fn compute_crew_order_path(
    grid: &ShipInteriorGrid,
    start: GridPos,
    order: &CrewOrder,
    config: &CrewSimConfig,
) -> Option<Vec<GridPos>> {
    compute_crew_order_path_for_species(grid, start, order, config, None)
}

fn path_is_still_walkable(grid: &ShipInteriorGrid, path: &[GridPos]) -> bool {
    !path.is_empty()
        && path
            .iter()
            .all(|pos| grid.get(pos.x(), pos.y()).is_some_and(is_tile_walkable))
}

#[allow(clippy::too_many_arguments)]
fn advance_movement_toward(
    grid: &ShipInteriorGrid,
    loc: &mut CrewLocation,
    exertion: &mut CrewExertion,
    target: GridPos,
    allow_adjacent_if_blocked: bool,
    dt_secs: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
    modifiers: CrewStatModifiers,
) {
    let target_walkable = grid
        .get(target.x(), target.y())
        .is_some_and(is_tile_walkable);
    let path_endpoint_matches = loc.path.last().is_some_and(|&end| {
        if target_walkable || !allow_adjacent_if_blocked {
            end == target
        } else {
            manhattan_distance(end, target) == 1
        }
    });

    if !path_endpoint_matches || !path_is_still_walkable(grid, &loc.path) {
        let new_path = if allow_adjacent_if_blocked {
            find_path_to_work_target_for_species(grid, loc.tile, target, config, species)
        } else {
            find_crew_path_for_species(grid, loc.tile, target, true, config, species)
        };
        let Some(new_path) = new_path else {
            loc.path.clear();
            loc.move_progress = 0.0;
            *exertion = CrewExertion::Idle;
            return;
        };
        loc.path = new_path;
        loc.move_progress = 0.0;
    }

    if loc.path.is_empty() {
        loc.move_progress = 0.0;
        *exertion = CrewExertion::Idle;
        return;
    }

    *exertion = CrewExertion::Moving;
    let speed = sanitize_nonneg(config.move_tiles_per_sec) * modifiers.move_speed_mult;
    if speed <= 0.0 {
        return;
    }
    loc.move_progress = sanitize_nonneg(loc.move_progress) + speed * dt_secs;

    while loc.move_progress >= 1.0 && !loc.path.is_empty() {
        let next = loc.path[0];
        if grid.get(next.x(), next.y()).is_some_and(is_tile_walkable) {
            loc.tile = loc.path.remove(0);
            loc.move_progress -= 1.0;
        } else {
            loc.path.clear();
            loc.move_progress = 0.0;
            break;
        }
    }

    if loc.path.is_empty() {
        loc.move_progress = 0.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn step_crew_order(
    grid: &mut ShipInteriorGrid,
    member: &mut CrewMember,
    loc: &mut CrewLocation,
    exertion: &mut CrewExertion,
    dt_secs: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
    modifiers: CrewStatModifiers,
    submodules: &[(&PersistentId, &Submodule)],
) {
    match member.current_order {
        CrewOrder::FollowDepartmentStance | CrewOrder::TreatPatient(_) => {
            loc.path.clear();
            loc.move_progress = 0.0;
            loc.work_progress = 0.0;
            *exertion = CrewExertion::Idle;
        }
        CrewOrder::ManStation(station_id) => {
            loc.work_progress = 0.0;
            let Some((_, sub)) = submodules
                .iter()
                .find(|(pid, s)| **pid == station_id && s.ship_id == loc.ship_id)
            else {
                reset_to_idle(member, loc, exertion);
                return;
            };
            if !is_mannable_station(sub.category) || !sub.health.is_finite() || sub.health <= 0.0 {
                reset_to_idle(member, loc, exertion);
                return;
            }

            if !is_tile_on_submodule(grid, sub, loc.tile) {
                let Some((target, _)) =
                    resolve_station_target_tile_for_species(grid, loc.tile, sub, config, species)
                else {
                    loc.path.clear();
                    loc.move_progress = 0.0;
                    *exertion = CrewExertion::Idle;
                    return;
                };
                advance_movement_toward(
                    grid, loc, exertion, target, false, dt_secs, config, species, modifiers,
                );
            }

            if is_tile_on_submodule(grid, sub, loc.tile) {
                loc.path.clear();
                loc.move_progress = 0.0;
                *exertion = if is_submodule_powered_and_intact(grid, sub) {
                    CrewExertion::Working
                } else {
                    CrewExertion::Idle
                };
            }
        }
        CrewOrder::MoveToTile { x, y } => {
            loc.work_progress = 0.0;
            let target = GridPos(x, y);
            if grid.index(x, y).is_none() {
                reset_to_idle(member, loc, exertion);
                return;
            }
            if loc.tile == target {
                reset_to_idle(member, loc, exertion);
                return;
            }
            advance_movement_toward(
                grid, loc, exertion, target, false, dt_secs, config, species, modifiers,
            );
            if loc.tile == target {
                reset_to_idle(member, loc, exertion);
            }
        }
        CrewOrder::RepairTile { x, y } => {
            let target = GridPos(x, y);
            let Some(tile_info) = grid.get(x, y).map(|t| {
                (
                    t.kind,
                    is_tile_walkable(t),
                    sanitize_nonneg(t.breach_severity),
                    t.conduit_intact,
                    sanitize_nonneg(t.integrity),
                    t.effective_max_integrity(),
                )
            }) else {
                reset_to_idle(member, loc, exertion);
                return;
            };
            let (kind, target_walkable, breach_sev, conduit_intact, integrity, eff_max) = tile_info;
            let needs_breach = breach_sev > 0.0;
            let needs_conduit = kind.supports_conduit() && !conduit_intact;
            let needs_integrity = integrity < eff_max;
            if !needs_breach && !needs_conduit && !needs_integrity {
                reset_to_idle(member, loc, exertion);
                return;
            }

            let in_position = loc.tile == target
                || (!target_walkable && manhattan_distance(loc.tile, target) == 1);
            if !in_position {
                loc.work_progress = 0.0;
                advance_movement_toward(
                    grid, loc, exertion, target, true, dt_secs, config, species, modifiers,
                );
                return;
            }

            loc.path.clear();
            loc.move_progress = 0.0;
            *exertion = CrewExertion::Working;

            if let Some(tile) = grid.get_mut(x, y) {
                tile.breach_severity = sanitize_nonneg(tile.breach_severity);
                let cap = tile.effective_max_integrity();
                if tile.breach_severity > 0.0 {
                    let rate = sanitize_nonneg(config.breach_repair_rate_per_sec)
                        * modifiers.work_rate_mult;
                    let next = (tile.breach_severity - rate * dt_secs).max(0.0);
                    tile.breach_severity = if next < 1e-4 { 0.0 } else { next };
                } else if tile.kind.supports_conduit() && !tile.conduit_intact {
                    let rate = sanitize_nonneg(config.conduit_repair_rate_per_sec)
                        * modifiers.work_rate_mult;
                    loc.work_progress = sanitize_nonneg(loc.work_progress) + rate * dt_secs;
                    if loc.work_progress >= 1.0 {
                        tile.conduit_intact = true;
                        loc.work_progress = 0.0;
                    }
                } else {
                    let cur = sanitize_nonneg(tile.integrity);
                    if cur < cap {
                        let rate = sanitize_nonneg(config.integrity_repair_rate_per_sec)
                            * modifiers.work_rate_mult;
                        let next = (cur + rate * dt_secs).min(cap);
                        tile.integrity = if next >= cap - 1e-4 { cap } else { next };
                    }
                }

                let done = tile.breach_severity == 0.0
                    && (!tile.kind.supports_conduit() || tile.conduit_intact)
                    && sanitize_nonneg(tile.integrity) >= cap;
                if done {
                    reset_to_idle(member, loc, exertion);
                }
            }
        }
        CrewOrder::FightFire { x, y } => {
            loc.work_progress = 0.0;
            let target = GridPos(x, y);
            let Some((target_walkable, fire_intensity)) = grid
                .get(x, y)
                .map(|t| (is_tile_walkable(t), sanitize_pct(t.fire_intensity)))
            else {
                reset_to_idle(member, loc, exertion);
                return;
            };
            if fire_intensity <= 0.0 {
                if let Some(tile) = grid.get_mut(x, y) {
                    tile.fire_intensity = 0.0;
                }
                reset_to_idle(member, loc, exertion);
                return;
            }

            let in_position = loc.tile == target
                || (!target_walkable && manhattan_distance(loc.tile, target) == 1);
            if !in_position {
                advance_movement_toward(
                    grid, loc, exertion, target, true, dt_secs, config, species, modifiers,
                );
                return;
            }

            loc.path.clear();
            loc.move_progress = 0.0;
            *exertion = CrewExertion::FightingFire;

            if let Some(tile) = grid.get_mut(x, y) {
                let current_fire = sanitize_pct(tile.fire_intensity);
                let rate = sanitize_nonneg(config.fire_fight_rate_per_sec)
                    * modifiers.firefighting_rate_mult;
                let next = (current_fire - rate * dt_secs).max(0.0);
                tile.fire_intensity = if next < 1e-4 { 0.0 } else { next };
                if tile.fire_intensity == 0.0 {
                    reset_to_idle(member, loc, exertion);
                }
            }
        }
    }
}

/// Applies one deterministic substep of species-aware respiration, byproduct emission,
/// hypoxia/toxic/fire health damage, and `max_health` clamping for an active (`health > 0.0`) crew member.
#[allow(clippy::too_many_arguments)]
pub fn step_crew_respiration_and_health(
    grid: &mut ShipInteriorGrid,
    member: &mut CrewMember,
    loc: &CrewLocation,
    exertion: CrewExertion,
    dt_secs: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
    modifiers: CrewStatModifiers,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    if valid_grid_dimensions(grid).is_none() {
        return;
    }

    let mods = modifiers.clamped();
    let max_hp = effective_crew_max_health(member, species, mods);
    member.max_health = max_hp;

    if !member.health.is_finite() || member.health <= 0.0 {
        member.health = 0.0;
        return;
    }
    member.health = member.health.clamp(0.0, max_hp);

    let Some(tile) = grid.get_mut(loc.tile.x(), loc.tile.y()) else {
        return;
    };

    let base_drain_rate = exertion_o2_drain_rate(exertion, config);
    let breathable = species_breathable_gas(species, config);

    let mut health_loss = 0.0_f32;
    if let Some((gas_id, min_safe_pct)) = breathable {
        let current_pct = sanitize_pct(tile.gas_pct(gas_id));
        let drain = sanitize_nonneg(base_drain_rate) * mods.gas_consumption_mult * dt_secs;
        let next_pct = sanitize_pct(current_pct - drain);
        tile.set_gas_pct(gas_id, next_pct);

        let threshold = sanitize_pct(min_safe_pct);
        if threshold > 0.0 && next_pct < threshold {
            let deficit_ratio = ((threshold - next_pct) / threshold).clamp(0.0, 1.0);
            health_loss += sanitize_nonneg(config.hypoxia_damage_per_sec) * deficit_ratio * dt_secs;
        }
    }

    health_loss += toxic_gas_damage_per_sec(&tile.gases, species) * dt_secs;

    let fire = sanitize_pct(tile.fire_intensity);
    if fire > 0.0 {
        health_loss +=
            sanitize_nonneg(config.fire_damage_at_max_per_sec) * (fire / 100.0) * dt_secs;
    }

    let scaled_loss = health_loss * mods.hazard_damage_mult;
    if scaled_loss > 0.0 {
        member.health = (member.health - scaled_loss).clamp(0.0, max_hp);
    }

    if member.health > 0.0
        && let Some(spec) = species
        && let Some(byproduct) = &spec.respiratory_byproduct
    {
        let emit = sanitize_nonneg(byproduct.emission_rate_per_sec) * dt_secs;
        if emit > 0.0 {
            let current = sanitize_pct(tile.gas_pct(&byproduct.gas_id));
            tile.set_gas_pct(&byproduct.gas_id, sanitize_pct(current + emit));
        }
    }
}

/// Applies one deterministic substep of local O2 consumption and low-O2 / fire health damage
/// for a single active (`health > 0.0`) crew member using default Human/config parameters.
pub fn step_crew_o2_and_health(
    grid: &mut ShipInteriorGrid,
    member: &mut CrewMember,
    loc: &CrewLocation,
    exertion: CrewExertion,
    dt_secs: f32,
    config: &CrewSimConfig,
) {
    step_crew_respiration_and_health(
        grid,
        member,
        loc,
        exertion,
        dt_secs,
        config,
        None,
        CrewStatModifiers::default(),
    );
}

/// Advances all crew simulation (respiration, byproduct emission, hazard health damage,
/// and species/trait-scaled order execution including station manning) for one deterministic
/// substep on a single ship.
pub fn step_crew_on_ship_with_stations(
    grid: &mut ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    crew: &mut [(&mut CrewMember, &mut CrewLocation, &mut CrewExertion)],
    submodules: &[(&PersistentId, &Submodule)],
    dt_secs: f32,
    config: &CrewSimConfig,
    species_defs: Option<&HashMap<String, SpeciesDef>>,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    let Some(ship_pid) = ship_pid else {
        return;
    };
    if valid_grid_dimensions(grid).is_none() {
        return;
    }

    for (member, loc, exertion) in crew.iter_mut() {
        if loc.ship_id != ship_pid {
            continue;
        }
        let species = species_defs.and_then(|map| map.get(&member.species_id));
        let modifiers = resolve_crew_modifiers(species, &member.traits, &config.trait_modifiers);
        let max_hp = effective_crew_max_health(member, species, modifiers);
        member.max_health = max_hp;

        if !member.health.is_finite() || member.health <= 0.0 {
            member.health = 0.0;
            loc.path.clear();
            loc.move_progress = 0.0;
            loc.work_progress = 0.0;
            **exertion = CrewExertion::Idle;
            continue;
        }
        member.health = member.health.clamp(0.0, max_hp);

        step_crew_order(
            grid, member, loc, exertion, dt_secs, config, species, modifiers, submodules,
        );
        step_crew_respiration_and_health(
            grid, member, loc, **exertion, dt_secs, config, species, modifiers,
        );
    }
}

/// Advances all crew simulation (respiration, byproduct emission, hazard health damage,
/// and species/trait-scaled order execution) for one deterministic substep on a single ship.
pub fn step_crew_on_ship(
    grid: &mut ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    crew: &mut [(&mut CrewMember, &mut CrewLocation, &mut CrewExertion)],
    dt_secs: f32,
    config: &CrewSimConfig,
    species_defs: Option<&HashMap<String, SpeciesDef>>,
) {
    step_crew_on_ship_with_stations(grid, ship_pid, crew, &[], dt_secs, config, species_defs);
}

/// Unified `FixedUpdate` interior simulation system running Life Support, crew actions/respiration/health,
/// and atmosphere/fire cellular automata in lockstep deterministic substeps scaled by `SimClock`.
#[allow(clippy::too_many_arguments)]
pub fn interior_simulation_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    atmo_config: Res<AtmosphereFireConfig>,
    crew_config: Res<CrewSimConfig>,
    registry: Option<Res<DataRegistry>>,
    mut ships: Query<(Option<&PersistentId>, &mut ShipInteriorGrid)>,
    submodules: Query<(&PersistentId, &Submodule)>,
    mut crew_query: Query<(
        &PersistentId,
        &mut CrewMember,
        &mut CrewLocation,
        &mut CrewExertion,
    )>,
) {
    let Some((total_steps, step_dt)) = compute_sim_substeps(&time, &clock, &atmo_config) else {
        return;
    };
    let gas_defs = registry.as_deref().map(|r| &r.gases);
    let species_defs = registry.as_deref().map(|r| &r.species);

    let mut subs_by_ship_stations: HashMap<PersistentId, Vec<(&PersistentId, &Submodule)>> =
        HashMap::new();
    let mut subs_by_ship: HashMap<PersistentId, Vec<&Submodule>> = HashMap::new();
    for (pid, sub) in &submodules {
        subs_by_ship_stations
            .entry(sub.ship_id)
            .or_default()
            .push((pid, sub));
        subs_by_ship.entry(sub.ship_id).or_default().push(sub);
    }

    let mut crew_items: Vec<_> = crew_query.iter_mut().collect();
    crew_items.sort_by_key(|(pid, _, _, _)| pid.0);

    for (ship_pid, mut grid) in &mut ships {
        let ship_subs: &[&Submodule] = ship_pid
            .and_then(|pid| subs_by_ship.get(pid))
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let ship_station_subs: &[(&PersistentId, &Submodule)] = ship_pid
            .and_then(|pid| subs_by_ship_stations.get(pid))
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        if let Some(pid) = ship_pid {
            let mut ship_crew_refs: Vec<(&mut CrewMember, &mut CrewLocation, &mut CrewExertion)> =
                crew_items
                    .iter_mut()
                    .filter(|(_, _, loc, _)| loc.ship_id == *pid)
                    .map(|(_, member, loc, exertion)| {
                        (member.as_mut(), loc.as_mut(), exertion.as_mut())
                    })
                    .collect();

            for _ in 0..total_steps {
                step_life_support(&mut grid, Some(*pid), ship_subs, step_dt);
                step_crew_on_ship_with_stations(
                    &mut grid,
                    Some(*pid),
                    &mut ship_crew_refs,
                    ship_station_subs,
                    step_dt,
                    &crew_config,
                    species_defs,
                );
                step_atmosphere_and_fire(&mut grid, step_dt, &atmo_config, gas_defs);
            }
        } else {
            for _ in 0..total_steps {
                step_atmosphere_and_fire(&mut grid, step_dt, &atmo_config, gas_defs);
            }
        }
    }
}
