//! Deterministic `FixedUpdate` physical conduit power flood-fill and Life Support coupling.

use crate::components::{
    DEFAULT_SUBMODULE_MAX_HEAT, GridPos, GridSize, PersistentId, ShipHull, ShipInteriorGrid,
    ShipPowerPolicy, Submodule, SubmoduleCategory, ThermalState,
};
use crate::resources::{DataRegistry, GasDef, SimClock, SubmoduleDef};
use crate::systems::atmosphere::{
    AtmosphereFireConfig, compute_sim_substeps, for_each_cardinal_neighbor, is_tile_permeable,
    sanitize_nonneg, sanitize_pct, step_atmosphere_and_fire, tile_oxidizer_pct,
    valid_grid_dimensions,
};
use bevy::prelude::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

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

/// Lightweight runtime diagnostic counters for `power_flood_fill_system`.
///
/// Tracks executed BFS recomputations vs. skipped evaluations across ticks.
/// Never serialized into save snapshots.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PowerFloodFillStats {
    /// Number of ship power-budget BFS recomputations executed.
    pub recompute_count: u64,
    /// Number of ship evaluations skipped because no power-topology input changed.
    pub skipped_count: u64,
}

#[inline]
pub(crate) fn is_submodule_alive_and_active(sub: &Submodule) -> bool {
    sub.active && sub.health.is_finite() && sub.health > 0.0
}

#[inline]
pub(crate) fn is_active_reactor(sub: &Submodule, ship_pid: PersistentId) -> bool {
    sub.ship_id == ship_pid
        && sub.category == SubmoduleCategory::Reactor
        && is_submodule_alive_and_active(sub)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SubmodulePowerKey {
    pub(crate) pid: PersistentId,
    pub(crate) ship_id: PersistentId,
    category: SubmoduleCategory,
    grid_pos: GridPos,
    footprint: GridSize,
    active: bool,
    intact: bool,
    power_output_bits: u32,
    power_draw_bits: u32,
}

impl SubmodulePowerKey {
    pub(crate) fn from_submodule(pid: PersistentId, sub: &Submodule) -> Self {
        let output = sanitize_nonneg(sub.power_output_mw);
        let draw = sanitize_nonneg(sub.power_draw_mw);
        Self {
            pid,
            ship_id: sub.ship_id,
            category: sub.category,
            grid_pos: sub.grid_pos,
            footprint: sub.footprint,
            active: sub.active,
            intact: sub.health.is_finite() && sub.health > 0.0,
            power_output_bits: if output == 0.0 { 0.0_f32 } else { output }.to_bits(),
            power_draw_bits: if draw == 0.0 { 0.0_f32 } else { draw }.to_bits(),
        }
    }
}

struct ShipPowerCache {
    ship_pid: Option<PersistentId>,
    grid_dims: (u16, u16, usize),
    conduit_bits: Vec<u64>,
    policy: ShipPowerPolicy,
    sub_keys: Vec<SubmodulePowerKey>,
}

/// Internal per-system cache for `power_flood_fill_system` dirty-flag topology tracking.
///
/// Reuses scratch buffers so unchanged ticks (including atmosphere, fire, and thermal
/// mutations on `ShipInteriorGrid`/`Submodule`) perform zero heap allocations.
#[derive(Default)]
pub struct PowerFloodFillCache {
    ships: HashMap<Entity, ShipPowerCache>,
    scratch_subs: Vec<(Entity, SubmodulePowerKey)>,
    scratch_dirty_ships: Vec<Entity>,
    scratch_dirty_pids: Vec<PersistentId>,
    scratch_policy_removed: HashSet<Entity>,
    scratch_pid_removed: HashSet<Entity>,
}

fn fill_conduit_bits(grid: &ShipInteriorGrid, out: &mut Vec<u64>) {
    let words = grid.tiles.len().div_ceil(64);
    out.clear();
    out.resize(words, 0);
    for (idx, tile) in grid.tiles.iter().enumerate() {
        if tile.conduit_intact {
            out[idx / 64] |= 1_u64 << (idx % 64);
        }
    }
}

fn conduit_bits_match(grid: &ShipInteriorGrid, cached: &[u64]) -> bool {
    if grid.tiles.len().div_ceil(64) != cached.len() {
        return false;
    }
    for (word_idx, chunk) in grid.tiles.chunks(64).enumerate() {
        let mut word = 0_u64;
        for (bit_idx, tile) in chunk.iter().enumerate() {
            if tile.conduit_intact {
                word |= 1_u64 << bit_idx;
            }
        }
        if word != cached[word_idx] {
            return false;
        }
    }
    true
}

pub(crate) fn ship_sub_keys_slice(
    sorted_subs: &[(Entity, SubmodulePowerKey)],
    ship_pid: Option<PersistentId>,
) -> &[(Entity, SubmodulePowerKey)] {
    let Some(ship_pid) = ship_pid else {
        return &[];
    };
    let start = sorted_subs.partition_point(|(_, k)| k.ship_id.0 < ship_pid.0);
    let end = start + sorted_subs[start..].partition_point(|(_, k)| k.ship_id.0 == ship_pid.0);
    &sorted_subs[start..end]
}

pub(crate) fn sub_keys_match(
    live: &[(Entity, SubmodulePowerKey)],
    cached: &[SubmodulePowerKey],
) -> bool {
    live.len() == cached.len() && live.iter().zip(cached).all(|((_, l), c)| l == c)
}

pub(crate) fn is_ship_pid_dirty(
    ship_ent: Entity,
    ship_pid_opt: &Option<Ref<'_, PersistentId>>,
    cached_pid: Option<PersistentId>,
    removed_pids: &HashSet<Entity>,
) -> bool {
    match ship_pid_opt {
        Some(pid_ref) => pid_ref.is_changed() && Some(**pid_ref) != cached_pid,
        None => removed_pids.contains(&ship_ent) && cached_pid.is_some(),
    }
}

type PowerShipQueryItem<'a> = (
    Entity,
    Option<Ref<'a, PersistentId>>,
    &'a mut ShipInteriorGrid,
    Option<Ref<'a, ShipPowerPolicy>>,
);

