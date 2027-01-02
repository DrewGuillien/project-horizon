//! Deterministic `FixedUpdate` per-room multi-gas atmosphere diffusion, `BreachNode` venting,
//! and `FireNode` combustion/spread/extinguish simulation for `ShipDeckplan` (`ADR-004`, `ADR-013`).

use crate::components::deckplan::is_finite_vec2;
use crate::components::{
    DECKPLAN_LEGACY_TILE_UNITS, DEFAULT_DOOR_PORTAL_WIDTH, DoorPortal, FireNode, PersistentId,
    Room, ShipDeckplan,
};
use crate::resources::{DataRegistry, GasDef, PersistentIdGenerator, SimClock};
use crate::systems::atmosphere::{
    AtmosphereFireConfig, FIRE_ZERO_EPSILON, VENT_ZERO_EPSILON, collect_combustible_gases,
    compute_sim_substeps, gas_supports_combustion, sanitize_gas_map, sanitize_nonneg, sanitize_pct,
};
use bevy::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Reference room area (`64.0 * 64.0 = 4096.0` sq units) equating one legacy tile to continuous
/// `Room.area()` for diffusion, venting, and combustion scaling (`ADR-013`).
pub const DECKPLAN_REF_ROOM_AREA: f32 = DECKPLAN_LEGACY_TILE_UNITS * DECKPLAN_LEGACY_TILE_UNITS;

/// Reference portal width (`40.0` ship-local units) for normalizing door conductance and open
/// airlock venting rates (`ADR-013`).
pub const DECKPLAN_REF_PORTAL_WIDTH: f32 = DEFAULT_DOOR_PORTAL_WIDTH;

/// Default radius assigned to a `FireNode` ignited in an adjacent room across an open portal.
pub const DEFAULT_SPREAD_FIRE_RADIUS: f32 = 16.0;

/// Maximum per-room explicit outgoing diffusion fraction per substep to guarantee monotonicity and
/// exact mass conservation across arbitrary room areas and portal counts.
const MAX_ROOM_DIFFUSION_FRACTION: f64 = 0.45;

/// `FixedUpdate` system advancing per-room multi-gas diffusion, `BreachNode` vacuum venting,
/// open-airlock venting, and `FireNode` combustion/spread/extinguish across all `ShipDeckplan`
/// entities, scaled deterministically by `SimClock::effective_scale()`.
pub fn deckplan_atmosphere_and_fire_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    config: Res<AtmosphereFireConfig>,
    registry: Option<Res<DataRegistry>>,
    mut id_gen: Option<ResMut<PersistentIdGenerator>>,
    mut deckplans: Query<(Entity, Option<&PersistentId>, &mut ShipDeckplan)>,
) {
    let Some((total_steps, step_dt)) = compute_sim_substeps(&time, &clock, &config) else {
        return;
    };
    let gas_defs = registry.as_deref().map(|r| &r.gases);

    // Sort dirty ships deterministically and build each topology index once per tick.
    let mut order: Vec<(Option<u64>, Entity, DeckplanAtmoIndex, u64)> = deckplans
        .iter()
        .filter_map(|(entity, pid, deckplan)| {
            let index = DeckplanAtmoIndex::build(deckplan);
            if deckplan_needs_step(deckplan, &index, &config, gas_defs) {
                let fallback_next = next_fallback_fire_id(deckplan);
                Some((pid.map(|p| p.0), entity, index, fallback_next))
            } else {
                None
            }
        })
        .collect();
    order.sort_unstable_by_key(|&(pid, entity, _, _)| (pid, entity));

    if order.is_empty() {
        return;
    }

    // Iterate substeps outside and ships inside so shared PersistentIdGenerator allocations match
    // identically across 1x, 4x, and 16x SimClock speeds.
    for _ in 0..total_steps {
        for (_, entity, index, fallback_next) in &mut order {
            let Ok((_, _, mut deckplan)) = deckplans.get_mut(*entity) else {
                continue;
            };
            let mut allocate = || match id_gen.as_deref_mut() {
                Some(generator) => generator.allocate(),
                None => {
                    let id = PersistentId(*fallback_next);
                    *fallback_next = fallback_next.saturating_add(1);
                    id
                }
            };
            step_deckplan_with_index(
                &mut deckplan,
                index,
                step_dt,
                &config,
                gas_defs,
                &mut allocate,
            );
        }
    }
}

