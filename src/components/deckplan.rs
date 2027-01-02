//! Zero-tile continuous 2D `ShipDeckplan` core geometry types and pure math helpers (`ADR-013`).
//!
//! All coordinates are ship-local `f32` values centered at `(0.0, 0.0)` matching `SpaceTransform`
//! world units directly (`DECKPLAN_LEGACY_TILE_UNITS` = `64.0` units ≈ 1 legacy tile).
//! Every cross-reference uses `PersistentId(u64)` and every serialized numeric field uses an
//! explicit fixed-width primitive (`f32`, `f64`, `u64`, `u16`, `u8`)—never Bevy `Entity`,
//! `usize`, or `isize`.

use super::{MAX_DEEP_SCAR_LEVEL, PersistentId};
use bevy::prelude::Component;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Ship-local continuous coordinate scale corresponding to one legacy interior tile (`ADR-013`).
pub const DECKPLAN_LEGACY_TILE_UNITS: f32 = 64.0;

/// Default ambient room temperature in degrees Celsius.
pub const DEFAULT_ROOM_TEMPERATURE_C: f32 = 20.0;

/// Default structural thickness for `WallSegment`s in ship-local units.
pub const DEFAULT_WALL_THICKNESS: f32 = 8.0;

/// Default maximum structural integrity for exterior hull wall segments.
pub const DEFAULT_EXTERIOR_WALL_INTEGRITY: f32 = 120.0;

/// Default maximum structural integrity for interior bulkhead wall segments.
pub const DEFAULT_INTERIOR_WALL_INTEGRITY: f32 = 80.0;

/// Default armor rating for exterior hull wall segments.
pub const DEFAULT_EXTERIOR_WALL_ARMOR: f32 = 25.0;

/// Default armor rating for interior bulkhead wall segments.
pub const DEFAULT_INTERIOR_WALL_ARMOR: f32 = 5.0;

/// Default door/airlock opening width in ship-local units.
pub const DEFAULT_DOOR_PORTAL_WIDTH: f32 = 40.0;

/// Default continuous crew collision radius in ship-local units (`ADR-013`).
///
/// Sized to clear all `40.0`-wide `DoorPortal`s and starter `station_anchor` clearances on
/// `aegis_mule_mk1` and `helios_gladius_mk1` without clipping solid walls or submodules.
pub const DEFAULT_CREW_COLLISION_RADIUS: f32 = 8.0;

/// Default arm/tool interaction reach radius for continuous `ShipDeckplan` crew (`ADR-013`).
pub const DEFAULT_CREW_REACH_RADIUS: f32 = 28.0;

/// Zero-tile continuous 2D ship interior deckplan (`ADR-013`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct ShipDeckplan {
    pub hull_polygon: Vec<[f32; 2]>,
    pub rooms: Vec<Room>,
    pub walls: Vec<WallSegment>,
    pub doors: Vec<DoorPortal>,
    pub conduit_nodes: Vec<ConduitNode>,
    pub conduit_segments: Vec<ConduitSegment>,
    pub fire_nodes: Vec<FireNode>,
    pub breach_nodes: Vec<BreachNode>,
    pub scar_nodes: Vec<ScarNode>,
}

impl ShipDeckplan {
    /// Returns the `intact` state of the `ConduitSegment` matching `segment_id`, if present.
    pub fn conduit_segment_intact(&self, segment_id: PersistentId) -> Option<bool> {
        self.conduit_segments
            .iter()
            .find(|seg| seg.id == segment_id)
            .map(|seg| seg.intact)
    }

    /// Sets `intact` on the `ConduitSegment` matching `segment_id`.
    ///
    /// Returns `true` if a matching segment was found and its `intact` state changed.
    /// When called on a Bevy `Mut<ShipDeckplan>`, prefer checking
    /// [`Self::conduit_segment_intact`] first so no-op calls do not mark the component changed.
    pub fn set_conduit_segment_intact(&mut self, segment_id: PersistentId, intact: bool) -> bool {
        let Some(seg) = self
            .conduit_segments
            .iter_mut()
            .find(|seg| seg.id == segment_id)
        else {
            return false;
        };
        if seg.intact == intact {
            return false;
        }
        seg.intact = intact;
        true
    }

    /// Severs the `ConduitSegment` matching `segment_id` (`intact = false`).
    ///
    /// Returns `true` if a matching segment was found and transitioned from intact to severed.
    #[inline]
    pub fn sever_conduit_segment(&mut self, segment_id: PersistentId) -> bool {
        self.set_conduit_segment_intact(segment_id, false)
    }

    /// Repairs the `ConduitSegment` matching `segment_id` (`intact = true`).
    ///
    /// Returns `true` if a matching segment was found and transitioned from severed to intact.
    #[inline]
    pub fn repair_conduit_segment(&mut self, segment_id: PersistentId) -> bool {
        self.set_conduit_segment_intact(segment_id, true)
    }
}

/// Functional classification of an enclosed continuous `Room` polygon (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RoomKind {
    #[default]
    Bay,
    Corridor,
}

fn default_room_temperature_c() -> f32 {
    DEFAULT_ROOM_TEMPERATURE_C
}

/// Enclosed continuous 2D room or corridor polygon carrying a multi-gas mixture (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Room {
    pub id: PersistentId,
    pub name: String,
    pub kind: RoomKind,
    /// Ordered room perimeter vertices in ship-local coordinates (CCW for valid deckplans).
    pub polygon: Vec<[f32; 2]>,
    /// Gas ID (`assets/data/gases.ron`) -> concentration percentage (`0.0..=100.0`).
    pub gases: HashMap<String, f32>,
    #[serde(default = "default_room_temperature_c")]
    pub temperature_c: f32,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            id: PersistentId::default(),
            name: String::new(),
            kind: RoomKind::Bay,
            polygon: Vec::new(),
            gases: HashMap::new(),
            temperature_c: DEFAULT_ROOM_TEMPERATURE_C,
        }
    }
}

impl Room {
    /// Returns the non-negative polygon area in squared ship-local units.
    #[inline]
    pub fn area(&self) -> f32 {
        polygon_signed_area(&self.polygon).abs()
    }

    /// Returns `true` if `point` lies inside or on the boundary of this room's polygon.
    #[inline]
    pub fn contains_point(&self, point: [f32; 2]) -> bool {
        point_in_polygon(point, &self.polygon)
    }

    /// Returns the concentration `[0.0, 100.0]` of `gas_id` in this room (`0.0` if absent or non-finite).
    pub fn gas_pct(&self, gas_id: &str) -> f32 {
        self.gases
            .get(gas_id)
            .copied()
            .filter(|v| v.is_finite())
            .map_or(0.0, |v| v.clamp(0.0, 100.0))
    }

    /// Sets the concentration `[0.0, 100.0]` of `gas_id` in this room (removing `<= 0.0` entries).
    pub fn set_gas_pct(&mut self, gas_id: &str, pct: f32) {
        let clamped = if pct.is_finite() {
            pct.clamp(0.0, 100.0)
        } else {
            0.0
        };
        if clamped <= 0.0 {
            self.gases.remove(gas_id);
        } else if let Some(entry) = self.gases.get_mut(gas_id) {
            *entry = clamped;
        } else {
            self.gases.insert(gas_id.to_string(), clamped);
        }
    }
}