/// `FixedUpdate` system computing `ShipTile::power_connected` and per-island MW priority
/// load-shedding (`Submodule::power_shed`) for every ship grid.
///
/// Tracks per-ship power-topology inputs (grid dimensions, `conduit_intact`, `ShipPowerPolicy`,
/// ship `PersistentId`, and submodule placement/active/alive/MW fields) so unchanged ticks—and
/// unrelated atmosphere, fire, or thermal updates—skip BFS flood-fill allocations entirely.
/// Never gates on `SimClock::paused`, so topology edits take effect immediately while paused.
#[allow(clippy::too_many_arguments)]
pub fn power_flood_fill_system(
    mut ships: Query<PowerShipQueryItem<'_>>,
    mut submodules: Query<(Entity, Ref<PersistentId>, &mut Submodule)>,
    mut removed_ships: RemovedComponents<ShipInteriorGrid>,
    mut removed_submodules: RemovedComponents<Submodule>,
    mut removed_policies: RemovedComponents<ShipPowerPolicy>,
    mut removed_pids: RemovedComponents<PersistentId>,
    mut cache: Local<PowerFloodFillCache>,
    mut stats: Option<ResMut<PowerFloodFillStats>>,
) {
    let default_policy = ShipPowerPolicy::default();
    let cache = &mut *cache;

    // Drain all removal streams unconditionally so buffers never accumulate.
    for ship_ent in removed_ships.read() {
        cache.ships.remove(&ship_ent);
    }
    let any_sub_removed = removed_submodules.read().count() > 0;
    cache.scratch_policy_removed.clear();
    cache.scratch_policy_removed.extend(removed_policies.read());
    cache.scratch_pid_removed.clear();
    cache.scratch_pid_removed.extend(removed_pids.read());

    let any_pid_removed = !cache.scratch_pid_removed.is_empty();
    let any_sub_changed = any_sub_removed
        || any_pid_removed
        || submodules
            .iter_mut()
            .any(|(_, pid, sub)| pid.is_changed() || sub.is_changed());

    let any_new_or_pid_dirty = ships.iter().any(|(ship_ent, ship_pid_opt, _, _)| {
        let Some(cached) = cache.ships.get(&ship_ent) else {
            return true;
        };
        is_ship_pid_dirty(
            ship_ent,
            &ship_pid_opt,
            cached.ship_pid,
            &cache.scratch_pid_removed,
        )
    });

    let subs_snapshot_ready = any_sub_changed || any_new_or_pid_dirty;
    if subs_snapshot_ready {
        cache.scratch_subs.clear();
        for (ent, pid, sub) in &submodules {
            cache
                .scratch_subs
                .push((ent, SubmodulePowerKey::from_submodule(*pid, sub)));
        }
        cache
            .scratch_subs
            .sort_unstable_by_key(|(ent, k)| (k.ship_id.0, k.pid.0, *ent));
    }

    cache.scratch_dirty_ships.clear();
    cache.scratch_dirty_pids.clear();
    let mut skipped_count = 0_u64;

    for (ship_ent, ship_pid_opt, grid, policy_opt) in &mut ships {
        let current_pid = ship_pid_opt.as_ref().map(|p| **p);
        let is_dirty = match cache.ships.get(&ship_ent) {
            None => true,
            Some(cached) => {
                let pid_dirty = is_ship_pid_dirty(
                    ship_ent,
                    &ship_pid_opt,
                    cached.ship_pid,
                    &cache.scratch_pid_removed,
                );

                let grid_dirty = grid.is_changed()
                    && ((grid.width, grid.height, grid.tiles.len()) != cached.grid_dims
                        || !conduit_bits_match(&grid, &cached.conduit_bits));

                let policy_dirty = match &policy_opt {
                    Some(policy_ref) => policy_ref.is_changed() && **policy_ref != cached.policy,
                    None => {
                        cache.scratch_policy_removed.contains(&ship_ent)
                            && cached.policy != default_policy
                    }
                };

                let subs_dirty = subs_snapshot_ready
                    && !sub_keys_match(
                        ship_sub_keys_slice(&cache.scratch_subs, current_pid),
                        &cached.sub_keys,
                    );

                pid_dirty || grid_dirty || policy_dirty || subs_dirty
            }
        };

        if is_dirty {
            cache.scratch_dirty_ships.push(ship_ent);
            if let Some(pid) = current_pid
                && !cache.scratch_dirty_pids.contains(&pid)
            {
                cache.scratch_dirty_pids.push(pid);
            }
        } else {
            skipped_count += 1;
        }
    }

    if cache.scratch_dirty_ships.is_empty() {
        if let Some(ref mut stats) = stats {
            stats.skipped_count += skipped_count;
        }
        return;
    }

    let mut all_subs: Vec<(PersistentId, Entity, Mut<'_, Submodule>)> = submodules
        .iter_mut()
        .filter(|(_, _, sub)| cache.scratch_dirty_pids.contains(&sub.ship_id))
        .map(|(ent, pid, sub)| (*pid, ent, sub))
        .collect();
    all_subs.sort_by_key(|(pid, ent, _)| (pid.0, *ent));

    let mut recomputed_count = 0_u64;
    for &ship_ent in &cache.scratch_dirty_ships {
        let Ok((_, ship_pid_opt, mut grid, policy_opt)) = ships.get_mut(ship_ent) else {
            continue;
        };
        let ship_pid = ship_pid_opt.as_ref().map(|p| **p);
        let policy = policy_opt.as_deref().unwrap_or(&default_policy);
        let mut ship_subs: Vec<(PersistentId, &mut Submodule)> = all_subs
            .iter_mut()
            .filter_map(|(pid, _, sub)| {
                (ship_pid == Some(sub.ship_id)).then_some((*pid, sub.as_mut()))
            })
            .collect();
        recompute_ship_power_budget_mut(&mut grid, ship_pid, policy, &mut ship_subs);

        let entry = cache
            .ships
            .entry(ship_ent)
            .or_insert_with(|| ShipPowerCache {
                ship_pid,
                grid_dims: (0, 0, 0),
                conduit_bits: Vec::new(),
                policy: ShipPowerPolicy::default(),
                sub_keys: Vec::new(),
            });
        entry.ship_pid = ship_pid;
        entry.grid_dims = (grid.width, grid.height, grid.tiles.len());
        fill_conduit_bits(&grid, &mut entry.conduit_bits);
        if entry.policy != *policy {
            entry.policy.clone_from(policy);
        }
        if subs_snapshot_ready {
            let live_subs = ship_sub_keys_slice(&cache.scratch_subs, ship_pid);
            entry.sub_keys.clear();
            entry.sub_keys.extend(live_subs.iter().map(|(_, k)| *k));
        }

        recomputed_count += 1;
    }

    if let Some(ref mut stats) = stats {
        stats.recompute_count += recomputed_count;
        stats.skipped_count += skipped_count;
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
        .filter_map(|(idx, (_, sub))| is_active_reactor(sub, ship_pid).then_some(idx))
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

    for (idx, (_, sub)) in submodules.iter().enumerate() {
        if sub.ship_id != ship_pid
            || sub.category == SubmoduleCategory::Reactor
            || !is_submodule_alive_and_active(sub)
        {
            continue;
        }
        let draw = sanitize_nonneg(sub.power_draw_mw);
        if draw <= 0.0 {
            continue;
        }
        let touched = collect_footprint_islands(grid, sub, &island_id);
        let Some(chosen_island) = select_best_island(&touched, &island_supply) else {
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

    allocate_island_power_budget(
        ship_pid,
        policy,
        submodules,
        &island_supply,
        &mut island_consumers,
        island_count,
    )
}

pub(crate) fn select_best_island(touched: &[u32], island_supply: &[f32]) -> Option<u32> {
    touched.iter().copied().max_by(|&a, &b| {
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
    })
}

/// Phase 3 shared MW priority allocator for both `ShipInteriorGrid` and `ShipDeckplan`.
///
/// Never mutates `Submodule::active`; only updates `Submodule::power_shed` when changed.
pub(crate) fn allocate_island_power_budget(
    ship_pid: PersistentId,
    policy: &ShipPowerPolicy,
    submodules: &mut [(PersistentId, &mut Submodule)],
    island_supply: &[f32],
    island_consumers: &mut [Vec<usize>],
    island_count: u32,
) -> PowerBudgetSummary {
    let mut new_shed = vec![false; submodules.len()];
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

/// Sanitizes `thermal` and adds an instantaneous heat impulse, latching overheat at `max_heat`.
pub fn apply_thermal_heat_impulse(thermal: &mut ThermalState, max_heat: f32, impulse: f32) {
    thermal.max_heat = max_heat;
    let max_heat = sanitize_thermal_state(thermal);
    if !impulse.is_finite() || impulse <= 0.0 {
        return;
    }
    thermal.heat += impulse;
    if thermal.heat >= max_heat {
        thermal.overheated = true;
        thermal.heat = max_heat;
    }
}

/// Applies passive thermal dissipation, clamps to `max_heat`, and clears overheat hysteresis.
pub fn cool_and_clear_thermal_overheat(thermal: &mut ThermalState, max_heat: f32, dt_secs: f32) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    thermal.max_heat = max_heat;
    let max_heat = sanitize_thermal_state(thermal);
    if thermal.heat > 0.0 {
        let cooling = (PASSIVE_COOLING_BASE_PER_SEC
            + PASSIVE_COOLING_PROPORTIONAL_PER_SEC * thermal.heat)
            * dt_secs;
        thermal.heat = (thermal.heat - cooling).max(0.0);
    }
    thermal.heat = thermal.heat.min(max_heat);
    if thermal.overheated && thermal.heat <= max_heat * OVERHEAT_CLEAR_RATIO {
        thermal.overheated = false;
    }
}

/// Adds an instantaneous thermal impulse to `sub.thermal` and triggers overheat if at capacity.
pub fn apply_submodule_heat_impulse(sub: &mut Submodule, impulse: f32) {
    let max_heat = sub.thermal.max_heat;
    apply_thermal_heat_impulse(&mut sub.thermal, max_heat, impulse);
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

    cool_and_clear_thermal_overheat(&mut sub.thermal, max_heat, dt_secs);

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
