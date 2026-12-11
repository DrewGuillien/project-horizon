//! Core ECS components for Project Horizon.
//!
//! Authoritative simulation state lives in pure `serde`-serializable components
//! decoupled from rendering and UI.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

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

/// Structural category of a single ship interior tile.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileKind {
    HullWall,
    Floor,
    Corridor,
    Airlock,
    Hardpoint,
}

/// Per-tile physical, atmospheric, power, and persistent scar state.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ShipTile {
    pub kind: TileKind,
    pub oxygen_pct: f32,
    pub fire_intensity: f32,
    pub power_connected: bool,
    pub conduit_intact: bool,
    pub breach_severity: f32,
    pub deep_scar_level: u8,
    pub submodule_id: Option<PersistentId>,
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
    MoveToTile { x: u16, y: u16 },
    RepairTile { x: u16, y: u16 },
    FightFire { x: u16, y: u16 },
    TreatPatient(PersistentId),
}

/// Crew member RPG & chain-of-command component.
#[derive(Component, Serialize, Deserialize, Debug, Clone)]
pub struct CrewMember {
    pub name: String,
    pub department: Department,
    pub rank: CrewRank,
    pub mentor_id: Option<PersistentId>,
    pub skills: HashMap<SkillType, f32>,
    pub traits: Vec<String>,
    pub health: f32,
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
