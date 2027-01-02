//! Pure deterministic room-`DoorPortal` navigation index, A* macro router,
//! wall line-of-sight checks, and local clearance steering for `ShipDeckplan` (`ADR-013`).

use crate::components::deckplan::{is_finite_vec2, polygon_centroid};
use crate::components::{
    CrewExertion, CrewStatModifiers, DECKPLAN_LEGACY_TILE_UNITS, DEFAULT_CREW_COLLISION_RADIUS,
    DeckplanCrewLocation, DeckplanNavStatus, DeckplanSubmodulePose, DoorPortal, PersistentId,
    Ray2D, Room, ShipDeckplan, Submodule, WallSegment, closest_point_on_segment, point_in_polygon,
    point_to_segment_distance, ray_segment_intersect,
};
use crate::resources::SpeciesDef;
use crate::systems::atmosphere::sanitize_nonneg;
use crate::systems::crew::{CrewSimConfig, is_gas_mix_hazardous_for_species};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

/// Quantization factor converting Euclidean ship-local distance to fixed-point `u64` A* cost.
const ASTAR_COST_SCALE: f64 = 1000.0;

/// Minimum progress threshold below which a continuous step is treated as stalled.
const MIN_STEP_PROGRESS_EPS: f32 = 1e-4;

/// Floating-point tolerance for doorway passability checks (`width >= 2*(r + half_t) - eps`).
const PORTAL_WIDTH_EPS: f32 = 1e-3;

/// Line-of-sight tolerance so targets anchored directly on a wall (e.g., `BreachNode`) remain
/// reachable from the room side without counting the endpoint touch as an occlusion.
const LOS_ENDPOINT_EPS: f32 = 1e-3;

/// Clearance tolerance allowing slight floating-point slack around obstacle/wall boundaries.
const CLEARANCE_EPS: f32 = 0.1;

/// Submodule containment tolerance matching `depenetrate` slack.
const SUBMODULE_BLOCK_EPS: f32 = 0.15;

/// Number of deterministic iterative depenetration passes after each continuous move step.
const DEPENETRATION_PASSES: usize = 4;

/// Number of discrete steps sampled along the obstacle-blocking probe ray (`0..=N`).
const OBSTACLE_PROBE_STEPS: usize = 10;

/// Lateral scan distance and step size used when evaluating passable obstacle sides.
const OBSTACLE_SCAN_MAX_DIST: f32 = 240.0;
const OBSTACLE_SCAN_STEP: f32 = 4.0;

/// Distance threshold from a blocking obstacle within which a two-sided wall seal reports `Blocked`.
const OBSTACLE_SEAL_DETECT_MULT: f32 = 2.5;
const OBSTACLE_SEAL_DETECT_PAD: f32 = 8.0;

/// Extra clearance staging distance past/before a portal plane so crew commit cleanly across walls.
const PORTAL_STAGE_PAD: f32 = 4.0;

/// Distance past a portal plane required to consider the doorway crossed.
const PORTAL_CROSS_DIST: f32 = 2.0;

/// Soft clearance reward weight and saturation distance for steering fan scoring.
const STEER_CLEARANCE_SAT_DIST: f32 = 12.0;
const STEER_CLEARANCE_WEIGHT: f64 = 0.12;

/// Penalty applied to candidate directions whose forward probe hits a wall or submodule.
const STEER_PROBE_BLOCKED_PENALTY: f64 = 0.85;

/// Bonus applied to candidate directions matching the obstacle detour side scan.
const STEER_DETOUR_SIDE_BIAS: f64 = 0.35;

/// Deterministic CCW tie-break epsilon for exact symmetric obstacles.
const STEER_CCW_TIE_EPS: f64 = 1e-4;

/// Minimum cosine alignment with the goal vector permitted for steering candidates.
const STEER_MIN_PROGRESS_COS: f64 = -0.1;

/// Candidate steering fan angles (degrees) relative to the desired heading, ordered so exact
/// ties break deterministically toward positive CCW deflection.
const STEER_FAN_DEGREES: [f32; 13] = [
    0.0, 15.0, -15.0, 30.0, -30.0, 45.0, -45.0, 60.0, -60.0, 75.0, -75.0, 90.0, -90.0,
];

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
pub(crate) struct SolidWallPiece {
    pub(crate) a: [f32; 2],
    pub(crate) b: [f32; 2],
    pub(crate) half_thickness: f32,
}

