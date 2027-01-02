//! Deterministic `FixedUpdate` explicit 2D `ConduitNode`/`ConduitSegment` power routing (`ADR-013`).
//!
//! Traverses intact conduit segments sorted deterministically by `PersistentId` via BFS/flood-fill
//! from active reactors to connected `Submodule`s, reusing `ShipPowerPolicy` priority ordering,
//! manual breaker semantics (`Submodule::active`), and shared MW allocation helpers from `power.rs`.

use crate::components::{
    PersistentId, ShipDeckplan, ShipPowerPolicy, Submodule, SubmoduleCategory,
};
use crate::systems::atmosphere::sanitize_nonneg;
use crate::systems::power::{
    PowerBudgetSummary, PowerFloodFillStats, SubmodulePowerKey, SubmodulePowerState,
    allocate_island_power_budget, is_active_reactor, is_ship_pid_dirty,
    is_submodule_alive_and_active, select_best_island, ship_sub_keys_slice, sub_keys_match,
};
use bevy::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Derived runtime power-routing state for a `ShipDeckplan` entity (`ADR-013`).
///
/// Recomputed deterministically by `deckplan_power_flood_fill_system` whenever conduit topology,
/// `ShipPowerPolicy`, or submodule power properties change. Never serialized into save snapshots.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct DeckplanPowerState {
    /// `ConduitNode` IDs energized by an active reactor, sorted by `PersistentId.0`.
    pub connected_nodes: Vec<PersistentId>,
    /// `(node_id, island_index)` pairs for energized conduit nodes, sorted by `node_id.0`.
    pub node_islands: Vec<(PersistentId, u32)>,
    /// `Submodule` IDs on this ship reachable from an active reactor via intact conduits,
    /// sorted by `PersistentId.0`.
    pub connected_submodules: Vec<PersistentId>,
    /// `Submodule` IDs that are alive, breaker-on (`active`), conduit-connected, and not
    /// load-shed, sorted by `PersistentId.0`.
    pub powered_submodules: Vec<PersistentId>,
    /// Deterministic MW supply/demand snapshot across connected reactor islands.
    pub summary: PowerBudgetSummary,
}

impl DeckplanPowerState {
    /// Returns `true` if `node_id` is energized by at least one active reactor via intact conduits.
    #[inline]
    pub fn is_node_connected(&self, node_id: PersistentId) -> bool {
        self.connected_nodes
            .binary_search_by_key(&node_id.0, |pid| pid.0)
            .is_ok()
    }

    /// Returns the reactor island index energizing `node_id`, if connected.
    #[inline]
    pub fn node_island(&self, node_id: PersistentId) -> Option<u32> {
        self.node_islands
            .binary_search_by_key(&node_id.0, |(pid, _)| pid.0)
            .ok()
            .map(|idx| self.node_islands[idx].1)
    }

    /// Returns `true` if `sub_id` is linked to a `ConduitNode` energized by an active reactor.
    #[inline]
    pub fn is_submodule_connected(&self, sub_id: PersistentId) -> bool {
        self.connected_submodules
            .binary_search_by_key(&sub_id.0, |pid| pid.0)
            .is_ok()
    }

    /// Returns `true` if `sub_id` is alive, breaker-on (`active`), conduit-connected, and funded
    /// within its reactor island's MW budget.
    #[inline]
    pub fn is_submodule_powered(&self, sub_id: PersistentId) -> bool {
        self.powered_submodules
            .binary_search_by_key(&sub_id.0, |pid| pid.0)
            .is_ok()
    }

    /// Classifies `sub`'s operational power state on this deckplan (`ADR-002`, `ADR-013`).
    #[inline]
    pub fn submodule_power_state(
        &self,
        sub_id: PersistentId,
        sub: &Submodule,
    ) -> SubmodulePowerState {
        deckplan_submodule_power_state(self, sub_id, sub)
    }
}

/// Classifies `sub`'s operational power state on a `ShipDeckplan` without confusing manual
/// breaker state, conduit disconnection, and MW deficit load-shedding (`ADR-002`, `ADR-013`).
pub fn deckplan_submodule_power_state(
    power_state: &DeckplanPowerState,
    sub_id: PersistentId,
    sub: &Submodule,
) -> SubmodulePowerState {
    if !sub.health.is_finite() || sub.health <= 0.0 {
        return SubmodulePowerState::Destroyed;
    }
    if !sub.active {
        return SubmodulePowerState::ManualOff;
    }
    if !power_state.is_submodule_connected(sub_id) {
        return SubmodulePowerState::Disconnected;
    }
    if sub.power_shed {
        return SubmodulePowerState::LoadShed;
    }
    SubmodulePowerState::Powered
}

