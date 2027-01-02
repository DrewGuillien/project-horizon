//! Deterministic continuous `ShipDeckplan` crew navigation via room-`DoorPortal` A*,
//! local clearance steering around solid `Submodule` footprints and `WallSegment`s,
//! reach-radius hazard/conduit/station interactions, and area-scaled room respiration
//! (`ADR-005`, `ADR-013`, Issue #125).

use crate::components::deckplan::is_finite_vec2;
use crate::components::{
    CrewExertion, CrewMember, CrewStatModifiers, DEFAULT_CREW_COLLISION_RADIUS,
    DEFAULT_CREW_REACH_RADIUS, DeckplanCrewLocation, DeckplanCrewOrder, DeckplanNavStatus,
    DeckplanSubmodulePose, DoorPortal, PersistentId, Room, ShipDeckplan, Submodule, WallSegment,
    point_in_polygon, point_to_segment_distance,
};
use crate::resources::{DataRegistry, PersistentIdGenerator, SimClock, SpeciesDef};
use crate::systems::atmosphere::{
    AtmosphereFireConfig, FIRE_ZERO_EPSILON, compute_sim_substeps, sanitize_nonneg, sanitize_pct,
};
use crate::systems::crew::{CrewSimConfig, effective_crew_max_health, resolve_crew_modifiers};
use crate::systems::deckplan_atmosphere::{
    DECKPLAN_REF_ROOM_AREA, DeckplanAtmoIndex, deckplan_needs_step, next_fallback_fire_id,
    step_deckplan_with_index,
};
use crate::systems::deckplan_power::DeckplanPowerState;
use bevy::prelude::*;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap};

/// Arrival distance threshold for `MoveTo` and `ManStation` orders in ship-local units.
const ARRIVAL_EPSILON: f32 = 2.0;

/// Quantization factor converting Euclidean ship-local distance to fixed-point `u64` A* cost.
const ASTAR_COST_SCALE: f64 = 1000.0;

/// Minimum progress threshold (fraction of desired step) below which movement is considered stalled.
const MIN_STEP_PROGRESS_EPS: f32 = 1e-4;

/// Number of deterministic iterative depenetration passes after each continuous move step.
const DEPENETRATION_PASSES: usize = 4;

/// Candidate steering fan angles (degrees) relative to the desired heading, ordered so exact
/// ties break deterministically toward positive CCW deflection.
const STEER_FAN_DEGREES: [f32; 13] = [
    0.0, 15.0, -15.0, 30.0, -30.0, 45.0, -45.0, 60.0, -60.0, 75.0, -75.0, 90.0, -90.0,
];

/// Command message assigning a continuous `DeckplanCrewOrder` to a crew entity (`ADR-013`).
///
/// Processed in `SimCommandSet::Apply` even while `SimClock.paused == true` so routes update
/// immediately.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct AssignDeckplanCrewOrder {
    pub crew_entity: Entity,
    pub order: DeckplanCrewOrder,
}

/// Deterministic room-to-portal macro route computed by [`find_deckplan_portal_path`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeckplanRoute {
    /// Ordered open `DoorPortal` IDs to cross (`portal_path[0]` is next).
    pub portal_path: Vec<PersistentId>,
    /// Ordered destination `Room` IDs reached after crossing each corresponding portal.
    pub room_path: Vec<PersistentId>,
}

/// Runtime submodule reference bundle used by continuous crew systems.
pub struct DeckplanSubmoduleRef<'a> {
    pub id: PersistentId,
    pub pose: &'a DeckplanSubmodulePose,
    pub submodule: Option<&'a Submodule>,
}

#[derive(Clone)]
struct SolidWallPiece {
    a: [f32; 2],
    b: [f32; 2],
    half_thickness: f32,
}

#[derive(Clone)]
struct NavRoom {
    id: PersistentId,
    vec_idx: usize,
    area: f64,
    centroid: [f32; 2],
}

#[derive(Clone)]
struct NavPortal {
    room_a: u64,
    room_b: u64,
    width: f32,
    anchor: [f32; 2],
    tangent: [f32; 2],
    normal_a_to_b: [f32; 2],
}

#[derive(Clone, Copy)]
struct PortalEdge {
    portal_id: u64,
    neighbor_room: u64,
    anchor: [f32; 2],
    width: f32,
}

/// Canonical, `PersistentId`-sorted topology index for continuous crew navigation.
struct DeckplanNavIndex {
    rooms: BTreeMap<u64, NavRoom>,
    portals: BTreeMap<u64, NavPortal>,
    adj: BTreeMap<u64, Vec<PortalEdge>>,
    solid_walls: Vec<SolidWallPiece>,
}

impl DeckplanNavIndex {
    fn build(deckplan: &ShipDeckplan) -> Self {
        let mut rooms: BTreeMap<u64, NavRoom> = BTreeMap::new();
        for (idx, room) in deckplan.rooms.iter().enumerate() {
            let raw_area = f64::from(room.area());
            let area = if raw_area.is_finite() && raw_area > 0.0 {
                raw_area
            } else {
                0.0
            };
            rooms.entry(room.id.0).or_insert_with(|| NavRoom {
                id: room.id,
                vec_idx: idx,
                area,
                centroid: polygon_centroid(&room.polygon),
            });
        }

        let mut walls: BTreeMap<u64, &WallSegment> = BTreeMap::new();
        for wall in &deckplan.walls {
            let len = wall.length();
            if len.is_finite()
                && len > 1e-4
                && is_finite_vec2(wall.p0)
                && is_finite_vec2(wall.p1)
                && wall.thickness.is_finite()
                && wall.thickness >= 0.0
            {
                walls.entry(wall.id.0).or_insert(wall);
            }
        }

        // Deduplicate portals deterministically (first entry wins).
        let mut portal_dedup: BTreeMap<u64, &DoorPortal> = BTreeMap::new();
        for portal in &deckplan.doors {
            portal_dedup.entry(portal.id.0).or_insert(portal);
        }

        let mut portals: BTreeMap<u64, NavPortal> = BTreeMap::new();
        let mut adj: BTreeMap<u64, Vec<PortalEdge>> = BTreeMap::new();
        let mut cutouts_by_wall: BTreeMap<u64, Vec<(f32, f32)>> = BTreeMap::new();
        for &rid in rooms.keys() {
            adj.insert(rid, Vec::new());
        }

        for (&pid, portal) in &portal_dedup {
            if !portal.door_open {
                continue;
            }
            let Some(room_b_pid) = portal.room_b else {
                // Exterior airlocks are never walkable even if opened.
                continue;
            };
            if room_b_pid == portal.room_a {
                continue;
            }
            let (Some(room_a), Some(room_b)) =
                (rooms.get(&portal.room_a.0), rooms.get(&room_b_pid.0))
            else {
                continue;
            };
            if room_a.area <= 0.0 || room_b.area <= 0.0 {
                continue;
            }
            if !portal.width.is_finite() || portal.width <= 0.0 {
                continue;
            }
            let Some(&wall) = walls.get(&portal.wall_segment_id.0) else {
                continue;
            };
            let wall_len = wall.length();
            if wall_len <= 1e-4 {
                continue;
            }

            let anchor = wall.point_at(portal.offset_t);
            if !is_finite_vec2(anchor) {
                continue;
            }
            let dx = wall.p1[0] - wall.p0[0];
            let dy = wall.p1[1] - wall.p0[1];
            let tangent = [dx / wall_len, dy / wall_len];
            let perp = [-tangent[1], tangent[0]];

            let probe_plus = [anchor[0] + perp[0] * 4.0, anchor[1] + perp[1] * 4.0];
            let probe_minus = [anchor[0] - perp[0] * 4.0, anchor[1] - perp[1] * 4.0];
            let poly_b = &deckplan.rooms[room_b.vec_idx].polygon;
            let plus_in_b = point_in_polygon(probe_plus, poly_b);
            let minus_in_b = point_in_polygon(probe_minus, poly_b);
            let normal_a_to_b = if plus_in_b && !minus_in_b {
                perp
            } else if minus_in_b && !plus_in_b {
                [-perp[0], -perp[1]]
            } else {
                let to_b = [
                    room_b.centroid[0] - anchor[0],
                    room_b.centroid[1] - anchor[1],
                ];
                if dot2(to_b, perp) >= 0.0 {
                    perp
                } else {
                    [-perp[0], -perp[1]]
                }
            };

            let t_clamped = if portal.offset_t.is_finite() {
                portal.offset_t.clamp(0.0, 1.0)
            } else {
                0.5
            };
            let center_s = t_clamped * wall_len;
            let half_w = 0.5 * portal.width;
            let s0 = (center_s - half_w).clamp(0.0, wall_len);
            let s1 = (center_s + half_w).clamp(0.0, wall_len);
            if s1 > s0 + 1e-4 {
                cutouts_by_wall.entry(wall.id.0).or_default().push((s0, s1));
            }

            portals.insert(
                pid,
                NavPortal {
                    room_a: room_a.id.0,
                    room_b: room_b.id.0,
                    width: portal.width,
                    anchor,
                    tangent,
                    normal_a_to_b,
                },
            );

            adj.entry(room_a.id.0).or_default().push(PortalEdge {
                portal_id: pid,
                neighbor_room: room_b.id.0,
                anchor,
                width: portal.width,
            });
            adj.entry(room_b.id.0).or_default().push(PortalEdge {
                portal_id: pid,
                neighbor_room: room_a.id.0,
                anchor,
                width: portal.width,
            });
        }

        for edges in adj.values_mut() {
            edges.sort_unstable_by_key(|e| (e.portal_id, e.neighbor_room));
        }

        // Build solid wall sub-segments by subtracting merged open interior portal cutouts.
        let mut solid_walls = Vec::new();
        for (&wall_id, &wall) in &walls {
            let wall_len = wall.length();
            let half_t = 0.5 * wall.thickness;
            let Some(mut cutouts) = cutouts_by_wall.remove(&wall_id) else {
                solid_walls.push(SolidWallPiece {
                    a: wall.p0,
                    b: wall.p1,
                    half_thickness: half_t,
                });
                continue;
            };
            cutouts.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.total_cmp(&y.1)));

