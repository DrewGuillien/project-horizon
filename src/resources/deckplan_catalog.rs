//! Continuous 2D `ShipDeckplanDef` RON catalog schema and startup geometric validation (`ADR-013`).
//!
//! Reuses pure geometry primitives (`polygon_signed_area`, `point_in_polygon`,
//! `point_to_segment_distance`, `WallSegment::length`) from `crate::components::deckplan`.

use crate::components::{
    AllowedMountKind, ConduitNode, ConduitSegment, DoorPortal, HardpointSlotType, PersistentId,
    Room, SubmoduleCategory, WallSegment, point_in_polygon, point_to_segment_distance,
    polygon_signed_area,
};
use crate::resources::{DataLoadError, SubmoduleDef};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const GEOM_EPS_F64: f64 = 1e-6;
const BOUNDARY_TOL_F64: f64 = 1e-4;
const BOUNDARY_TOL_F32: f32 = 1e-4;

/// Collision footprint shape for a continuously placed submodule in a `ShipDeckplanDef` (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub enum FootprintShapeDef {
    /// Full width and height of an oriented bounding box in ship-local units.
    Rect { width: f32, height: f32 },
    /// Radius of a circular collision footprint in ship-local units.
    Circle { radius: f32 },
}

impl Default for FootprintShapeDef {
    fn default() -> Self {
        Self::Rect {
            width: 0.0,
            height: 0.0,
        }
    }
}

/// Exterior hardpoint mount definition anchored to a continuous `ShipDeckplanDef` (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct DeckplanHardpointDef {
    pub id: String,
    pub slot_type: HardpointSlotType,
    /// Ship-local mount position `[x, y]` inside or along `hull_polygon`.
    pub pos: [f32; 2],
    pub mount_facing_deg: f32,
    pub max_swivel_arc_deg: f32,
    pub allowed_mounts: AllowedMountKind,
}

impl Default for DeckplanHardpointDef {
    fn default() -> Self {
        Self {
            id: String::new(),
            slot_type: HardpointSlotType::SmallWeapon,
            pos: [0.0, 0.0],
            mount_facing_deg: 0.0,
            max_swivel_arc_deg: 0.0,
            allowed_mounts: AllowedMountKind::default(),
        }
    }
}

/// Continuously placed factory submodule entry within a `ShipDeckplanDef` (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct DeckplanSubmoduleDef {
    pub id: PersistentId,
    pub submodule_id: String,
    /// Ship-local center position `[x, y]`.
    pub pos: [f32; 2],
    /// Counter-clockwise rotation angle in degrees around `pos`.
    pub rotation_deg: f32,
    /// Collision footprint in ship-local units.
    pub footprint: FootprintShapeDef,
    /// Optional walkable crew station position in ship-local coordinates.
    pub station_anchor: Option<[f32; 2]>,
    /// Optional enclosing `Room` ID used to validate `station_anchor` containment.
    pub room_id: Option<PersistentId>,
    /// Optional perimeter hardpoint ID bound to this submodule (required for `Weapon`).
    pub hardpoint_id: Option<String>,
}

impl Default for DeckplanSubmoduleDef {
    fn default() -> Self {
        Self {
            id: PersistentId::default(),
            submodule_id: String::new(),
            pos: [0.0, 0.0],
            rotation_deg: 0.0,
            footprint: FootprintShapeDef::default(),
            station_anchor: None,
            room_id: None,
            hardpoint_id: None,
        }
    }
}

/// Data-driven continuous 2D ship deckplan specification embedded optionally in `HullDef` (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct ShipDeckplanDef {
    pub hull_polygon: Vec<[f32; 2]>,
    pub rooms: Vec<Room>,
    pub walls: Vec<WallSegment>,
    pub doors: Vec<DoorPortal>,
    pub conduit_nodes: Vec<ConduitNode>,
    pub conduit_segments: Vec<ConduitSegment>,
    pub hardpoints: Vec<DeckplanHardpointDef>,
    pub submodules: Vec<DeckplanSubmoduleDef>,
}

