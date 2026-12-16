//! Core ECS components for Project Horizon.
//!
//! Authoritative simulation state lives in pure `serde`-serializable components
//! decoupled from rendering and UI.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 2D integer grid coordinate using fixed-width `u16` for cross-platform serialization.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GridPos(pub u16, pub u16);

impl GridPos {
    pub const fn x(self) -> u16 {
        self.0
    }

    pub const fn y(self) -> u16 {
        self.1
    }
}

/// 2D integer grid dimensions using fixed-width `u16`.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GridSize {
    pub width: u16,
    pub height: u16,
}

/// Corporate vessel hull classifications (ADR-003).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HullClass {
    LightCourier,
    MediumFreighter,
    Gunship,
    HeavyCruiser,
}

/// Functional categories for ship submodules (ADR-003).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubmoduleCategory {
    Reactor,
    LifeSupport,
    Medbay,
    Thruster,
    Shield,
    Weapon,
    CargoBay,
    BusAdapter,
    JumpDrive,
}

/// Exterior hardpoint mount classifications on a hull frame.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HardpointSlotType {
    SmallWeapon,
    MediumWeapon,
    MainThruster,
    UtilityPod,
}

/// Unique persistent ID used across save files instead of ephemeral Bevy `Entity` IDs.
#[derive(Component, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PersistentId(pub u64);

/// Interior tile grid for a ship entity.
#[derive(Component, Serialize, Deserialize, Debug, Clone)]
pub struct ShipInteriorGrid {
    pub width: u16,
    pub height: u16,
    pub tiles: Vec<ShipTile>,
}

impl ShipInteriorGrid {
    /// Converts `(x, y)` coordinates into a flat `tiles` index, returning `None` if out of bounds.
    pub fn index(&self, x: u16, y: u16) -> Option<usize> {
        if x < self.width && y < self.height {
            Some(usize::from(y) * usize::from(self.width) + usize::from(x))
        } else {
            None
        }
    }

    /// Returns a shared reference to the tile at `(x, y)`, or `None` if out of bounds.
    pub fn get(&self, x: u16, y: u16) -> Option<&ShipTile> {
        self.index(x, y).and_then(|idx| self.tiles.get(idx))
    }

    /// Returns a mutable reference to the tile at `(x, y)`, or `None` if out of bounds.
    pub fn get_mut(&mut self, x: u16, y: u16) -> Option<&mut ShipTile> {
        self.index(x, y).and_then(|idx| self.tiles.get_mut(idx))
    }
}

/// Hardpoint mount instance attached to a spawned ship hull.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct HardpointMount {
    pub id: String,
    pub slot_type: HardpointSlotType,
    pub grid_pos: GridPos,
}

/// Authoritative hull metadata component for a spawned ship entity.
#[derive(Component, Serialize, Deserialize, Debug, Clone)]
pub struct ShipHull {
    pub hull_id: String,
    pub display_name: String,
    pub manufacturer_id: String,
    pub hull_class: HullClass,
    pub base_hull_hp: f32,
    pub current_hull_hp: f32,
    pub mass_tons: f32,
    pub hardpoints: Vec<HardpointMount>,
}

fn default_submodule_health() -> f32 {
    100.0
}

/// Authoritative installed submodule entity linked to a ship via `PersistentId`.
#[derive(Component, Serialize, Deserialize, Debug, Clone)]
pub struct Submodule {
    pub def_id: String,
    pub display_name: String,
    pub manufacturer_id: String,
    pub category: SubmoduleCategory,
    pub ship_id: PersistentId,
    pub grid_pos: GridPos,
    pub footprint: GridSize,
    pub power_output_mw: f32,
    pub power_draw_mw: f32,
    #[serde(default)]
    pub gas_generation: HashMap<String, f32>,
    #[serde(default)]
    pub gas_scrubbing: HashMap<String, f32>,
    pub active: bool,
    #[serde(default = "default_submodule_health")]
    pub health: f32,
}

/// Structural category of a single ship interior tile.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileKind {
    HullWall,
    Floor,
    Corridor,
    BulkheadDoor,
    Airlock,
    Hardpoint,
}

impl TileKind {
    /// Parses a single ASCII layout legend character into a `TileKind`.
    pub fn from_layout_char(ch: char) -> Option<Self> {
        match ch {
            '#' => Some(Self::HullWall),
            '.' => Some(Self::Floor),
            '=' => Some(Self::Corridor),
            '+' => Some(Self::BulkheadDoor),
            'A' => Some(Self::Airlock),
            'H' => Some(Self::Hardpoint),
            _ => None,
        }
    }

    /// Returns `true` if this tile kind carries a physical power conduit slot.
    #[inline]
    pub const fn supports_conduit(self) -> bool {
        matches!(
            self,
            Self::Floor | Self::Corridor | Self::BulkheadDoor | Self::Hardpoint
        )
    }
}

/// Per-tile physical, atmospheric, power, and persistent scar state.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ShipTile {
    pub kind: TileKind,
    #[serde(default)]
    pub door_open: bool,
    #[serde(default)]
    pub gases: HashMap<String, f32>,
    pub fire_intensity: f32,
    pub power_connected: bool,
    pub conduit_intact: bool,
    pub breach_severity: f32,
    pub deep_scar_level: u8,
    pub submodule_id: Option<PersistentId>,
}

impl ShipTile {
    /// Returns the concentration `[0.0, 100.0]` of `gas_id` on this tile (`0.0` if absent or non-finite).
    pub fn gas_pct(&self, gas_id: &str) -> f32 {
        self.gases
            .get(gas_id)
            .copied()
            .filter(|v| v.is_finite())
            .map_or(0.0, |v| v.clamp(0.0, 100.0))
    }