fn default_wall_thickness() -> f32 {
    DEFAULT_WALL_THICKNESS
}

fn default_wall_integrity() -> f32 {
    DEFAULT_INTERIOR_WALL_INTEGRITY
}

fn default_wall_armor() -> f32 {
    DEFAULT_INTERIOR_WALL_ARMOR
}

/// Continuous 2D structural wall or exterior hull armor segment (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(default)]
pub struct WallSegment {
    pub id: PersistentId,
    pub p0: [f32; 2],
    pub p1: [f32; 2],
    #[serde(default = "default_wall_thickness")]
    pub thickness: f32,
    pub is_exterior: bool,
    #[serde(default = "default_wall_integrity")]
    pub integrity: f32,
    #[serde(default = "default_wall_integrity")]
    pub max_integrity: f32,
    #[serde(default = "default_wall_armor")]
    pub armor: f32,
    /// Persistent fatigue accumulator toward Deep Scar creation (`ADR-007`, `ADR-013`).
    pub scar_stress: f32,
}

impl Default for WallSegment {
    fn default() -> Self {
        Self {
            id: PersistentId::default(),
            p0: [0.0, 0.0],
            p1: [0.0, 0.0],
            thickness: DEFAULT_WALL_THICKNESS,
            is_exterior: false,
            integrity: DEFAULT_INTERIOR_WALL_INTEGRITY,
            max_integrity: DEFAULT_INTERIOR_WALL_INTEGRITY,
            armor: DEFAULT_INTERIOR_WALL_ARMOR,
            scar_stress: 0.0,
        }
    }
}

impl WallSegment {
    /// Creates a pristine wall segment initialized with default integrity and armor for its side.
    pub fn new(id: PersistentId, p0: [f32; 2], p1: [f32; 2], is_exterior: bool) -> Self {
        let max_integrity = if is_exterior {
            DEFAULT_EXTERIOR_WALL_INTEGRITY
        } else {
            DEFAULT_INTERIOR_WALL_INTEGRITY
        };
        let armor = if is_exterior {
            DEFAULT_EXTERIOR_WALL_ARMOR
        } else {
            DEFAULT_INTERIOR_WALL_ARMOR
        };
        Self {
            id,
            p0,
            p1,
            thickness: DEFAULT_WALL_THICKNESS,
            is_exterior,
            integrity: max_integrity,
            max_integrity,
            armor,
            scar_stress: 0.0,
        }
    }

    /// Returns the segment length in ship-local units (`0.0` if endpoints are non-finite).
    pub fn length(&self) -> f32 {
        if !is_finite_vec2(self.p0) || !is_finite_vec2(self.p1) {
            return 0.0;
        }
        let dx = f64::from(self.p1[0]) - f64::from(self.p0[0]);
        let dy = f64::from(self.p1[1]) - f64::from(self.p0[1]);
        (dx * dx + dy * dy).sqrt() as f32
    }

    /// Evaluates a parametric point along the segment at `t` clamped to `[0.0, 1.0]`.
    pub fn point_at(&self, t: f32) -> [f32; 2] {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        [
            self.p0[0] + (self.p1[0] - self.p0[0]) * t,
            self.p0[1] + (self.p1[1] - self.p0[1]) * t,
        ]
    }
}

/// Type of sealable opening anchored along a `WallSegment` (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DoorPortalKind {
    #[default]
    BulkheadDoor,
    Airlock,
}

fn default_portal_offset_t() -> f32 {
    0.5
}

fn default_portal_width() -> f32 {
    DEFAULT_DOOR_PORTAL_WIDTH
}

/// Sealable door or airlock opening anchored parametrically along a `WallSegment` (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(default)]
pub struct DoorPortal {
    pub id: PersistentId,
    pub kind: DoorPortalKind,
    pub wall_segment_id: PersistentId,
    /// Normalized anchor position along the host `WallSegment` (`0.0..=1.0`).
    #[serde(default = "default_portal_offset_t")]
    pub offset_t: f32,
    #[serde(default = "default_portal_width")]
    pub width: f32,
    pub door_open: bool,
    pub room_a: PersistentId,
    /// Connected adjacent room, or `None` when opening onto vacuum (`Airlock`).
    pub room_b: Option<PersistentId>,
}

impl Default for DoorPortal {
    fn default() -> Self {
        Self {
            id: PersistentId::default(),
            kind: DoorPortalKind::BulkheadDoor,
            wall_segment_id: PersistentId::default(),
            offset_t: 0.5,
            width: DEFAULT_DOOR_PORTAL_WIDTH,
            door_open: false,
            room_a: PersistentId::default(),
            room_b: None,
        }
    }
}

impl DoorPortal {
    /// Returns `true` if this portal is an airlock or vents directly to vacuum (`room_b.is_none()`).
    #[inline]
    pub const fn is_airlock(&self) -> bool {
        matches!(self.kind, DoorPortalKind::Airlock) || self.room_b.is_none()
    }
}

/// Node in the explicit 2D power/data conduit graph (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct ConduitNode {
    pub id: PersistentId,
    pub pos: [f32; 2],
    pub room_id: Option<PersistentId>,
    /// Optional `Submodule` powered or fed by this conduit junction.
    pub submodule_id: Option<PersistentId>,
}

/// Segment connecting two `ConduitNode`s in the explicit 2D power/data conduit graph (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(default)]
pub struct ConduitSegment {
    pub id: PersistentId,
    pub node_a: PersistentId,
    pub node_b: PersistentId,
    pub intact: bool,
}

impl Default for ConduitSegment {
    fn default() -> Self {
        Self {
            id: PersistentId::default(),
            node_a: PersistentId::default(),
            node_b: PersistentId::default(),
            intact: true,
        }
    }
}

/// Localized continuous fire hazard marker inside a `Room` (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct FireNode {
    pub id: PersistentId,
    pub pos: [f32; 2],
    pub radius: f32,
    /// Fire intensity (`0.0..=100.0`).
    pub intensity: f32,
    pub room_id: PersistentId,
}

/// Localized hull or wall puncture venting gases from its enclosing `Room` (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct BreachNode {
    pub id: PersistentId,
    pub pos: [f32; 2],
    /// Anchored wall segment, if punctured through a structural wall.
    pub wall_segment_id: Option<PersistentId>,
    pub severity: f32,
    pub room_id: PersistentId,
}

fn default_scar_level() -> u8 {
    1
}

/// Persistent localized Deep Scar marker (`level: 1..=3`) requiring drydock repair (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(default)]
pub struct ScarNode {
    pub id: PersistentId,
    pub pos: [f32; 2],
    pub radius: f32,
    /// Scar severity tier (`1..=MAX_DEEP_SCAR_LEVEL`, i.e., `1..=3`).
    #[serde(default = "default_scar_level")]
    pub level: u8,
    pub wall_segment_id: Option<PersistentId>,
    pub submodule_id: Option<PersistentId>,
}

impl Default for ScarNode {
    fn default() -> Self {
        Self {
            id: PersistentId::default(),
            pos: [0.0, 0.0],
            radius: 0.0,
            level: 1,
            wall_segment_id: None,
            submodule_id: None,
        }
    }
}