/// Validates geometric, topological, and referential integrity of a `ShipDeckplanDef` without panicking.
pub fn validate_deckplan(
    hull_id: &str,
    deckplan: &ShipDeckplanDef,
    submodules: &HashMap<String, SubmoduleDef>,
) -> Result<(), DataLoadError> {
    let err = |reason: String| DataLoadError::InvalidHullDefinition {
        hull_id: hull_id.to_string(),
        reason,
    };

    validate_simple_ccw_polygon("deckplan hull_polygon", &deckplan.hull_polygon).map_err(err)?;
    let rooms_by_id = validate_rooms(&deckplan.hull_polygon, &deckplan.rooms).map_err(err)?;
    let walls_by_id = validate_walls(&deckplan.walls).map_err(err)?;
    validate_portals(&deckplan.doors, &walls_by_id, &rooms_by_id).map_err(err)?;

    let hardpoints_by_id =
        validate_hardpoints(&deckplan.hull_polygon, &deckplan.hardpoints).map_err(err)?;
    let deckplan_sub_ids = validate_submodules(
        &deckplan.hull_polygon,
        &deckplan.submodules,
        &rooms_by_id,
        &hardpoints_by_id,
        submodules,
    )
    .map_err(err)?;
    validate_conduits(
        &deckplan.conduit_nodes,
        &deckplan.conduit_segments,
        &rooms_by_id,
        &deckplan_sub_ids,
    )
    .map_err(err)?;

    Ok(())
}

#[inline]
fn is_finite_vec2(v: [f32; 2]) -> bool {
    v[0].is_finite() && v[1].is_finite()
}

#[inline]
fn segment_length_f64(a: [f32; 2], b: [f32; 2]) -> f64 {
    let dx = f64::from(b[0]) - f64::from(a[0]);
    let dy = f64::from(b[1]) - f64::from(a[1]);
    (dx * dx + dy * dy).sqrt()
}

