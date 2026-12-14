//! Deterministic crew A* pathfinding, exertion-scaled O2 consumption,
//! hazard health damage, and repair/firefighting order execution.

use crate::components::{
    CrewExertion, CrewLocation, CrewMember, CrewOrder, GridPos, PersistentId, ShipInteriorGrid,
    ShipTile, Submodule, TileKind,
};
use crate::resources::{DataRegistry, SimClock};
use crate::systems::atmosphere::{
    AtmosphereFireConfig, compute_sim_substeps, sanitize_nonneg, sanitize_pct,
    step_atmosphere_and_fire, valid_grid_dimensions,
};
use crate::systems::power::step_life_support;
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
    /// `fire_intensity` suppressed per second during `CrewOrder::FightFire`.
    pub fire_fight_rate_per_sec: f32,
    /// Extra A* traversal cost added to hazardous (vacuum/fire) tiles when `allow_hazards == true`.
    pub hazard_path_penalty: u32,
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
            fire_fight_rate_per_sec: 75.0,
            hazard_path_penalty: 50,
        }
    }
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

/// Returns `true` if `tile` has active fire or oxygen below `config.low_o2_threshold_pct`.
#[inline]
pub fn is_tile_hazardous(tile: &ShipTile, config: &CrewSimConfig) -> bool {
    let fire_unsafe = !tile.fire_intensity.is_finite() || tile.fire_intensity > 0.0;
    let o2_raw_nonfinite = tile.gases.get("oxygen").is_some_and(|v| !v.is_finite());
    let o2_unsafe = o2_raw_nonfinite || tile.gas_pct("oxygen") < config.low_o2_threshold_pct;
    fire_unsafe || o2_unsafe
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
) -> Option<(Vec<GridPos>, u32)> {
    let (width, height) = valid_grid_dimensions(grid)?;
    let start_idx = grid.index(start.x(), start.y())?;
    let goal_idx = grid.index(goal.x(), goal.y())?;

    let goal_tile = &grid.tiles[goal_idx];
    if !is_tile_walkable(goal_tile) {
        return None;
    }
    if !allow_hazards && is_tile_hazardous(goal_tile, config) {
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
            let hazardous = is_tile_hazardous(n_tile, config);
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
    find_crew_path_with_cost(grid, start, goal, allow_hazards, config).map(|(path, _)| path)
}

fn reset_to_idle(member: &mut CrewMember, loc: &mut CrewLocation, exertion: &mut CrewExertion) {
    member.current_order = CrewOrder::FollowDepartmentStance;
    loc.path.clear();
    loc.move_progress = 0.0;
    loc.work_progress = 0.0;
    *exertion = CrewExertion::Idle;
}

/// Finds a deterministic A* path to `target` if walkable, or to the best adjacent walkable tile
/// (ordered by `(cost, goal.y, goal.x)`) when `target` is unwalkable (e.g., breached `HullWall`).
pub fn find_path_to_work_target(
    grid: &ShipInteriorGrid,
    start: GridPos,
    target: GridPos,
    config: &CrewSimConfig,
) -> Option<Vec<GridPos>> {
    let target_tile = grid.get(target.x(), target.y())?;
    if is_tile_walkable(target_tile) {
        return find_crew_path(grid, start, target, true, config);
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
        let Some((path, cost)) = find_crew_path_with_cost(grid, start, goal, true, config) else {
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
    match *order {
        CrewOrder::FollowDepartmentStance | CrewOrder::TreatPatient(_) => Some(Vec::new()),
        CrewOrder::MoveToTile { x, y } => {
            grid.get(x, y)?;
            let target = GridPos(x, y);
            if start == target {
                Some(Vec::new())
            } else {
                find_crew_path(grid, start, target, true, config)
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
                find_path_to_work_target(grid, start, target, config)
            }
        }
    }
}

fn path_is_still_walkable(grid: &ShipInteriorGrid, path: &[GridPos]) -> bool {
    !path.is_empty()
        && path
            .iter()
            .all(|pos| grid.get(pos.x(), pos.y()).is_some_and(is_tile_walkable))
}

fn advance_movement_toward(
    grid: &ShipInteriorGrid,
    loc: &mut CrewLocation,
    exertion: &mut CrewExertion,
    target: GridPos,
    allow_adjacent_if_blocked: bool,
    dt_secs: f32,
    config: &CrewSimConfig,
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
            find_path_to_work_target(grid, loc.tile, target, config)
        } else {
            find_crew_path(grid, loc.tile, target, true, config)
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
    let speed = sanitize_nonneg(config.move_tiles_per_sec);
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

fn step_crew_order(
    grid: &mut ShipInteriorGrid,
    member: &mut CrewMember,
    loc: &mut CrewLocation,
    exertion: &mut CrewExertion,
    dt_secs: f32,
    config: &CrewSimConfig,
) {
    match member.current_order {
        CrewOrder::FollowDepartmentStance | CrewOrder::TreatPatient(_) => {
            loc.path.clear();
            loc.move_progress = 0.0;
            loc.work_progress = 0.0;
            *exertion = CrewExertion::Idle;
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
            advance_movement_toward(grid, loc, exertion, target, false, dt_secs, config);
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
                )
            }) else {
                reset_to_idle(member, loc, exertion);
                return;
            };
            let (kind, target_walkable, breach_sev, conduit_intact) = tile_info;
            let needs_breach = breach_sev > 0.0;
            let needs_conduit = kind.supports_conduit() && !conduit_intact;
            if !needs_breach && !needs_conduit {
                reset_to_idle(member, loc, exertion);
                return;
            }

            let in_position = loc.tile == target
                || (!target_walkable && manhattan_distance(loc.tile, target) == 1);
            if !in_position {
                loc.work_progress = 0.0;
                advance_movement_toward(grid, loc, exertion, target, true, dt_secs, config);
                return;
            }

            loc.path.clear();
            loc.move_progress = 0.0;
            *exertion = CrewExertion::Working;

            if let Some(tile) = grid.get_mut(x, y) {
                tile.breach_severity = sanitize_nonneg(tile.breach_severity);
                if tile.breach_severity > 0.0 {
                    let next = (tile.breach_severity
                        - sanitize_nonneg(config.breach_repair_rate_per_sec) * dt_secs)
                        .max(0.0);
                    tile.breach_severity = if next < 1e-4 { 0.0 } else { next };
                } else if tile.kind.supports_conduit() && !tile.conduit_intact {
                    loc.work_progress = sanitize_nonneg(loc.work_progress)
                        + sanitize_nonneg(config.conduit_repair_rate_per_sec) * dt_secs;
                    if loc.work_progress >= 1.0 {
                        tile.conduit_intact = true;
                        loc.work_progress = 0.0;
                    }
                }

                let done = tile.breach_severity == 0.0
                    && (!tile.kind.supports_conduit() || tile.conduit_intact);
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
                advance_movement_toward(grid, loc, exertion, target, true, dt_secs, config);
                return;
            }

            loc.path.clear();
            loc.move_progress = 0.0;
            *exertion = CrewExertion::FightingFire;

            if let Some(tile) = grid.get_mut(x, y) {
                let current_fire = sanitize_pct(tile.fire_intensity);
                let next = (current_fire
                    - sanitize_nonneg(config.fire_fight_rate_per_sec) * dt_secs)
                    .max(0.0);
                tile.fire_intensity = if next < 1e-4 { 0.0 } else { next };
                if tile.fire_intensity == 0.0 {
                    reset_to_idle(member, loc, exertion);
                }
            }
        }
    }
}

/// Applies one deterministic substep of local O2 consumption and low-O2 / fire health damage
/// for a single active (`health > 0.0`) crew member.
pub fn step_crew_o2_and_health(
    grid: &mut ShipInteriorGrid,
    member: &mut CrewMember,
    loc: &CrewLocation,
    exertion: CrewExertion,
    dt_secs: f32,
    config: &CrewSimConfig,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    if valid_grid_dimensions(grid).is_none() {
        return;
    }

    if !member.health.is_finite() || member.health <= 0.0 {
        member.health = 0.0;
        return;
    }

    let Some(tile) = grid.get_mut(loc.tile.x(), loc.tile.y()) else {
        return;
    };

    let drain_rate = match exertion {
        CrewExertion::Idle => config.idle_o2_drain_per_sec,
        CrewExertion::Moving => config.moving_o2_drain_per_sec,
        CrewExertion::Working => config.working_o2_drain_per_sec,
        CrewExertion::FightingFire => config.fighting_fire_o2_drain_per_sec,
    };
    let current_o2 = sanitize_pct(tile.gas_pct("oxygen"));
    let drain = sanitize_nonneg(drain_rate) * dt_secs;
    let next_o2 = sanitize_pct(current_o2 - drain);
    tile.set_gas_pct("oxygen", next_o2);

    let mut health_loss = 0.0_f32;
    let low_o2_threshold = sanitize_pct(config.low_o2_threshold_pct);
    if low_o2_threshold > 0.0 && next_o2 < low_o2_threshold {
        let deficit_ratio = ((low_o2_threshold - next_o2) / low_o2_threshold).clamp(0.0, 1.0);
        health_loss += sanitize_nonneg(config.hypoxia_damage_per_sec) * deficit_ratio * dt_secs;
    }

    let fire = sanitize_pct(tile.fire_intensity);
    if fire > 0.0 {
        health_loss +=
            sanitize_nonneg(config.fire_damage_at_max_per_sec) * (fire / 100.0) * dt_secs;
    }

    if health_loss > 0.0 {
        member.health = (member.health - health_loss).clamp(0.0, 100.0);
    }
}

/// Advances all crew simulation (O2 drain, hazard health damage, and order execution)
/// for one deterministic substep on a single ship.
pub fn step_crew_on_ship(
    grid: &mut ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    crew: &mut [(&mut CrewMember, &mut CrewLocation, &mut CrewExertion)],
    dt_secs: f32,
    config: &CrewSimConfig,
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
        if !member.health.is_finite() || member.health <= 0.0 {
            member.health = 0.0;
            loc.path.clear();
            loc.move_progress = 0.0;
            loc.work_progress = 0.0;
            **exertion = CrewExertion::Idle;
            continue;
        }
        step_crew_order(grid, member, loc, exertion, dt_secs, config);
        step_crew_o2_and_health(grid, member, loc, **exertion, dt_secs, config);
    }
}

