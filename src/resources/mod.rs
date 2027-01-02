//! Authoritative simulation resources for Project Horizon.

pub mod catalog;
pub mod deckplan_catalog;
pub mod settings;

pub use crate::components::{
    AllowedMountKind, CrewStatModifiers, DamageProfile, DroneBehavior, HullClass, MountKind,
    ShieldSpec, SubmoduleCategory, ThrusterSpec, WeaponRole, WeaponSpec,
};
pub use catalog::{
    BrandSynergy, BreathableGasSpec, CrewRecommendation, DataLoadError, DataRegistry, DroneDef,
    DroneWeaponDef, FactoryLoadoutEntry, FlightControlConfig, GasByproductSpec, GasDef,
    HardpointDef, HullDef, ManufacturerDef, NonMatchingPenalty, SpeciesDef, SubmoduleDef,
    TileSetPaths, ToxicGasSpec, validate_asset_path, validate_flight_control_config,
};
pub use deckplan_catalog::{
    DeckplanHardpointDef, DeckplanSubmoduleDef, FootprintShapeDef, ShipDeckplanDef,
    validate_deckplan,
};
pub use settings::{
    CursorMode, DisplayMode, PlayerSettings, SETTINGS_APP_DIR, SETTINGS_FILE_NAME,
    default_cursor_mode_for_env, is_wsl_environment, load_player_settings,
    load_player_settings_from_path, resolve_settings_path, save_player_settings,
    save_player_settings_to_path, settings_path_from_env,
};

use crate::components::PersistentId;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Monotonic generator for `PersistentId` values across ships, submodules, and crew.
#[derive(Resource, Serialize, Deserialize, Debug, Clone)]
pub struct PersistentIdGenerator {
    pub next_id: u64,
}

impl Default for PersistentIdGenerator {
    fn default() -> Self {
        Self { next_id: 1 }
    }
}

impl PersistentIdGenerator {
    /// Allocates the next unique `PersistentId`.
    pub fn allocate(&mut self) -> PersistentId {
        let id = PersistentId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }
}

/// Authoritative simulation clock supporting tactical pause and 1x/4x/16x time compression.
#[derive(Resource, Serialize, Deserialize, Debug, Clone)]
pub struct SimClock {
    pub paused: bool,
    pub speed_multiplier: u8,
    pub total_elapsed_seconds: f64,
}

impl Default for SimClock {
    fn default() -> Self {
        Self {
            paused: false,
            speed_multiplier: 1,
            total_elapsed_seconds: 0.0,
        }
    }
}

impl SimClock {
    /// Returns the effective simulation scale (`0.0` when paused).
    pub fn effective_scale(&self) -> f64 {
        if self.paused {
            0.0
        } else {
            f64::from(self.speed_multiplier)
        }
    }
}

/// Cross-system event carried by physical NPC courier traffic across Jump Gates.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum GalaxyEventPayload {
    PriceShock {
        station_id: String,
        commodity_id: String,
        multiplier: f32,
    },
    BountyUpdate {
        target_id: String,
        amount: i64,
    },
    FactionRepChange {
        faction_id: String,
        delta: i32,
    },
}

/// Delayed cross-system information packet.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CourierPacket {
    pub origin_system: String,
    pub destination_system: String,
    pub payload: GalaxyEventPayload,
    pub arrival_timestamp: f64,
}
