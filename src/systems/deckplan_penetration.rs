//! Deterministic continuous 2D raycast penetration for `ShipDeckplan` (`ADR-007`, `ADR-013`).
//!
//! Intersects ship-local rays against `WallSegment`s, intact `ConduitSegment`s, and oriented-box
//! or circular `DeckplanSubmodulePose` footprints, resolving hits in strict ascending `t_enter`
//! order (tie-broken by target kind, then ascending `PersistentId.0`).

use crate::components::deckplan::is_finite_vec2;
use crate::components::{
    BreachNode, DEEP_SCAR_CONDUIT_RELIABILITY_MULTS, DEEP_SCAR_INTEGRITY_CAP_MULTS,
    DEEP_SCAR_STRESS_THRESHOLD, DamageProfile, DeckplanFootprint, DeckplanSubmodulePose, FireNode,
    MAX_DEEP_SCAR_LEVEL, ObbHit, OrientedBox2D, PersistentId, Ray2D, ScarNode, ShipDeckplan,
    SpaceTransform, Submodule, point_in_polygon, ray_obb_intersect, ray_segment_intersect,
};
use crate::resources::GasDef;
use crate::systems::atmosphere::{sanitize_nonneg, sanitize_pct};
use crate::systems::deckplan_atmosphere::room_oxidizer_pct;
use crate::systems::deckplan_nav::find_enclosing_room;
use crate::systems::power::apply_submodule_heat_impulse;
use crate::systems::space_physics::{
    ARMOR_CHIP_INTEGRITY_FACTOR, BREACH_ENERGY_SCALE, DEFAULT_RAYCAST_SCAR_IMPULSE,
    IMPACT_SCAR_MIN_ENERGY, IMPACT_SCAR_STRESS_SCALE, KINETIC_BREACH_MULT,
    KINETIC_CONDUIT_SEVER_THRESHOLD, KINETIC_FIRE_ENERGY_SCALE, THERMAL_BREACH_MULT,
    THERMAL_CONDUIT_SEVER_THRESHOLD, THERMAL_FIRE_ENERGY_SCALE,
};
use std::collections::{BTreeMap, HashMap};

/// Default radius (ship-local units) assigned to newly created `ScarNode` markers.
pub const DEFAULT_SCAR_RADIUS: f32 = 18.0;

/// Default radius (ship-local units) assigned to impact-ignited `FireNode` markers.
pub const DEFAULT_IMPACT_FIRE_RADIUS: f32 = 18.0;

/// Merge radius for reinforcing an existing `FireNode` inside the same room.
const FIRE_MERGE_RADIUS: f32 = 24.0;

/// Merge radius for intensifying an existing `BreachNode` on the same `WallSegment`.
const BREACH_MERGE_RADIUS: f32 = 16.0;

/// Fallback heat impulse per post-armor energy unit when a caller passes `heat_impulse == 0.0`
/// for a `DamageProfile::Thermal` hit.
const DEFAULT_THERMAL_HEAT_PER_ENERGY: f32 = 0.45;

/// Minimum finite ray length when no hull polygon bounds are available.
const DEFAULT_RAY_MAX_DIST: f32 = 2048.0;

/// Small interior probe distance when snapping boundary wall hits to an enclosing room.
const ROOM_PROBE_OFFSET: f32 = 1.0;

const GEOM_EPS_F64: f64 = 1e-9;

/// Target archetype ordering used to break exact `t_enter` ties deterministically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeckplanHitKind {
    WallSegment = 0,
    ConduitSegment = 1,
    Submodule = 2,
}

/// Deterministic continuous raycast hit against a `ShipDeckplan` target (`ADR-013`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeckplanRayHit {
    /// Entry distance from `ray.origin` along the normalized ray direction (`>= 0.0`).
    pub t_enter: f32,
    /// Target kind tie-breaker (`WallSegment < ConduitSegment < Submodule`).
    pub kind: DeckplanHitKind,
    /// Persistent ID of the intersected wall, conduit segment, or submodule.
    pub id: PersistentId,
    /// Ship-local intersection point.
    pub point: [f32; 2],
    /// Unit outward normal at entry (zeroed if not applicable).
    pub normal: [f32; 2],
}

/// Summary of effects produced by a continuous `ShipDeckplan` penetrating raycast.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeckplanPenetrationReport {
    pub hits_resolved: u32,
    pub walls_damaged: Vec<PersistentId>,
    pub conduits_severed_ids: Vec<PersistentId>,
    pub submodules_damaged: Vec<PersistentId>,
    pub remaining_energy: f32,
    pub total_wall_damage: f32,
    pub total_submodule_damage: f32,
    pub breaches_caused: u32,
    pub fires_ignited: u32,
    pub conduits_severed: u32,
    pub scars_inflicted: u32,
    pub scar_nodes_created: u32,
    pub scar_nodes_upgraded: u32,
    pub heat_applied: f32,
}