    /// Sets the concentration `[0.0, 100.0]` of `gas_id` on this tile (removing `<= 0.0` entries).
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

/// Functional ship department for command hierarchy and stances.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Department {
    Helm,
    Engineering,
    Gunnery,
    Medbay,
    Logistics,
}

/// Rank within the crew succession pipeline.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrewRank {
    Junior,
    Specialist,
    SeniorOfficer,
}

/// Core crew skill categories.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkillType {
    Piloting,
    Engineering,
    Gunnery,
    Medicine,
    Logistics,
}

/// Active individual or departmental order for a crew member.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub enum CrewOrder {
    #[default]
    FollowDepartmentStance,
    MoveToTile {
        x: u16,
        y: u16,
    },
    RepairTile {
        x: u16,
        y: u16,
    },
    FightFire {
        x: u16,
        y: u16,
    },
    TreatPatient(PersistentId),
}

/// Physical exertion level of a crew member, scaling local O2 consumption.
#[derive(Component, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CrewExertion {
    #[default]
    Idle,
    Moving,
    Working,
    FightingFire,
}

/// Authoritative grid placement and path state of a `CrewMember` aboard a ship.
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CrewLocation {
    pub ship_id: PersistentId,
    pub tile: GridPos,
    /// Continuous movement progress `[0.0, 1.0)` toward the next waypoint tile.
    #[serde(default)]
    pub move_progress: f32,
    /// Remaining tile waypoints (next immediate step at index `0`).
    #[serde(default)]
    pub path: Vec<GridPos>,
    /// Continuous progress `[0.0, 1.0)` on multi-step tile repairs such as severed conduits.
    #[serde(default)]
    pub work_progress: f32,
}

/// Default baseline maximum health for a crew member before species/trait scaling.
pub const BASE_CREW_MAX_HEALTH: f32 = 100.0;

/// Minimum bound for positive multiplicative crew stat modifiers (speed, work, firefighting, max health).
pub const MIN_CREW_POSITIVE_MULT: f32 = 0.05;

/// Minimum bound for non-negative multiplicative crew stat modifiers (gas consumption, hazard damage).
pub const MIN_CREW_NONNEG_MULT: f32 = 0.0;

/// Maximum bound for multiplicative crew stat modifiers.
pub const MAX_CREW_STAT_MULT: f32 = 10.0;

fn default_one_f32() -> f32 {
    1.0
}

/// Phase 1 multiplicative crew stat modifiers (`species baseline × active trait multipliers`, ADR-005).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(default)]
pub struct CrewStatModifiers {
    #[serde(default = "default_one_f32")]
    pub move_speed_mult: f32,
    #[serde(default = "default_one_f32")]
    pub gas_consumption_mult: f32,
    #[serde(default = "default_one_f32")]
    pub work_rate_mult: f32,
    #[serde(default = "default_one_f32")]
    pub firefighting_rate_mult: f32,
    #[serde(default = "default_one_f32")]
    pub hazard_damage_mult: f32,
    #[serde(default = "default_one_f32")]
    pub max_health_mult: f32,
}

impl Default for CrewStatModifiers {
    fn default() -> Self {
        Self {
            move_speed_mult: 1.0,
            gas_consumption_mult: 1.0,
            work_rate_mult: 1.0,
            firefighting_rate_mult: 1.0,
            hazard_damage_mult: 1.0,
            max_health_mult: 1.0,
        }
    }
}

impl CrewStatModifiers {
    /// Clamps every modifier field to safe, finite Phase 1 bounds.
    pub fn clamped(self) -> Self {
        let clamp_field = |val: f32, min: f32| {
            if val.is_finite() {
                val.clamp(min, MAX_CREW_STAT_MULT)
            } else {
                1.0
            }
        };
        Self {
            move_speed_mult: clamp_field(self.move_speed_mult, MIN_CREW_POSITIVE_MULT),
            gas_consumption_mult: clamp_field(self.gas_consumption_mult, MIN_CREW_NONNEG_MULT),
            work_rate_mult: clamp_field(self.work_rate_mult, MIN_CREW_POSITIVE_MULT),
            firefighting_rate_mult: clamp_field(
                self.firefighting_rate_mult,
                MIN_CREW_POSITIVE_MULT,
            ),
            hazard_damage_mult: clamp_field(self.hazard_damage_mult, MIN_CREW_NONNEG_MULT),
            max_health_mult: clamp_field(self.max_health_mult, MIN_CREW_POSITIVE_MULT),
        }
    }
}

fn default_human_species() -> String {
    "human".to_string()
}

fn default_crew_max_health() -> f32 {
    BASE_CREW_MAX_HEALTH
}

/// Crew member RPG & chain-of-command component.
#[derive(Component, Serialize, Deserialize, Debug, Clone)]
pub struct CrewMember {
    pub name: String,
    #[serde(default = "default_human_species")]
    pub species_id: String,
    pub department: Department,
    pub rank: CrewRank,
    pub mentor_id: Option<PersistentId>,
    pub skills: HashMap<SkillType, f32>,
    pub traits: Vec<String>,
    pub health: f32,
    #[serde(default = "default_crew_max_health")]
    pub max_health: f32,
    pub morale: f32,
    pub fatigue: f32,
    pub current_order: CrewOrder,
}

/// Station market state for emergent supply/demand simulation.
#[derive(Component, Serialize, Deserialize, Debug, Clone)]
pub struct MarketNode {
    pub station_name: String,
    pub faction_id: String,
    pub system_id: String,
    pub inventories: HashMap<String, CommodityStock>,
}

/// Individual commodity stockpile and elasticity parameters at a station.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CommodityStock {
    pub current_units: f32,
    pub target_equilibrium: f32,
    pub production_per_day: f32,
    pub consumption_per_day: f32,
    pub base_price: f32,
}