/// Advances one deterministic atmosphere, venting, and fire substep of `dt_secs` on `deckplan`.
///
/// Newly spread `FireNode`s receive deterministic fallback IDs starting after the current maximum
/// `FireNode.id.0`. Use [`step_deckplan_atmosphere_and_fire_with_ids`] to supply IDs from
/// `PersistentIdGenerator`.
pub fn step_deckplan_atmosphere_and_fire(
    deckplan: &mut ShipDeckplan,
    dt_secs: f32,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
) {
    let mut next_raw = next_fallback_fire_id(deckplan);
    step_deckplan_atmosphere_and_fire_with_ids(deckplan, dt_secs, config, gas_defs, &mut || {
        let id = PersistentId(next_raw);
        next_raw = next_raw.saturating_add(1);
        id
    });
}

/// Advances one deterministic atmosphere, venting, and fire substep of `dt_secs` on `deckplan`,
/// allocating IDs for newly spread `FireNode`s via `next_id`.
pub fn step_deckplan_atmosphere_and_fire_with_ids(
    deckplan: &mut ShipDeckplan,
    dt_secs: f32,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
    next_id: &mut impl FnMut() -> PersistentId,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }

    let index = DeckplanAtmoIndex::build(deckplan);
    step_deckplan_with_index(deckplan, &index, dt_secs, config, gas_defs, next_id);
}

pub(crate) fn step_deckplan_with_index(
    deckplan: &mut ShipDeckplan,
    index: &DeckplanAtmoIndex,
    dt_secs: f32,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
    next_id: &mut impl FnMut() -> PersistentId,
) {
    sanitize_all_room_gases(&mut deckplan.rooms);
    diffuse_rooms(deckplan, index, dt_secs, config, gas_defs);
    vent_rooms(deckplan, index, dt_secs, config);
    step_fire_nodes(deckplan, index, dt_secs, config, gas_defs, next_id);
}

/// Canonical, ID-sorted lookup tables for a `ShipDeckplan` snapshot (deduplicating duplicate
/// `PersistentId`s deterministically, first entry wins).
pub(crate) struct DeckplanAtmoIndex {
    /// `room_id.0 -> (room_vec_idx, positive_finite_area_or_0)`.
    rooms: BTreeMap<u64, (usize, f64)>,
    /// Canonical interior portals (`door_open`, `room_b.is_some()`, distinct valid positive-area
    /// endpoints, positive finite width), sorted by `portal.id.0`.
    open_interior_portals: Vec<CanonicalPortal>,
    /// Combined deduplicated `BreachNode` severities and open vacuum portal widths (normalized by
    /// `DECKPLAN_REF_PORTAL_WIDTH`) per valid positive-area room ID.
    effective_breaches: BTreeMap<u64, f64>,
}

struct CanonicalPortal {
    id: u64,
    room_a: u64,
    room_b: u64,
    width: f64,
    anchor_pos: [f32; 2],
}