/// Normalizes `-0.0` to `+0.0` so `total_cmp` treats signed zeros identically.
#[inline]
fn canon_zero(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

/// Returns a deterministic fallback ID strictly above all existing hazard/scar node IDs.
pub(crate) fn next_fallback_deckplan_node_id(deckplan: &ShipDeckplan) -> u64 {
    let max_fire = deckplan
        .fire_nodes
        .iter()
        .map(|n| n.id.0)
        .max()
        .unwrap_or(0);
    let max_breach = deckplan
        .breach_nodes
        .iter()
        .map(|n| n.id.0)
        .max()
        .unwrap_or(0);
    let max_scar = deckplan
        .scar_nodes
        .iter()
        .map(|n| n.id.0)
        .max()
        .unwrap_or(0);
    max_fire.max(max_breach).max(max_scar).saturating_add(1)
}

/// Converts a world-space point and direction into ship-local `Ray2D` coordinates on a
/// `ShipDeckplan`, inverting ship translation and rotation.
///
/// Returns `None` for non-finite inputs or zero-length direction vectors.
pub fn world_to_deckplan_ray(
    world_point: [f64; 2],
    world_dir: [f32; 2],
    ship_tf: &SpaceTransform,
) -> Option<Ray2D> {
    if !ship_tf.x.is_finite()
        || !ship_tf.y.is_finite()
        || !ship_tf.rotation.is_finite()
        || !world_point[0].is_finite()
        || !world_point[1].is_finite()
        || !is_finite_vec2(world_dir)
    {
        return None;
    }
    let dir_len = f64::from(world_dir[0]).hypot(f64::from(world_dir[1]));
    if !dir_len.is_finite() || dir_len <= GEOM_EPS_F64 {
        return None;
    }
    let ndx = f64::from(world_dir[0]) / dir_len;
    let ndy = f64::from(world_dir[1]) / dir_len;

    let dx = world_point[0] - ship_tf.x;
    let dy = world_point[1] - ship_tf.y;
    let (sin_r, cos_r) = f64::from(ship_tf.rotation).sin_cos();

    let lx = (dx * cos_r + dy * sin_r) as f32;
    let ly = (-dx * sin_r + dy * cos_r) as f32;
    let dlx = (ndx * cos_r + ndy * sin_r) as f32;
    let dly = (-ndx * sin_r + ndy * cos_r) as f32;
    if !is_finite_vec2([lx, ly]) || !is_finite_vec2([dlx, dly]) {
        return None;
    }
    Some(Ray2D {
        origin: [lx, ly],
        dir: [dlx, dly],
    })
}

/// Intersects `ray` (up to `max_dist`) with a circle centered at `center` with `radius`,
/// returning an `ObbHit` for uniform handling alongside `ray_obb_intersect`.
///
/// Returns `None` for misses, non-positive radius, zero-direction rays, negative `max_dist`,
/// or non-finite inputs.
pub fn ray_circle_intersect(
    ray: Ray2D,
    max_dist: f32,
    id: PersistentId,
    center: [f32; 2],
    radius: f32,
) -> Option<ObbHit> {
    if !max_dist.is_finite()
        || max_dist < 0.0
        || !is_finite_vec2(ray.origin)
        || !is_finite_vec2(ray.dir)
        || !is_finite_vec2(center)
        || !radius.is_finite()
        || radius <= 0.0
    {
        return None;
    }
    let dx = f64::from(ray.dir[0]);
    let dy = f64::from(ray.dir[1]);
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= GEOM_EPS_F64 {
        return None;
    }
    let dir = [dx / len, dy / len];
    let ox = f64::from(ray.origin[0]) - f64::from(center[0]);
    let oy = f64::from(ray.origin[1]) - f64::from(center[1]);
    let r = f64::from(radius);
    let max_d = f64::from(max_dist);

    let b = ox * dir[0] + oy * dir[1];
    let c = ox * ox + oy * oy - r * r;
    let disc = b * b - c;
    if !disc.is_finite() || disc < -GEOM_EPS_F64 {
        return None;
    }
    let sqrt_d = disc.max(0.0).sqrt();
    let t1 = -b - sqrt_d;
    let t2 = -b + sqrt_d;
    if !t2.is_finite() || t2 < 0.0 || t1 > max_d + GEOM_EPS_F64 {
        return None;
    }

    let started_inside = t1 < 0.0;
    let t_enter = t1.clamp(0.0, max_d);
    let t_exit = t2.max(t_enter);
    let hx = f64::from(ray.origin[0]) + dir[0] * t_enter;
    let hy = f64::from(ray.origin[1]) + dir[1] * t_enter;
    let normal = if started_inside {
        [(-dir[0]) as f32, (-dir[1]) as f32]
    } else {
        let nx = hx - f64::from(center[0]);
        let ny = hy - f64::from(center[1]);
        let nlen = nx.hypot(ny);
        if nlen > GEOM_EPS_F64 {
            [(nx / nlen) as f32, (ny / nlen) as f32]
        } else {
            [(-dir[0]) as f32, (-dir[1]) as f32]
        }
    };

    Some(ObbHit {
        id,
        t_enter: canon_zero(t_enter as f32),
        t_exit: canon_zero(t_exit as f32),
        point: [hx as f32, hy as f32],
        normal,
    })
}

/// Tests whether a world-space projectile step `p0..=p1` intersects `deckplan.hull_polygon`
/// (or falls back to the tight AABB of deckplan geometry when `hull_polygon` is empty).
///
/// Returns `Some((world_entry, local_impact_angle_rad))` on hit, or `None` on miss/degenerate input.
pub fn segment_intersects_hull_polygon(
    p0: [f64; 2],
    p1: [f64; 2],
    ship_tf: &SpaceTransform,
    deckplan: &ShipDeckplan,
) -> Option<([f64; 2], f32)> {
    if !ship_tf.x.is_finite()
        || !ship_tf.y.is_finite()
        || !ship_tf.rotation.is_finite()
        || !p0[0].is_finite()
        || !p0[1].is_finite()
        || !p1[0].is_finite()
        || !p1[1].is_finite()
    {
        return None;
    }

    let (sin_r, cos_r) = f64::from(ship_tf.rotation).sin_cos();
    let dx0 = p0[0] - ship_tf.x;
    let dy0 = p0[1] - ship_tf.y;
    let l0 = [
        (dx0 * cos_r + dy0 * sin_r) as f32,
        (-dx0 * sin_r + dy0 * cos_r) as f32,
    ];
    let dx1 = p1[0] - ship_tf.x;
    let dy1 = p1[1] - ship_tf.y;
    let l1 = [
        (dx1 * cos_r + dy1 * sin_r) as f32,
        (-dx1 * sin_r + dy1 * cos_r) as f32,
    ];
    if !is_finite_vec2(l0) || !is_finite_vec2(l1) {
        return None;
    }

    if deckplan.hull_polygon.len() >= 3 {
        if point_in_polygon(l0, &deckplan.hull_polygon) {
            return Some((p0, l0[1].atan2(l0[0])));
        }
        let seg_dx = l1[0] - l0[0];
        let seg_dy = l1[1] - l0[1];
        let seg_len = f64::from(seg_dx).hypot(f64::from(seg_dy)) as f32;
        if !seg_len.is_finite() || seg_len <= 1e-6 {
            return None;
        }
        let ray = Ray2D {
            origin: l0,
            dir: [seg_dx, seg_dy],
        };
        let n = deckplan.hull_polygon.len();
        let mut best: Option<(f32, [f32; 2])> = None;
        for i in 0..n {
            let a = deckplan.hull_polygon[i];
            let b = deckplan.hull_polygon[(i + 1) % n];
            if let Some(hit) = ray_segment_intersect(ray, seg_len, a, b)
                && best.is_none_or(|(best_t, _)| hit.t_ray.total_cmp(&best_t).is_lt())
            {
                best = Some((hit.t_ray, hit.point));
            }
        }
        let (t_ray, hit_local) = best?;
        let t_frac = (f64::from(t_ray) / f64::from(seg_len)).clamp(0.0, 1.0);
        let world_entry = [
            p0[0] + (p1[0] - p0[0]) * t_frac,
            p0[1] + (p1[1] - p0[1]) * t_frac,
        ];
        return Some((world_entry, hit_local[1].atan2(hit_local[0])));
    }

    None
}

/// Computes whether `deckplan` contains any continuous geometry suitable for raycast penetration.
#[inline]
pub(crate) fn deckplan_has_geometry(deckplan: &ShipDeckplan) -> bool {
    !deckplan.hull_polygon.is_empty()
        || !deckplan.walls.is_empty()
        || !deckplan.conduit_segments.is_empty()
}

/// Intersects a ship-local segment `p0..=p1` against the tight AABB of `deckplan` walls and
/// conduit nodes when `hull_polygon` is empty.
pub(crate) fn segment_intersects_deckplan_bounds(
    p0: [f64; 2],
    p1: [f64; 2],
    ship_tf: &SpaceTransform,
    deckplan: &ShipDeckplan,
    extra_points: &[[f32; 2]],
) -> Option<([f64; 2], f32)> {
    if let Some(hit) = segment_intersects_hull_polygon(p0, p1, ship_tf, deckplan) {
        return Some(hit);
    }
    if !deckplan.hull_polygon.is_empty()
        || !ship_tf.x.is_finite()
        || !ship_tf.y.is_finite()
        || !ship_tf.rotation.is_finite()
        || !p0[0].is_finite()
        || !p0[1].is_finite()
        || !p1[0].is_finite()
        || !p1[1].is_finite()
    {
        return None;
    }

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut include = |pt: [f32; 2]| {
        if is_finite_vec2(pt) {
            min_x = min_x.min(pt[0]);
            min_y = min_y.min(pt[1]);
            max_x = max_x.max(pt[0]);
            max_y = max_y.max(pt[1]);
        }
    };
    for w in &deckplan.walls {
        include(w.p0);
        include(w.p1);
    }
    for n in &deckplan.conduit_nodes {
        include(n.pos);
    }
    for &pt in extra_points {
        include(pt);
    }
    if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
        return None;
    }
    let hw = ((max_x - min_x) * 0.5).max(1.0);
    let hh = ((max_y - min_y) * 0.5).max(1.0);
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;

    let (sin_r, cos_r) = f64::from(ship_tf.rotation).sin_cos();
    let dx0 = p0[0] - ship_tf.x;
    let dy0 = p0[1] - ship_tf.y;
    let l0 = [
        (dx0 * cos_r + dy0 * sin_r) as f32,
        (-dx0 * sin_r + dy0 * cos_r) as f32,
    ];
    let dx1 = p1[0] - ship_tf.x;
    let dy1 = p1[1] - ship_tf.y;
    let l1 = [
        (dx1 * cos_r + dy1 * sin_r) as f32,
        (-dx1 * sin_r + dy1 * cos_r) as f32,
    ];
    let seg_dx = l1[0] - l0[0];
    let seg_dy = l1[1] - l0[1];
    let seg_len = f64::from(seg_dx).hypot(f64::from(seg_dy)) as f32;
    if !seg_len.is_finite() || seg_len <= 1e-6 {
        return None;
    }
    let obb = OrientedBox2D {
        center: [cx, cy],
        half_extents: [hw, hh],
        rotation_rad: 0.0,
    };
    let hit = ray_obb_intersect(
        Ray2D {
            origin: l0,
            dir: [seg_dx, seg_dy],
        },
        seg_len,
        PersistentId(0),
        obb,
    )?;
    let t_frac = (f64::from(hit.t_enter) / f64::from(seg_len)).clamp(0.0, 1.0);
    let world_entry = [
        p0[0] + (p1[0] - p0[0]) * t_frac,
        p0[1] + (p1[1] - p0[1]) * t_frac,
    ];
    Some((world_entry, hit.point[1].atan2(hit.point[0])))
}