#[derive(Clone)]
pub(crate) struct NavRoom {
    pub(crate) id: PersistentId,
    pub(crate) vec_idx: usize,
    pub(crate) area: f64,
    pub(crate) centroid: [f32; 2],
}

#[derive(Clone)]
pub(crate) struct NavPortal {
    pub(crate) room_a: u64,
    pub(crate) room_b: u64,
    /// Actual clamped doorway cutout span (`s1 - s0`) along the host `WallSegment`.
    pub(crate) effective_width: f32,
    pub(crate) host_half_thickness: f32,
    pub(crate) anchor: [f32; 2],
    pub(crate) tangent: [f32; 2],
    pub(crate) normal_a_to_b: [f32; 2],
}

#[derive(Clone, Copy)]
struct PortalEdge {
    portal_id: u64,
    neighbor_room: u64,
    anchor: [f32; 2],
    effective_width: f32,
    host_half_thickness: f32,
}

/// Canonical, `PersistentId`-sorted topology index for continuous crew navigation.
pub(crate) struct DeckplanNavIndex {
    pub(crate) rooms: BTreeMap<u64, NavRoom>,
    pub(crate) portals: BTreeMap<u64, NavPortal>,
    adj: BTreeMap<u64, Vec<PortalEdge>>,
    pub(crate) solid_walls: Vec<SolidWallPiece>,
}