/// Recomputes deterministic conduit-graph connectivity and per-island MW priority load-shedding
/// for `deckplan` and `submodules` according to `policy` (`ADR-002`, `ADR-013`).
///
/// Traverses only `intact == true` `ConduitSegment`s in ascending `PersistentId.0` order.
/// Safely ignores dangling segment endpoints, empty graphs, duplicate IDs, and cyclic loops
/// with zero panics. Never mutates `Submodule::active`; only updates `Submodule::power_shed`
/// when a value actually changes.
pub fn recompute_deckplan_power_budget(
    deckplan: &ShipDeckplan,
    ship_pid: Option<PersistentId>,
    policy: &ShipPowerPolicy,
    submodules: &mut [(PersistentId, &mut Submodule)],
) -> DeckplanPowerState {
    let Some(ship_pid) = ship_pid else {
        return DeckplanPowerState::default();
    };

    // Deduplicate conduit nodes deterministically by ascending PersistentId.0.
    let mut node_map: BTreeMap<u64, Option<u64>> = BTreeMap::new();
    for node in &deckplan.conduit_nodes {
        node_map
            .entry(node.id.0)
            .or_insert_with(|| node.submodule_id.map(|pid| pid.0));
    }

    if node_map.is_empty() {
        for (_, sub) in submodules.iter_mut() {
            if sub.ship_id == ship_pid && sub.power_shed {
                sub.power_shed = false;
            }
        }
        return DeckplanPowerState::default();
    }

    let node_count = node_map.len();
    let mut node_ids: Vec<u64> = Vec::with_capacity(node_count);
    let mut node_idx: HashMap<u64, usize> = HashMap::with_capacity(node_count);
    let mut sub_to_nodes: BTreeMap<u64, Vec<usize>> = BTreeMap::new();

    for (idx, (&nid, &sub_id_opt)) in node_map.iter().enumerate() {
        node_ids.push(nid);
        node_idx.insert(nid, idx);
        if let Some(sub_id) = sub_id_opt {
            sub_to_nodes.entry(sub_id).or_default().push(idx);
        }
    }

    // Build undirected adjacency lists over intact segments, ignoring dangling node IDs.
    let mut adj: Vec<Vec<(u64, usize)>> = vec![Vec::new(); node_count];
    for seg in &deckplan.conduit_segments {
        if !seg.intact {
            continue;
        }
        let (Some(&a), Some(&b)) = (node_idx.get(&seg.node_a.0), node_idx.get(&seg.node_b.0))
        else {
            continue;
        };
        if a == b {
            continue;
        }
        adj[a].push((seg.id.0, b));
        adj[b].push((seg.id.0, a));
    }
    for neighbors in &mut adj {
        neighbors.sort_unstable_by_key(|&(seg_id, n_idx)| (seg_id, node_ids[n_idx]));
    }

    let mut reactor_indices: Vec<usize> = submodules
        .iter()
        .enumerate()
        .filter_map(|(idx, (_, sub))| is_active_reactor(sub, ship_pid).then_some(idx))
        .collect();
    reactor_indices.sort_by_key(|&i| submodules[i].0.0);

    // Phase 1: Deterministic BFS flood-fill assigning connected reactor islands.
    let mut node_island: Vec<Option<u32>> = vec![None; node_count];
    let mut island_count: u32 = 0;
    let mut queue = VecDeque::new();

    for &r_idx in &reactor_indices {
        let reactor_pid = submodules[r_idx].0.0;
        let Some(linked_nodes) = sub_to_nodes.get(&reactor_pid) else {
            continue;
        };
        for &start_node in linked_nodes {
            if node_island[start_node].is_some() {
                continue;
            }
            let cur_island = island_count;
            island_count = island_count.saturating_add(1);
            node_island[start_node] = Some(cur_island);
            queue.push_back(start_node);

            while let Some(u) = queue.pop_front() {
                for &(_, v) in &adj[u] {
                    if node_island[v].is_none() {
                        node_island[v] = Some(cur_island);
                        queue.push_back(v);
                    }
                }
            }
        }
    }

    let mut connected_nodes = Vec::new();
    let mut node_islands = Vec::new();
    for (idx, &nid) in node_ids.iter().enumerate() {
        if let Some(island) = node_island[idx] {
            let pid = PersistentId(nid);
            connected_nodes.push(pid);
            node_islands.push((pid, island));
        }
    }

    let island_len = usize::try_from(island_count).unwrap_or(0);
    let mut island_supply = vec![0.0_f32; island_len];
    let mut touched = Vec::new();

    for &r_idx in &reactor_indices {
        let (r_pid, ref sub) = submodules[r_idx];
        collect_linked_node_islands(&sub_to_nodes, r_pid.0, &node_island, &mut touched);
        if touched.is_empty() {
            continue;
        }
        let output = sanitize_nonneg(sub.power_output_mw);
        let share = output / (touched.len() as f32);
        for &id in &touched {
            if let Some(slot) = usize::try_from(id)
                .ok()
                .and_then(|i| island_supply.get_mut(i))
            {
                *slot += share;
            }
        }
    }

    // Phase 2: Record connected submodules and bucket active, healthy consumers by island.
    let mut connected_submodules = Vec::new();
    let mut island_consumers: Vec<Vec<usize>> = vec![Vec::new(); island_len];

    for (idx, (sub_pid, sub)) in submodules.iter().enumerate() {
        if sub.ship_id != ship_pid {
            continue;
        }
        collect_linked_node_islands(&sub_to_nodes, sub_pid.0, &node_island, &mut touched);
        if touched.is_empty() {
            continue;
        }
        connected_submodules.push(*sub_pid);

        if sub.category == SubmoduleCategory::Reactor || !is_submodule_alive_and_active(sub) {
            continue;
        }
        let draw = sanitize_nonneg(sub.power_draw_mw);
        if draw <= 0.0 {
            continue;
        }
        let Some(chosen_island) = select_best_island(&touched, &island_supply) else {
            continue;
        };
        if let Some(bucket) = usize::try_from(chosen_island)
            .ok()
            .and_then(|i| island_consumers.get_mut(i))
        {
            bucket.push(idx);
        }
    }

    connected_submodules.sort_unstable_by_key(|pid| pid.0);

    // Phase 3: Shared MW priority allocation & conditional Submodule::power_shed updates.
    let summary = allocate_island_power_budget(
        ship_pid,
        policy,
        submodules,
        &island_supply,
        &mut island_consumers,
        island_count,
    );

    let mut powered_submodules = Vec::new();
    for (sub_pid, sub) in submodules.iter() {
        if sub.ship_id == ship_pid
            && is_submodule_alive_and_active(sub)
            && !sub.power_shed
            && connected_submodules
                .binary_search_by_key(&sub_pid.0, |pid| pid.0)
                .is_ok()
        {
            powered_submodules.push(*sub_pid);
        }
    }
    powered_submodules.sort_unstable_by_key(|pid| pid.0);

    DeckplanPowerState {
        connected_nodes,
        node_islands,
        connected_submodules,
        powered_submodules,
        summary,
    }
}