/// Unified `FixedUpdate` interior simulation system running Life Support, crew actions/O2/health,
/// and atmosphere/fire cellular automata in lockstep deterministic substeps scaled by `SimClock`.
#[allow(clippy::too_many_arguments)]
pub fn interior_simulation_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    atmo_config: Res<AtmosphereFireConfig>,
    crew_config: Res<CrewSimConfig>,
    registry: Option<Res<DataRegistry>>,
    mut ships: Query<(Option<&PersistentId>, &mut ShipInteriorGrid)>,
    submodules: Query<&Submodule>,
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

    let mut subs_by_ship: HashMap<PersistentId, Vec<&Submodule>> = HashMap::new();
    for sub in &submodules {
        subs_by_ship.entry(sub.ship_id).or_default().push(sub);
    }

    let mut crew_items: Vec<_> = crew_query.iter_mut().collect();
    crew_items.sort_by_key(|(pid, _, _, _)| pid.0);

    for (ship_pid, mut grid) in &mut ships {
        let ship_subs: &[&Submodule] = ship_pid
            .and_then(|pid| subs_by_ship.get(pid))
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
                step_crew_on_ship(
                    &mut grid,
                    Some(*pid),
                    &mut ship_crew_refs,
                    step_dt,
                    &crew_config,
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