#[inline]
fn orient2d(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f64 {
    let abx = f64::from(b[0]) - f64::from(a[0]);
    let aby = f64::from(b[1]) - f64::from(a[1]);
    let acx = f64::from(c[0]) - f64::from(a[0]);
    let acy = f64::from(c[1]) - f64::from(a[1]);
    abx * acy - aby * acx
}

#[inline]
fn point_on_segment_inclusive(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> bool {
    point_to_segment_distance(p, a, b) <= BOUNDARY_TOL_F32
}

fn segments_intersect_inclusive(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> bool {
    let tol_ab = GEOM_EPS_F64 * segment_length_f64(a, b).max(1.0);
    let tol_cd = GEOM_EPS_F64 * segment_length_f64(c, d).max(1.0);
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);

    if ((o1 > tol_ab && o2 < -tol_ab) || (o1 < -tol_ab && o2 > tol_ab))
        && ((o3 > tol_cd && o4 < -tol_cd) || (o3 < -tol_cd && o4 > tol_cd))
    {
        return true;
    }

    (o1.abs() <= tol_ab && point_on_segment_inclusive(c, a, b))
        || (o2.abs() <= tol_ab && point_on_segment_inclusive(d, a, b))
        || (o3.abs() <= tol_cd && point_on_segment_inclusive(a, c, d))
        || (o4.abs() <= tol_cd && point_on_segment_inclusive(b, c, d))
}

fn segments_strictly_cross(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> bool {
    let tol_ab = GEOM_EPS_F64 * segment_length_f64(a, b).max(1.0);
    let tol_cd = GEOM_EPS_F64 * segment_length_f64(c, d).max(1.0);
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);
    ((o1 > tol_ab && o2 < -tol_ab) || (o1 < -tol_ab && o2 > tol_ab))
        && ((o3 > tol_cd && o4 < -tol_cd) || (o3 < -tol_cd && o4 > tol_cd))
}

/// Projects `p` onto `a..=b` and returns normalized parameter `t` in `[0.0, 1.0]` if `p` lies
/// within `BOUNDARY_TOL_F32` of the segment.
fn segment_param_if_on_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> Option<f64> {
    if !point_on_segment_inclusive(p, a, b) {
        return None;
    }
    let abx = f64::from(b[0]) - f64::from(a[0]);
    let aby = f64::from(b[1]) - f64::from(a[1]);
    let len_sq = abx * abx + aby * aby;
    if len_sq <= GEOM_EPS_F64 * GEOM_EPS_F64 {
        return None;
    }
    let t = (((f64::from(p[0]) - f64::from(a[0])) * abx
        + (f64::from(p[1]) - f64::from(a[1])) * aby)
        / len_sq)
        .clamp(0.0, 1.0);
    Some(t)
}

fn validate_simple_ccw_polygon(label: &str, vertices: &[[f32; 2]]) -> Result<(), String> {
    if vertices.len() < 3 {
        return Err(format!(
            "{label} must have at least 3 vertices (got {})",
            vertices.len()
        ));
    }
    for (idx, &v) in vertices.iter().enumerate() {
        if !is_finite_vec2(v) {
            return Err(format!("{label} vertex {idx} must have finite coordinates"));
        }
    }

    let n = vertices.len();
    for i in 0..n {
        let a = vertices[i];
        let b = vertices[(i + 1) % n];
        if segment_length_f64(a, b) <= GEOM_EPS_F64 {
            return Err(format!(
                "{label} has duplicate consecutive vertices at index {i} -> {}",
                (i + 1) % n
            ));
        }
    }

    for i in 0..n {
        let prev = vertices[(i + n - 1) % n];
        let curr = vertices[i];
        let next = vertices[(i + 1) % n];
        let abx = f64::from(curr[0]) - f64::from(prev[0]);
        let aby = f64::from(curr[1]) - f64::from(prev[1]);
        let bcx = f64::from(next[0]) - f64::from(curr[0]);
        let bcy = f64::from(next[1]) - f64::from(curr[1]);
        let len_ab = (abx * abx + aby * aby).sqrt();
        let len_bc = (bcx * bcx + bcy * bcy).sqrt();
        let cross = abx * bcy - aby * bcx;
        let dot = abx * bcx + aby * bcy;
        if cross.abs() <= GEOM_EPS_F64 * len_ab * len_bc && dot < 0.0 {
            return Err(format!(
                "{label} has collinear fold-back edge at vertex index {i}"
            ));
        }
    }

    for i in 0..n {
        let a = vertices[i];
        let b = vertices[(i + 1) % n];
        for j in (i + 2)..n {
            if i == 0 && j == n - 1 {
                continue;
            }
            let c = vertices[j];
            let d = vertices[(j + 1) % n];
            if segments_intersect_inclusive(a, b, c, d) {
                return Err(format!(
                    "{label} is self-intersecting between edges {i} and {j}"
                ));
            }
        }
    }

    let area = polygon_signed_area(vertices);
    if !area.is_finite() || area <= 0.0 {
        return Err(format!(
            "{label} must have positive CCW winding (signed area = {area})"
        ));
    }

    Ok(())
}

fn validate_room_in_hull(room: &Room, hull_polygon: &[[f32; 2]]) -> Result<(), String> {
    for (idx, &v) in room.polygon.iter().enumerate() {
        if !point_in_polygon(v, hull_polygon) {
            return Err(format!(
                "deckplan room {:?} (`{}`) vertex {idx} ({}, {}) lies outside hull_polygon",
                room.id, room.name, v[0], v[1]
            ));
        }
    }

    let r_len = room.polygon.len();
    let h_len = hull_polygon.len();
    for i in 0..r_len {
        let r0 = room.polygon[i];
        let r1 = room.polygon[(i + 1) % r_len];
        let mut splits = vec![0.0_f64, 1.0_f64];

        for j in 0..h_len {
            let h0 = hull_polygon[j];
            let h1 = hull_polygon[(j + 1) % h_len];
            if segments_strictly_cross(r0, r1, h0, h1) {
                return Err(format!(
                    "deckplan room {:?} (`{}`) edge {i} crosses hull_polygon edge {j}",
                    room.id, room.name
                ));
            }
            if let Some(t) = segment_param_if_on_segment(h0, r0, r1) {
                splits.push(t);
            }
            if let Some(t) = segment_param_if_on_segment(h1, r0, r1) {
                splits.push(t);
            }
        }

        splits.sort_by(f64::total_cmp);
        splits.dedup_by(|a, b| (*a - *b).abs() <= GEOM_EPS_F64);
        for pair in splits.windows(2) {
            let t_mid = 0.5 * (pair[0] + pair[1]);
            let mid = [
                (f64::from(r0[0]) + (f64::from(r1[0]) - f64::from(r0[0])) * t_mid) as f32,
                (f64::from(r0[1]) + (f64::from(r1[1]) - f64::from(r0[1])) * t_mid) as f32,
            ];
            if !point_in_polygon(mid, hull_polygon) {
                return Err(format!(
                    "deckplan room {:?} (`{}`) edge {i} exits hull_polygon at ({}, {})",
                    room.id, room.name, mid[0], mid[1]
                ));
            }
        }
    }

    Ok(())
}

fn validate_rooms<'a>(
    hull_polygon: &[[f32; 2]],
    rooms: &'a [Room],
) -> Result<HashMap<PersistentId, &'a Room>, String> {
    let mut rooms_by_id = HashMap::with_capacity(rooms.len());
    for room in rooms {
        if rooms_by_id.contains_key(&room.id) {
            return Err(format!("deckplan has duplicate room id {:?}", room.id));
        }
        if !room.temperature_c.is_finite() {
            return Err(format!(
                "deckplan room {:?} temperature_c must be finite",
                room.id
            ));
        }
        let label = format!("deckplan room {:?} (`{}`)", room.id, room.name);
        validate_simple_ccw_polygon(&label, &room.polygon)?;
        validate_room_in_hull(room, hull_polygon)?;
        rooms_by_id.insert(room.id, room);
    }
    Ok(rooms_by_id)
}