            let mut merged: Vec<(f32, f32)> = Vec::with_capacity(cutouts.len());
            for (s0, s1) in cutouts {
                if let Some(last) = merged.last_mut()
                    && s0 <= last.1 + 1e-4
                {
                    last.1 = last.1.max(s1);
                    continue;
                }
                merged.push((s0, s1));
            }

            let mut cursor = 0.0_f32;
            for (s0, s1) in merged {
                if s0 - cursor > 1e-3 {
                    solid_walls.push(SolidWallPiece {
                        a: wall.point_at(cursor / wall_len),
                        b: wall.point_at(s0 / wall_len),
                        half_thickness: half_t,
                    });
                }
                cursor = cursor.max(s1);
            }
            if wall_len - cursor > 1e-3 {
                solid_walls.push(SolidWallPiece {
                    a: wall.point_at(cursor / wall_len),
                    b: wall.p1,
                    half_thickness: half_t,
                });
            }
        }

        Self {
            rooms,
            portals,
            adj,
            solid_walls,
        }
    }

    fn portal_normal_into(&self, portal_id: u64, target_room: u64) -> Option<[f32; 2]> {
        let p = self.portals.get(&portal_id)?;
        if p.room_b == target_room {
            Some(p.normal_a_to_b)
        } else if p.room_a == target_room {
            Some([-p.normal_a_to_b[0], -p.normal_a_to_b[1]])
        } else {
            None
        }
    }
}

/// Returns the `PersistentId` of the enclosing positive-area `Room` containing `point`,
/// tie-breaking shared boundaries deterministically by ascending `Room.id.0`.
pub fn find_enclosing_room(point: &[f32; 2], deckplan: &ShipDeckplan) -> Option<PersistentId> {
    if !is_finite_vec2(*point) {
        return None;
    }
    let mut best: Option<PersistentId> = None;
    for room in &deckplan.rooms {
        if room.area() <= 0.0 {
            continue;
        }
        if best.is_some_and(|b| room.id.0 >= b.0) {
            continue;
        }
        if point_in_polygon(*point, &room.polygon) {
            best = Some(room.id);
        }
    }
    best
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct PortalOpenNode {
    f_cost: u64,
    h_cost: u64,
    room_id: u64,
    entry_portal_id: u64,
}

impl Ord for PortalOpenNode {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap with deterministic tie-breaking by (f_cost, h_cost, room_id, entry_portal_id).
        other
            .f_cost
            .cmp(&self.f_cost)
            .then_with(|| other.h_cost.cmp(&self.h_cost))
            .then_with(|| other.room_id.cmp(&self.room_id))
            .then_with(|| other.entry_portal_id.cmp(&self.entry_portal_id))
    }
}