impl DeckplanAtmoIndex {
    pub(crate) fn build(deckplan: &ShipDeckplan) -> Self {
        let mut rooms: BTreeMap<u64, (usize, f64)> = BTreeMap::new();
        for (idx, room) in deckplan.rooms.iter().enumerate() {
            let raw_area = f64::from(room.area());
            let area = if raw_area.is_finite() && raw_area > 0.0 {
                raw_area
            } else {
                0.0
            };
            rooms.entry(room.id.0).or_insert((idx, area));
        }

        let mut wall_map: BTreeMap<u64, usize> = BTreeMap::new();
        for (idx, wall) in deckplan.walls.iter().enumerate() {
            wall_map.entry(wall.id.0).or_insert(idx);
        }

        let mut portal_dedup: BTreeMap<u64, &DoorPortal> = BTreeMap::new();
        for portal in &deckplan.doors {
            portal_dedup.entry(portal.id.0).or_insert(portal);
        }

        let mut open_interior_portals = Vec::new();
        let mut effective_breaches: BTreeMap<u64, f64> = BTreeMap::new();
        let ref_width = f64::from(DECKPLAN_REF_PORTAL_WIDTH);

        for (&pid, portal) in &portal_dedup {
            if !portal.door_open {
                continue;
            }
            let width = f64::from(portal.width);
            if !width.is_finite() || width <= 0.0 {
                continue;
            }
            let Some(&(_, area_a)) = rooms.get(&portal.room_a.0) else {
                continue;
            };
            if area_a <= 0.0 {
                continue;
            }

            match portal.room_b {
                None => {
                    *effective_breaches.entry(portal.room_a.0).or_insert(0.0) += width / ref_width;
                }
                Some(room_b_pid) => {
                    if room_b_pid == portal.room_a {
                        continue;
                    }
                    let Some(&(_, area_b)) = rooms.get(&room_b_pid.0) else {
                        continue;
                    };
                    if area_b <= 0.0 {
                        continue;
                    }
                    let anchor_pos =
                        resolve_portal_anchor(deckplan, &rooms, &wall_map, portal, room_b_pid);
                    open_interior_portals.push(CanonicalPortal {
                        id: pid,
                        room_a: portal.room_a.0,
                        room_b: room_b_pid.0,
                        width,
                        anchor_pos,
                    });
                }
            }
        }

        let mut seen_breach = BTreeSet::new();
        for breach in &deckplan.breach_nodes {
            if !seen_breach.insert(breach.id.0) {
                continue;
            }
            let sev = f64::from(sanitize_nonneg(breach.severity));
            if sev <= 0.0 {
                continue;
            }
            if let Some(&(_, area)) = rooms.get(&breach.room_id.0)
                && area > 0.0
            {
                *effective_breaches.entry(breach.room_id.0).or_insert(0.0) += sev;
            }
        }

        Self {
            rooms,
            open_interior_portals,
            effective_breaches,
        }
    }
}