fn validate_walls(walls: &[WallSegment]) -> Result<HashMap<PersistentId, &WallSegment>, String> {
    let mut walls_by_id = HashMap::with_capacity(walls.len());
    for wall in walls {
        if walls_by_id.contains_key(&wall.id) {
            return Err(format!("deckplan has duplicate wall id {:?}", wall.id));
        }
        if !is_finite_vec2(wall.p0) || !is_finite_vec2(wall.p1) {
            return Err(format!(
                "deckplan wall {:?} endpoints must be finite",
                wall.id
            ));
        }
        let len_f64 = segment_length_f64(wall.p0, wall.p1);
        let len_f32 = wall.length();
        if !len_f64.is_finite() || !len_f32.is_finite() {
            return Err(format!(
                "deckplan wall {:?} must have finite length",
                wall.id
            ));
        }
        if len_f64 <= GEOM_EPS_F64 || len_f32 <= 0.0 {
            return Err(format!(
                "deckplan wall {:?} must have non-zero length",
                wall.id
            ));
        }
        if !wall.thickness.is_finite() || wall.thickness <= 0.0 {
            return Err(format!(
                "deckplan wall {:?} thickness must be finite and > 0.0",
                wall.id
            ));
        }
        if !wall.max_integrity.is_finite() || wall.max_integrity <= 0.0 {
            return Err(format!(
                "deckplan wall {:?} max_integrity must be finite and > 0.0",
                wall.id
            ));
        }
        if !wall.integrity.is_finite() || wall.integrity < 0.0 {
            return Err(format!(
                "deckplan wall {:?} integrity must be finite and >= 0.0",
                wall.id
            ));
        }
        if !wall.armor.is_finite() || wall.armor < 0.0 {
            return Err(format!(
                "deckplan wall {:?} armor must be finite and >= 0.0",
                wall.id
            ));
        }
        if !wall.scar_stress.is_finite() || wall.scar_stress < 0.0 {
            return Err(format!(
                "deckplan wall {:?} scar_stress must be finite and >= 0.0",
                wall.id
            ));
        }
        walls_by_id.insert(wall.id, wall);
    }
    Ok(walls_by_id)
}