impl PartialOrd for PortalOpenNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Deterministic A* macro router across open interior `DoorPortal`s on a `ShipDeckplan`.
///
/// Rejects closed/locked portals, exterior airlocks, dangling references, and doorways narrower
/// than `2.0 * collision_radius`. Prefers hazard-free rooms when detours exist.
#[allow(clippy::too_many_arguments)]
pub fn find_deckplan_portal_path(
    deckplan: &ShipDeckplan,
    start_pos: [f32; 2],
    start_room: PersistentId,
    goal_pos: [f32; 2],
    goal_room: PersistentId,
    collision_radius: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> Option<DeckplanRoute> {
    let nav = DeckplanNavIndex::build(deckplan);
    find_portal_path_with_index(
        deckplan,
        &nav,
        start_pos,
        start_room,
        goal_pos,
        goal_room,
        collision_radius,
        config,
        species,
    )
}

#[allow(clippy::too_many_arguments)]
fn find_portal_path_with_index(
    deckplan: &ShipDeckplan,
    nav: &DeckplanNavIndex,
    start_pos: [f32; 2],
    start_room: PersistentId,
    goal_pos: [f32; 2],
    goal_room: PersistentId,
    collision_radius: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> Option<DeckplanRoute> {
    if !is_finite_vec2(start_pos) || !is_finite_vec2(goal_pos) {
        return None;
    }
    let start_entry = nav.rooms.get(&start_room.0)?;
    let goal_entry = nav.rooms.get(&goal_room.0)?;
    if start_entry.area <= 0.0 || goal_entry.area <= 0.0 {
        return None;
    }
    if start_room == goal_room {
        return Some(DeckplanRoute::default());
    }

    let radius = sanitize_collision_radius(collision_radius);
    let min_door_width = 2.0 * radius - 1e-3;
    let hazard_penalty = u64::from(config.hazard_path_penalty).saturating_mul(1000);

    let mut g_score: BTreeMap<u64, u64> = BTreeMap::new();
    let mut entry_pos: BTreeMap<u64, [f32; 2]> = BTreeMap::new();
    let mut came_from: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
    let mut closed: BTreeMap<u64, bool> = BTreeMap::new();
    let mut open = BinaryHeap::new();

    g_score.insert(start_room.0, 0);
    entry_pos.insert(start_room.0, start_pos);
    let start_h = quantize_dist(start_pos, goal_pos);
    open.push(PortalOpenNode {
        f_cost: start_h,
        h_cost: start_h,
        room_id: start_room.0,
        entry_portal_id: 0,
    });

    while let Some(current) = open.pop() {
        if closed.get(&current.room_id).copied().unwrap_or(false) {
            continue;
        }
        if current.room_id == goal_room.0 {
            let mut portal_path = Vec::new();
            let mut room_path = Vec::new();
            let mut trace = goal_room.0;
            while trace != start_room.0 {
                let &(prev_room, portal_id) = came_from.get(&trace)?;
                portal_path.push(PersistentId(portal_id));
                room_path.push(PersistentId(trace));
                trace = prev_room;
            }
            portal_path.reverse();
            room_path.reverse();
            return Some(DeckplanRoute {
                portal_path,
                room_path,
            });
        }

        closed.insert(current.room_id, true);
        let cur_g = g_score.get(&current.room_id).copied().unwrap_or(u64::MAX);
        let cur_pos = entry_pos
            .get(&current.room_id)
            .copied()
            .unwrap_or(start_pos);

        let Some(edges) = nav.adj.get(&current.room_id) else {
            continue;
        };
        for edge in edges {
            if closed.get(&edge.neighbor_room).copied().unwrap_or(false) {
                continue;
            }
            if edge.width < min_door_width {
                continue;
            }
            let Some(neighbor_info) = nav.rooms.get(&edge.neighbor_room) else {
                continue;
            };
            let room_hazardous = is_room_hazardous_for_species(
                deckplan,
                &deckplan.rooms[neighbor_info.vec_idx],
                config,
                species,
            );
            let step_cost = quantize_dist(cur_pos, edge.anchor).saturating_add(if room_hazardous {
                hazard_penalty
            } else {
                0
            });
            let tentative_g = cur_g.saturating_add(step_cost);

            let prev_best = g_score
                .get(&edge.neighbor_room)
                .copied()
                .unwrap_or(u64::MAX);
            if tentative_g < prev_best {
                g_score.insert(edge.neighbor_room, tentative_g);
                entry_pos.insert(edge.neighbor_room, edge.anchor);
                came_from.insert(edge.neighbor_room, (current.room_id, edge.portal_id));
                let h = quantize_dist(edge.anchor, goal_pos);
                open.push(PortalOpenNode {
                    f_cost: tentative_g.saturating_add(h),
                    h_cost: h,
                    room_id: edge.neighbor_room,
                    entry_portal_id: edge.portal_id,
                });
            }
        }
    }

    None
}

/// Immediately applies a `DeckplanCrewOrder` to a living crew member on `deckplan`, validating
/// targets and precomputing `portal_path` / `room_path` (works while `SimClock.paused == true`).
#[allow(clippy::too_many_arguments)]
pub fn apply_assign_deckplan_crew_order(
    deckplan: &ShipDeckplan,
    member: &mut CrewMember,
    loc: &mut DeckplanCrewLocation,
    exertion: &mut CrewExertion,
    order: &DeckplanCrewOrder,
    submodules: &[DeckplanSubmoduleRef<'_>],
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> bool {
    if !member.health.is_finite() || member.health <= 0.0 || !is_finite_vec2(loc.pos) {
        return false;
    }

    let nav = DeckplanNavIndex::build(deckplan);
    loc.collision_radius = sanitize_collision_radius(loc.collision_radius);
    loc.room_id = find_enclosing_room(&loc.pos, deckplan);

    match *order {
        DeckplanCrewOrder::Idle => {
            reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            true
        }
        other => {
            let Some((goal_pos, goal_room, _)) =
                resolve_order_target(deckplan, &nav, loc, &other, submodules)
            else {
                return false;
            };
            let Some(start_room) = loc.room_id else {
                return false;
            };
            let Some(route) = find_portal_path_with_index(
                deckplan,
                &nav,
                loc.pos,
                start_room,
                goal_pos,
                goal_room,
                loc.collision_radius,
                config,
                species,
            ) else {
                loc.order = other;
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.work_progress = 0.0;
                loc.nav_status = DeckplanNavStatus::Blocked;
                *exertion = CrewExertion::Idle;
                return false;
            };
            loc.order = other;
            loc.portal_path = route.portal_path;
            loc.room_path = route.room_path;
            loc.work_progress = 0.0;
            loc.nav_status = DeckplanNavStatus::Moving;
            true
        }
    }
}

/// Applies one deterministic substep of room-based respiration, toxic gas damage, local
/// `FireNode` proximity damage, and area-scaled byproduct emission for a living crew member.
#[allow(clippy::too_many_arguments)]
pub fn step_deckplan_crew_respiration_and_health(
    deckplan: &mut ShipDeckplan,
    member: &mut CrewMember,
    loc: &mut DeckplanCrewLocation,
    exertion: CrewExertion,
    dt_secs: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
    modifiers: CrewStatModifiers,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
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

    if !is_finite_vec2(loc.pos) {
        loc.room_id = None;
        return;
    }
    let radius = sanitize_collision_radius(loc.collision_radius);
    let room_id = find_enclosing_room(&loc.pos, deckplan);
    loc.room_id = room_id;
    let Some(room_id) = room_id else {
        return;
    };
    let Some(room_idx) = deckplan.rooms.iter().position(|r| r.id == room_id) else {
        return;
    };

    let area = f64::from(deckplan.rooms[room_idx].area());
    if !area.is_finite() || area <= 0.0 {
        return;
    }
    let area_scale = f64::from(DECKPLAN_REF_ROOM_AREA) / area;

    let base_drain_rate = match exertion {
        CrewExertion::Idle => config.idle_o2_drain_per_sec,
        CrewExertion::Moving => config.moving_o2_drain_per_sec,
        CrewExertion::Working => config.working_o2_drain_per_sec,
        CrewExertion::FightingFire => config.fighting_fire_o2_drain_per_sec,
    };

    let breathable: Option<(&str, f32)> = match species {
        Some(spec) => spec
            .breathable_gas
            .as_ref()
            .map(|b| (b.gas_id.as_str(), b.min_safe_pct)),
        None => Some(("oxygen", config.low_o2_threshold_pct)),
    };

    let mut health_loss = 0.0_f32;
    if let Some((gas_id, min_safe_pct)) = breathable {
        let current_pct = f64::from(sanitize_pct(deckplan.rooms[room_idx].gas_pct(gas_id)));
        let drain = f64::from(sanitize_nonneg(base_drain_rate))
            * f64::from(mods.gas_consumption_mult)
            * area_scale
            * f64::from(dt_secs);
        let next_pct = sanitize_pct((current_pct - drain) as f32);
        deckplan.rooms[room_idx].set_gas_pct(gas_id, next_pct);

        let threshold = sanitize_pct(min_safe_pct);
        if threshold > 0.0 && next_pct < threshold {
            let deficit_ratio = ((threshold - next_pct) / threshold).clamp(0.0, 1.0);
            health_loss += sanitize_nonneg(config.hypoxia_damage_per_sec) * deficit_ratio * dt_secs;
        }
    }

    if let Some(spec) = species {
        // Sort toxic gas checks deterministically by gas ID.
        let mut toxic_refs: Vec<_> = spec.toxic_gases.iter().collect();
        toxic_refs.sort_by(|a, b| a.gas_id.cmp(&b.gas_id));
        for toxic in toxic_refs {
            let max_safe = sanitize_pct(toxic.max_safe_pct);
            let current_pct = sanitize_pct(deckplan.rooms[room_idx].gas_pct(&toxic.gas_id));
            if current_pct > max_safe && max_safe < 100.0 {
                let excess_ratio = ((current_pct - max_safe) / (100.0 - max_safe)).clamp(0.0, 1.0);
                health_loss += sanitize_nonneg(toxic.damage_per_sec) * excess_ratio * dt_secs;
            }
        }
    }

    // Apply damage from the strongest active FireNode touching the crew member's circle.
    let mut max_fire = 0.0_f32;
    for fire in &deckplan.fire_nodes {
        if fire.room_id != room_id || !is_finite_vec2(fire.pos) {
            continue;
        }
        let intensity = sanitize_pct(fire.intensity);
        if intensity <= 0.0 {
            continue;
        }
        let touch_dist = sanitize_nonneg(fire.radius) + radius;
        if dist2(loc.pos, fire.pos) <= touch_dist {
            max_fire = max_fire.max(intensity);
        }
    }
    if max_fire > 0.0 {
        health_loss +=
            sanitize_nonneg(config.fire_damage_at_max_per_sec) * (max_fire / 100.0) * dt_secs;
    }

    let scaled_loss = health_loss * mods.hazard_damage_mult;
    if scaled_loss > 0.0 {
        member.health = (member.health - scaled_loss).clamp(0.0, max_hp);
    }

    if member.health > 0.0
        && let Some(spec) = species
        && let Some(byproduct) = &spec.respiratory_byproduct
    {
        let emit = f64::from(sanitize_nonneg(byproduct.emission_rate_per_sec))
            * area_scale
            * f64::from(dt_secs);
        if emit > 0.0 {
            let current = f64::from(sanitize_pct(
                deckplan.rooms[room_idx].gas_pct(&byproduct.gas_id),
            ));
            deckplan.rooms[room_idx]
                .set_gas_pct(&byproduct.gas_id, sanitize_pct((current + emit) as f32));
        }
    }
}

/// Advances one deterministic substep of continuous crew navigation, reach-radius interactions,
/// and room-based respiration/health for all crew aboard `deckplan`.
pub fn step_deckplan_crew_on_ship(
    deckplan: &mut ShipDeckplan,
    ship_pid: Option<PersistentId>,
    crew: &mut [(
        &mut CrewMember,
        &mut DeckplanCrewLocation,
        &mut CrewExertion,
    )],
    submodules: &[DeckplanSubmoduleRef<'_>],
    dt_secs: f32,
    config: &CrewSimConfig,
    species_defs: Option<&HashMap<String, SpeciesDef>>,
) {
    step_deckplan_crew_on_ship_with_power(
        deckplan,
        ship_pid,
        None,
        crew,
        submodules,
        dt_secs,
        config,
        species_defs,
    );
}

#[allow(clippy::too_many_arguments)]
fn step_deckplan_crew_on_ship_with_power(
    deckplan: &mut ShipDeckplan,
    ship_pid: Option<PersistentId>,
    power_state: Option<&DeckplanPowerState>,
    crew: &mut [(
        &mut CrewMember,
        &mut DeckplanCrewLocation,
        &mut CrewExertion,
    )],
    submodules: &[DeckplanSubmoduleRef<'_>],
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

    let nav = DeckplanNavIndex::build(deckplan);

    for (member, loc, exertion) in crew.iter_mut() {
        if loc.ship_id != ship_pid {
            continue;
        }
        loc.collision_radius = sanitize_collision_radius(loc.collision_radius);
        loc.work_progress = sanitize_nonneg(loc.work_progress);

        let species = species_defs.and_then(|map| map.get(&member.species_id));
        let modifiers = resolve_crew_modifiers(species, &member.traits, &config.trait_modifiers);
        let max_hp = effective_crew_max_health(member, species, modifiers);
        member.max_health = max_hp;

        if !member.health.is_finite() || member.health <= 0.0 {
            member.health = 0.0;
            reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            continue;
        }
        member.health = member.health.clamp(0.0, max_hp);

        if !is_finite_vec2(loc.pos) {
            loc.room_id = None;
            loc.portal_path.clear();
            loc.room_path.clear();
            loc.work_progress = 0.0;
            loc.nav_status = DeckplanNavStatus::Blocked;
            **exertion = CrewExertion::Idle;
            continue;
        }

        loc.room_id = find_enclosing_room(&loc.pos, deckplan);

        step_deckplan_crew_order(
            deckplan,
            &nav,
            power_state,
            loc,
            exertion,
            submodules,
            dt_secs,
            config,
            species,
            modifiers,
        );
        step_deckplan_crew_respiration_and_health(
            deckplan, member, loc, **exertion, dt_secs, config, species, modifiers,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn step_deckplan_crew_order(
    deckplan: &mut ShipDeckplan,
    nav: &DeckplanNavIndex,
    power_state: Option<&DeckplanPowerState>,
    loc: &mut DeckplanCrewLocation,
    exertion: &mut CrewExertion,
    submodules: &[DeckplanSubmoduleRef<'_>],
    dt_secs: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
    modifiers: CrewStatModifiers,
) {
    let order = loc.order;
    match order {
        DeckplanCrewOrder::Idle => {
            loc.portal_path.clear();
            loc.room_path.clear();
            loc.work_progress = 0.0;
            loc.nav_status = DeckplanNavStatus::Idle;
            *exertion = CrewExertion::Idle;
        }
        DeckplanCrewOrder::MoveTo { pos } => {
            loc.work_progress = 0.0;
            let Some((goal_pos, goal_room, _)) =
                resolve_order_target(deckplan, nav, loc, &order, submodules)
            else {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Blocked;
                *exertion = CrewExertion::Idle;
                return;
            };
            if is_point_blocked_by_submodule(pos, loc.collision_radius, submodules, loc.ship_id) {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Blocked;
                *exertion = CrewExertion::Idle;
                return;
            }
            if dist2(loc.pos, goal_pos) <= ARRIVAL_EPSILON {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Arrived;
                *exertion = CrewExertion::Idle;
                return;
            }
            advance_deckplan_movement(
                deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                species, modifiers,
            );
            if dist2(loc.pos, goal_pos) <= ARRIVAL_EPSILON {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Arrived;
                *exertion = CrewExertion::Idle;
            }
        }
        DeckplanCrewOrder::ManStation(station_id) => {
            loc.work_progress = 0.0;
            let Some(sub_ref) = submodules
                .iter()
                .find(|s| s.id == station_id && s.pose.ship_id == loc.ship_id)
            else {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Blocked;
                *exertion = CrewExertion::Idle;
                return;
            };
            if let Some(sub) = sub_ref.submodule
                && (!sub.health.is_finite() || sub.health <= 0.0)
            {
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Blocked);
                return;
            }
            let Some((goal_pos, goal_room, _)) =
                resolve_order_target(deckplan, nav, loc, &order, submodules)
            else {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Blocked;
                *exertion = CrewExertion::Idle;
                return;
            };

            if dist2(loc.pos, goal_pos) > ARRIVAL_EPSILON {
                advance_deckplan_movement(
                    deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                    species, modifiers,
                );
            }
            if dist2(loc.pos, goal_pos) <= ARRIVAL_EPSILON {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Arrived;
                let powered_and_alive = match sub_ref.submodule {
                    None => true,
                    Some(sub) => {
                        sub.health.is_finite()
                            && sub.health > 0.0
                            && sub.active
                            && !sub.power_shed
                            && power_state.is_none_or(|ps| ps.is_submodule_powered(station_id))
                    }
                };
                *exertion = if powered_and_alive {
                    CrewExertion::Working
                } else {
                    CrewExertion::Idle
                };
            }
        }
        DeckplanCrewOrder::FightFire(fire_id) => {
            loc.work_progress = 0.0;
            let Some(fire_idx) = deckplan.fire_nodes.iter().position(|f| f.id == fire_id) else {
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            };
            let fire_intensity = sanitize_pct(deckplan.fire_nodes[fire_idx].intensity);
            if fire_intensity <= 0.0 {
                deckplan.fire_nodes.remove(fire_idx);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            }
            let Some((goal_pos, goal_room, reach_bonus)) =
                resolve_order_target(deckplan, nav, loc, &order, submodules)
            else {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Blocked;
                *exertion = CrewExertion::Idle;
                return;
            };
            let interact_dist = DEFAULT_CREW_REACH_RADIUS + reach_bonus;
            if dist2(loc.pos, goal_pos) > interact_dist {
                advance_deckplan_movement(
                    deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                    species, modifiers,
                );
                if dist2(loc.pos, goal_pos) > interact_dist {
                    return;
                }
            }

            loc.portal_path.clear();
            loc.room_path.clear();
            loc.nav_status = DeckplanNavStatus::Working;
            *exertion = CrewExertion::FightingFire;

            let rate = sanitize_nonneg(config.fire_fight_rate_per_sec)
                * modifiers.clamped().firefighting_rate_mult;
            let next = (fire_intensity - rate * dt_secs).max(0.0);
            if next < FIRE_ZERO_EPSILON {
                deckplan.fire_nodes.remove(fire_idx);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            } else {
                deckplan.fire_nodes[fire_idx].intensity = next;
            }
        }
        DeckplanCrewOrder::RepairBreach(breach_id) => {
            loc.work_progress = 0.0;
            let Some(breach_idx) = deckplan.breach_nodes.iter().position(|b| b.id == breach_id)
            else {
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            };
            let sev = sanitize_nonneg(deckplan.breach_nodes[breach_idx].severity);
            if sev <= 0.0 {
                deckplan.breach_nodes.remove(breach_idx);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            }
            let Some((goal_pos, goal_room, _)) =
                resolve_order_target(deckplan, nav, loc, &order, submodules)
            else {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.nav_status = DeckplanNavStatus::Blocked;
                *exertion = CrewExertion::Idle;
                return;
            };
            if dist2(loc.pos, goal_pos) > DEFAULT_CREW_REACH_RADIUS {
                advance_deckplan_movement(
                    deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                    species, modifiers,
                );
                if dist2(loc.pos, goal_pos) > DEFAULT_CREW_REACH_RADIUS {
                    return;
                }
            }

            loc.portal_path.clear();
            loc.room_path.clear();
            loc.nav_status = DeckplanNavStatus::Working;
            *exertion = CrewExertion::Working;

            let rate = sanitize_nonneg(config.breach_repair_rate_per_sec)
                * modifiers.clamped().work_rate_mult;
            let next = (sev - rate * dt_secs).max(0.0);
            if next < FIRE_ZERO_EPSILON {
                deckplan.breach_nodes.remove(breach_idx);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            } else {
                deckplan.breach_nodes[breach_idx].severity = next;
            }
        }
        DeckplanCrewOrder::RepairConduit(seg_id) => {
            if deckplan.conduit_segment_intact(seg_id) != Some(false) {
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
                return;
            }
            let Some((node_a, node_b)) = conduit_segment_endpoints(deckplan, seg_id) else {
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.work_progress = 0.0;
                loc.nav_status = DeckplanNavStatus::Blocked;
                *exertion = CrewExertion::Idle;
                return;
            };
            let seg_dist = point_to_segment_distance(loc.pos, node_a, node_b);
            if seg_dist > DEFAULT_CREW_REACH_RADIUS {
                let Some((goal_pos, goal_room, _)) =
                    resolve_order_target(deckplan, nav, loc, &order, submodules)
                else {
                    loc.portal_path.clear();
                    loc.room_path.clear();
                    loc.work_progress = 0.0;
                    loc.nav_status = DeckplanNavStatus::Blocked;
                    *exertion = CrewExertion::Idle;
                    return;
                };
                advance_deckplan_movement(
                    deckplan, nav, loc, exertion, goal_pos, goal_room, submodules, dt_secs, config,
                    species, modifiers,
                );
                if point_to_segment_distance(loc.pos, node_a, node_b) > DEFAULT_CREW_REACH_RADIUS {
                    return;
                }
            }

            loc.portal_path.clear();
            loc.room_path.clear();
            loc.nav_status = DeckplanNavStatus::Working;
            *exertion = CrewExertion::Working;

            let rate = sanitize_nonneg(config.conduit_repair_rate_per_sec)
                * modifiers.clamped().work_rate_mult;
            loc.work_progress = sanitize_nonneg(loc.work_progress) + rate * dt_secs;
            if loc.work_progress >= 1.0 {
                // Reuse the #124 ShipDeckplan conduit repair seam.
                deckplan.repair_conduit_segment(seg_id);
                reset_deckplan_crew_to_idle(loc, exertion, DeckplanNavStatus::Idle);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn advance_deckplan_movement(
    deckplan: &ShipDeckplan,
    nav: &DeckplanNavIndex,
    loc: &mut DeckplanCrewLocation,
    exertion: &mut CrewExertion,
    goal_pos: [f32; 2],
    goal_room: PersistentId,
    submodules: &[DeckplanSubmoduleRef<'_>],
    dt_secs: f32,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
    modifiers: CrewStatModifiers,
) {
    let Some(cur_room) = loc.room_id else {
        loc.portal_path.clear();
        loc.room_path.clear();
        loc.nav_status = DeckplanNavStatus::Blocked;
        *exertion = CrewExertion::Idle;
        return;
    };

    let route_valid = is_route_still_valid(nav, loc, cur_room, goal_room);
    if !route_valid {
        let Some(route) = find_portal_path_with_index(
            deckplan,
            nav,
            loc.pos,
            cur_room,
            goal_pos,
            goal_room,
            loc.collision_radius,
            config,
            species,
        ) else {
            loc.portal_path.clear();
            loc.room_path.clear();
            loc.nav_status = DeckplanNavStatus::Blocked;
            *exertion = CrewExertion::Idle;
            return;
        };
        loc.portal_path = route.portal_path;
        loc.room_path = route.room_path;
    }

    // Pop portals already crossed cleanly onto the destination side.
    while let (Some(&next_portal_id), Some(&next_room_id)) =
        (loc.portal_path.first(), loc.room_path.first())
    {
        let Some(portal) = nav.portals.get(&next_portal_id.0) else {
            break;
        };
        let Some(normal) = nav.portal_normal_into(next_portal_id.0, next_room_id.0) else {
            break;
        };
        let rel = [loc.pos[0] - portal.anchor[0], loc.pos[1] - portal.anchor[1]];
        let across = dot2(rel, normal);
        let lateral = dot2(rel, portal.tangent).abs();
        let in_next = nav
            .rooms
            .get(&next_room_id.0)
            .is_some_and(|r| point_in_polygon(loc.pos, &deckplan.rooms[r.vec_idx].polygon));
        if (across >= 2.0 && lateral <= 0.5 * portal.width + loc.collision_radius)
            || (in_next && across >= 1.0 && loc.room_id == Some(next_room_id))
        {
            loc.portal_path.remove(0);
            loc.room_path.remove(0);
        } else {
            break;
        }
    }

    let local_target = if let (Some(&next_portal_id), Some(&next_room_id)) =
        (loc.portal_path.first(), loc.room_path.first())
    {
        if let (Some(portal), Some(normal)) = (
            nav.portals.get(&next_portal_id.0),
            nav.portal_normal_into(next_portal_id.0, next_room_id.0),
        ) {
            let rel = [loc.pos[0] - portal.anchor[0], loc.pos[1] - portal.anchor[1]];
            let across = dot2(rel, normal);
            let lateral = dot2(rel, portal.tangent).abs();
            let max_lat = (0.5 * portal.width - loc.collision_radius).max(2.0);
            if across < -1.0 && lateral > max_lat {
                let stage = loc.collision_radius + 4.0;
                [
                    portal.anchor[0] - normal[0] * stage,
                    portal.anchor[1] - normal[1] * stage,
                ]
            } else {
                let cross = loc.collision_radius + 4.0;
                [
                    portal.anchor[0] + normal[0] * cross,
                    portal.anchor[1] + normal[1] * cross,
                ]
            }
        } else {
            goal_pos
        }
    } else {
        goal_pos
    };

    let speed = sanitize_nonneg(config.move_tiles_per_sec)
        * crate::components::DECKPLAN_LEGACY_TILE_UNITS
        * modifiers.clamped().move_speed_mult;
    if speed <= 0.0 {
        loc.nav_status = DeckplanNavStatus::Moving;
        *exertion = CrewExertion::Idle;
        return;
    }

    let step_len = speed * dt_secs;
    let next = steer_local_step(
        loc.pos,
        loc.collision_radius,
        local_target,
        step_len,
        &nav.solid_walls,
        submodules,
        loc.ship_id,
    );

    match next {
        Some(new_pos) if dist2(loc.pos, new_pos) > MIN_STEP_PROGRESS_EPS => {
            loc.pos = new_pos;
            loc.room_id = find_enclosing_room(&loc.pos, deckplan);
            loc.nav_status = DeckplanNavStatus::Moving;
            *exertion = CrewExertion::Moving;
        }
        _ => {
            loc.portal_path.clear();
            loc.room_path.clear();
            loc.nav_status = DeckplanNavStatus::Blocked;
            *exertion = CrewExertion::Idle;
        }
    }
}

fn is_route_still_valid(
    nav: &DeckplanNavIndex,
    loc: &DeckplanCrewLocation,
    cur_room: PersistentId,
    goal_room: PersistentId,
) -> bool {
    if loc.portal_path.len() != loc.room_path.len() {
        return false;
    }
    if loc.portal_path.is_empty() {
        return cur_room == goal_room;
    }
    let mut expected_from = cur_room.0;
    for (&portal_id, &to_room) in loc.portal_path.iter().zip(loc.room_path.iter()) {
        let Some(portal) = nav.portals.get(&portal_id.0) else {
            return false;
        };
        if portal.width < 2.0 * loc.collision_radius - 1e-3 {
            return false;
        }
        let connects = (portal.room_a == expected_from && portal.room_b == to_room.0)
            || (portal.room_b == expected_from && portal.room_a == to_room.0);
        if !connects {
            return false;
        }
        expected_from = to_room.0;
    }
    expected_from == goal_room.0
}

/// Deterministic local clearance steering around solid submodule footprints and wall segments.
fn steer_local_step(
    pos: [f32; 2],
    radius: f32,
    target: [f32; 2],
    step_len: f32,
    solid_walls: &[SolidWallPiece],
    submodules: &[DeckplanSubmoduleRef<'_>],
    ship_id: PersistentId,
) -> Option<[f32; 2]> {
    if !is_finite_vec2(pos) || !is_finite_vec2(target) || !step_len.is_finite() || step_len <= 0.0 {
        return None;
    }
    let dx = target[0] - pos[0];
    let dy = target[1] - pos[1];
    let d_target = dx.hypot(dy);
    if d_target <= 1e-4 {
        return Some(target);
    }
    let d_goal = [dx / d_target, dy / d_target];
    let move_dist = step_len.min(d_target);
    let probe_dist = d_target.min((radius * 3.0 + 24.0).max(move_dist * 2.0));

    // Check if an obstacle blocks the direct line and pick the passable side deterministically.
    let preferred_side = choose_obstacle_detour_side(
        pos,
        d_goal,
        probe_dist,
        radius,
        solid_walls,
        submodules,
        ship_id,
    );
    if preferred_side == Some(0) {
        // Obstacle completely seals both sides against walls inside this corridor.
        return None;
    }

    let mut best_pos: Option<[f32; 2]> = None;
    let mut best_score = f64::NEG_INFINITY;

    for &angle_deg in &STEER_FAN_DEGREES {
        let ang = angle_deg.to_radians();
        let (s, c) = ang.sin_cos();
        let cand = [d_goal[0] * c - d_goal[1] * s, d_goal[0] * s + d_goal[1] * c];

        let raw_step = [pos[0] + cand[0] * move_dist, pos[1] + cand[1] * move_dist];
        let resolved = depenetrate(raw_step, radius, solid_walls, submodules, ship_id);
        if !is_finite_vec2(resolved) {
            continue;
        }
        let actual_dx = resolved[0] - pos[0];
        let actual_dy = resolved[1] - pos[1];
        let actual_len = actual_dx.hypot(actual_dy);
        if actual_len <= MIN_STEP_PROGRESS_EPS {
            continue;
        }
        let step_clearance = min_clearance(resolved, solid_walls, submodules, ship_id) - radius;
        if step_clearance < -0.15 {
            continue;
        }

        // Compute probe clearance slightly ahead along this heading to steer early around obstacles.
        let probe_pt = [pos[0] + cand[0] * probe_dist, pos[1] + cand[1] * probe_dist];
        let probe_blocked =
            segment_is_blocked(pos, probe_pt, radius, solid_walls, submodules, ship_id);
        let progress_cos =
            f64::from((actual_dx / actual_len) * d_goal[0] + (actual_dy / actual_len) * d_goal[1]);
        if progress_cos < -0.1 {
            continue;
        }
        let clearance_bonus = f64::from(step_clearance.clamp(0.0, 12.0)) / 12.0 * 0.12;
        let probe_penalty = if probe_blocked { 0.85 } else { 0.0 };
        let side_bias = match preferred_side {
            Some(1) if angle_deg > 0.0 => 0.35,
            Some(-1) if angle_deg < 0.0 => 0.35,
            _ => 0.0,
        };
        // Slight deterministic CCW tie-break for exact symmetry around centered obstacles.
        let ccw_tie = if angle_deg > 0.0 { 1e-4 } else { 0.0 };
        let score = progress_cos + clearance_bonus + side_bias + ccw_tie - probe_penalty;

        if score > best_score {
            best_score = score;
            best_pos = Some(resolved);
        }
    }

    best_pos
}

/// Checks if a solid submodule directly blocks `pos -> pos + d_goal * probe_dist`.
///
/// Returns:
/// - `None`: no immediate blocking submodule (or detour not needed)
/// - `Some(1)`: prefer CCW (`+perp`) side
/// - `Some(-1)`: prefer CW (`-perp`) side
/// - `Some(0)`: neither side of the blocking submodule clears walls (corridor sealed)
fn choose_obstacle_detour_side(
    pos: [f32; 2],
    d_goal: [f32; 2],
    probe_dist: f32,
    radius: f32,
    solid_walls: &[SolidWallPiece],
    submodules: &[DeckplanSubmoduleRef<'_>],
    ship_id: PersistentId,
) -> Option<i8> {
    let perp = [-d_goal[1], d_goal[0]];
    let end = [
        pos[0] + d_goal[0] * probe_dist,
        pos[1] + d_goal[1] * probe_dist,
    ];

    // Find closest blocking submodule along the probe segment (sorted deterministically by id).
    let mut blocking: Option<(f32, &DeckplanSubmoduleRef<'_>)> = None;
    let mut sorted_subs: Vec<&DeckplanSubmoduleRef<'_>> = submodules
        .iter()
        .filter(|s| s.pose.ship_id == ship_id)
        .collect();
    sorted_subs.sort_unstable_by_key(|s| s.id.0);

    for sub in sorted_subs {
        let mut t = 0.0_f32;
        while t <= 1.0 {
            let sample = [
                pos[0] + (end[0] - pos[0]) * t,
                pos[1] + (end[1] - pos[1]) * t,
            ];
            if let Some((sd, _)) = sub.pose.footprint.signed_distance_and_normal(
                sample,
                sub.pose.pos,
                sub.pose.rotation_deg,
            ) && sd < radius
            {
                let dist_hit = t * probe_dist;
                if blocking.is_none_or(|(best_d, _)| dist_hit < best_d) {
                    blocking = Some((dist_hit, sub));
                }
                break;
            }
            t += 0.1;
        }
    }

    let (hit_dist, sub) = blocking?;
    // Scan laterally along the blocking submodule's own depth plane so doorway jambs behind
    // the crew never falsely register as blocking walls around an obstacle ahead.
    let sub_depth =
        dot2([sub.pose.pos[0] - pos[0], sub.pose.pos[1] - pos[1]], d_goal).max(hit_dist);
    let scan_origin = [
        pos[0] + d_goal[0] * sub_depth,
        pos[1] + d_goal[1] * sub_depth,
    ];
    let max_scan = 240.0_f32;
    let step = 4.0_f32;
    let test_side = |sign: f32| -> bool {
        let mut offset = step;
        while offset <= max_scan {
            let lat_pt = [
                scan_origin[0] + perp[0] * sign * offset,
                scan_origin[1] + perp[1] * sign * offset,
            ];
            // Stop if we hit a solid wall before finding a gap around the obstacle.
            if min_wall_clearance(lat_pt, solid_walls) < radius - 0.1 {
                return false;
            }
            let clears_sub = sub
                .pose
                .footprint
                .signed_distance_and_normal(lat_pt, sub.pose.pos, sub.pose.rotation_deg)
                .is_none_or(|(sd, _)| sd >= radius - 0.1);
            if clears_sub {
                return true;
            }
            offset += step;
        }
        false
    };

    let ccw_ok = test_side(1.0);
    let cw_ok = test_side(-1.0);
    match (ccw_ok, cw_ok) {
        (true, true) => {
            // Bias slightly toward the side where the goal or open space lies, else CCW (+1).
            let rel_center = dot2([sub.pose.pos[0] - pos[0], sub.pose.pos[1] - pos[1]], perp);
            if rel_center > 1e-2 { Some(-1) } else { Some(1) }
        }
        (true, false) => Some(1),
        (false, true) => Some(-1),
        (false, false) => {
            // Only declare the corridor sealed when actually close to the blocking obstacle
            // and neither side clears before hitting a wall.
            if hit_dist <= radius * 2.5 + 8.0 {
                Some(0)
            } else {
                None
            }
        }
    }
}

fn segment_is_blocked(
    a: [f32; 2],
    b: [f32; 2],
    radius: f32,
    solid_walls: &[SolidWallPiece],
    submodules: &[DeckplanSubmoduleRef<'_>],
    ship_id: PersistentId,
) -> bool {
    let seg_len = dist2(a, b);
    let steps = ((seg_len / 6.0).ceil() as usize).clamp(2, 24);
    for i in 1..=steps {
        let t = (i as f32) / (steps as f32);
        let sample = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        if min_clearance(sample, solid_walls, submodules, ship_id) < radius - 0.1 {
            return true;
        }
    }
    false
}

fn min_wall_clearance(pos: [f32; 2], solid_walls: &[SolidWallPiece]) -> f32 {
    let mut best = f32::INFINITY;
    for w in solid_walls {
        let d = point_to_segment_distance(pos, w.a, w.b) - w.half_thickness;
        if d < best {
            best = d;
        }
    }
    best
}

fn min_clearance(
    pos: [f32; 2],
    solid_walls: &[SolidWallPiece],
    submodules: &[DeckplanSubmoduleRef<'_>],
    ship_id: PersistentId,
) -> f32 {
    let mut best = min_wall_clearance(pos, solid_walls);
    for sub in submodules {
        if sub.pose.ship_id != ship_id {
            continue;
        }
        if let Some((sd, _)) =
            sub.pose
                .footprint
                .signed_distance_and_normal(pos, sub.pose.pos, sub.pose.rotation_deg)
            && sd < best
        {
            best = sd;
        }
    }
    best
}

fn depenetrate(
    mut pos: [f32; 2],
    radius: f32,
    solid_walls: &[SolidWallPiece],
    submodules: &[DeckplanSubmoduleRef<'_>],
    ship_id: PersistentId,
) -> [f32; 2] {
    for _ in 0..DEPENETRATION_PASSES {
        let mut pushed = false;
        for sub in submodules {
            if sub.pose.ship_id != ship_id {
                continue;
            }
            if let Some((sd, normal)) = sub.pose.footprint.signed_distance_and_normal(
                pos,
                sub.pose.pos,
                sub.pose.rotation_deg,
            ) && sd < radius
            {
                let push = radius - sd;
                pos[0] += normal[0] * push;
                pos[1] += normal[1] * push;
                pushed = true;
            }
        }
        for w in solid_walls {
            let min_dist = radius + w.half_thickness;
            let closest = closest_point_on_segment(pos, w.a, w.b);
            let dx = pos[0] - closest[0];
            let dy = pos[1] - closest[1];
            let d = dx.hypot(dy);
            if d < min_dist {
                if d > 1e-5 {
                    let push = min_dist - d;
                    pos[0] += (dx / d) * push;
                    pos[1] += (dy / d) * push;
                } else {
                    let wx = w.b[0] - w.a[0];
                    let wy = w.b[1] - w.a[1];
                    let wl = wx.hypot(wy);
                    if wl > 1e-5 {
                        pos[0] += (-wy / wl) * min_dist;
                        pos[1] += (wx / wl) * min_dist;
                    }
                }
                pushed = true;
            }
        }
        if !pushed {
            break;
        }
    }
    pos
}

/// Resolves `(target_pos, target_room, extra_reach_radius)` for a `DeckplanCrewOrder`.
fn resolve_order_target(
    deckplan: &ShipDeckplan,
    nav: &DeckplanNavIndex,
    loc: &DeckplanCrewLocation,
    order: &DeckplanCrewOrder,
    submodules: &[DeckplanSubmoduleRef<'_>],
) -> Option<([f32; 2], PersistentId, f32)> {
    match *order {
        DeckplanCrewOrder::Idle => None,
        DeckplanCrewOrder::MoveTo { pos } => {
            if !is_finite_vec2(pos) {
                return None;
            }
            let room = find_enclosing_room(&pos, deckplan)?;
            Some((pos, room, 0.0))
        }
        DeckplanCrewOrder::ManStation(station_id) => {
            let sub_ref = submodules
                .iter()
                .find(|s| s.id == station_id && s.pose.ship_id == loc.ship_id)?;
            let anchor = sub_ref.pose.station_anchor?;
            if !is_finite_vec2(anchor) {
                return None;
            }
            let room = sub_ref
                .pose
                .room_id
                .filter(|rid| nav.rooms.contains_key(&rid.0))
                .or_else(|| find_enclosing_room(&anchor, deckplan))?;
            Some((anchor, room, 0.0))
        }
        DeckplanCrewOrder::FightFire(fire_id) => {
            let fire = deckplan.fire_nodes.iter().find(|f| f.id == fire_id)?;
            if !is_finite_vec2(fire.pos) {
                return None;
            }
            let room = if nav.rooms.contains_key(&fire.room_id.0) {
                fire.room_id
            } else {
                find_enclosing_room(&fire.pos, deckplan)?
            };
            Some((fire.pos, room, sanitize_nonneg(fire.radius)))
        }
        DeckplanCrewOrder::RepairBreach(breach_id) => {
            let breach = deckplan.breach_nodes.iter().find(|b| b.id == breach_id)?;
            if !is_finite_vec2(breach.pos) {
                return None;
            }
            let room = if nav.rooms.contains_key(&breach.room_id.0) {
                breach.room_id
            } else {
                find_enclosing_room(&breach.pos, deckplan)?
            };
            Some((breach.pos, room, 0.0))
        }
        DeckplanCrewOrder::RepairConduit(seg_id) => {
            let (a, b) = conduit_segment_endpoints(deckplan, seg_id)?;
            let closest = closest_point_on_segment(loc.pos, a, b);
            let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
            for candidate in [closest, mid, a, b] {
                if let Some(room) = find_enclosing_room(&candidate, deckplan) {
                    return Some((candidate, room, 0.0));
                }
            }
            None
        }
    }
}

fn conduit_segment_endpoints(
    deckplan: &ShipDeckplan,
    seg_id: PersistentId,
) -> Option<([f32; 2], [f32; 2])> {
    let seg = deckplan.conduit_segments.iter().find(|s| s.id == seg_id)?;
    let node_a = deckplan.conduit_nodes.iter().find(|n| n.id == seg.node_a)?;
    let node_b = deckplan.conduit_nodes.iter().find(|n| n.id == seg.node_b)?;
    if !is_finite_vec2(node_a.pos) || !is_finite_vec2(node_b.pos) {
        return None;
    }
    Some((node_a.pos, node_b.pos))
}

fn is_point_blocked_by_submodule(
    point: [f32; 2],
    radius: f32,
    submodules: &[DeckplanSubmoduleRef<'_>],
    ship_id: PersistentId,
) -> bool {
    submodules.iter().any(|s| {
        s.pose.ship_id == ship_id
            && s.pose
                .footprint
                .signed_distance_and_normal(point, s.pose.pos, s.pose.rotation_deg)
                .is_some_and(|(sd, _)| sd < radius - 0.15)
    })
}

fn is_room_hazardous_for_species(
    deckplan: &ShipDeckplan,
    room: &Room,
    config: &CrewSimConfig,
    species: Option<&SpeciesDef>,
) -> bool {
    if deckplan
        .fire_nodes
        .iter()
        .any(|f| f.room_id == room.id && (!f.intensity.is_finite() || f.intensity > 0.0))
    {
        return true;
    }
    let has_nonfinite = |gas_id: &str| room.gases.get(gas_id).is_some_and(|v| !v.is_finite());
    if let Some(spec) = species {
        if let Some(breathable) = &spec.breathable_gas
            && (has_nonfinite(&breathable.gas_id)
                || room.gas_pct(&breathable.gas_id) < sanitize_pct(breathable.min_safe_pct))
        {
            return true;
        }
        for toxic in &spec.toxic_gases {
            if has_nonfinite(&toxic.gas_id)
                || room.gas_pct(&toxic.gas_id) > sanitize_pct(toxic.max_safe_pct)
            {
                return true;
            }
        }
        false
    } else {
        has_nonfinite("oxygen") || room.gas_pct("oxygen") < config.low_o2_threshold_pct
    }
}

fn reset_deckplan_crew_to_idle(
    loc: &mut DeckplanCrewLocation,
    exertion: &mut CrewExertion,
    status: DeckplanNavStatus,
) {
    loc.order = DeckplanCrewOrder::Idle;
    loc.portal_path.clear();
    loc.room_path.clear();
    loc.work_progress = 0.0;
    loc.nav_status = status;
    *exertion = CrewExertion::Idle;
}

#[inline]
fn sanitize_collision_radius(radius: f32) -> f32 {
    if radius.is_finite() && radius > 0.0 {
        radius
    } else {
        DEFAULT_CREW_COLLISION_RADIUS
    }
}

#[inline]
fn quantize_dist(a: [f32; 2], b: [f32; 2]) -> u64 {
    let d = f64::from(a[0] - b[0]).hypot(f64::from(a[1] - b[1]));
    if !d.is_finite() || d <= 0.0 {
        return 0;
    }
    let scaled = (d * ASTAR_COST_SCALE).round();
    if scaled >= (u64::MAX as f64) {
        u64::MAX
    } else {
        scaled as u64
    }
}

#[inline]
fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[inline]
fn dot2(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn closest_point_on_segment(point: [f32; 2], a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    let abx = f64::from(b[0]) - f64::from(a[0]);
    let aby = f64::from(b[1]) - f64::from(a[1]);
    let len_sq = abx * abx + aby * aby;
    let t = if len_sq <= 1e-12 {
        0.0
    } else {
        (((f64::from(point[0]) - f64::from(a[0])) * abx
            + (f64::from(point[1]) - f64::from(a[1])) * aby)
            / len_sq)
            .clamp(0.0, 1.0)
    };
    [
        (f64::from(a[0]) + t * abx) as f32,
        (f64::from(a[1]) + t * aby) as f32,
    ]
}

fn polygon_centroid(poly: &[[f32; 2]]) -> [f32; 2] {
    let mut sx = 0.0_f64;
    let mut sy = 0.0_f64;
    let mut count = 0_usize;
    for &v in poly {
        if is_finite_vec2(v) {
            sx += f64::from(v[0]);
            sy += f64::from(v[1]);
            count += 1;
        }
    }
    if count == 0 {
        [0.0, 0.0]
    } else {
        [(sx / count as f64) as f32, (sy / count as f64) as f32]
    }
}

/// Applies pending `AssignDeckplanCrewOrder` messages in `SimCommandSet::Apply`, updating
/// continuous orders and precomputing room-portal A* routes even while `SimClock.paused == true`.
#[allow(clippy::too_many_arguments)]
pub fn apply_assign_deckplan_crew_order_system(
    mut messages: MessageReader<AssignDeckplanCrewOrder>,
    crew_config: Res<CrewSimConfig>,
    registry: Option<Res<DataRegistry>>,
    deckplans: Query<(&PersistentId, &ShipDeckplan)>,
    submodules: Query<(&PersistentId, &DeckplanSubmodulePose, Option<&Submodule>)>,
    mut crew_query: Query<(
        &mut CrewMember,
        &mut DeckplanCrewLocation,
        &mut CrewExertion,
    )>,
) {
    let species_defs = registry.as_deref().map(|r| &r.species);
    let mut ship_map: HashMap<PersistentId, &ShipDeckplan> = HashMap::new();
    for (pid, dp) in &deckplans {
        ship_map.entry(*pid).or_insert(dp);
    }
    let mut subs_by_ship: HashMap<PersistentId, Vec<DeckplanSubmoduleRef<'_>>> = HashMap::new();
    for (pid, pose, sub) in &submodules {
        subs_by_ship
            .entry(pose.ship_id)
            .or_default()
            .push(DeckplanSubmoduleRef {
                id: *pid,
                pose,
                submodule: sub,
            });
    }
    for list in subs_by_ship.values_mut() {
        list.sort_unstable_by_key(|s| s.id.0);
    }

    for msg in messages.read() {
        let Ok((mut member, mut loc, mut exertion)) = crew_query.get_mut(msg.crew_entity) else {
            continue;
        };
        let Some(&dp) = ship_map.get(&loc.ship_id) else {
            continue;
        };
        let ship_subs = subs_by_ship
            .get(&loc.ship_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let species = species_defs.and_then(|map| map.get(&member.species_id));
        apply_assign_deckplan_crew_order(
            dp,
            &mut member,
            &mut loc,
            &mut exertion,
            &msg.order,
            ship_subs,
            &crew_config,
            species,
        );
    }
}

/// Unified `FixedUpdate` system advancing continuous `ShipDeckplan` crew navigation/respiration
/// and per-room multi-gas atmosphere/fire simulation in lockstep deterministic substeps scaled
/// by `SimClock::effective_scale()`.
#[allow(clippy::too_many_arguments)]
pub fn deckplan_interior_simulation_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    atmo_config: Res<AtmosphereFireConfig>,
    crew_config: Res<CrewSimConfig>,
    registry: Option<Res<DataRegistry>>,
    mut id_gen: Option<ResMut<PersistentIdGenerator>>,
    mut deckplans: Query<(
        Entity,
        Option<&PersistentId>,
        &mut ShipDeckplan,
        Option<&DeckplanPowerState>,
    )>,
    submodules: Query<(&PersistentId, &DeckplanSubmodulePose, Option<&Submodule>)>,
    mut crew_query: Query<(
        Entity,
        Option<&PersistentId>,
        &mut CrewMember,
        &mut DeckplanCrewLocation,
        &mut CrewExertion,
    )>,
) {
    let Some((total_steps, step_dt)) = compute_sim_substeps(&time, &clock, &atmo_config) else {
        return;
    };
    let gas_defs = registry.as_deref().map(|r| &r.gases);
    let species_defs = registry.as_deref().map(|r| &r.species);

    // Build deterministic per-ship submodule lists sorted by PersistentId.0.
    let mut subs_by_ship: HashMap<PersistentId, Vec<DeckplanSubmoduleRef<'_>>> = HashMap::new();
    for (pid, pose, sub) in &submodules {
        subs_by_ship
            .entry(pose.ship_id)
            .or_default()
            .push(DeckplanSubmoduleRef {
                id: *pid,
                pose,
                submodule: sub,
            });
    }
    for list in subs_by_ship.values_mut() {
        list.sort_unstable_by_key(|s| s.id.0);
    }

    // Collect ships in canonical (pid, entity) order.
    let mut ship_entries: Vec<(Option<u64>, Entity, u64)> = deckplans
        .iter()
        .map(|(ent, pid, dp, _)| (pid.map(|p| p.0), ent, next_fallback_fire_id(dp)))
        .collect();
    ship_entries.sort_unstable_by_key(|&(pid, ent, _)| (pid, ent));
    if ship_entries.is_empty() {
        return;
    }

    // Collect all continuous crew sorted canonically by (PersistentId.0, Entity).
    let mut crew_items: Vec<_> = crew_query.iter_mut().collect();
    crew_items.sort_unstable_by_key(|(ent, pid, _, _, _)| (pid.map(|p| p.0), *ent));

    // Lockstep outer-substep, inner-ship loop preserves identical results across 1x/4x/16x.
    for _ in 0..total_steps {
        for (ship_pid_raw, ship_ent, fallback_next) in &mut ship_entries {
            let Ok((_, ship_pid_opt, mut deckplan, power_state)) = deckplans.get_mut(*ship_ent)
            else {
                continue;
            };
            let ship_pid = ship_pid_opt.copied();

            if let Some(pid) = *ship_pid_raw {
                let ship_pid_val = PersistentId(pid);
                let ship_subs = subs_by_ship
                    .get(&ship_pid_val)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut ship_crew: Vec<(
                    &mut CrewMember,
                    &mut DeckplanCrewLocation,
                    &mut CrewExertion,
                )> = crew_items
                    .iter_mut()
                    .filter(|(_, _, _, loc, _)| loc.ship_id == ship_pid_val)
                    .map(|(_, _, member, loc, exertion)| {
                        (member.as_mut(), loc.as_mut(), exertion.as_mut())
                    })
                    .collect();

                if !ship_crew.is_empty() {
                    step_deckplan_crew_on_ship_with_power(
                        &mut deckplan,
                        ship_pid,
                        power_state,
                        &mut ship_crew,
                        ship_subs,
                        step_dt,
                        &crew_config,
                        species_defs,
                    );
                }
            }

            let atmo_index = DeckplanAtmoIndex::build(&deckplan);
            if deckplan_needs_step(&deckplan, &atmo_index, &atmo_config, gas_defs) {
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
                    &atmo_index,
                    step_dt,
                    &atmo_config,
                    gas_defs,
                    &mut allocate,
                );
            }
        }
    }
}