/// Computes a finite ray traversal distance spanning the deckplan's bounding diagonal.
fn compute_ray_max_dist(deckplan: &ShipDeckplan, origin: [f32; 2]) -> f32 {
    let mut min_x = origin[0];
    let mut min_y = origin[1];
    let mut max_x = origin[0];
    let mut max_y = origin[1];
    let mut include = |pt: [f32; 2]| {
        if is_finite_vec2(pt) {
            min_x = min_x.min(pt[0]);
            min_y = min_y.min(pt[1]);
            max_x = max_x.max(pt[0]);
            max_y = max_y.max(pt[1]);
        }
    };
    for &v in &deckplan.hull_polygon {
        include(v);
    }
    for w in &deckplan.walls {
        include(w.p0);
        include(w.p1);
    }
    for n in &deckplan.conduit_nodes {
        include(n.pos);
    }
    let diag = f64::from(max_x - min_x).hypot(f64::from(max_y - min_y)) as f32;
    if diag.is_finite() && diag > 0.0 {
        (diag + 64.0).max(DEFAULT_RAY_MAX_DIST)
    } else {
        DEFAULT_RAY_MAX_DIST
    }
}

/// Collects all `WallSegment`, intact `ConduitSegment`, and `DeckplanSubmodulePose` intersections
/// along `ray` up to `max_dist`, sorted deterministically by `(t_enter.total_cmp, kind, id.0)`.
///
/// Duplicate `PersistentId`s within the same target kind are deduplicated deterministically
/// (first entry in input order wins). Degenerate/non-finite entries are skipped safely.
pub fn collect_deckplan_ray_hits(
    deckplan: &ShipDeckplan,
    submodules: &[(PersistentId, &DeckplanSubmodulePose)],
    ray: Ray2D,
    max_dist: f32,
) -> Vec<DeckplanRayHit> {
    if !max_dist.is_finite()
        || max_dist < 0.0
        || !is_finite_vec2(ray.origin)
        || !is_finite_vec2(ray.dir)
    {
        return Vec::new();
    }
    let dir_len = f64::from(ray.dir[0]).hypot(f64::from(ray.dir[1]));
    if !dir_len.is_finite() || dir_len <= GEOM_EPS_F64 {
        return Vec::new();
    }

    let mut hits = Vec::new();

    // 1. Walls (deduplicated by PersistentId.0, first entry wins).
    let mut seen_walls: BTreeMap<u64, usize> = BTreeMap::new();
    for (idx, wall) in deckplan.walls.iter().enumerate() {
        seen_walls.entry(wall.id.0).or_insert(idx);
    }
    for &idx in seen_walls.values() {
        let wall = &deckplan.walls[idx];
        if let Some(hit) = ray_segment_intersect(ray, max_dist, wall.p0, wall.p1) {
            hits.push(DeckplanRayHit {
                t_enter: canon_zero(hit.t_ray),
                kind: DeckplanHitKind::WallSegment,
                id: wall.id,
                point: hit.point,
                normal: [0.0, 0.0],
            });
        }
    }

    // 2. Intact conduits (deduplicated nodes & segments, first entry wins).
    let mut node_pos: BTreeMap<u64, [f32; 2]> = BTreeMap::new();
    for node in &deckplan.conduit_nodes {
        if is_finite_vec2(node.pos) {
            node_pos.entry(node.id.0).or_insert(node.pos);
        }
    }
    let mut seen_segs: BTreeMap<u64, usize> = BTreeMap::new();
    for (idx, seg) in deckplan.conduit_segments.iter().enumerate() {
        seen_segs.entry(seg.id.0).or_insert(idx);
    }
    for &idx in seen_segs.values() {
        let seg = &deckplan.conduit_segments[idx];
        if !seg.intact {
            continue;
        }
        let (Some(&a), Some(&b)) = (node_pos.get(&seg.node_a.0), node_pos.get(&seg.node_b.0))
        else {
            continue;
        };
        if let Some(hit) = ray_segment_intersect(ray, max_dist, a, b) {
            hits.push(DeckplanRayHit {
                t_enter: canon_zero(hit.t_ray),
                kind: DeckplanHitKind::ConduitSegment,
                id: seg.id,
                point: hit.point,
                normal: [0.0, 0.0],
            });
        }
    }

    // 3. Submodule footprints (deduplicated by PersistentId.0, first entry wins).
    let mut seen_subs: BTreeMap<u64, usize> = BTreeMap::new();
    for (idx, &(sub_id, _)) in submodules.iter().enumerate() {
        seen_subs.entry(sub_id.0).or_insert(idx);
    }
    for &idx in seen_subs.values() {
        let (sub_id, pose) = submodules[idx];
        if !is_finite_vec2(pose.pos) || !pose.rotation_deg.is_finite() {
            continue;
        }
        let hit_opt = match pose.footprint {
            DeckplanFootprint::Rect { width, height } => {
                if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                    None
                } else {
                    ray_obb_intersect(
                        ray,
                        max_dist,
                        sub_id,
                        OrientedBox2D {
                            center: pose.pos,
                            half_extents: [0.5 * width, 0.5 * height],
                            rotation_rad: pose.rotation_deg.to_radians(),
                        },
                    )
                }
            }
            DeckplanFootprint::Circle { radius } => {
                ray_circle_intersect(ray, max_dist, sub_id, pose.pos, radius)
            }
        };
        if let Some(hit) = hit_opt {
            hits.push(DeckplanRayHit {
                t_enter: canon_zero(hit.t_enter),
                kind: DeckplanHitKind::Submodule,
                id: sub_id,
                point: hit.point,
                normal: hit.normal,
            });
        }
    }

    hits.sort_by(|a, b| {
        a.t_enter
            .total_cmp(&b.t_enter)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.id.0.cmp(&b.id.0))
    });
    hits
}