fn validate_portals(
    doors: &[DoorPortal],
    walls_by_id: &HashMap<PersistentId, &WallSegment>,
    rooms_by_id: &HashMap<PersistentId, &Room>,
) -> Result<(), String> {
    let mut seen_ids = HashSet::with_capacity(doors.len());
    let mut spans_by_wall: HashMap<u64, Vec<(f64, f64, PersistentId)>> = HashMap::new();

    for door in doors {
        if !seen_ids.insert(door.id) {
            return Err(format!("deckplan has duplicate door id {:?}", door.id));
        }
        let wall = walls_by_id.get(&door.wall_segment_id).ok_or_else(|| {
            format!(
                "deckplan door {:?} references unknown wall_segment_id {:?}",
                door.id, door.wall_segment_id
            )
        })?;
        if !rooms_by_id.contains_key(&door.room_a) {
            return Err(format!(
                "deckplan door {:?} references unknown room_a {:?}",
                door.id, door.room_a
            ));
        }
        if let Some(room_b) = door.room_b {
            if !rooms_by_id.contains_key(&room_b) {
                return Err(format!(
                    "deckplan door {:?} references unknown room_b {:?}",
                    door.id, room_b
                ));
            }
            if room_b == door.room_a {
                return Err(format!(
                    "deckplan door {:?} room_b must differ from room_a {:?}",
                    door.id, door.room_a
                ));
            }
        }
        if !door.offset_t.is_finite() || !(0.0..=1.0).contains(&door.offset_t) {
            return Err(format!(
                "deckplan door {:?} offset_t must be finite and in [0.0, 1.0]",
                door.id
            ));
        }
        if !door.width.is_finite() || door.width <= 0.0 {
            return Err(format!(
                "deckplan door {:?} width must be finite and > 0.0",
                door.id
            ));
        }

        let wall_len = segment_length_f64(wall.p0, wall.p1);
        if !wall_len.is_finite() || wall_len <= 0.0 {
            return Err(format!(
                "deckplan door {:?} host wall {:?} must have finite positive length",
                door.id, wall.id
            ));
        }
        let width = f64::from(door.width);
        let center = f64::from(door.offset_t) * wall_len;
        let half_w = 0.5 * width;
        let start = center - half_w;
        let end = center + half_w;
        let tol = BOUNDARY_TOL_F64.min(wall_len * 1e-4);
        if !start.is_finite()
            || !end.is_finite()
            || width > wall_len + tol
            || start < -tol
            || end > wall_len + tol
        {
            return Err(format!(
                "deckplan door {:?} overhangs host wall {:?} (span [{start:.6}, {end:.6}] vs length {wall_len:.6})",
                door.id, wall.id
            ));
        }

        spans_by_wall
            .entry(wall.id.0)
            .or_default()
            .push((start, end, door.id));
    }

    let mut wall_keys: Vec<u64> = spans_by_wall.keys().copied().collect();
    wall_keys.sort_unstable();
    for wall_key in wall_keys {
        let Some(wall) = walls_by_id.get(&PersistentId(wall_key)) else {
            continue;
        };
        let wall_len = segment_length_f64(wall.p0, wall.p1);
        let tol = BOUNDARY_TOL_F64.min(wall_len * 1e-4);
        if let Some(spans) = spans_by_wall.get_mut(&wall_key) {
            spans.sort_by(|a, b| {
                a.0.total_cmp(&b.0)
                    .then_with(|| a.1.total_cmp(&b.1))
                    .then_with(|| a.2.0.cmp(&b.2.0))
            });
            for pair in spans.windows(2) {
                let prev = pair[0];
                let curr = pair[1];
                if curr.0 < prev.1 - tol {
                    return Err(format!(
                        "deckplan doors {:?} and {:?} overlap on wall {:?}",
                        prev.2,
                        curr.2,
                        PersistentId(wall_key)
                    ));
                }
            }
        }
    }

    Ok(())
}