impl ScarNode {
    /// Returns `level` clamped to the valid Deep Scar tier range `1..=MAX_DEEP_SCAR_LEVEL`.
    #[inline]
    pub const fn clamped_level(&self) -> u8 {
        if self.level < 1 {
            1
        } else if self.level > MAX_DEEP_SCAR_LEVEL {
            MAX_DEEP_SCAR_LEVEL
        } else {
            self.level
        }
    }
}

/// Ship-local 2D oriented bounding box (OBB) for continuous submodule footprints and raycasts.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct OrientedBox2D {
    pub center: [f32; 2],
    pub half_extents: [f32; 2],
    /// Counter-clockwise rotation angle in radians around `center`.
    pub rotation_rad: f32,
}

/// Continuous collision footprint for a submodule placed on a `ShipDeckplan` (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub enum DeckplanFootprint {
    /// Full width and height of an oriented bounding box in ship-local units.
    Rect { width: f32, height: f32 },
    /// Radius of a circular collision footprint in ship-local units.
    Circle { radius: f32 },
}

impl Default for DeckplanFootprint {
    fn default() -> Self {
        Self::Rect {
            width: 0.0,
            height: 0.0,
        }
    }
}

impl DeckplanFootprint {
    /// Computes the signed distance from `point` to this footprint's boundary (negative inside,
    /// zero on boundary, positive outside) together with a unit outward normal.
    ///
    /// Returns `None` for non-positive dimensions or non-finite inputs.
    pub fn signed_distance_and_normal(
        self,
        point: [f32; 2],
        center: [f32; 2],
        rotation_deg: f32,
    ) -> Option<(f32, [f32; 2])> {
        if !is_finite_vec2(point) || !is_finite_vec2(center) || !rotation_deg.is_finite() {
            return None;
        }
        let rel_x = f64::from(point[0]) - f64::from(center[0]);
        let rel_y = f64::from(point[1]) - f64::from(center[1]);

        match self {
            Self::Circle { radius } => {
                if !radius.is_finite() || radius <= 0.0 {
                    return None;
                }
                let d = (rel_x * rel_x + rel_y * rel_y).sqrt();
                let normal = if d > GEOM_EPSILON_F64 {
                    [(rel_x / d) as f32, (rel_y / d) as f32]
                } else {
                    [1.0, 0.0]
                };
                Some(((d - f64::from(radius)) as f32, normal))
            }
            Self::Rect { width, height } => {
                if !width.is_finite() || width <= 0.0 || !height.is_finite() || height <= 0.0 {
                    return None;
                }
                let hw = 0.5 * f64::from(width);
                let hh = 0.5 * f64::from(height);
                let rot = f64::from(rotation_deg).to_radians();
                let (sin_r, cos_r) = rot.sin_cos();

                // Transform into box local frame (-rotation_deg).
                let lx = rel_x * cos_r + rel_y * sin_r;
                let ly = -rel_x * sin_r + rel_y * cos_r;

                let qx = lx.abs() - hw;
                let qy = ly.abs() - hh;

                let (sd_local, n_local) = if qx > 0.0 || qy > 0.0 {
                    let ox = qx.max(0.0);
                    let oy = qy.max(0.0);
                    let out_len = (ox * ox + oy * oy).sqrt();
                    let sx = if lx >= 0.0 { 1.0 } else { -1.0 };
                    let sy = if ly >= 0.0 { 1.0 } else { -1.0 };
                    let nx = if out_len > GEOM_EPSILON_F64 {
                        sx * ox / out_len
                    } else {
                        sx
                    };
                    let ny = if out_len > GEOM_EPSILON_F64 {
                        sy * oy / out_len
                    } else {
                        sy
                    };
                    (out_len, [nx, ny])
                } else if qx > qy {
                    // Closer to left/right face.
                    (qx, [if lx >= 0.0 { 1.0 } else { -1.0 }, 0.0])
                } else {
                    // Closer to bottom/top face.
                    (qy, [0.0, if ly >= 0.0 { 1.0 } else { -1.0 }])
                };

                // Rotate outward normal back to ship-local frame (+rotation_deg).
                let nx = n_local[0] * cos_r - n_local[1] * sin_r;
                let ny = n_local[0] * sin_r + n_local[1] * cos_r;
                Some((sd_local as f32, [nx as f32, ny as f32]))
            }
        }
    }

    /// Returns `true` if `point` lies strictly inside or on the boundary of this footprint.
    #[inline]
    pub fn contains_point(self, point: [f32; 2], center: [f32; 2], rotation_deg: f32) -> bool {
        self.signed_distance_and_normal(point, center, rotation_deg)
            .is_some_and(|(sd, _)| sd <= 0.0)
    }
}

/// Runtime ship-local pose, collision footprint, and optional `station_anchor` for a
/// `Submodule` installed on a `ShipDeckplan` (`ADR-013`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct DeckplanSubmodulePose {
    pub ship_id: PersistentId,
    pub pos: [f32; 2],
    pub rotation_deg: f32,
    pub footprint: DeckplanFootprint,
    pub station_anchor: Option<[f32; 2]>,
    pub room_id: Option<PersistentId>,
    pub hardpoint_id: Option<String>,
}

impl Default for DeckplanSubmodulePose {
    fn default() -> Self {
        Self {
            ship_id: PersistentId::default(),
            pos: [0.0, 0.0],
            rotation_deg: 0.0,
            footprint: DeckplanFootprint::default(),
            station_anchor: None,
            room_id: None,
            hardpoint_id: None,
        }
    }
}

/// Active continuous deckplan order for a crew member (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
pub enum DeckplanCrewOrder {
    #[default]
    Idle,
    /// Navigate to a continuous ship-local position `[x, y]`.
    MoveTo { pos: [f32; 2] },
    /// Navigate to and man a submodule's `station_anchor`.
    ManStation(PersistentId),
    /// Navigate within reach of a `FireNode` and extinguish it.
    FightFire(PersistentId),
    /// Navigate within reach of a `BreachNode` and patch/seal it.
    RepairBreach(PersistentId),
    /// Navigate within reach of a severed `ConduitSegment` and repair it.
    RepairConduit(PersistentId),
}

/// Macro navigation status for continuous room-portal crew movement (`ADR-013`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeckplanNavStatus {
    #[default]
    Idle,
    Moving,
    Arrived,
    Working,
    Blocked,
}

fn default_crew_collision_radius() -> f32 {
    DEFAULT_CREW_COLLISION_RADIUS
}

/// Authoritative continuous ship-local pose and navigation state for a `CrewMember`
/// aboard a `ShipDeckplan` (`ADR-013`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct DeckplanCrewLocation {
    pub ship_id: PersistentId,
    /// Ship-local continuous position `[x, y]`.
    pub pos: [f32; 2],
    /// Crew collision radius in ship-local units (`> 0.0`).
    #[serde(default = "default_crew_collision_radius")]
    pub collision_radius: f32,
    /// Cached enclosing `Room` ID (derived deterministically from `pos`).
    pub room_id: Option<PersistentId>,
    /// Remaining macro-route sequence of open `DoorPortal` IDs (next portal at index `0`).
    pub portal_path: Vec<PersistentId>,
    /// Remaining macro-route sequence of destination `Room` IDs corresponding to `portal_path`.
    pub room_path: Vec<PersistentId>,
    /// Active continuous deckplan order.
    pub order: DeckplanCrewOrder,
    /// Current navigation status (`Idle`, `Moving`, `Arrived`, `Working`, `Blocked`).
    pub nav_status: DeckplanNavStatus,
    /// Continuous progress `[0.0, 1.0)` on multi-step repairs such as severed conduits.
    pub work_progress: f32,
}

