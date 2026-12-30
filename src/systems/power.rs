//! Deterministic `FixedUpdate` physical conduit power flood-fill and Life Support coupling.

use crate::components::{
    DEFAULT_SUBMODULE_MAX_HEAT, PersistentId, ShipHull, ShipInteriorGrid, ShipPowerPolicy,
    Submodule, SubmoduleCategory, ThermalState,
};
use crate::resources::{DataRegistry, GasDef, SimClock, SubmoduleDef};
use crate::systems::atmosphere::{
    AtmosphereFireConfig, compute_sim_substeps, for_each_cardinal_neighbor, is_tile_permeable,
    sanitize_nonneg, sanitize_pct, step_atmosphere_and_fire, tile_oxidizer_pct,
    valid_grid_dimensions,
};
use bevy::prelude::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};

/// Output and fire-rate multiplier applied when a `Submodule` is overheated (`ADR-007`).
pub const OVERHEAT_THROTTLE_MULT: f32 = 0.5;
/// Fraction of `max_heat` at or below which an overheated `Submodule` clears its overheat state.
pub const OVERHEAT_CLEAR_RATIO: f32 = 0.65;
/// Baseline passive thermal dissipation rate per second (`heat / s`).
pub const PASSIVE_COOLING_BASE_PER_SEC: f32 = 3.5;
/// Proportional passive thermal dissipation coefficient (`1 / s`).
pub const PASSIVE_COOLING_PROPORTIONAL_PER_SEC: f32 = 0.11;
/// Tile fire ignition rate per second while a `Submodule` is overheated (`intensity / s`).
pub const OVERHEAT_FIRE_IGNITION_RATE_PER_SEC: f32 = 25.0;

fn group_submodules_by_ship<'a>(
    submodules: &'a Query<&Submodule>,
) -> HashMap<PersistentId, Vec<&'a Submodule>> {
    let mut subs_by_ship: HashMap<PersistentId, Vec<&'a Submodule>> = HashMap::new();
    for sub in submodules {
        subs_by_ship.entry(sub.ship_id).or_default().push(sub);
    }
    subs_by_ship
}

fn subs_for_ship<'a>(
    subs_by_ship: &'a HashMap<PersistentId, Vec<&'a Submodule>>,
    ship_pid: Option<&PersistentId>,
) -> &'a [&'a Submodule] {
    ship_pid
        .and_then(|pid| subs_by_ship.get(pid))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Floating-point tolerance when comparing island MW supply against submodule MW demand.
const POWER_BUDGET_EPSILON_MW: f32 = 1e-4;

/// Distinct operational power states for an installed `Submodule` (`ADR-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubmodulePowerState {
    /// Submodule integrity is `<= 0.0` or non-finite.
    Destroyed,
    /// Player manually turned off the submodule breaker (`Submodule.active == false`).
    ManualOff,
    /// Breaker is on, but no occupied tile connects to an active reactor via intact conduits.
    Disconnected,
    /// Connected to an active reactor, but load-shed due to MW deficit on its reactor island.
    LoadShed,
    /// Active, intact, conduit-connected, and funded within its reactor island's MW budget.
    Powered,
}

/// Deterministic MW supply/demand snapshot across a ship's connected reactor islands.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PowerBudgetSummary {
    pub total_supply_mw: f32,
    pub total_demand_mw: f32,
    pub total_allocated_mw: f32,
    pub island_count: u32,
    pub shed_submodules: Vec<PersistentId>,
}