fn validate_conduits(
    nodes: &[ConduitNode],
    segments: &[ConduitSegment],
    rooms_by_id: &HashMap<PersistentId, &Room>,
    submodule_ids: &HashSet<PersistentId>,
) -> Result<(), String> {
    let mut seen_nodes = HashSet::with_capacity(nodes.len());
    for node in nodes {
        if !seen_nodes.insert(node.id) {
            return Err(format!(
                "deckplan has duplicate conduit node id {:?}",
                node.id
            ));
        }
        if !is_finite_vec2(node.pos) {
            return Err(format!(
                "deckplan conduit node {:?} position must be finite",
                node.id
            ));
        }
        if let Some(room_id) = node.room_id
            && !rooms_by_id.contains_key(&room_id)
        {
            return Err(format!(
                "deckplan conduit node {:?} references unknown room_id {:?}",
                node.id, room_id
            ));
        }
        if let Some(submodule_id) = node.submodule_id
            && !submodule_ids.contains(&submodule_id)
        {
            return Err(format!(
                "deckplan conduit node {:?} references unknown submodule_id {:?}",
                node.id, submodule_id
            ));
        }
    }

    let mut seen_segments = HashSet::with_capacity(segments.len());
    for seg in segments {
        if !seen_segments.insert(seg.id) {
            return Err(format!(
                "deckplan has duplicate conduit segment id {:?}",
                seg.id
            ));
        }
        if !seen_nodes.contains(&seg.node_a) {
            return Err(format!(
                "deckplan conduit segment {:?} references unknown node_a {:?}",
                seg.id, seg.node_a
            ));
        }
        if !seen_nodes.contains(&seg.node_b) {
            return Err(format!(
                "deckplan conduit segment {:?} references unknown node_b {:?}",
                seg.id, seg.node_b
            ));
        }
        if seg.node_a == seg.node_b {
            return Err(format!(
                "deckplan conduit segment {:?} is a self-loop on node {:?}",
                seg.id, seg.node_a
            ));
        }
    }

    Ok(())
}

fn validate_hardpoints<'a>(
    hull_polygon: &[[f32; 2]],
    hardpoints: &'a [DeckplanHardpointDef],
) -> Result<HashMap<&'a str, &'a DeckplanHardpointDef>, String> {
    let mut by_id = HashMap::with_capacity(hardpoints.len());
    for hp in hardpoints {
        if hp.id.is_empty() {
            return Err("deckplan hardpoint id must not be empty".to_string());
        }
        if by_id.insert(hp.id.as_str(), hp).is_some() {
            return Err(format!("deckplan has duplicate hardpoint id `{}`", hp.id));
        }
        if !is_finite_vec2(hp.pos) {
            return Err(format!("deckplan hardpoint `{}` pos must be finite", hp.id));
        }
        if !point_in_polygon(hp.pos, hull_polygon) {
            return Err(format!(
                "deckplan hardpoint `{}` pos ({}, {}) lies outside hull_polygon",
                hp.id, hp.pos[0], hp.pos[1]
            ));
        }
        if !hp.mount_facing_deg.is_finite() {
            return Err(format!(
                "deckplan hardpoint `{}` mount_facing_deg must be finite",
                hp.id
            ));
        }
        if !hp.max_swivel_arc_deg.is_finite() || !(0.0..=360.0).contains(&hp.max_swivel_arc_deg) {
            return Err(format!(
                "deckplan hardpoint `{}` max_swivel_arc_deg must be finite and in [0.0, 360.0]",
                hp.id
            ));
        }
    }
    Ok(by_id)
}