/// Applies continuous exterior-to-interior weapon penetration on a `ShipDeckplan`, using
/// deterministic fallback IDs starting past all existing hazard/scar node IDs.
#[allow(clippy::too_many_arguments)]
pub fn apply_projectile_deckplan_raycast(
    ship_pid: PersistentId,
    deckplan: &mut ShipDeckplan,
    ship_tf: &SpaceTransform,
    world_impact_point: [f64; 2],
    world_dir: [f32; 2],
    penetrating_energy: f32,
    armor_penetration: f32,
    scar_impulse: f32,
    heat_impulse: f32,
    damage_profile: DamageProfile,
    submodules: &mut [(PersistentId, &DeckplanSubmodulePose, &mut Submodule)],
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_fire_oxidizer_pct: f32,
) -> DeckplanPenetrationReport {
    let mut next_raw = next_fallback_deckplan_node_id(deckplan);
    apply_projectile_deckplan_raycast_with_ids(
        ship_pid,
        deckplan,
        ship_tf,
        world_impact_point,
        world_dir,
        penetrating_energy,
        armor_penetration,
        scar_impulse,
        heat_impulse,
        damage_profile,
        submodules,
        gas_defs,
        min_fire_oxidizer_pct,
        &mut || {
            let id = PersistentId(next_raw);
            next_raw = next_raw.saturating_add(1);
            id
        },
    )
}