impl Default for DeckplanCrewLocation {
    fn default() -> Self {
        Self {
            ship_id: PersistentId::default(),
            pos: [0.0, 0.0],
            collision_radius: DEFAULT_CREW_COLLISION_RADIUS,
            room_id: None,
            portal_path: Vec::new(),
            room_path: Vec::new(),
            order: DeckplanCrewOrder::Idle,
            nav_status: DeckplanNavStatus::Idle,
            work_progress: 0.0,
        }
    }
}

/// Ship-local 2D ray defined by origin and direction vector.
///
/// Intersection distances (`t_ray`, `t_enter`, `t_exit`) are measured as Euclidean distances along
/// the normalized `dir` vector.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct Ray2D {
    pub origin: [f32; 2],
    pub dir: [f32; 2],
}

/// Result of a ray-vs-line-segment intersection test.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct SegmentHit {
    /// Distance from `ray.origin` along normalized `ray.dir`.
    pub t_ray: f32,
    /// Normalized parameter `[0.0, 1.0]` along the hit segment `a -> b`.
    pub t_segment: f32,
    /// Ship-local intersection point.
    pub point: [f32; 2],
}

/// Result of a ray-vs-OBB intersection test tagged with the target's `PersistentId`.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct ObbHit {
    pub id: PersistentId,
    /// Entry distance from `ray.origin` along normalized `ray.dir` (`>= 0.0`).
    pub t_enter: f32,
    /// Exit distance from `ray.origin` along normalized `ray.dir` (`>= t_enter`).
    pub t_exit: f32,
    /// Ship-local entry point.
    pub point: [f32; 2],
    /// Unit outward normal at entry (opposes `ray.dir` if the ray originates inside the box).
    pub normal: [f32; 2],
}

#[inline]
pub(crate) fn is_finite_vec2(v: [f32; 2]) -> bool {
    v[0].is_finite() && v[1].is_finite()
}

/// Computes the signed shoelace area of a 2D polygon (`> 0.0` for CCW, `< 0.0` for CW).
///
/// Returns `0.0` for polygons with fewer than 3 vertices or any non-finite coordinate.
pub fn polygon_signed_area(vertices: &[[f32; 2]]) -> f32 {
    if vertices.len() < 3 || vertices.iter().any(|&v| !is_finite_vec2(v)) {
        return 0.0;
    }
    let mut sum = 0.0_f64;
    let len = vertices.len();
    for i in 0..len {
        let a = vertices[i];
        let b = vertices[(i + 1) % len];
        sum += f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1]);
    }
    (0.5 * sum) as f32
}

const GEOM_EPSILON_F32: f32 = 1e-5;
const GEOM_EPSILON_F64: f64 = 1e-9;