fn validate_submodules(
    hull_polygon: &[[f32; 2]],
    placements: &[DeckplanSubmoduleDef],
    rooms_by_id: &HashMap<PersistentId, &Room>,
    hardpoints_by_id: &HashMap<&str, &DeckplanHardpointDef>,
    catalog: &HashMap<String, SubmoduleDef>,
) -> Result<HashSet<PersistentId>, String> {
    let mut seen_ids = HashSet::with_capacity(placements.len());
    let mut bound_hardpoints: HashSet<&str> = HashSet::new();

    for entry in placements {
        if !seen_ids.insert(entry.id) {
            return Err(format!(
                "deckplan has duplicate submodule id {:?}",
                entry.id
            ));
        }
        let sub_def = catalog.get(&entry.submodule_id).ok_or_else(|| {
            format!(
                "deckplan submodule {:?} references unknown submodule_id `{}`",
                entry.id, entry.submodule_id
            )
        })?;
        if !is_finite_vec2(entry.pos) {
            return Err(format!(
                "deckplan submodule {:?} pos must be finite",
                entry.id
            ));
        }
        if !entry.rotation_deg.is_finite() {
            return Err(format!(
                "deckplan submodule {:?} rotation_deg must be finite",
                entry.id
            ));
        }
        match entry.footprint {
            FootprintShapeDef::Rect { width, height } => {
                if !width.is_finite() || width <= 0.0 || !height.is_finite() || height <= 0.0 {
                    return Err(format!(
                        "deckplan submodule {:?} Rect footprint dimensions must be finite and > 0.0",
                        entry.id
                    ));
                }
            }
            FootprintShapeDef::Circle { radius } => {
                if !radius.is_finite() || radius <= 0.0 {
                    return Err(format!(
                        "deckplan submodule {:?} Circle footprint radius must be finite and > 0.0",
                        entry.id
                    ));
                }
            }
        }
        if !point_in_polygon(entry.pos, hull_polygon) {
            return Err(format!(
                "deckplan submodule {:?} pos ({}, {}) lies outside hull_polygon",
                entry.id, entry.pos[0], entry.pos[1]
            ));
        }

        let enclosing_room = if let Some(room_id) = entry.room_id {
            let room = rooms_by_id.get(&room_id).copied().ok_or_else(|| {
                format!(
                    "deckplan submodule {:?} references unknown room_id {:?}",
                    entry.id, room_id
                )
            })?;
            Some(room)
        } else {
            None
        };

        let requires_station = matches!(
            sub_def.category,
            SubmoduleCategory::Helm | SubmoduleCategory::FireControl | SubmoduleCategory::Weapon
        );
        match entry.station_anchor {
            Some(anchor) => {
                if !is_finite_vec2(anchor) {
                    return Err(format!(
                        "deckplan submodule {:?} station_anchor must be finite",
                        entry.id
                    ));
                }
                if !point_in_polygon(anchor, hull_polygon) {
                    return Err(format!(
                        "deckplan submodule {:?} station_anchor ({}, {}) lies outside hull_polygon",
                        entry.id, anchor[0], anchor[1]
                    ));
                }
                if let Some(room) = enclosing_room
                    && !point_in_polygon(anchor, &room.polygon)
                {
                    return Err(format!(
                        "deckplan submodule {:?} station_anchor ({}, {}) lies outside room {:?}",
                        entry.id, anchor[0], anchor[1], room.id
                    ));
                }
            }
            None if requires_station => {
                return Err(format!(
                    "deckplan {:?} submodule {:?} (`{}`) must specify station_anchor",
                    sub_def.category, entry.id, entry.submodule_id
                ));
            }
            None => {}
        }

        if sub_def.category == SubmoduleCategory::Weapon {
            let hp_id = entry.hardpoint_id.as_deref().ok_or_else(|| {
                format!(
                    "deckplan Weapon submodule {:?} (`{}`) must specify hardpoint_id",
                    entry.id, entry.submodule_id
                )
            })?;
            let hp = hardpoints_by_id.get(hp_id).copied().ok_or_else(|| {
                format!(
                    "deckplan submodule {:?} references unknown hardpoint `{hp_id}`",
                    entry.id
                )
            })?;
            if !bound_hardpoints.insert(hp_id) {
                return Err(format!(
                    "deckplan hardpoint `{hp_id}` is linked by multiple submodules"
                ));
            }
            if !hp.slot_type.is_weapon_slot() {
                return Err(format!(
                    "deckplan Weapon `{}` cannot link to non-weapon hardpoint `{hp_id}` ({:?})",
                    entry.submodule_id, hp.slot_type
                ));
            }
            let weapon_spec = sub_def.weapon_spec.as_ref().ok_or_else(|| {
                format!(
                    "deckplan Weapon `{}` missing weapon_spec",
                    entry.submodule_id
                )
            })?;
            if !hp.allowed_mounts.allows(weapon_spec.mount_kind) {
                return Err(format!(
                    "deckplan Weapon `{}` ({:?}) violates hardpoint `{hp_id}` allowed_mounts ({:?})",
                    entry.submodule_id, weapon_spec.mount_kind, hp.allowed_mounts
                ));
            }
            if !hp.slot_type.accepts_weapon_slot(weapon_spec.slot_type) {
                return Err(format!(
                    "deckplan Weapon `{}` slot {:?} does not fit hardpoint `{hp_id}` slot {:?}",
                    entry.submodule_id, weapon_spec.slot_type, hp.slot_type
                ));
            }
        } else if entry.hardpoint_id.is_some() {
            return Err(format!(
                "deckplan non-Weapon submodule {:?} (`{}`) cannot specify hardpoint_id",
                entry.id, entry.submodule_id
            ));
        }
    }

    Ok(seen_ids)
}