pub(crate) fn next_fallback_fire_id(deckplan: &ShipDeckplan) -> u64 {
    deckplan
        .fire_nodes
        .iter()
        .map(|f| f.id.0)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

fn resolve_portal_anchor(
    deckplan: &ShipDeckplan,
    rooms: &BTreeMap<u64, (usize, f64)>,
    wall_map: &BTreeMap<u64, usize>,
    portal: &DoorPortal,
    fallback_room_id: PersistentId,
) -> [f32; 2] {
    if let Some(&wall_idx) = wall_map.get(&portal.wall_segment_id.0) {
        let wall = &deckplan.walls[wall_idx];
        let pt = wall.point_at(portal.offset_t);
        if is_finite_vec2(pt) {
            return pt;
        }
    }
    if let Some(&(room_idx, _)) = rooms.get(&fallback_room_id.0) {
        let room = &deckplan.rooms[room_idx];
        let mut sx = 0.0_f64;
        let mut sy = 0.0_f64;
        let mut count = 0_usize;
        for &v in &room.polygon {
            if is_finite_vec2(v) {
                sx += f64::from(v[0]);
                sy += f64::from(v[1]);
                count += 1;
            }
        }
        if count > 0 {
            return [(sx / count as f64) as f32, (sy / count as f64) as f32];
        }
    }
    [0.0, 0.0]
}

fn has_dirty_gas(room: &Room) -> bool {
    room.gases
        .values()
        .any(|&v| !v.is_finite() || v <= 0.0 || v > 100.0)
}

fn gas_diffusion_rate_mult(gas_id: &str, gas_defs: Option<&HashMap<String, GasDef>>) -> f64 {
    gas_defs
        .and_then(|defs| defs.get(gas_id))
        .map_or(1.0, |def| {
            f64::from(sanitize_nonneg(def.diffusion_rate_mult))
        })
}

fn portal_conductance_dt(base_rate: f64, rate_mult: f64, portal_width: f64, dt: f64) -> f64 {
    base_rate
        * rate_mult
        * f64::from(DECKPLAN_REF_ROOM_AREA)
        * (portal_width / f64::from(DECKPLAN_REF_PORTAL_WIDTH))
        * dt
}

fn room_oxidizer_pct(room: &Room, gas_defs: Option<&HashMap<String, GasDef>>) -> f32 {
    let mut entries: Vec<(&str, f32)> = room
        .gases
        .iter()
        .filter(|(gas_id, _)| gas_supports_combustion(gas_id, gas_defs))
        .filter_map(|(gas_id, &raw_pct)| {
            let pct = sanitize_pct(raw_pct);
            (pct > 0.0).then_some((gas_id.as_str(), pct))
        })
        .collect();
    entries.sort_by_key(|(gas_id, _)| *gas_id);
    entries.into_iter().map(|(_, pct)| pct).sum()
}

fn has_diffusing_gas_gradient(
    room_a: &Room,
    room_b: &Room,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> bool {
    room_a
        .gases
        .keys()
        .chain(room_b.gases.keys())
        .any(|gas_id| {
            gas_diffusion_rate_mult(gas_id, gas_defs) > 0.0
                && room_a.gas_pct(gas_id) != room_b.gas_pct(gas_id)
        })
}

fn fires_need_step(
    deckplan: &ShipDeckplan,
    index: &DeckplanAtmoIndex,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> bool {
    if deckplan.fire_nodes.is_empty() {
        return false;
    }

    let min_oxidizer = sanitize_pct(config.fire_combustion_min_o2_pct);
    let can_burn = sanitize_nonneg(config.fire_growth_rate_per_sec) > 0.0
        || sanitize_nonneg(config.fire_o2_consumption_at_max) > 0.0
        || sanitize_nonneg(config.fire_spread_rate_per_sec) > 0.0;
    let can_extinguish = sanitize_nonneg(config.fire_extinguish_rate_per_sec) > 0.0;

    let mut seen_ids = BTreeSet::new();
    for fire in &deckplan.fire_nodes {
        if !seen_ids.insert(fire.id.0)
            || !fire.intensity.is_finite()
            || fire.intensity <= 0.0
            || fire.intensity > 100.0
            || !fire.radius.is_finite()
            || fire.radius < 0.0
        {
            return true;
        }
        let oxidizer = match index.rooms.get(&fire.room_id.0) {
            Some(&(room_idx, area)) if area > 0.0 => {
                room_oxidizer_pct(&deckplan.rooms[room_idx], gas_defs)
            }
            _ => 0.0,
        };
        if oxidizer >= min_oxidizer {
            if can_burn {
                return true;
            }
        } else if can_extinguish {
            return true;
        }
    }

    false
}

pub(crate) fn deckplan_needs_step(
    deckplan: &ShipDeckplan,
    index: &DeckplanAtmoIndex,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> bool {
    if deckplan.rooms.iter().any(has_dirty_gas)
        || fires_need_step(deckplan, index, config, gas_defs)
    {
        return true;
    }

    let can_vent = sanitize_nonneg(config.breach_vent_proportional_rate) > 0.0
        || sanitize_nonneg(config.breach_vent_base_rate) > 0.0;
    if can_vent
        && index.effective_breaches.iter().any(|(&room_id, &sev)| {
            sev > 0.0
                && index
                    .rooms
                    .get(&room_id)
                    .is_some_and(|&(idx, _)| !deckplan.rooms[idx].gases.is_empty())
        })
    {
        return true;
    }

    if sanitize_nonneg(config.o2_diffusion_rate_per_sec) > 0.0 {
        for portal in &index.open_interior_portals {
            if let (Some(&(idx_a, _)), Some(&(idx_b, _))) = (
                index.rooms.get(&portal.room_a),
                index.rooms.get(&portal.room_b),
            ) && has_diffusing_gas_gradient(
                &deckplan.rooms[idx_a],
                &deckplan.rooms[idx_b],
                gas_defs,
            ) {
                return true;
            }
        }
    }

    false
}

fn sanitize_all_room_gases(rooms: &mut [Room]) {
    for room in rooms {
        sanitize_gas_map(&mut room.gases);
    }
}

fn collect_sorted_gas_ids(deckplan: &ShipDeckplan, index: &DeckplanAtmoIndex) -> Vec<String> {
    let mut ids = BTreeSet::new();
    for &(room_idx, area) in index.rooms.values() {
        if area <= 0.0 {
            continue;
        }
        for gas_id in deckplan.rooms[room_idx].gases.keys() {
            ids.insert(gas_id.clone());
        }
    }
    ids.into_iter().collect()
}

fn diffuse_rooms(
    deckplan: &mut ShipDeckplan,
    index: &DeckplanAtmoIndex,
    dt_secs: f32,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
) {
    if index.open_interior_portals.is_empty() {
        return;
    }

    let base_rate = f64::from(sanitize_nonneg(config.o2_diffusion_rate_per_sec));
    if base_rate <= 0.0 {
        return;
    }

    let sorted_gas_ids = collect_sorted_gas_ids(deckplan, index);
    if sorted_gas_ids.is_empty() {
        return;
    }

    let dt = f64::from(dt_secs);

    for gas_id in sorted_gas_ids {
        let rate_mult = gas_diffusion_rate_mult(&gas_id, gas_defs);
        if rate_mult <= 0.0 {
            continue;
        }

        // Accumulate each room's unconstrained explicit outgoing fraction to compute symmetric
        // stability scaling factors preserving exact mass conservation.
        let mut raw_lambda: BTreeMap<u64, f64> = BTreeMap::new();
        for portal in &index.open_interior_portals {
            let conductance_dt = portal_conductance_dt(base_rate, rate_mult, portal.width, dt);
            if let Some(&(_, area_a)) = index.rooms.get(&portal.room_a) {
                *raw_lambda.entry(portal.room_a).or_insert(0.0) += conductance_dt / area_a;
            }
            if let Some(&(_, area_b)) = index.rooms.get(&portal.room_b) {
                *raw_lambda.entry(portal.room_b).or_insert(0.0) += conductance_dt / area_b;
            }
        }

        let mut safety_scale: BTreeMap<u64, f64> = BTreeMap::new();
        for (&room_id, &lambda) in &raw_lambda {
            let s = if lambda > MAX_ROOM_DIFFUSION_FRACTION {
                MAX_ROOM_DIFFUSION_FRACTION / lambda
            } else {
                1.0
            };
            safety_scale.insert(room_id, s);
        }

        let prev: BTreeMap<u64, f64> = index
            .rooms
            .iter()
            .filter(|&(_, &(_, area))| area > 0.0)
            .map(|(&room_id, &(room_idx, _))| {
                (
                    room_id,
                    f64::from(deckplan.rooms[room_idx].gas_pct(&gas_id)),
                )
            })
            .collect();
        let mut delta: BTreeMap<u64, f64> = BTreeMap::new();

        for portal in &index.open_interior_portals {
            let (Some(&(_, area_a)), Some(&(_, area_b))) = (
                index.rooms.get(&portal.room_a),
                index.rooms.get(&portal.room_b),
            ) else {
                continue;
            };
            let c_a = prev.get(&portal.room_a).copied().unwrap_or(0.0);
            let c_b = prev.get(&portal.room_b).copied().unwrap_or(0.0);
            let s_a = safety_scale.get(&portal.room_a).copied().unwrap_or(1.0);
            let s_b = safety_scale.get(&portal.room_b).copied().unwrap_or(1.0);
            let conductance_dt = portal_conductance_dt(base_rate, rate_mult, portal.width, dt);
            let flux_mass = conductance_dt * s_a.min(s_b) * (c_b - c_a);
            if flux_mass == 0.0 {
                continue;
            }
            *delta.entry(portal.room_a).or_insert(0.0) += flux_mass / area_a;
            *delta.entry(portal.room_b).or_insert(0.0) -= flux_mass / area_b;
        }

        for (room_id, d) in delta {
            if let Some(&(room_idx, _)) = index.rooms.get(&room_id) {
                let c_prev = prev.get(&room_id).copied().unwrap_or(0.0);
                deckplan.rooms[room_idx].set_gas_pct(&gas_id, sanitize_pct((c_prev + d) as f32));
            }
        }
    }
}

fn vent_rooms(
    deckplan: &mut ShipDeckplan,
    index: &DeckplanAtmoIndex,
    dt_secs: f32,
    config: &AtmosphereFireConfig,
) {
    if index.effective_breaches.is_empty() {
        return;
    }

    let prop_rate = f64::from(sanitize_nonneg(config.breach_vent_proportional_rate));
    let base_rate = f64::from(sanitize_nonneg(config.breach_vent_base_rate));
    if prop_rate <= 0.0 && base_rate <= 0.0 {
        return;
    }

    let ref_area = f64::from(DECKPLAN_REF_ROOM_AREA);
    let dt = f64::from(dt_secs);

    for (&room_id, &sev) in &index.effective_breaches {
        let Some(&(room_idx, area)) = index.rooms.get(&room_id) else {
            continue;
        };
        if area <= 0.0 || sev <= 0.0 {
            continue;
        }
        let room = &mut deckplan.rooms[room_idx];
        let mut gas_ids: Vec<String> = room.gases.keys().cloned().collect();
        if gas_ids.is_empty() {
            continue;
        }
        gas_ids.sort();
        let total_gas: f64 = gas_ids.iter().map(|id| f64::from(room.gas_pct(id))).sum();
        if total_gas <= 0.0 {
            continue;
        }
        let area_scale = ref_area / area;
        let total_drain = (total_gas * prop_rate + base_rate) * sev * area_scale * dt;
        if total_drain <= 0.0 {
            continue;
        }
        let remaining_ratio = ((total_gas - total_drain) / total_gas).clamp(0.0, 1.0);
        for gas_id in gas_ids {
            let current = f64::from(room.gas_pct(&gas_id));
            let next = (current * remaining_ratio) as f32;
            room.set_gas_pct(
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

struct RoomSpreadAccum {
    total_spread: f32,
    anchor_portal_id: u64,
    anchor_pos: [f32; 2],
}

fn step_fire_nodes(
    deckplan: &mut ShipDeckplan,
    index: &DeckplanAtmoIndex,
    dt_secs: f32,
    config: &AtmosphereFireConfig,
    gas_defs: Option<&HashMap<String, GasDef>>,
    next_id: &mut impl FnMut() -> PersistentId,
) {
    if deckplan.fire_nodes.is_empty() {
        return;
    }

    // Deduplicate FireNode IDs (first entry wins, matching Room/Wall/Door/Breach) and sanitize.
    let mut seen_fire_ids = BTreeSet::new();
    deckplan.fire_nodes.retain(|f| seen_fire_ids.insert(f.id.0));
    for fire in &mut deckplan.fire_nodes {
        fire.intensity = sanitize_pct(fire.intensity);
        fire.radius = sanitize_nonneg(fire.radius);
    }

    let mut fire_order: Vec<(u64, usize)> = deckplan
        .fire_nodes
        .iter()
        .enumerate()
        .map(|(idx, f)| (f.id.0, idx))
        .collect();
    fire_order.sort_unstable();

    let min_oxidizer = sanitize_pct(config.fire_combustion_min_o2_pct);
    let spread_threshold = sanitize_pct(config.fire_spread_threshold);
    let o2_consumption = sanitize_nonneg(config.fire_o2_consumption_at_max);
    let growth_rate = sanitize_nonneg(config.fire_growth_rate_per_sec);
    let spread_rate = sanitize_nonneg(config.fire_spread_rate_per_sec);
    let extinguish_rate = sanitize_nonneg(config.fire_extinguish_rate_per_sec);
    let ref_area = f64::from(DECKPLAN_REF_ROOM_AREA);

    // Precompute sorted combustible gas entries and oxidizer totals per valid positive-area room.
    let mut room_oxidizer: BTreeMap<u64, f32> = BTreeMap::new();
    let mut room_combustible: BTreeMap<u64, Vec<(String, f32)>> = BTreeMap::new();
    for (&room_id, &(room_idx, area)) in &index.rooms {
        if area <= 0.0 {
            continue;
        }
        let (entries, total) = collect_combustible_gases(&deckplan.rooms[room_idx].gases, gas_defs);
        room_oxidizer.insert(room_id, total);
        room_combustible.insert(room_id, entries);
    }

    let prev_intensities: Vec<f32> = deckplan.fire_nodes.iter().map(|f| f.intensity).collect();
    let mut next_intensities = prev_intensities.clone();
    let mut room_consumed: BTreeMap<u64, f64> = BTreeMap::new();

    for &(_, idx) in &fire_order {
        let fire = &deckplan.fire_nodes[idx];
        let prev = prev_intensities[idx];
        if prev <= 0.0 {
            continue;
        }
        // Dangling or zero-area rooms supply zero oxidizer so orphaned fires extinguish cleanly.
        let (area, oxidizer) = match index.rooms.get(&fire.room_id.0) {
            Some(&(_, area)) if area > 0.0 => (
                area,
                room_oxidizer.get(&fire.room_id.0).copied().unwrap_or(0.0),
            ),
            _ => (0.0, 0.0),
        };
        if area > 0.0 && oxidizer >= min_oxidizer {
            let area_scale = ref_area / area;
            let consumed = f64::from(o2_consumption)
                * f64::from(prev / 100.0)
                * area_scale
                * f64::from(dt_secs);
            *room_consumed.entry(fire.room_id.0).or_insert(0.0) += consumed;

            let growth = growth_rate * (oxidizer.min(100.0) / 100.0) * dt_secs;
            next_intensities[idx] = sanitize_pct(prev + growth);
        } else {
            let decayed = (prev - extinguish_rate * dt_secs).max(0.0);
            next_intensities[idx] = if decayed < FIRE_ZERO_EPSILON {
                0.0
            } else {
                decayed
            };
        }
    }

    // Consume combustible gases proportionally per room in deterministic sorted key order.
    for (room_id, total_consumed) in room_consumed {
        let Some(&(room_idx, _)) = index.rooms.get(&room_id) else {
            continue;
        };
        let Some(entries) = room_combustible.get(&room_id) else {
            continue;
        };
        let oxidizer_total = f64::from(room_oxidizer.get(&room_id).copied().unwrap_or(0.0));
        if oxidizer_total <= 0.0 {
            continue;
        }
        let clamped_consumed = total_consumed.clamp(0.0, oxidizer_total);
        let room = &mut deckplan.rooms[room_idx];
        if entries.len() == 1 {
            let (gas_id, pct) = &entries[0];
            let next = (f64::from(*pct) - clamped_consumed) as f32;
            room.set_gas_pct(gas_id, sanitize_pct(next));
        } else {
            for (gas_id, pct) in entries {
                let share = clamped_consumed * (f64::from(*pct) / oxidizer_total);
                let next = (f64::from(*pct) - share) as f32;
                room.set_gas_pct(gas_id, sanitize_pct(next));
            }
        }
    }

    // Spread from pre-step burning fires within overlapping radii and across open portals only.
    let mut portal_spreads: BTreeMap<u64, RoomSpreadAccum> = BTreeMap::new();

    for &(_, src_idx) in &fire_order {
        let src_prev = prev_intensities[src_idx];
        if src_prev < spread_threshold {
            continue;
        }
        let src = &deckplan.fire_nodes[src_idx];
        let Some(&(_, src_area)) = index.rooms.get(&src.room_id.0) else {
            continue;
        };
        if src_area <= 0.0
            || room_oxidizer.get(&src.room_id.0).copied().unwrap_or(0.0) < min_oxidizer
        {
            continue;
        }
        let spread = spread_rate * (src_prev / 100.0) * dt_secs;
        if spread <= 0.0 {
            continue;
        }

        // Within-room spread to overlapping FireNodes.
        for &(_, dst_idx) in &fire_order {
            if dst_idx == src_idx {
                continue;
            }
            let dst = &deckplan.fire_nodes[dst_idx];
            if dst.room_id != src.room_id {
                continue;
            }
            if fires_overlap(src, dst) {
                next_intensities[dst_idx] = sanitize_pct(next_intensities[dst_idx] + spread);
            }
        }

        // Cross-portal spread to adjacent rooms strictly across open interior DoorPortals.
        for portal in &index.open_interior_portals {
            let dst_room_id = if portal.room_a == src.room_id.0 {
                portal.room_b
            } else if portal.room_b == src.room_id.0 {
                portal.room_a
            } else {
                continue;
            };
            if room_oxidizer.get(&dst_room_id).copied().unwrap_or(0.0) < min_oxidizer {
                continue;
            }
            let entry = portal_spreads
                .entry(dst_room_id)
                .or_insert_with(|| RoomSpreadAccum {
                    total_spread: 0.0,
                    anchor_portal_id: portal.id,
                    anchor_pos: portal.anchor_pos,
                });
            entry.total_spread = sanitize_pct(entry.total_spread + spread);
            if portal.id < entry.anchor_portal_id {
                entry.anchor_portal_id = portal.id;
                entry.anchor_pos = portal.anchor_pos;
            }
        }
    }

    for (idx, fire) in deckplan.fire_nodes.iter_mut().enumerate() {
        fire.intensity = next_intensities[idx];
    }

    let mut spawned_fires = Vec::new();
    for (dst_room_id, accum) in portal_spreads {
        if accum.total_spread <= 0.0 {
            continue;
        }
        // Reinforce the nearest live FireNode in dst_room (tie-broken by ascending PersistentId.0).
        let target_idx = deckplan
            .fire_nodes
            .iter()
            .enumerate()
            .filter(|(_, f)| f.room_id.0 == dst_room_id && f.intensity > 0.0)
            .min_by(|(_, a), (_, b)| {
                let da = dist_sq_f64(a.pos, accum.anchor_pos);
                let db = dist_sq_f64(b.pos, accum.anchor_pos);
                da.total_cmp(&db).then_with(|| a.id.0.cmp(&b.id.0))
            })
            .map(|(idx, _)| idx);

        match target_idx {
            Some(idx) => {
                let next = sanitize_pct(deckplan.fire_nodes[idx].intensity + accum.total_spread);
                deckplan.fire_nodes[idx].intensity = next;
            }
            None => {
                spawned_fires.push(FireNode {
                    id: next_id(),
                    pos: accum.anchor_pos,
                    radius: DEFAULT_SPREAD_FIRE_RADIUS,
                    intensity: accum.total_spread,
                    room_id: PersistentId(dst_room_id),
                });
            }
        }
    }

    deckplan.fire_nodes.retain(|f| f.intensity > 0.0);
    deckplan.fire_nodes.extend(spawned_fires);
}

fn dist_sq_f64(a: [f32; 2], b: [f32; 2]) -> f64 {
    if !is_finite_vec2(a) || !is_finite_vec2(b) {
        return f64::INFINITY;
    }
    let dx = f64::from(a[0]) - f64::from(b[0]);
    let dy = f64::from(a[1]) - f64::from(b[1]);
    dx * dx + dy * dy
}

fn fires_overlap(a: &FireNode, b: &FireNode) -> bool {
    let r_sum = f64::from(a.radius) + f64::from(b.radius);
    if !r_sum.is_finite() || r_sum <= 0.0 {
        return false;
    }
    dist_sq_f64(a.pos, b.pos) <= r_sum * r_sum
}