/// Returns `true` if `point` lies inside or on the boundary of the simple 2D polygon `vertices`
/// (supports convex and concave polygons).
///
/// Returns `false` for polygons with fewer than 3 vertices or any non-finite input coordinate.
pub fn point_in_polygon(point: [f32; 2], vertices: &[[f32; 2]]) -> bool {
    if !is_finite_vec2(point) || vertices.len() < 3 || vertices.iter().any(|&v| !is_finite_vec2(v))
    {
        return false;
    }

    let len = vertices.len();
    for i in 0..len {
        let a = vertices[i];
        let b = vertices[(i + 1) % len];
        if point_to_segment_distance(point, a, b) <= GEOM_EPSILON_F32 {
            return true;
        }
    }

    let px = f64::from(point[0]);
    let py = f64::from(point[1]);
    let mut inside = false;
    let mut j = len - 1;
    for (i, &vi) in vertices.iter().enumerate() {
        let vj = vertices[j];
        let xi = f64::from(vi[0]);
        let yi = f64::from(vi[1]);
        let xj = f64::from(vj[0]);
        let yj = f64::from(vj[1]);
        let intersects = (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi;
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Projects `point` onto the line segment `a..=b` and returns the closest point on that segment.
///
/// Returns `a` if the segment is degenerate (zero-length) or returns `[f32::NAN, f32::NAN]` if
/// any input coordinate is non-finite.
pub fn closest_point_on_segment(point: [f32; 2], a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    if !is_finite_vec2(point) || !is_finite_vec2(a) || !is_finite_vec2(b) {
        return [f32::NAN, f32::NAN];
    }
    let ax = f64::from(a[0]);
    let ay = f64::from(a[1]);
    let abx = f64::from(b[0]) - ax;
    let aby = f64::from(b[1]) - ay;
    let len_sq = abx * abx + aby * aby;
    let t = if len_sq <= 1e-12 {
        0.0
    } else {
        (((f64::from(point[0]) - ax) * abx + (f64::from(point[1]) - ay) * aby) / len_sq)
            .clamp(0.0, 1.0)
    };
    [(ax + t * abx) as f32, (ay + t * aby) as f32]
}

/// Computes the arithmetic centroid of finite vertices in `vertices` (`[0.0, 0.0]` if none).
pub(crate) fn polygon_centroid(vertices: &[[f32; 2]]) -> [f32; 2] {
    let mut sx = 0.0_f64;
    let mut sy = 0.0_f64;
    let mut count = 0_usize;
    for &v in vertices {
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

/// Computes the minimum Euclidean distance from `point` to the line segment `a..=b`.
///
/// Returns `f32::INFINITY` if any input coordinate is non-finite.
pub fn point_to_segment_distance(point: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let closest = closest_point_on_segment(point, a, b);
    if !is_finite_vec2(closest) {
        return f32::INFINITY;
    }
    let dx = f64::from(point[0]) - f64::from(closest[0]);
    let dy = f64::from(point[1]) - f64::from(closest[1]);
    (dx * dx + dy * dy).sqrt() as f32
}

fn normalize_ray(ray: Ray2D) -> Option<([f64; 2], [f64; 2])> {
    if !is_finite_vec2(ray.origin) || !is_finite_vec2(ray.dir) {
        return None;
    }
    let dx = f64::from(ray.dir[0]);
    let dy = f64::from(ray.dir[1]);
    let len = (dx * dx + dy * dy).sqrt();
    if !len.is_finite() || len <= GEOM_EPSILON_F64 {
        return None;
    }
    Some((
        [f64::from(ray.origin[0]), f64::from(ray.origin[1])],
        [dx / len, dy / len],
    ))
}

/// Intersects `ray` (up to `max_dist`) with line segment `a..=b`.
///
/// Returns `None` for misses, parallel/collinear segments, zero-length segments, zero-direction
/// rays, negative `max_dist`, or non-finite inputs.
pub fn ray_segment_intersect(
    ray: Ray2D,
    max_dist: f32,
    a: [f32; 2],
    b: [f32; 2],
) -> Option<SegmentHit> {
    if !max_dist.is_finite() || max_dist < 0.0 || !is_finite_vec2(a) || !is_finite_vec2(b) {
        return None;
    }
    let (orig, dir) = normalize_ray(ray)?;
    let ax = f64::from(a[0]);
    let ay = f64::from(a[1]);
    let sx = f64::from(b[0]) - ax;
    let sy = f64::from(b[1]) - ay;
    let seg_len = (sx * sx + sy * sy).sqrt();
    if !seg_len.is_finite() || seg_len <= GEOM_EPSILON_F64 {
        return None;
    }

    let denom = dir[0] * sy - dir[1] * sx;
    if denom.abs() <= GEOM_EPSILON_F64 * seg_len {
        return None;
    }
    let qx = ax - orig[0];
    let qy = ay - orig[1];
    let t_ray = (qx * sy - qy * sx) / denom;
    let t_seg = (qx * dir[1] - qy * dir[0]) / denom;
    let max_d = f64::from(max_dist);

    if t_ray < -GEOM_EPSILON_F64
        || t_ray > max_d + GEOM_EPSILON_F64
        || t_seg < -GEOM_EPSILON_F64
        || t_seg > 1.0 + GEOM_EPSILON_F64
    {
        return None;
    }
    let t_ray = t_ray.clamp(0.0, max_d);
    let t_seg = t_seg.clamp(0.0, 1.0);
    Some(SegmentHit {
        t_ray: t_ray as f32,
        t_segment: t_seg as f32,
        point: [
            (orig[0] + dir[0] * t_ray) as f32,
            (orig[1] + dir[1] * t_ray) as f32,
        ],
    })
}

/// Intersects `ray` (up to `max_dist`) with a single oriented bounding box tagged with `id`.
///
/// Returns `None` for misses, non-positive extents, zero-direction rays, negative `max_dist`,
/// or non-finite inputs.
pub fn ray_obb_intersect(
    ray: Ray2D,
    max_dist: f32,
    id: PersistentId,
    obb: OrientedBox2D,
) -> Option<ObbHit> {
    if !max_dist.is_finite()
        || max_dist < 0.0
        || !is_finite_vec2(obb.center)
        || !is_finite_vec2(obb.half_extents)
        || !obb.rotation_rad.is_finite()
        || obb.half_extents[0] <= 0.0
        || obb.half_extents[1] <= 0.0
    {
        return None;
    }
    let (orig, dir) = normalize_ray(ray)?;
    let max_d = f64::from(max_dist);

    let rot = f64::from(obb.rotation_rad);
    let cos_r = rot.cos();
    let sin_r = rot.sin();

    // Transform ray origin & direction into OBB local frame (rotate by -rotation_rad).
    let rel_x = orig[0] - f64::from(obb.center[0]);
    let rel_y = orig[1] - f64::from(obb.center[1]);
    let local_orig = [
        rel_x * cos_r + rel_y * sin_r,
        -rel_x * sin_r + rel_y * cos_r,
    ];
    let local_dir = [
        dir[0] * cos_r + dir[1] * sin_r,
        -dir[0] * sin_r + dir[1] * cos_r,
    ];
    let half = [
        f64::from(obb.half_extents[0]),
        f64::from(obb.half_extents[1]),
    ];

    let mut t_enter = 0.0_f64;
    let mut t_exit = f64::INFINITY;
    let mut normal_local = [0.0_f64; 2];
    let mut started_inside = true;

    for axis in 0..2 {
        if local_dir[axis].abs() <= GEOM_EPSILON_F64 {
            if local_orig[axis] < -half[axis] || local_orig[axis] > half[axis] {
                return None;
            }
        } else {
            let inv_d = 1.0 / local_dir[axis];
            let t1 = (-half[axis] - local_orig[axis]) * inv_d;
            let t2 = (half[axis] - local_orig[axis]) * inv_d;
            let (slab_near, slab_far, n_sign) = if t1 <= t2 {
                (t1, t2, -1.0)
            } else {
                (t2, t1, 1.0)
            };
            if slab_near > t_enter {
                t_enter = slab_near;
                normal_local = [0.0, 0.0];
                normal_local[axis] = n_sign;
                started_inside = false;
            }
            if slab_far < t_exit {
                t_exit = slab_far;
            }
            if t_enter > t_exit {
                return None;
            }
        }
    }

    if !t_exit.is_finite() || t_exit < 0.0 || t_enter > max_d + GEOM_EPSILON_F64 {
        return None;
    }
    let t_enter = t_enter.clamp(0.0, max_d);
    let t_exit = t_exit.max(t_enter);

    let normal = if started_inside {
        [(-dir[0]) as f32, (-dir[1]) as f32]
    } else {
        // Rotate outward normal back into ship-local frame (+rotation_rad).
        [
            (normal_local[0] * cos_r - normal_local[1] * sin_r) as f32,
            (normal_local[0] * sin_r + normal_local[1] * cos_r) as f32,
        ]
    };

    Some(ObbHit {
        id,
        t_enter: t_enter as f32,
        t_exit: t_exit as f32,
        point: [
            (orig[0] + dir[0] * t_enter) as f32,
            (orig[1] + dir[1] * t_enter) as f32,
        ],
        normal,
    })
}

/// Intersects `ray` (up to `max_dist`) against all `(id, obb)` targets and returns hits sorted
/// deterministically by ascending `t_enter`, tie-broken by ascending `PersistentId.0`.
pub fn raycast_obbs(
    ray: Ray2D,
    max_dist: f32,
    targets: &[(PersistentId, OrientedBox2D)],
) -> Vec<ObbHit> {
    let mut hits: Vec<ObbHit> = targets
        .iter()
        .filter_map(|&(id, obb)| ray_obb_intersect(ray, max_dist, id, obb))
        .collect();
    hits.sort_by(|a, b| {
        a.t_enter
            .total_cmp(&b.t_enter)
            .then_with(|| a.id.0.cmp(&b.id.0))
    });
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_approx(actual: f32, expected: f32, eps: f32, label: &str) {
        assert!(
            (actual - expected).abs() <= eps,
            "{label}: expected {expected}, got {actual} (eps {eps})"
        );
    }

    fn assert_ron_and_bincode_round_trip<T>(label: &str, value: &T)
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    {
        let ron_text = ron::to_string(value).unwrap_or_else(|e| panic!("{label} RON encode: {e}"));
        let ron_decoded: T =
            ron::from_str(&ron_text).unwrap_or_else(|e| panic!("{label} RON decode: {e}"));
        assert_eq!(&ron_decoded, value, "{label} RON round-trip mismatch");

        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(value, cfg)
            .unwrap_or_else(|e| panic!("{label} bincode encode: {e}"));
        let (bin_decoded, consumed): (T, usize) = bincode::serde::decode_from_slice(&bytes, cfg)
            .unwrap_or_else(|e| panic!("{label} bincode decode: {e}"));
        assert_eq!(consumed, bytes.len(), "{label} bincode trailing bytes");
        assert_eq!(&bin_decoded, value, "{label} bincode round-trip mismatch");
    }

    #[test]
    fn deckplan_ron_and_bincode_round_trip_and_defaults() {
        let mut gases = HashMap::new();
        gases.insert("oxygen".to_string(), 96.5);
        gases.insert("carbon_dioxide".to_string(), 3.5);

        let deckplan = ShipDeckplan {
            hull_polygon: vec![
                [-128.0, -64.0],
                [128.0, -64.0],
                [160.0, 0.0],
                [128.0, 64.0],
                [-128.0, 64.0],
            ],
            rooms: vec![
                Room {
                    id: PersistentId(10),
                    name: "Bridge".to_string(),
                    kind: RoomKind::Bay,
                    polygon: vec![[0.0, -64.0], [128.0, -64.0], [128.0, 64.0], [0.0, 64.0]],
                    gases,
                    temperature_c: 21.5,
                },
                Room {
                    id: PersistentId(11),
                    name: "Spine Corridor".to_string(),
                    kind: RoomKind::Corridor,
                    polygon: vec![[-128.0, -32.0], [0.0, -32.0], [0.0, 32.0], [-128.0, 32.0]],
                    gases: HashMap::new(),
                    temperature_c: 19.0,
                },
            ],
            walls: vec![
                WallSegment::new(PersistentId(20), [0.0, -64.0], [0.0, 64.0], false),
                WallSegment::new(PersistentId(21), [128.0, -64.0], [128.0, 64.0], true),
            ],
            doors: vec![
                DoorPortal {
                    id: PersistentId(30),
                    kind: DoorPortalKind::BulkheadDoor,
                    wall_segment_id: PersistentId(20),
                    offset_t: 0.5,
                    width: 40.0,
                    door_open: true,
                    room_a: PersistentId(10),
                    room_b: Some(PersistentId(11)),
                },
                DoorPortal {
                    id: PersistentId(31),
                    kind: DoorPortalKind::Airlock,
                    wall_segment_id: PersistentId(21),
                    offset_t: 0.5,
                    width: 44.0,
                    door_open: false,
                    room_a: PersistentId(10),
                    room_b: None,
                },
            ],
            conduit_nodes: vec![
                ConduitNode {
                    id: PersistentId(40),
                    pos: [-64.0, 0.0],
                    room_id: Some(PersistentId(11)),
                    submodule_id: Some(PersistentId(90)),
                },
                ConduitNode {
                    id: PersistentId(41),
                    pos: [64.0, 0.0],
                    room_id: Some(PersistentId(10)),
                    submodule_id: None,
                },
            ],
            conduit_segments: vec![ConduitSegment {
                id: PersistentId(50),
                node_a: PersistentId(40),
                node_b: PersistentId(41),
                intact: false,
            }],
            fire_nodes: vec![FireNode {
                id: PersistentId(60),
                pos: [32.0, 12.0],
                radius: 18.0,
                intensity: 55.0,
                room_id: PersistentId(10),
            }],
            breach_nodes: vec![BreachNode {
                id: PersistentId(70),
                pos: [128.0, -20.0],
                wall_segment_id: Some(PersistentId(21)),
                severity: 0.65,
                room_id: PersistentId(10),
            }],
            scar_nodes: vec![ScarNode {
                id: PersistentId(80),
                pos: [120.0, -18.0],
                radius: 22.0,
                level: 2,
                wall_segment_id: Some(PersistentId(21)),
                submodule_id: Some(PersistentId(91)),
            }],
        };

        assert_ron_and_bincode_round_trip("ShipDeckplan", &deckplan);
        assert_ron_and_bincode_round_trip(
            "OrientedBox2D",
            &OrientedBox2D {
                center: [12.0, -8.0],
                half_extents: [24.0, 16.0],
                rotation_rad: 0.75,
            },
        );
        assert_ron_and_bincode_round_trip(
            "Ray2D",
            &Ray2D {
                origin: [-10.0, 5.0],
                dir: [1.0, 0.0],
            },
        );

        // Verify safe defaults on minimal structs.
        assert!(ConduitSegment::default().intact);
        assert_eq!(ScarNode::default().level, 1);
        assert_eq!(
            ScarNode {
                level: 0,
                ..Default::default()
            }
            .clamped_level(),
            1
        );
        assert_eq!(
            ScarNode {
                level: 9,
                ..Default::default()
            }
            .clamped_level(),
            3
        );
        assert_approx(
            Room::default().temperature_c,
            DEFAULT_ROOM_TEMPERATURE_C,
            1e-6,
            "default temp",
        );
        assert!(deckplan.doors[1].is_airlock());
        assert!(!deckplan.doors[0].is_airlock());
        assert_approx(deckplan.walls[0].length(), 128.0, 1e-4, "wall length");
        assert_eq!(deckplan.walls[0].point_at(0.5), [0.0, 0.0]);
        assert_eq!(deckplan.walls[0].point_at(f32::NAN), [0.0, -64.0]);

        // Verify exterior vs interior wall defaults and gas clamping helpers.
        assert_approx(
            deckplan.walls[1].max_integrity,
            DEFAULT_EXTERIOR_WALL_INTEGRITY,
            1e-6,
            "exterior integrity",
        );
        assert_approx(
            deckplan.walls[0].max_integrity,
            DEFAULT_INTERIOR_WALL_INTEGRITY,
            1e-6,
            "interior integrity",
        );
        let mut gas_room = Room::default();
        gas_room.set_gas_pct("oxygen", 140.0);
        assert_approx(gas_room.gas_pct("oxygen"), 100.0, 1e-6, "gas clamp high");
        gas_room.set_gas_pct("nitrogen", f32::NAN);
        assert_eq!(gas_room.gas_pct("nitrogen"), 0.0);
        assert!(!gas_room.gases.contains_key("nitrogen"));
        gas_room.set_gas_pct("oxygen", 0.0);
        assert!(!gas_room.gases.contains_key("oxygen"));
    }

    #[test]
    fn polygon_signed_area_ccw_cw_and_degenerate() {
        let ccw_square = [[0.0, 0.0], [64.0, 0.0], [64.0, 64.0], [0.0, 64.0]];
        assert_approx(polygon_signed_area(&ccw_square), 4096.0, 1e-3, "CCW square");

        let cw_square = [[0.0, 0.0], [0.0, 64.0], [64.0, 64.0], [64.0, 0.0]];
        assert_approx(polygon_signed_area(&cw_square), -4096.0, 1e-3, "CW square");

        // Concave L-shape: 128x128 minus 64x64 top-right quadrant = 12288.0.
        let ccw_l = [
            [0.0, 0.0],
            [128.0, 0.0],
            [128.0, 64.0],
            [64.0, 64.0],
            [64.0, 128.0],
            [0.0, 128.0],
        ];
        assert_approx(polygon_signed_area(&ccw_l), 12288.0, 1e-3, "CCW L-shape");

        let room = Room {
            polygon: cw_square.to_vec(),
            ..Default::default()
        };
        assert_approx(room.area(), 4096.0, 1e-3, "Room::area abs");

        // Degenerate inputs.
        assert_eq!(polygon_signed_area(&[]), 0.0);
        assert_eq!(polygon_signed_area(&[[0.0, 0.0], [10.0, 0.0]]), 0.0);
        assert_eq!(
            polygon_signed_area(&[[0.0, 0.0], [10.0, 10.0], [20.0, 20.0]]),
            0.0
        );
        assert_eq!(
            polygon_signed_area(&[[0.0, 0.0], [f32::NAN, 0.0], [10.0, 10.0]]),
            0.0
        );
        assert_eq!(
            polygon_signed_area(&[[0.0, 0.0], [f32::INFINITY, 0.0], [10.0, 10.0]]),
            0.0
        );
    }

    #[test]
    fn point_to_segment_distance_projection_endpoints_and_degenerate() {
        let a = [0.0, 0.0];
        let b = [100.0, 0.0];

        assert_approx(
            point_to_segment_distance([40.0, 30.0], a, b),
            30.0,
            1e-4,
            "perp projection",
        );
        assert_approx(
            point_to_segment_distance([40.0, 0.0], a, b),
            0.0,
            1e-4,
            "on segment",
        );
        assert_approx(
            point_to_segment_distance([-3.0, 4.0], a, b),
            5.0,
            1e-4,
            "before a",
        );
        assert_approx(
            point_to_segment_distance([103.0, -4.0], a, b),
            5.0,
            1e-4,
            "past b",
        );

        // Diagonal segment.
        assert_approx(
            point_to_segment_distance([0.0, 10.0], [0.0, 0.0], [10.0, 10.0]),
            5.0 * std::f32::consts::SQRT_2,
            1e-4,
            "diagonal midpoint",
        );

        // Zero-length segment.
        assert_approx(
            point_to_segment_distance([3.0, 4.0], [0.0, 0.0], [0.0, 0.0]),
            5.0,
            1e-4,
            "zero-length segment",
        );

        // Non-finite inputs return +inf without panicking.
        assert!(point_to_segment_distance([f32::NAN, 0.0], a, b).is_infinite());
        assert!(point_to_segment_distance([0.0, 0.0], [f32::INFINITY, 0.0], b).is_infinite());
        assert!(point_to_segment_distance([0.0, 0.0], a, [0.0, f32::NEG_INFINITY]).is_infinite());
    }

    #[test]
    fn point_in_polygon_convex_concave_boundary_and_degenerate() {
        // Concave U-shaped bay opening toward +Y.
        let u_bay = [
            [0.0, 0.0],
            [120.0, 0.0],
            [120.0, 100.0],
            [80.0, 100.0],
            [80.0, 40.0],
            [40.0, 40.0],
            [40.0, 100.0],
            [0.0, 100.0],
        ];
        // Inside left arm, right arm, and bottom crossbar.
        assert!(point_in_polygon([20.0, 80.0], &u_bay));
        assert!(point_in_polygon([100.0, 80.0], &u_bay));
        assert!(point_in_polygon([60.0, 20.0], &u_bay));
        // Inside the concave notch (must be OUTSIDE).
        assert!(!point_in_polygon([60.0, 70.0], &u_bay));
        // Ray aligned horizontally with concave interior edge y = 40.0 and top edge y = 100.0.
        assert!(
            point_in_polygon([60.0, 40.0], &u_bay),
            "on horizontal notch edge"
        );
        assert!(!point_in_polygon([60.0, 100.0], &u_bay), "across top gap");
        assert!(
            !point_in_polygon([-10.0, 100.0], &u_bay),
            "left of top vertex"
        );
        // Exterior point far outside.
        assert!(!point_in_polygon([200.0, 50.0], &u_bay));
        // Boundary edge & vertex.
        assert!(point_in_polygon([0.0, 50.0], &u_bay));
        assert!(point_in_polygon([80.0, 40.0], &u_bay));

        let room = Room {
            polygon: u_bay.to_vec(),
            ..Default::default()
        };
        assert!(room.contains_point([20.0, 20.0]));
        assert!(!room.contains_point([60.0, 80.0]));

        // Degenerate inputs.
        assert!(!point_in_polygon([0.0, 0.0], &[]));
        assert!(!point_in_polygon([5.0, 0.0], &[[0.0, 0.0], [10.0, 0.0]]));
        assert!(!point_in_polygon([f32::NAN, 20.0], &u_bay));
        assert!(!point_in_polygon(
            [5.0, 5.0],
            &[[0.0, 0.0], [f32::INFINITY, 0.0], [10.0, 10.0]]
        ));
        // Collinear triangle should not trap interior points off the segment.
        assert!(!point_in_polygon(
            [5.0, 1.0],
            &[[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]]
        ));
    }

    #[test]
    fn ray_segment_intersect_hits_misses_and_degenerate() {
        // Perpendicular hit with unnormalized direction vector (distance still normalized).
        let ray = Ray2D {
            origin: [0.0, 0.0],
            dir: [5.0, 0.0],
        };
        let hit = ray_segment_intersect(ray, 100.0, [40.0, -20.0], [40.0, 20.0])
            .expect("should hit vertical wall");
        assert_approx(hit.t_ray, 40.0, 1e-4, "t_ray normalized");
        assert_approx(hit.t_segment, 0.5, 1e-4, "t_segment midpoint");
        assert_approx(hit.point[0], 40.0, 1e-4, "hit x");
        assert_approx(hit.point[1], 0.0, 1e-4, "hit y");

        // Endpoint hit on segment start (t_segment == 0.0) and origin on segment (t_ray == 0.0).
        let end_hit = ray_segment_intersect(ray, 100.0, [40.0, 0.0], [40.0, 20.0])
            .expect("should hit endpoint");
        assert_approx(end_hit.t_segment, 0.0, 1e-4, "t_segment start");

        let origin_hit = ray_segment_intersect(ray, 10.0, [0.0, -5.0], [0.0, 5.0])
            .expect("should hit at origin");
        assert_approx(origin_hit.t_ray, 0.0, 1e-4, "t_ray origin");

        // Out of range, behind ray, and miss off segment end.
        assert!(ray_segment_intersect(ray, 39.0, [40.0, -20.0], [40.0, 20.0]).is_none());
        assert!(ray_segment_intersect(ray, 100.0, [-10.0, -20.0], [-10.0, 20.0]).is_none());
        assert!(ray_segment_intersect(ray, 100.0, [40.0, 5.0], [40.0, 20.0]).is_none());

        // Parallel & collinear segments return None cleanly.
        assert!(ray_segment_intersect(ray, 100.0, [10.0, 5.0], [50.0, 5.0]).is_none());
        assert!(ray_segment_intersect(ray, 100.0, [10.0, 0.0], [50.0, 0.0]).is_none());

        // Zero-direction ray, zero-length segment, negative max_dist, NaN/Inf.
        assert!(
            ray_segment_intersect(
                Ray2D {
                    origin: [0.0, 0.0],
                    dir: [0.0, 0.0],
                },
                100.0,
                [10.0, -10.0],
                [10.0, 10.0],
            )
            .is_none()
        );
        assert!(ray_segment_intersect(ray, 100.0, [10.0, 0.0], [10.0, 0.0]).is_none());
        assert!(ray_segment_intersect(ray, -1.0, [10.0, -10.0], [10.0, 10.0]).is_none());
        assert!(
            ray_segment_intersect(
                Ray2D {
                    origin: [f32::NAN, 0.0],
                    dir: [1.0, 0.0],
                },
                100.0,
                [10.0, -10.0],
                [10.0, 10.0],
            )
            .is_none()
        );
        assert!(ray_segment_intersect(ray, f32::NAN, [10.0, -10.0], [10.0, 10.0]).is_none());
        assert!(ray_segment_intersect(ray, 100.0, [f32::INFINITY, 0.0], [10.0, 10.0]).is_none());
    }

    #[test]
    fn ray_obb_intersect_rotated_inside_and_sorted_tie_break() {
        let ray = Ray2D {
            origin: [0.0, 0.0],
            dir: [2.0, 0.0],
        };

        // Axis-aligned OBB hit.
        let box_a = OrientedBox2D {
            center: [50.0, 0.0],
            half_extents: [10.0, 15.0],
            rotation_rad: 0.0,
        };
        let hit = ray_obb_intersect(ray, 100.0, PersistentId(7), box_a).expect("should hit AABB");
        assert_eq!(hit.id, PersistentId(7));
        assert_approx(hit.t_enter, 40.0, 1e-4, "AABB t_enter");
        assert_approx(hit.t_exit, 60.0, 1e-4, "AABB t_exit");
        assert_approx(hit.point[0], 40.0, 1e-4, "AABB hit x");
        assert_approx(hit.point[1], 0.0, 1e-4, "AABB hit y");
        assert_approx(hit.normal[0], -1.0, 1e-4, "AABB normal x");
        assert_approx(hit.normal[1], 0.0, 1e-4, "AABB normal y");

        // 45-degree rotated square centered at (50, 0) with half_extents (10, 10):
        // nearest diamond vertex sits at x = 50 - 10 * sqrt(2).
        let box_rot = OrientedBox2D {
            center: [50.0, 0.0],
            half_extents: [10.0, 10.0],
            rotation_rad: std::f32::consts::FRAC_PI_4,
        };
        let expected_enter = 50.0 - 10.0 * std::f32::consts::SQRT_2;
        let expected_exit = 50.0 + 10.0 * std::f32::consts::SQRT_2;
        let rot_hit = ray_obb_intersect(ray, 100.0, PersistentId(9), box_rot)
            .expect("should hit rotated OBB");
        assert_approx(rot_hit.t_enter, expected_enter, 1e-3, "rotated t_enter");
        assert_approx(rot_hit.t_exit, expected_exit, 1e-3, "rotated t_exit");

        // Hit flat side of a 45-degree rotated box (ray shifted up to y = 5.0 hits upper-left face).
        let side_ray = Ray2D {
            origin: [0.0, 5.0],
            dir: [1.0, 0.0],
        };
        let side_hit =
            ray_obb_intersect(side_ray, 100.0, PersistentId(10), box_rot).expect("hits flat face");
        let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
        assert_approx(side_hit.normal[0], -inv_sqrt2, 1e-4, "flat face normal x");
        assert_approx(side_hit.normal[1], inv_sqrt2, 1e-4, "flat face normal y");

        // Ray originating inside OBB reports t_enter == 0.0 and opposes ray dir.
        let inside_box = OrientedBox2D {
            center: [0.0, 0.0],
            half_extents: [10.0, 10.0],
            rotation_rad: 0.0,
        };
        let inside_hit =
            ray_obb_intersect(ray, 5.0, PersistentId(1), inside_box).expect("origin inside hits");
        assert_approx(inside_hit.t_enter, 0.0, 1e-4, "inside t_enter");
        assert_approx(inside_hit.t_exit, 10.0, 1e-4, "inside t_exit");
        assert_eq!(inside_hit.point, [0.0, 0.0]);
        assert_approx(inside_hit.normal[0], -1.0, 1e-4, "inside normal x");

        // Hit past max_dist or behind ray returns None.
        assert!(ray_obb_intersect(ray, 39.0, PersistentId(7), box_a).is_none());
        let behind = OrientedBox2D {
            center: [-50.0, 0.0],
            half_extents: [10.0, 10.0],
            rotation_rad: 0.0,
        };
        assert!(ray_obb_intersect(ray, 100.0, PersistentId(2), behind).is_none());

        // Degenerate inputs.
        assert!(
            ray_obb_intersect(
                Ray2D {
                    origin: [0.0, 0.0],
                    dir: [0.0, 0.0],
                },
                100.0,
                PersistentId(3),
                box_a,
            )
            .is_none()
        );
        assert!(
            ray_obb_intersect(
                ray,
                100.0,
                PersistentId(4),
                OrientedBox2D {
                    center: [50.0, 0.0],
                    half_extents: [0.0, 10.0],
                    rotation_rad: 0.0,
                },
            )
            .is_none()
        );
        assert!(
            ray_obb_intersect(
                ray,
                100.0,
                PersistentId(5),
                OrientedBox2D {
                    center: [50.0, 0.0],
                    half_extents: [10.0, 10.0],
                    rotation_rad: f32::NAN,
                },
            )
            .is_none()
        );
        assert!(ray_obb_intersect(ray, -5.0, PersistentId(6), box_a).is_none());

        // Deterministic sorting by t_enter with tie-breaking by ascending PersistentId.0.
        let far = OrientedBox2D {
            center: [80.0, 0.0],
            half_extents: [5.0, 10.0],
            rotation_rad: 0.0,
        };
        let tie_high = OrientedBox2D {
            center: [30.0, 0.0],
            half_extents: [10.0, 10.0],
            rotation_rad: 0.0,
        };
        let tie_low = OrientedBox2D {
            center: [30.0, 2.0],
            half_extents: [10.0, 10.0],
            rotation_rad: 0.0,
        };
        let miss = OrientedBox2D {
            center: [30.0, 50.0],
            half_extents: [5.0, 5.0],
            rotation_rad: 0.0,
        };

        let hits = raycast_obbs(
            ray,
            100.0,
            &[
                (PersistentId(99), far),
                (PersistentId(42), tie_high),
                (PersistentId(12), tie_low),
                (PersistentId(5), miss),
            ],
        );
        let ids: Vec<u64> = hits.iter().map(|h| h.id.0).collect();
        assert_eq!(ids, vec![12, 42, 99], "sorted by t_enter then PersistentId");
        assert_approx(hits[0].t_enter, 20.0, 1e-4, "tie_low t_enter");
        assert_approx(hits[1].t_enter, 20.0, 1e-4, "tie_high t_enter");
        assert_approx(hits[2].t_enter, 75.0, 1e-4, "far t_enter");
    }

    #[test]
    fn sever_and_repair_conduit_segment_are_idempotent_and_safe_for_missing_ids() {
        let mut deckplan = ShipDeckplan {
            conduit_segments: vec![
                ConduitSegment {
                    id: PersistentId(50),
                    node_a: PersistentId(1),
                    node_b: PersistentId(2),
                    intact: true,
                },
                ConduitSegment {
                    id: PersistentId(51),
                    node_a: PersistentId(2),
                    node_b: PersistentId(3),
                    intact: false,
                },
            ],
            ..Default::default()
        };

        // Missing ID returns false without mutating existing segments.
        assert!(!deckplan.sever_conduit_segment(PersistentId(999)));
        assert!(!deckplan.repair_conduit_segment(PersistentId(999)));
        assert!(deckplan.conduit_segments[0].intact);
        assert!(!deckplan.conduit_segments[1].intact);

        // Severing an intact segment flips it and returns true; repeating returns false.
        assert!(deckplan.sever_conduit_segment(PersistentId(50)));
        assert!(!deckplan.conduit_segments[0].intact);
        assert!(!deckplan.sever_conduit_segment(PersistentId(50)));

        // Repairing a severed segment flips it and returns true; repeating returns false.
        assert!(deckplan.repair_conduit_segment(PersistentId(51)));
        assert!(deckplan.conduit_segments[1].intact);
        assert!(!deckplan.repair_conduit_segment(PersistentId(51)));

        // Generic setter mirrors both transitions.
        assert!(deckplan.set_conduit_segment_intact(PersistentId(51), false));
        assert!(!deckplan.conduit_segments[1].intact);
        assert!(!deckplan.set_conduit_segment_intact(PersistentId(51), false));
        assert!(deckplan.set_conduit_segment_intact(PersistentId(50), true));
        assert!(deckplan.conduit_segments[0].intact);
    }
}