fn submodule_has_connected_tile(grid: &ShipInteriorGrid, sub: &Submodule) -> bool {
    if valid_grid_dimensions(grid).is_none() {
        return false;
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
    for ty in sub.grid_pos.y()..end_y {
        for tx in sub.grid_pos.x()..end_x {
            if grid.get(tx, ty).is_some_and(|t| t.power_connected) {
                return true;
            }
        }
    }
    false
}

/// Classifies `sub`'s operational power state without confusing manual breaker state,
/// conduit disconnection, and MW deficit load-shedding (`ADR-002`).
pub fn submodule_power_state(grid: &ShipInteriorGrid, sub: &Submodule) -> SubmodulePowerState {
    if !sub.health.is_finite() || sub.health <= 0.0 {
        return SubmodulePowerState::Destroyed;
    }
    if !sub.active {
        return SubmodulePowerState::ManualOff;
    }
    if !submodule_has_connected_tile(grid, sub) {
        return SubmodulePowerState::Disconnected;
    }
    if sub.power_shed {
        return SubmodulePowerState::LoadShed;
    }
    SubmodulePowerState::Powered
}

/// `FixedUpdate` system computing `ShipTile::power_connected` and per-island MW priority
/// load-shedding (`Submodule::power_shed`) for every ship grid.
///
/// Writes to `ShipTile::power_connected` and `Submodule::power_shed` are guarded by inequality
/// checks so steady-state ticks avoid spurious Bevy change detection.
pub fn power_flood_fill_system(
    mut ships: Query<(
        Option<&PersistentId>,
        &mut ShipInteriorGrid,
        Option<&ShipPowerPolicy>,
    )>,
    mut submodules: Query<(&PersistentId, &mut Submodule)>,
) {
    let default_policy = ShipPowerPolicy::default();
    let mut all_subs: Vec<(PersistentId, Mut<'_, Submodule>)> = submodules
        .iter_mut()
        .map(|(pid, sub)| (*pid, sub))
        .collect();
    all_subs.sort_by_key(|(pid, _)| pid.0);

    for (ship_pid, mut grid, policy_opt) in &mut ships {
        let policy = policy_opt.unwrap_or(&default_policy);
        let mut ship_subs: Vec<(PersistentId, &mut Submodule)> = all_subs
            .iter_mut()
            .filter_map(|(pid, sub)| {
                (ship_pid.copied() == Some(sub.ship_id)).then_some((*pid, sub.as_mut()))
            })
            .collect();
        recompute_ship_power_budget_mut(&mut grid, ship_pid.copied(), policy, &mut ship_subs);
    }
}

/// `FixedUpdate` system advancing Life Support gas generation/scrubbing alongside atmosphere
/// diffusion, vacuum venting, and fire cellular automata in lockstep deterministic substeps.
pub fn interior_atmosphere_and_life_support_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    config: Res<AtmosphereFireConfig>,
    registry: Option<Res<DataRegistry>>,
    mut ships: Query<(Option<&PersistentId>, &mut ShipInteriorGrid)>,
    submodules: Query<&Submodule>,
) {
    let Some((total_steps, step_dt)) = compute_sim_substeps(&time, &clock, &config) else {
        return;
    };

    let gas_defs = registry.as_deref().map(|r| &r.gases);
    let subs_by_ship = group_submodules_by_ship(&submodules);

    for (ship_pid, mut grid) in &mut ships {
        let ship_subs = subs_for_ship(&subs_by_ship, ship_pid);

        for _ in 0..total_steps {
            step_life_support(&mut grid, ship_pid.copied(), ship_subs, step_dt);
            step_atmosphere_and_fire(&mut grid, step_dt, &config, gas_defs);
        }
    }
}

/// Recomputes `power_connected` on `grid` via BFS from active Reactor tiles across `conduit_intact` tiles.
///
/// Writes are guarded so unchanged tiles are not spuriously marked dirty.
pub fn recompute_ship_power(
    grid: &mut ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    submodules: &[&Submodule],
) {
    let Some(ship_pid) = ship_pid else {
        for tile in &mut grid.tiles {
            if tile.power_connected {
                tile.power_connected = false;
            }
        }
        return;
    };

    let Some((width, height)) = valid_grid_dimensions(grid) else {
        for tile in &mut grid.tiles {
            if tile.power_connected {
                tile.power_connected = false;
            }
        }
        return;
    };

    let mut connected = vec![false; grid.tiles.len()];
    let mut queue = VecDeque::new();

    for sub in submodules {
        if sub.ship_id != ship_pid
            || sub.category != SubmoduleCategory::Reactor
            || !sub.active
            || !sub.health.is_finite()
            || sub.health <= 0.0
        {
            continue;
        }

        let start_x = sub.grid_pos.x();
        let start_y = sub.grid_pos.y();
        let end_x = start_x.saturating_add(sub.footprint.width).min(grid.width);
        let end_y = start_y
            .saturating_add(sub.footprint.height)
            .min(grid.height);

        for ty in start_y..end_y {
            for tx in start_x..end_x {
                if let Some(idx) = grid.index(tx, ty)
                    && grid.tiles[idx].conduit_intact
                    && !connected[idx]
                {
                    connected[idx] = true;
                    queue.push_back((usize::from(tx), usize::from(ty)));
                }
            }
        }
    }

    while let Some((x, y)) = queue.pop_front() {
        for_each_cardinal_neighbor(x, y, width, height, |n_idx| {
            if grid.tiles[n_idx].conduit_intact && !connected[n_idx] {
                connected[n_idx] = true;
                queue.push_back((n_idx % width, n_idx / width));
            }
        });
    }

    for (tile, is_conn) in grid.tiles.iter_mut().zip(connected) {
        if tile.power_connected != is_conn {
            tile.power_connected = is_conn;
        }
    }
}

fn collect_footprint_islands(
    grid: &ShipInteriorGrid,
    sub: &Submodule,
    island_id: &[Option<u32>],
) -> Vec<u32> {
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
    let mut touched = Vec::new();
    for ty in sub.grid_pos.y()..end_y {
        for tx in sub.grid_pos.x()..end_x {
            if let Some(idx) = grid.index(tx, ty)
                && let Some(id) = island_id[idx]
                && !touched.contains(&id)
            {
                touched.push(id);
            }
        }
    }
    touched.sort_unstable();
    touched
}

/// Recomputes `ShipTile::power_connected` per connected reactor island and enforces
/// deterministic priority MW load-shedding on `submodules` according to `policy` (`ADR-002`).
///
/// Never mutates `Submodule::active`; only updates `Submodule::power_shed` and
/// `ShipTile::power_connected` when a value actually changes.
pub fn recompute_ship_power_budget(
    grid: &mut ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    policy: &ShipPowerPolicy,
    submodules: &mut [(PersistentId, &mut Submodule)],
) -> PowerBudgetSummary {
    recompute_ship_power_budget_mut(grid, ship_pid, policy, submodules)
}

fn recompute_ship_power_budget_mut(
    grid: &mut ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    policy: &ShipPowerPolicy,
    submodules: &mut [(PersistentId, &mut Submodule)],
) -> PowerBudgetSummary {
    let Some(ship_pid) = ship_pid else {
        for tile in &mut grid.tiles {
            if tile.power_connected {
                tile.power_connected = false;
            }
        }
        return PowerBudgetSummary::default();
    };

    let Some((width, height)) = valid_grid_dimensions(grid) else {
        for tile in &mut grid.tiles {
            if tile.power_connected {
                tile.power_connected = false;
            }
        }
        for (_, sub) in submodules.iter_mut() {
            if sub.ship_id == ship_pid && sub.power_shed {
                sub.power_shed = false;
            }
        }
        return PowerBudgetSummary::default();
    };

    let mut reactor_indices: Vec<usize> = submodules
        .iter()
        .enumerate()
        .filter_map(|(idx, (_, sub))| {
            (sub.ship_id == ship_pid
                && sub.category == SubmoduleCategory::Reactor
                && sub.active
                && sub.health.is_finite()
                && sub.health > 0.0)
                .then_some(idx)
        })
        .collect();
    reactor_indices.sort_by_key(|&i| submodules[i].0.0);

    // Phase 1: Orthogonal flood-fill assigning connected reactor islands.
    let mut island_id: Vec<Option<u32>> = vec![None; grid.tiles.len()];
    let mut island_count: u32 = 0;
    let mut queue = VecDeque::new();

    for &r_idx in &reactor_indices {
        let sub = &submodules[r_idx].1;
        let start_x = sub.grid_pos.x();
        let start_y = sub.grid_pos.y();
        let end_x = start_x.saturating_add(sub.footprint.width).min(grid.width);
        let end_y = start_y
            .saturating_add(sub.footprint.height)
            .min(grid.height);

        for ty in start_y..end_y {
            for tx in start_x..end_x {
                if let Some(idx) = grid.index(tx, ty)
                    && grid.tiles[idx].conduit_intact
                    && island_id[idx].is_none()
                {
                    let cur_island = island_count;
                    island_count = island_count.saturating_add(1);
                    island_id[idx] = Some(cur_island);
                    queue.push_back((usize::from(tx), usize::from(ty)));

                    while let Some((x, y)) = queue.pop_front() {
                        for_each_cardinal_neighbor(x, y, width, height, |n_idx| {
                            if grid.tiles[n_idx].conduit_intact && island_id[n_idx].is_none() {
                                island_id[n_idx] = Some(cur_island);
                                queue.push_back((n_idx % width, n_idx / width));
                            }
                        });
                    }
                }
            }
        }
    }

    // Conditionally update ShipTile::power_connected (avoids spurious Changed<ShipInteriorGrid>).
    for (tile, island) in grid.tiles.iter_mut().zip(&island_id) {
        let is_conn = island.is_some();
        if tile.power_connected != is_conn {
            tile.power_connected = is_conn;
        }
    }

    let island_len = usize::try_from(island_count).unwrap_or(0);
    let mut island_supply = vec![0.0_f32; island_len];
    for &r_idx in &reactor_indices {
        let sub = &submodules[r_idx].1;
        let touched = collect_footprint_islands(grid, sub, &island_id);
        if touched.is_empty() {
            continue;
        }
        let output = sanitize_nonneg(sub.power_output_mw);
        let share = output / (touched.len() as f32);
        for id in touched {
            if let Some(slot) = usize::try_from(id)
                .ok()
                .and_then(|i| island_supply.get_mut(i))
            {
                *slot += share;
            }
        }
    }

    // Phase 2: Bucket active, healthy, connected consumers by reactor island.
    let mut island_consumers: Vec<Vec<usize>> = vec![Vec::new(); island_len];
    let mut new_shed = vec![false; submodules.len()];

    for (idx, (_, sub)) in submodules.iter().enumerate() {
        if sub.ship_id != ship_pid
            || sub.category == SubmoduleCategory::Reactor
            || !sub.active
            || !sub.health.is_finite()
            || sub.health <= 0.0
        {
            continue;
        }
        let draw = sanitize_nonneg(sub.power_draw_mw);
        if draw <= 0.0 {
            continue;
        }
        let touched = collect_footprint_islands(grid, sub, &island_id);
        let Some(&chosen_island) = touched.iter().max_by(|&&a, &&b| {
            let sup_a = usize::try_from(a)
                .ok()
                .and_then(|i| island_supply.get(i))
                .copied()
                .unwrap_or(0.0);
            let sup_b = usize::try_from(b)
                .ok()
                .and_then(|i| island_supply.get(i))
                .copied()
                .unwrap_or(0.0);
            sup_a.total_cmp(&sup_b).then_with(|| b.cmp(&a))
        }) else {
            // Disconnected from all active reactor islands: NOT load-shed.
            continue;
        };
        if let Some(bucket) = usize::try_from(chosen_island)
            .ok()
            .and_then(|i| island_consumers.get_mut(i))
        {
            bucket.push(idx);
        }
    }

    // Phase 3: Allocate MW greedily from highest priority to lowest per island.
    let mut total_supply_mw = 0.0_f32;
    let mut total_demand_mw = 0.0_f32;
    let mut total_allocated_mw = 0.0_f32;
    let mut shed_submodules = Vec::new();

    for (island_idx, consumers) in island_consumers.iter_mut().enumerate() {
        let supply = island_supply.get(island_idx).copied().unwrap_or(0.0);
        total_supply_mw += supply;
        let mut remaining = supply;

        consumers.sort_by_key(|&i| policy.priority_key(submodules[i].0, submodules[i].1.category));

        for &sub_idx in consumers.iter() {
            let draw = sanitize_nonneg(submodules[sub_idx].1.power_draw_mw);
            total_demand_mw += draw;
            if remaining + POWER_BUDGET_EPSILON_MW >= draw {
                remaining = (remaining - draw).max(0.0);
                total_allocated_mw += draw;
                new_shed[sub_idx] = false;
            } else {
                new_shed[sub_idx] = true;
                shed_submodules.push(submodules[sub_idx].0);
            }
        }
    }

    // Conditionally update Submodule::power_shed (avoids spurious Changed<Submodule>).
    for ((_, sub), &shed) in submodules.iter_mut().zip(&new_shed) {
        if sub.ship_id == ship_pid && sub.power_shed != shed {
            sub.power_shed = shed;
        }
    }

    shed_submodules.sort_by_key(|pid| pid.0);

    PowerBudgetSummary {
        total_supply_mw,
        total_demand_mw,
        total_allocated_mw,
        island_count,
        shed_submodules,
    }
}

fn sorted_positive_gas_deltas(
    rates: &HashMap<String, f32>,
    area: u32,
    dt_secs: f32,
) -> Vec<(&str, f32)> {
    let mut entries: Vec<(&str, f32)> = rates
        .iter()
        .filter_map(|(gas_id, &rate)| {
            if !rate.is_finite() || rate <= 0.0 {
                return None;
            }
            let delta = (rate / (area as f32)) * dt_secs;
            (delta.is_finite() && delta > 0.0).then_some((gas_id.as_str(), delta))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    entries
}

fn tile_reliability_pct(tile: &crate::components::ShipTile) -> u16 {
    (tile.conduit_reliability() * 100.0)
        .round()
        .clamp(0.0, 100.0) as u16
}

/// Computes deterministic per-tile conduit power reliability (`0.0..=1.0`) via max-bottleneck
/// Dijkstra from active, intact Reactor tiles across `conduit_intact` tiles.
///
/// Unscarred routes yield `1.0`, unreachable tiles yield `0.0`, and routes forced through
/// tiles with `deep_scar_level` `1..=3` attenuate by `ShipTile::conduit_reliability()`
/// (`0.75`, `0.50`, `0.25`). Redundant unscarred paths bypass scarred corridors.
pub fn compute_ship_power_reliability(
    grid: &ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    submodules: &[&Submodule],
) -> Vec<f32> {
    let mut best_pct = vec![0_u16; grid.tiles.len()];
    let Some(ship_pid) = ship_pid else {
        return vec![0.0_f32; grid.tiles.len()];
    };
    let Some((width, height)) = valid_grid_dimensions(grid) else {
        return vec![0.0_f32; grid.tiles.len()];
    };

    let mut heap: BinaryHeap<(u16, Reverse<usize>)> = BinaryHeap::new();
    for sub in submodules {
        if sub.ship_id != ship_pid
            || sub.category != SubmoduleCategory::Reactor
            || !sub.active
            || !sub.health.is_finite()
            || sub.health <= 0.0
        {
            continue;
        }
        let start_x = sub.grid_pos.x();
        let start_y = sub.grid_pos.y();
        let end_x = start_x.saturating_add(sub.footprint.width).min(grid.width);
        let end_y = start_y
            .saturating_add(sub.footprint.height)
            .min(grid.height);
        for ty in start_y..end_y {
            for tx in start_x..end_x {
                if let Some(idx) = grid.index(tx, ty)
                    && grid.tiles[idx].conduit_intact
                {
                    let rel = tile_reliability_pct(&grid.tiles[idx]);
                    if rel > best_pct[idx] {
                        best_pct[idx] = rel;
                        heap.push((rel, Reverse(idx)));
                    }
                }
            }
        }
    }

    while let Some((cur_rel, Reverse(idx))) = heap.pop() {
        if cur_rel < best_pct[idx] {
            continue;
        }
        let x = idx % width;
        let y = idx / width;
        for_each_cardinal_neighbor(x, y, width, height, |n_idx| {
            if grid.tiles[n_idx].conduit_intact {
                let next_rel = cur_rel.min(tile_reliability_pct(&grid.tiles[n_idx]));
                if next_rel > best_pct[n_idx] {
                    best_pct[n_idx] = next_rel;
                    heap.push((next_rel, Reverse(n_idx)));
                }
            }
        });
    }

    best_pct
        .into_iter()
        .map(|pct| f32::from(pct) / 100.0)
        .collect()
}

/// Returns the best conduit power reliability (`0.0..=1.0`) across tiles occupied by `sub`.
pub fn submodule_power_reliability(
    grid: &ShipInteriorGrid,
    sub: &Submodule,
    reliability: &[f32],
) -> f32 {
    if !sub.active || !sub.health.is_finite() || sub.health <= 0.0 {
        return 0.0;
    }
    if valid_grid_dimensions(grid).is_none() || reliability.len() != grid.tiles.len() {
        return 0.0;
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
    let mut best = 0.0_f32;
    for ty in sub.grid_pos.y()..end_y {
        for tx in sub.grid_pos.x()..end_x {
            if let Some(idx) = grid.index(tx, ty) {
                let r = reliability[idx];
                if r.is_finite() && r > best {
                    best = r;
                }
            }
        }
    }
    best.clamp(0.0, 1.0)
}

/// Applies one deterministic substep of Life Support gas generation and scrubbing on `grid`.
///
/// Only active, healthy (`health > 0.0`) Life Support submodules on tiles with
/// `power_connected == true` and `breach_severity == 0.0` generate or scrub gases.
/// Output scales deterministically by conduit power reliability across Deep Scarred routes.
pub fn step_life_support(
    grid: &mut ShipInteriorGrid,
    ship_pid: Option<PersistentId>,
    submodules: &[&Submodule],
    dt_secs: f32,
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

    let has_active_ls = submodules.iter().any(|sub| {
        sub.ship_id == ship_pid
            && sub.category == SubmoduleCategory::LifeSupport
            && sub.active
            && !sub.power_shed
            && sub.health.is_finite()
            && sub.health > 0.0
    });
    if !has_active_ls {
        return;
    }
    let reliability = compute_ship_power_reliability(grid, Some(ship_pid), submodules);

    for sub in submodules {
        if sub.ship_id != ship_pid
            || sub.category != SubmoduleCategory::LifeSupport
            || !sub.active
            || sub.power_shed
            || !sub.health.is_finite()
            || sub.health <= 0.0
        {
            continue;
        }

        let area = u32::from(sub.footprint.width).saturating_mul(u32::from(sub.footprint.height));
        if area == 0 {
            continue;
        }
        let eff_dt = if sub.thermal.overheated {
            dt_secs * OVERHEAT_THROTTLE_MULT
        } else {
            dt_secs
        };
        let gen_deltas = sorted_positive_gas_deltas(&sub.gas_generation, area, eff_dt);
        let scrub_deltas = sorted_positive_gas_deltas(&sub.gas_scrubbing, area, eff_dt);
        if gen_deltas.is_empty() && scrub_deltas.is_empty() {
            continue;
        }

        let start_x = sub.grid_pos.x();
        let start_y = sub.grid_pos.y();
        let end_x = start_x.saturating_add(sub.footprint.width).min(grid.width);
        let end_y = start_y
            .saturating_add(sub.footprint.height)
            .min(grid.height);

        for ty in start_y..end_y {
            for tx in start_x..end_x {
                if let Some(idx) = grid.index(tx, ty) {
                    let tile = &mut grid.tiles[idx];
                    let rel = reliability[idx];
                    if tile.power_connected
                        && rel > 0.0
                        && tile.breach_severity == 0.0
                        && is_tile_permeable(tile)
                    {
                        for (gas_id, delta) in &gen_deltas {
                            let cur = tile.gas_pct(gas_id);
                            tile.set_gas_pct(gas_id, sanitize_pct(cur + delta * rel));
                        }
                        for (gas_id, scrub) in &scrub_deltas {
                            let cur = tile.gas_pct(gas_id);
                            if cur > 0.0 {
                                tile.set_gas_pct(gas_id, sanitize_pct(cur - scrub * rel));
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Returns `true` if `sub` is active, not load-shed, has positive finite health,
/// and at least one occupied tile is conduit-connected to an active reactor.
pub fn is_submodule_powered_and_intact(grid: &ShipInteriorGrid, sub: &Submodule) -> bool {
    if !sub.active || sub.power_shed || !sub.health.is_finite() || sub.health <= 0.0 {
        return false;
    }
    submodule_has_connected_tile(grid, sub)
}

/// Returns `true` if the ship has an active, intact, powered `BusAdapter` submodule (`ADR-007`).
pub fn has_powered_bus_adapter(grid: &ShipInteriorGrid, submodules: &[&Submodule]) -> bool {
    submodules.iter().any(|sub| {
        sub.category == SubmoduleCategory::BusAdapter && is_submodule_powered_and_intact(grid, sub)
    })
}

/// Computes same-brand efficiency synergy (`1.15x` for matched Helios hardware) (`ADR-007`).
pub fn submodule_brand_synergy_multiplier(
    hull_manufacturer_id: &str,
    sub: &Submodule,
    def: &SubmoduleDef,
    submodules: &[&Submodule],
) -> f32 {
    def.brand_synergy
        .as_ref()
        .filter(|syn| {
            syn.efficiency_multiplier.is_finite()
                && syn.efficiency_multiplier > 0.0
                && (hull_manufacturer_id == syn.matching_manufacturer
                    || submodules.iter().any(|other| {
                        other.ship_id == sub.ship_id
                            && other.active
                            && other.health.is_finite()
                            && other.health > 0.0
                            && other.manufacturer_id == syn.matching_manufacturer
                            && if sub.category == SubmoduleCategory::Reactor {
                                other.category != SubmoduleCategory::Reactor
                            } else {
                                other.category == SubmoduleCategory::Reactor
                            }
                    }))
        })
        .map_or(1.0, |syn| syn.efficiency_multiplier)
}

/// Computes `(heat_generation_multiplier, output_efficiency_multiplier)` for `sub` (`ADR-007`).
///
/// Unadapted cross-manufacturer mismatches apply `non_matching_penalty.extra_heat_multiplier`
/// (`1.20x`) unless a powered `BusAdapter` is installed or the manufacturer is exempt.
/// Matching Helios hardware applies `+15%` efficiency synergy (`1.0 / 1.15` heat, `1.15x` output).
pub fn submodule_thermal_multipliers(
    hull: Option<&ShipHull>,
    sub: &Submodule,
    def: Option<&SubmoduleDef>,
    grid: &ShipInteriorGrid,
    submodules: &[&Submodule],
    registry: Option<&DataRegistry>,
) -> (f32, f32) {
    let Some(def) = def else {
        return (1.0, 1.0);
    };
    let hull_mfg = hull.map_or(sub.manufacturer_id.as_str(), |h| h.manufacturer_id.as_str());
    let is_exempt = registry
        .and_then(|r| r.manufacturer(&sub.manufacturer_id))
        .is_some_and(|m| m.cross_brand_penalty_exempt);
    let mismatched = !is_exempt && sub.manufacturer_id != hull_mfg;
    let has_adapter = has_powered_bus_adapter(grid, submodules);

    if mismatched && !has_adapter {
        let extra = def.non_matching_penalty.extra_heat_multiplier;
        let clamped_extra = if extra.is_finite() && extra > 0.0 {
            extra
        } else {
            1.0
        };
        return (clamped_extra, 1.0);
    }

    let synergy = submodule_brand_synergy_multiplier(hull_mfg, sub, def, submodules);
    if synergy > 1.0 {
        (1.0 / synergy, synergy)
    } else {
        (1.0, 1.0)
    }
}

/// Sanitizes `thermal.max_heat` and `thermal.heat`, returning the validated `max_heat`.
pub fn sanitize_thermal_state(thermal: &mut ThermalState) -> f32 {
    let max_heat = if thermal.max_heat.is_finite() && thermal.max_heat > 0.0 {
        thermal.max_heat
    } else {
        DEFAULT_SUBMODULE_MAX_HEAT
    };
    thermal.max_heat = max_heat;
    if !thermal.heat.is_finite() || thermal.heat < 0.0 {
        thermal.heat = 0.0;
    }
    max_heat
}

/// Adds an instantaneous thermal impulse to `sub.thermal` and triggers overheat if at capacity.
pub fn apply_submodule_heat_impulse(sub: &mut Submodule, impulse: f32) {
    if !impulse.is_finite() || impulse <= 0.0 {
        return;
    }
    let max_heat = sanitize_thermal_state(&mut sub.thermal);
    sub.thermal.heat += impulse;
    if sub.thermal.heat >= max_heat {
        sub.thermal.overheated = true;
        sub.thermal.heat = max_heat;
    }
}

/// Advances one deterministic thermal load & passive dissipation substep for `sub` (`ADR-007`).
///
/// Overheat ignition checks total concentration of gases flagged `supports_combustion` in `gas_defs`
/// (falling back to `"oxygen"` when `gas_defs` is `None`) against
/// `config.fire_combustion_min_o2_pct` (`ADR-004`).
#[allow(clippy::too_many_arguments)]
pub fn step_submodule_thermal(
    sub: &mut Submodule,
    grid: &mut ShipInteriorGrid,
    base_heat_gen: f32,
    heat_mult: f32,
    is_generating: bool,
    dt_secs: f32,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    let max_heat = sanitize_thermal_state(&mut sub.thermal);

    if sub.thermal.heat >= max_heat {
        sub.thermal.overheated = true;
    }

    if is_generating {
        let heat_gen_rate = sanitize_nonneg(base_heat_gen);
        let mult = if heat_mult.is_finite() && heat_mult >= 0.0 {
            heat_mult
        } else {
            1.0
        };
        let throttle = if sub.thermal.overheated {
            OVERHEAT_THROTTLE_MULT
        } else {
            1.0
        };
        sub.thermal.heat += heat_gen_rate * mult * throttle * dt_secs;
        if sub.thermal.heat >= max_heat {
            sub.thermal.overheated = true;
        }
    }

    if sub.thermal.heat > 0.0 {
        let cooling = (PASSIVE_COOLING_BASE_PER_SEC
            + PASSIVE_COOLING_PROPORTIONAL_PER_SEC * sub.thermal.heat)
            * dt_secs;
        sub.thermal.heat = (sub.thermal.heat - cooling).max(0.0);
    }
    sub.thermal.heat = sub.thermal.heat.min(max_heat);

    if sub.thermal.overheated && sub.thermal.heat <= max_heat * OVERHEAT_CLEAR_RATIO {
        sub.thermal.overheated = false;
    }

    if sub.thermal.overheated && valid_grid_dimensions(grid).is_some() {
        let min_oxidizer = sanitize_pct(config.fire_combustion_min_o2_pct);
        let start_x = sub.grid_pos.x();
        let start_y = sub.grid_pos.y();
        let end_x = start_x.saturating_add(sub.footprint.width).min(grid.width);
        let end_y = start_y
            .saturating_add(sub.footprint.height)
            .min(grid.height);
        for ty in start_y..end_y {
            for tx in start_x..end_x {
                if let Some(tile) = grid.get_mut(tx, ty)
                    && is_tile_permeable(tile)
                    && tile_oxidizer_pct(tile, gas_defs) >= min_oxidizer
                {
                    let next_fire =
                        tile.fire_intensity + OVERHEAT_FIRE_IGNITION_RATE_PER_SEC * dt_secs;
                    tile.fire_intensity = sanitize_pct(next_fire);
                }
            }
        }
    }
}