impl DeckplanNavIndex {
    pub(crate) fn build(deckplan: &ShipDeckplan) -> Self {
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
                && len > MIN_STEP_PROGRESS_EPS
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
            if wall_len <= MIN_STEP_PROGRESS_EPS {
                continue;
            }

            let t_clamped = if portal.offset_t.is_finite() {
                portal.offset_t.clamp(0.0, 1.0)
            } else {
                0.5
            };
            let center_s = t_clamped * wall_len;
            let half_w = 0.5 * portal.width;
            let s0 = (center_s - half_w).clamp(0.0, wall_len);
            let s1 = (center_s + half_w).clamp(0.0, wall_len);
            let effective_width = (s1 - s0).max(0.0);
            if effective_width <= MIN_STEP_PROGRESS_EPS {
                continue;
            }

            let cutout_mid_t = (0.5 * (s0 + s1)) / wall_len;
            let anchor = wall.point_at(cutout_mid_t);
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

            let host_half_thickness = 0.5 * wall.thickness;
            cutouts_by_wall.entry(wall.id.0).or_default().push((s0, s1));

            portals.insert(
                pid,
                NavPortal {
                    room_a: room_a.id.0,
                    room_b: room_b.id.0,
                    effective_width,
                    host_half_thickness,
                    anchor,
                    tangent,
                    normal_a_to_b,
                },
            );

            adj.entry(room_a.id.0).or_default().push(PortalEdge {
                portal_id: pid,
                neighbor_room: room_b.id.0,
                anchor,
                effective_width,
                host_half_thickness,
            });
            adj.entry(room_b.id.0).or_default().push(PortalEdge {
                portal_id: pid,
                neighbor_room: room_a.id.0,
                anchor,
                effective_width,
                host_half_thickness,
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
                    && s0 <= last.1 + MIN_STEP_PROGRESS_EPS
                {
                    last.1 = last.1.max(s1);
                    continue;
                }
                merged.push((s0, s1));
            }

            let mut cursor = 0.0_f32;
            for (s0, s1) in merged {
                if s0 - cursor > PORTAL_WIDTH_EPS {
                    solid_walls.push(SolidWallPiece {
                        a: wall.point_at(cursor / wall_len),
                        b: wall.point_at(s0 / wall_len),
                        half_thickness: half_t,
                    });
                }
                cursor = cursor.max(s1);
            }
            if wall_len - cursor > PORTAL_WIDTH_EPS {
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

    pub(crate) fn portal_normal_into(&self, portal_id: u64, target_room: u64) -> Option<[f32; 2]> {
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

/// Returns `true` if a crew circle of `radius` can pass between the solid wall jambs of a portal
/// with clamped cutout span `effective_width` and host wall `host_half_thickness`.
///
/// Matches the capsule clearance enforced by [`depenetrate`] (`2.0 * (radius + half_thickness)`).
#[inline]
pub(crate) fn portal_is_passable(
    effective_width: f32,
    host_half_thickness: f32,
    radius: f32,
) -> bool {
    if !effective_width.is_finite() || !host_half_thickness.is_finite() || !radius.is_finite() {
        return false;
    }
    let min_width = 2.0 * (radius + host_half_thickness.max(0.0)) - PORTAL_WIDTH_EPS;
    effective_width >= min_width
}

/// Returns `true` if the straight segment `a..=b` does not cross the interior of any solid wall
/// piece strictly before reaching `b`.
///
/// Targets anchored directly on a wall surface (such as exterior `BreachNode`s) remain reachable
/// from inside their room because an endpoint contact (`t_ray >= dist - LOS_ENDPOINT_EPS`) is
/// not treated as an occlusion.
pub(crate) fn has_wall_line_of_sight(
    a: [f32; 2],
    b: [f32; 2],
    solid_walls: &[SolidWallPiece],
) -> bool {
    if !is_finite_vec2(a) || !is_finite_vec2(b) {
        return false;
    }
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dist = dx.hypot(dy);
    if !dist.is_finite() || dist <= LOS_ENDPOINT_EPS {
        return true;
    }
    let ray = Ray2D {
        origin: a,
        dir: [dx, dy],
    };
    let max_dist = dist - LOS_ENDPOINT_EPS;
    for wall in solid_walls {
        if let Some(hit) = ray_segment_intersect(ray, max_dist, wall.a, wall.b)
            && hit.t_ray < max_dist
        {
            return false;
        }
    }
    true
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
/// Rejects closed/locked portals, exterior airlocks, dangling references, and doorways whose
/// clamped opening cannot fit `2.0 * (collision_radius + host_wall_half_thickness)`.
/// Prefers hazard-free rooms when detours exist.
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
pub(crate) fn find_portal_path_with_index(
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
            if !portal_is_passable(edge.effective_width, edge.host_half_thickness, radius) {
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn advance_deckplan_movement(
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
        set_blocked(loc, exertion);
        return;
    };

    if !is_route_still_valid(nav, loc, cur_room, goal_room) {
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
            set_blocked(loc, exertion);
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
        if (across >= PORTAL_CROSS_DIST
            && lateral <= 0.5 * portal.effective_width + loc.collision_radius)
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
            let max_lat =
                (0.5 * portal.effective_width - loc.collision_radius - portal.host_half_thickness)
                    .max(0.0);
            let stage = loc.collision_radius + PORTAL_STAGE_PAD;
            if across < -1.0 && lateral > max_lat {
                [
                    portal.anchor[0] - normal[0] * stage,
                    portal.anchor[1] - normal[1] * stage,
                ]
            } else {
                [
                    portal.anchor[0] + normal[0] * stage,
                    portal.anchor[1] + normal[1] * stage,
                ]
            }
        } else {
            goal_pos
        }
    } else {
        goal_pos
    };

    let speed = sanitize_nonneg(config.move_tiles_per_sec)
        * DECKPLAN_LEGACY_TILE_UNITS
        * modifiers.clamped().move_speed_mult;
    if speed <= 0.0 {
        loc.nav_status = DeckplanNavStatus::Idle;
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
        _ => set_blocked(loc, exertion),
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
        if !portal_is_passable(
            portal.effective_width,
            portal.host_half_thickness,
            loc.collision_radius,
        ) {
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
    if d_target <= MIN_STEP_PROGRESS_EPS {
        return Some(target);
    }
    let d_goal = [dx / d_target, dy / d_target];
    let move_dist = step_len.min(d_target);
    let probe_dist = d_target.min((radius * 3.0 + 24.0).max(move_dist * 2.0));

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
        if step_clearance < -SUBMODULE_BLOCK_EPS {
            continue;
        }

        let probe_pt = [pos[0] + cand[0] * probe_dist, pos[1] + cand[1] * probe_dist];
        let probe_blocked =
            segment_is_blocked(pos, probe_pt, radius, solid_walls, submodules, ship_id);
        let progress_cos =
            f64::from((actual_dx / actual_len) * d_goal[0] + (actual_dy / actual_len) * d_goal[1]);
        if progress_cos < STEER_MIN_PROGRESS_COS {
            continue;
        }
        let clearance_bonus = f64::from(step_clearance.clamp(0.0, STEER_CLEARANCE_SAT_DIST))
            / f64::from(STEER_CLEARANCE_SAT_DIST)
            * STEER_CLEARANCE_WEIGHT;
        let probe_penalty = if probe_blocked {
            STEER_PROBE_BLOCKED_PENALTY
        } else {
            0.0
        };
        let side_bias = match preferred_side {
            Some(1) if angle_deg > 0.0 => STEER_DETOUR_SIDE_BIAS,
            Some(-1) if angle_deg < 0.0 => STEER_DETOUR_SIDE_BIAS,
            _ => 0.0,
        };
        let ccw_tie = if angle_deg > 0.0 {
            STEER_CCW_TIE_EPS
        } else {
            0.0
        };
        let score = progress_cos + clearance_bonus + side_bias + ccw_tie - probe_penalty;

        if score > best_score {
            best_score = score;
            best_pos = Some(resolved);
        }
    }

    best_pos
}

/// Checks if a solid submodule directly blocks `pos -> pos + d_goal * probe_dist` and scans
/// sideways along the obstacle's depth plane to determine the passable side.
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

    let mut blocking: Option<(f32, &DeckplanSubmoduleRef<'_>)> = None;
    let mut sorted_subs: Vec<&DeckplanSubmoduleRef<'_>> = submodules
        .iter()
        .filter(|s| s.pose.ship_id == ship_id)
        .collect();
    sorted_subs.sort_unstable_by_key(|s| s.id.0);

    for sub in sorted_subs {
        for i in 0..=OBSTACLE_PROBE_STEPS {
            let t = (i as f32) / (OBSTACLE_PROBE_STEPS as f32);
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
        }
    }

    let (hit_dist, sub) = blocking?;
    let sub_depth =
        dot2([sub.pose.pos[0] - pos[0], sub.pose.pos[1] - pos[1]], d_goal).max(hit_dist);
    let scan_origin = [
        pos[0] + d_goal[0] * sub_depth,
        pos[1] + d_goal[1] * sub_depth,
    ];
    let test_side = |sign: f32| -> bool {
        let mut offset = OBSTACLE_SCAN_STEP;
        while offset <= OBSTACLE_SCAN_MAX_DIST {
            let lat_pt = [
                scan_origin[0] + perp[0] * sign * offset,
                scan_origin[1] + perp[1] * sign * offset,
            ];
            if min_wall_clearance(lat_pt, solid_walls) < radius - CLEARANCE_EPS {
                return false;
            }
            let clears_sub = sub
                .pose
                .footprint
                .signed_distance_and_normal(lat_pt, sub.pose.pos, sub.pose.rotation_deg)
                .is_none_or(|(sd, _)| sd >= radius - CLEARANCE_EPS);
            if clears_sub {
                return true;
            }
            offset += OBSTACLE_SCAN_STEP;
        }
        false
    };

    let ccw_ok = test_side(1.0);
    let cw_ok = test_side(-1.0);
    match (ccw_ok, cw_ok) {
        (true, true) => {
            let rel_center = dot2([sub.pose.pos[0] - pos[0], sub.pose.pos[1] - pos[1]], perp);
            if rel_center > 1e-2 { Some(-1) } else { Some(1) }
        }
        (true, false) => Some(1),
        (false, true) => Some(-1),
        (false, false) => {
            if hit_dist <= radius * OBSTACLE_SEAL_DETECT_MULT + OBSTACLE_SEAL_DETECT_PAD {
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
        if min_clearance(sample, solid_walls, submodules, ship_id) < radius - CLEARANCE_EPS {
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

pub(crate) fn is_point_blocked_by_submodule(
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
                .is_some_and(|(sd, _)| sd < radius - SUBMODULE_BLOCK_EPS)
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
    is_gas_mix_hazardous_for_species(&room.gases, config, species)
}

fn set_blocked(loc: &mut DeckplanCrewLocation, exertion: &mut CrewExertion) {
    loc.portal_path.clear();
    loc.room_path.clear();
    loc.work_progress = 0.0;
    loc.nav_status = DeckplanNavStatus::Blocked;
    *exertion = CrewExertion::Idle;
}

#[inline]
pub(crate) fn sanitize_collision_radius(radius: f32) -> f32 {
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
pub(crate) fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[inline]
fn dot2(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