/// Applies continuous exterior-to-interior weapon penetration on a `ShipDeckplan`, allocating
/// IDs for new `BreachNode`, `FireNode`, and `ScarNode` markers via `next_id`.
#[allow(clippy::too_many_arguments)]
pub fn apply_projectile_deckplan_raycast_with_ids(
    ship_pid: PersistentId,
    deckplan: &mut ShipDeckplan,
    ship_tf: &SpaceTransform,
    world_impact_point: [f64; 2],
    world_dir: [f32; 2],
    penetrating_energy: f32,
    armor_penetration: f32,
    scar_impulse: f32,
    heat_impulse: f32,
    damage_profile: DamageProfile,
    submodules: &mut [(PersistentId, &DeckplanSubmodulePose, &mut Submodule)],
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_fire_oxidizer_pct: f32,
    next_id: &mut impl FnMut() -> PersistentId,
) -> DeckplanPenetrationReport {
    let mut report = DeckplanPenetrationReport::default();
    let mut energy = sanitize_nonneg(penetrating_energy);
    if energy <= 0.0 {
        return report;
    }

    let Some(ray) = world_to_deckplan_ray(world_impact_point, world_dir, ship_tf) else {
        return report;
    };
    let max_dist = compute_ray_max_dist(deckplan, ray.origin);

    let sub_refs: Vec<(PersistentId, &DeckplanSubmodulePose)> = submodules
        .iter()
        .filter(|(_, pose, sub)| sub.ship_id == ship_pid && pose.ship_id == ship_pid)
        .map(|(pid, pose, _)| (*pid, *pose))
        .collect();
    let hits = collect_deckplan_ray_hits(deckplan, &sub_refs, ray, max_dist);
    if hits.is_empty() {
        report.remaining_energy = energy;
        return report;
    }

    let pen = if armor_penetration.is_finite() {
        armor_penetration.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let impulse = sanitize_nonneg(scar_impulse);
    let heat_in = sanitize_nonneg(heat_impulse);
    let min_ox = sanitize_pct(min_fire_oxidizer_pct);

    let ray_dir_len = f64::from(ray.dir[0]).hypot(f64::from(ray.dir[1]));
    let norm_dir = if ray_dir_len > GEOM_EPS_F64 {
        [
            (f64::from(ray.dir[0]) / ray_dir_len) as f32,
            (f64::from(ray.dir[1]) / ray_dir_len) as f32,
        ]
    } else {
        [1.0, 0.0]
    };

    for hit in hits {
        if energy <= 0.0 {
            break;
        }
        match hit.kind {
            DeckplanHitKind::WallSegment => {
                resolve_wall_hit(
                    deckplan,
                    &hit,
                    norm_dir,
                    &mut energy,
                    pen,
                    impulse,
                    damage_profile,
                    gas_defs,
                    min_ox,
                    next_id,
                    &mut report,
                );
            }
            DeckplanHitKind::ConduitSegment => {
                let base_threshold = match damage_profile {
                    DamageProfile::Kinetic => KINETIC_CONDUIT_SEVER_THRESHOLD,
                    DamageProfile::Thermal => THERMAL_CONDUIT_SEVER_THRESHOLD,
                };
                let sever_threshold =
                    base_threshold * nearby_scar_conduit_reliability(deckplan, hit.point);
                if energy >= sever_threshold && deckplan.sever_conduit_segment(hit.id) {
                    report.conduits_severed = report.conduits_severed.saturating_add(1);
                    report.conduits_severed_ids.push(hit.id);
                }
                report.hits_resolved = report.hits_resolved.saturating_add(1);
            }
            DeckplanHitKind::Submodule => {
                resolve_submodule_hit(
                    deckplan,
                    submodules,
                    ship_pid,
                    &hit,
                    norm_dir,
                    &mut energy,
                    pen,
                    impulse,
                    heat_in,
                    damage_profile,
                    gas_defs,
                    min_ox,
                    next_id,
                    &mut report,
                );
            }
        }
    }

    report.remaining_energy = energy;
    report
}

/// Computes the lowest conduit reliability multiplier among `ScarNode`s overlapping `point`.
fn nearby_scar_conduit_reliability(deckplan: &ShipDeckplan, point: [f32; 2]) -> f32 {
    if !is_finite_vec2(point) {
        return 1.0;
    }
    let mut worst_level = 0_u8;
    for scar in &deckplan.scar_nodes {
        if !is_finite_vec2(scar.pos) || !scar.radius.is_finite() || scar.radius <= 0.0 {
            continue;
        }
        let dx = f64::from(point[0]) - f64::from(scar.pos[0]);
        let dy = f64::from(point[1]) - f64::from(scar.pos[1]);
        if dx * dx + dy * dy <= f64::from(scar.radius) * f64::from(scar.radius) {
            worst_level = worst_level.max(scar.clamped_level());
        }
    }
    DEEP_SCAR_CONDUIT_RELIABILITY_MULTS[usize::from(worst_level)]
}

/// Resolves the enclosing `Room` ID for a hit point, probing slightly forward/backward along
/// `norm_dir` when a wall intersection sits numerically outside a room boundary.
fn resolve_hit_room_id(
    deckplan: &ShipDeckplan,
    point: [f32; 2],
    norm_dir: [f32; 2],
    prefer_forward: bool,
) -> Option<PersistentId> {
    let fwd = [
        point[0] + norm_dir[0] * ROOM_PROBE_OFFSET,
        point[1] + norm_dir[1] * ROOM_PROBE_OFFSET,
    ];
    let back = [
        point[0] - norm_dir[0] * ROOM_PROBE_OFFSET,
        point[1] - norm_dir[1] * ROOM_PROBE_OFFSET,
    ];
    if prefer_forward {
        find_enclosing_room(&fwd, deckplan)
            .or_else(|| find_enclosing_room(&point, deckplan))
            .or_else(|| find_enclosing_room(&back, deckplan))
    } else {
        find_enclosing_room(&point, deckplan)
            .or_else(|| find_enclosing_room(&fwd, deckplan))
            .or_else(|| find_enclosing_room(&back, deckplan))
    }
}

fn dist_sq_f64(a: [f32; 2], b: [f32; 2]) -> f64 {
    let dx = f64::from(a[0]) - f64::from(b[0]);
    let dy = f64::from(a[1]) - f64::from(b[1]);
    dx * dx + dy * dy
}

#[allow(clippy::too_many_arguments)]
fn try_ignite_or_reinforce_fire(
    deckplan: &mut ShipDeckplan,
    pos: [f32; 2],
    room_id: PersistentId,
    post_armor_energy: f32,
    damage_profile: DamageProfile,
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_ox: f32,
    next_id: &mut impl FnMut() -> PersistentId,
) -> bool {
    let oxidizer = deckplan
        .rooms
        .iter()
        .find(|r| r.id == room_id)
        .map_or(0.0, |r| room_oxidizer_pct(r, gas_defs));
    if oxidizer < min_ox {
        return false;
    }

    let fire_scale = match damage_profile {
        DamageProfile::Thermal => THERMAL_FIRE_ENERGY_SCALE,
        DamageProfile::Kinetic => KINETIC_FIRE_ENERGY_SCALE,
    };
    let fire_delta = (post_armor_energy * fire_scale).clamp(0.0, 100.0);
    if fire_delta <= 0.0 {
        return false;
    }

    let merge_sq = f64::from(FIRE_MERGE_RADIUS) * f64::from(FIRE_MERGE_RADIUS);
    let existing_idx = deckplan
        .fire_nodes
        .iter()
        .enumerate()
        .filter(|(_, f)| f.room_id == room_id && dist_sq_f64(f.pos, pos) <= merge_sq)
        .min_by_key(|(_, f)| f.id.0)
        .map(|(idx, _)| idx);

    if let Some(idx) = existing_idx {
        let fire = &mut deckplan.fire_nodes[idx];
        let prev = sanitize_pct(fire.intensity);
        fire.intensity = (prev + fire_delta).clamp(0.0, 100.0);
        fire.radius = sanitize_nonneg(fire.radius).max(DEFAULT_IMPACT_FIRE_RADIUS);
    } else {
        deckplan.fire_nodes.push(FireNode {
            id: next_id(),
            pos,
            radius: DEFAULT_IMPACT_FIRE_RADIUS,
            intensity: fire_delta,
            room_id,
        });
    }
    true
}

fn create_or_reinforce_breach(
    deckplan: &mut ShipDeckplan,
    wall_id: PersistentId,
    pos: [f32; 2],
    room_id: PersistentId,
    breach_delta: f32,
    next_id: &mut impl FnMut() -> PersistentId,
) {
    let merge_sq = f64::from(BREACH_MERGE_RADIUS) * f64::from(BREACH_MERGE_RADIUS);
    let existing_idx = deckplan
        .breach_nodes
        .iter()
        .enumerate()
        .filter(|(_, b)| b.wall_segment_id == Some(wall_id) && dist_sq_f64(b.pos, pos) <= merge_sq)
        .min_by_key(|(_, b)| b.id.0)
        .map(|(idx, _)| idx);

    if let Some(idx) = existing_idx {
        let breach = &mut deckplan.breach_nodes[idx];
        let prev = if breach.severity.is_finite() {
            breach.severity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        breach.severity = (prev + breach_delta).clamp(0.0, 1.0);
    } else {
        deckplan.breach_nodes.push(BreachNode {
            id: next_id(),
            pos,
            wall_segment_id: Some(wall_id),
            severity: breach_delta.clamp(0.0, 1.0),
            room_id,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_wall_hit(
    deckplan: &mut ShipDeckplan,
    hit: &DeckplanRayHit,
    norm_dir: [f32; 2],
    energy: &mut f32,
    pen: f32,
    impulse: f32,
    damage_profile: DamageProfile,
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_ox: f32,
    next_id: &mut impl FnMut() -> PersistentId,
    report: &mut DeckplanPenetrationReport,
) {
    let Some(wall_idx) = deckplan.walls.iter().position(|w| w.id == hit.id) else {
        return;
    };

    let (is_exterior, post_armor_energy, total_loss, max_integrity) = {
        let wall = &mut deckplan.walls[wall_idx];
        let cur_integrity = sanitize_nonneg(wall.integrity);
        let max_integrity = sanitize_nonneg(wall.max_integrity);
        let base_armor = sanitize_nonneg(wall.armor);
        let integrity_ratio = if max_integrity > 0.0 {
            (cur_integrity / max_integrity).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let effective_armor = base_armor * integrity_ratio * (1.0 - pen);
        let absorbed_by_armor = (*energy).min(effective_armor);
        let post_armor_energy = (*energy - absorbed_by_armor).max(0.0);

        let pass_through_cost = if wall.is_exterior {
            10.0 * (1.0 - pen * 0.60)
        } else {
            10.0 * (1.0 - pen * 0.50)
        };
        let wall_damage = post_armor_energy.min(pass_through_cost);
        let armor_chip = absorbed_by_armor * ARMOR_CHIP_INTEGRITY_FACTOR;
        let total_loss = wall_damage + armor_chip;

        wall.integrity = (cur_integrity - total_loss).max(0.0);
        *energy = (post_armor_energy - wall_damage).max(0.0);
        (
            wall.is_exterior,
            post_armor_energy,
            total_loss,
            max_integrity,
        )
    };

    report.hits_resolved = report.hits_resolved.saturating_add(1);
    report.total_wall_damage += total_loss;
    if !report.walls_damaged.contains(&hit.id) {
        report.walls_damaged.push(hit.id);
    }

    if post_armor_energy <= 0.0 {
        return;
    }

    if let Some(room_id) = resolve_hit_room_id(deckplan, hit.point, norm_dir, is_exterior) {
        let breach_mult = match damage_profile {
            DamageProfile::Kinetic => KINETIC_BREACH_MULT,
            DamageProfile::Thermal => THERMAL_BREACH_MULT,
        };
        let breach_delta = (post_armor_energy * BREACH_ENERGY_SCALE * breach_mult).clamp(0.0, 1.0);
        if breach_delta > 0.0 {
            create_or_reinforce_breach(deckplan, hit.id, hit.point, room_id, breach_delta, next_id);
            report.breaches_caused = report.breaches_caused.saturating_add(1);
        }

        if try_ignite_or_reinforce_fire(
            deckplan,
            hit.point,
            room_id,
            post_armor_energy,
            damage_profile,
            gas_defs,
            min_ox,
            next_id,
        ) {
            report.fires_ignited = report.fires_ignited.saturating_add(1);
        }
    }

    // Deep Scar accumulation & level 1..=3 creation/escalation on the struck WallSegment.
    if impulse > 0.0 && post_armor_energy >= IMPACT_SCAR_MIN_ENERGY {
        let scar_delta = post_armor_energy * impulse * IMPACT_SCAR_STRESS_SCALE;
        if scar_delta.is_finite() && scar_delta > 0.0 {
            let existing_scar_idx = deckplan
                .scar_nodes
                .iter()
                .enumerate()
                .filter(|(_, s)| s.wall_segment_id == Some(hit.id))
                .min_by_key(|(_, s)| s.id.0)
                .map(|(idx, _)| idx);
            let current_level =
                existing_scar_idx.map_or(0, |idx| deckplan.scar_nodes[idx].clamped_level());

            if current_level >= MAX_DEEP_SCAR_LEVEL {
                let wall = &mut deckplan.walls[wall_idx];
                wall.scar_stress = 0.0;
                let cap =
                    max_integrity * DEEP_SCAR_INTEGRITY_CAP_MULTS[usize::from(MAX_DEEP_SCAR_LEVEL)];
                wall.integrity = sanitize_nonneg(wall.integrity).min(cap);
                return;
            }

            let prev_stress = sanitize_nonneg(deckplan.walls[wall_idx].scar_stress);
            let mut stress = prev_stress + scar_delta;
            let mut gained: u8 = 0;
            while stress >= DEEP_SCAR_STRESS_THRESHOLD
                && current_level.saturating_add(gained) < MAX_DEEP_SCAR_LEVEL
            {
                stress -= DEEP_SCAR_STRESS_THRESHOLD;
                gained = gained.saturating_add(1);
            }

            let next_level = current_level
                .saturating_add(gained)
                .min(MAX_DEEP_SCAR_LEVEL);
            if gained > 0 {
                if let Some(scar_idx) = existing_scar_idx {
                    let scar = &mut deckplan.scar_nodes[scar_idx];
                    scar.level = next_level.clamp(1, MAX_DEEP_SCAR_LEVEL);
                    report.scar_nodes_upgraded = report.scar_nodes_upgraded.saturating_add(1);
                } else {
                    deckplan.scar_nodes.push(ScarNode {
                        id: next_id(),
                        pos: hit.point,
                        radius: DEFAULT_SCAR_RADIUS,
                        level: next_level.clamp(1, MAX_DEEP_SCAR_LEVEL),
                        wall_segment_id: Some(hit.id),
                        submodule_id: None,
                    });
                    report.scar_nodes_created = report.scar_nodes_created.saturating_add(1);
                }
                report.scars_inflicted = report.scars_inflicted.saturating_add(u32::from(gained));
                let cap = max_integrity * DEEP_SCAR_INTEGRITY_CAP_MULTS[usize::from(next_level)];
                let wall = &mut deckplan.walls[wall_idx];
                wall.integrity = sanitize_nonneg(wall.integrity).min(cap);
            }

            deckplan.walls[wall_idx].scar_stress = if next_level >= MAX_DEEP_SCAR_LEVEL {
                0.0
            } else {
                stress.clamp(0.0, DEEP_SCAR_STRESS_THRESHOLD)
            };
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_submodule_hit(
    deckplan: &mut ShipDeckplan,
    submodules: &mut [(PersistentId, &DeckplanSubmodulePose, &mut Submodule)],
    ship_pid: PersistentId,
    hit: &DeckplanRayHit,
    norm_dir: [f32; 2],
    energy: &mut f32,
    pen: f32,
    impulse: f32,
    heat_in: f32,
    damage_profile: DamageProfile,
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_ox: f32,
    next_id: &mut impl FnMut() -> PersistentId,
    report: &mut DeckplanPenetrationReport,
) {
    let Some(sub_idx) = submodules.iter().position(|(pid, pose, sub)| {
        *pid == hit.id && sub.ship_id == ship_pid && pose.ship_id == ship_pid
    }) else {
        return;
    };

    let post_armor_energy = *energy;
    let pass_through_cost = 8.0 * (1.0 - pen * 0.50);
    let sub_damage = post_armor_energy.min(pass_through_cost);
    let heat_delta = if heat_in > 0.0 {
        heat_in
    } else if damage_profile == DamageProfile::Thermal {
        post_armor_energy * DEFAULT_THERMAL_HEAT_PER_ENERGY
    } else {
        0.0
    };

    let applied_hp_loss = {
        let sub = &mut submodules[sub_idx].2;
        let cur_hp = sanitize_nonneg(sub.health);
        let next_hp = (cur_hp - sub_damage).max(0.0);
        sub.health = next_hp;
        if heat_delta > 0.0 {
            apply_submodule_heat_impulse(sub, heat_delta);
        }
        cur_hp - next_hp
    };
    *energy = (post_armor_energy - sub_damage).max(0.0);

    report.hits_resolved = report.hits_resolved.saturating_add(1);
    report.total_submodule_damage += applied_hp_loss;
    report.heat_applied += heat_delta;
    if !report.submodules_damaged.contains(&hit.id) {
        report.submodules_damaged.push(hit.id);
    }

    // Optional fire ignition gated on combustible room atmosphere.
    let room_opt = submodules[sub_idx]
        .1
        .room_id
        .filter(|rid| deckplan.rooms.iter().any(|r| r.id == *rid))
        .or_else(|| resolve_hit_room_id(deckplan, hit.point, norm_dir, false));
    if let Some(room_id) = room_opt
        && try_ignite_or_reinforce_fire(
            deckplan,
            hit.point,
            room_id,
            post_armor_energy,
            damage_profile,
            gas_defs,
            min_ox,
            next_id,
        )
    {
        report.fires_ignited = report.fires_ignited.saturating_add(1);
    }

    // Heavy penetrating hit inflicts/upgrades a ScarNode anchored to this Submodule (clamped 1..=3).
    if impulse > 0.0 && post_armor_energy >= IMPACT_SCAR_MIN_ENERGY {
        let scar_delta = post_armor_energy * impulse * IMPACT_SCAR_STRESS_SCALE;
        if scar_delta.is_finite() && scar_delta >= DEEP_SCAR_STRESS_THRESHOLD {
            let levels = (scar_delta / DEEP_SCAR_STRESS_THRESHOLD).floor() as u32;
            let levels_u8 = levels.clamp(1, u32::from(MAX_DEEP_SCAR_LEVEL)) as u8;
            let existing_scar_idx = deckplan
                .scar_nodes
                .iter()
                .enumerate()
                .filter(|(_, s)| s.submodule_id == Some(hit.id))
                .min_by_key(|(_, s)| s.id.0)
                .map(|(idx, _)| idx);

            if let Some(scar_idx) = existing_scar_idx {
                let scar = &mut deckplan.scar_nodes[scar_idx];
                let prev = scar.clamped_level();
                let next = prev.saturating_add(levels_u8).min(MAX_DEEP_SCAR_LEVEL);
                if next > prev {
                    scar.level = next;
                    report.scar_nodes_upgraded = report.scar_nodes_upgraded.saturating_add(1);
                    report.scars_inflicted = report
                        .scars_inflicted
                        .saturating_add(u32::from(next - prev));
                }
            } else {
                let level = levels_u8.clamp(1, MAX_DEEP_SCAR_LEVEL);
                deckplan.scar_nodes.push(ScarNode {
                    id: next_id(),
                    pos: hit.point,
                    radius: DEFAULT_SCAR_RADIUS,
                    level,
                    wall_segment_id: None,
                    submodule_id: Some(hit.id),
                });
                report.scar_nodes_created = report.scar_nodes_created.saturating_add(1);
                report.scars_inflicted = report.scars_inflicted.saturating_add(u32::from(level));
            }
        }
    }
}

/// Keeps `DEFAULT_RAYCAST_SCAR_IMPULSE` re-exported cleanly for callers inspecting defaults.
pub const DECKPLAN_DEFAULT_RAYCAST_SCAR_IMPULSE: f32 = DEFAULT_RAYCAST_SCAR_IMPULSE;