fn collect_linked_node_islands(
    sub_to_nodes: &BTreeMap<u64, Vec<usize>>,
    sub_pid: u64,
    node_island: &[Option<u32>],
    out: &mut Vec<u32>,
) {
    out.clear();
    let Some(linked_nodes) = sub_to_nodes.get(&sub_pid) else {
        return;
    };
    for &idx in linked_nodes {
        if let Some(id) = node_island.get(idx).copied().flatten()
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out.sort_unstable();
}

struct DeckplanShipCache {
    ship_pid: Option<PersistentId>,
    nodes_key: Vec<(u64, Option<u64>)>,
    segments_key: Vec<(u64, u64, u64, bool)>,
    policy: ShipPowerPolicy,
    sub_keys: Vec<SubmodulePowerKey>,
}

/// Internal per-system dirty-flag cache for `deckplan_power_flood_fill_system`.
///
/// Reuses scratch buffers so unchanged ticks—and unrelated room gas, fire, breach, or scar
/// mutations on `ShipDeckplan`—perform zero heap allocations.
#[derive(Default)]
pub struct DeckplanPowerCache {
    ships: HashMap<Entity, DeckplanShipCache>,
    scratch_nodes: Vec<(u64, Option<u64>)>,
    scratch_segments: Vec<(u64, u64, u64, bool)>,
    scratch_subs: Vec<(Entity, SubmodulePowerKey)>,
    scratch_dirty_ships: Vec<Entity>,
    scratch_dirty_pids: Vec<PersistentId>,
    scratch_policy_removed: HashSet<Entity>,
    scratch_pid_removed: HashSet<Entity>,
}

fn fill_deckplan_topology_keys(
    deckplan: &ShipDeckplan,
    nodes_out: &mut Vec<(u64, Option<u64>)>,
    segments_out: &mut Vec<(u64, u64, u64, bool)>,
) {
    nodes_out.clear();
    nodes_out.extend(
        deckplan
            .conduit_nodes
            .iter()
            .map(|n| (n.id.0, n.submodule_id.map(|pid| pid.0))),
    );
    nodes_out.sort_unstable();

    segments_out.clear();
    segments_out.extend(
        deckplan
            .conduit_segments
            .iter()
            .map(|s| (s.id.0, s.node_a.0, s.node_b.0, s.intact)),
    );
    segments_out.sort_unstable();
}

type DeckplanShipQueryItem<'a> = (
    Entity,
    Option<Ref<'a, PersistentId>>,
    Ref<'a, ShipDeckplan>,
    Option<&'a mut DeckplanPowerState>,
    Option<Ref<'a, ShipPowerPolicy>>,
);

/// `FixedUpdate` system computing `DeckplanPowerState` and per-island MW priority load-shedding
/// (`Submodule::power_shed`) for every `ShipDeckplan` entity (`ADR-013`).
///
/// Tracks per-ship conduit topology (node IDs/submodule links, segment endpoints/`intact` flags),
/// `ShipPowerPolicy`, ship `PersistentId`, and submodule power properties so unchanged ticks and
/// unrelated atmosphere/fire/breach/scar updates skip BFS recomputations entirely.
/// Never gates on `SimClock::paused`, so topology edits take effect on the next `FixedUpdate` tick.
#[allow(clippy::too_many_arguments)]
pub fn deckplan_power_flood_fill_system(
    mut commands: Commands,
    mut ships: Query<DeckplanShipQueryItem<'_>>,
    mut submodules: Query<(Entity, Ref<PersistentId>, &mut Submodule)>,
    mut removed_ships: RemovedComponents<ShipDeckplan>,
    mut removed_submodules: RemovedComponents<Submodule>,
    mut removed_policies: RemovedComponents<ShipPowerPolicy>,
    mut removed_pids: RemovedComponents<PersistentId>,
    mut cache: Local<DeckplanPowerCache>,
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

    let any_new_or_pid_dirty = ships
        .iter()
        .any(|(ship_ent, ship_pid_opt, _, state_opt, _)| {
            let Some(cached) = cache.ships.get(&ship_ent) else {
                return true;
            };
            state_opt.is_none()
                || is_ship_pid_dirty(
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

    for (ship_ent, ship_pid_opt, deckplan, state_opt, policy_opt) in &ships {
        let current_pid = ship_pid_opt.as_ref().map(|p| **p);
        let is_dirty = match cache.ships.get(&ship_ent) {
            None => true,
            Some(cached) => {
                let state_missing = state_opt.is_none();
                let pid_dirty = is_ship_pid_dirty(
                    ship_ent,
                    &ship_pid_opt,
                    cached.ship_pid,
                    &cache.scratch_pid_removed,
                );
                let topology_dirty = if deckplan.is_changed() {
                    fill_deckplan_topology_keys(
                        &deckplan,
                        &mut cache.scratch_nodes,
                        &mut cache.scratch_segments,
                    );
                    cache.scratch_nodes != cached.nodes_key
                        || cache.scratch_segments != cached.segments_key
                } else {
                    false
                };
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

                state_missing || pid_dirty || topology_dirty || policy_dirty || subs_dirty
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
        let Ok((_, ship_pid_opt, deckplan, state_opt, policy_opt)) = ships.get_mut(ship_ent) else {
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

        let next_state =
            recompute_deckplan_power_budget(&deckplan, ship_pid, policy, &mut ship_subs);

        match state_opt {
            Some(mut state_mut) => {
                if *state_mut != next_state {
                    *state_mut = next_state;
                }
            }
            None => {
                commands.entity(ship_ent).insert(next_state);
            }
        }

        let entry = cache
            .ships
            .entry(ship_ent)
            .or_insert_with(|| DeckplanShipCache {
                ship_pid,
                nodes_key: Vec::new(),
                segments_key: Vec::new(),
                policy: ShipPowerPolicy::default(),
                sub_keys: Vec::new(),
            });
        entry.ship_pid = ship_pid;
        fill_deckplan_topology_keys(&deckplan, &mut entry.nodes_key, &mut entry.segments_key);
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
