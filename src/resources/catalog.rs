//! RON catalog definitions, cross-reference validation, and asset path enforcement.

use crate::components::{
    AllowedMountKind, CrewStatModifiers, DamageProfile, DroneBehavior, GridPos, GridSize,
    HardpointSlotType, HullClass, MAX_CREW_STAT_MULT, MIN_CREW_NONNEG_MULT, MIN_CREW_POSITIVE_MULT,
    MountKind, ShieldSpec, SubmoduleCategory, ThrusterSpec, TileKind, WeaponRole, WeaponSpec,
};
pub use crate::resources::deckplan_catalog::{
    DeckplanHardpointDef, DeckplanSubmoduleDef, FootprintShapeDef, ShipDeckplanDef,
    validate_deckplan,
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::Path;

/// Errors returned when loading or validating RON game data catalogs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataLoadError {
    /// An asset path violated Cross-Platform Invariant 1 (lowercase `snake_case`, forward slashes).
    InvalidAssetPath { path: String, reason: String },
    /// Filesystem I/O failure or exact filename casing mismatch on disk.
    IoError { path: String, message: String },
    /// RON syntax or schema deserialization failure.
    ParseError { file: String, message: String },
    /// Duplicate entity ID within a catalog table.
    DuplicateId { kind: &'static str, id: String },
    /// Hull or submodule referenced an unknown manufacturer ID.
    UnknownManufacturer {
        item_kind: &'static str,
        item_id: String,
        manufacturer_id: String,
    },
    /// Manufacturer does not support the hull's `HullClass` (ADR-003).
    UnsupportedHullClass {
        hull_id: String,
        manufacturer_id: String,
        hull_class: String,
    },
    /// Manufacturer does not support the submodule's `SubmoduleCategory` (ADR-003).
    UnsupportedSubmoduleCategory {
        submodule_id: String,
        manufacturer_id: String,
        category: String,
    },
    /// Manufacturer definition has an invalid identifier or parameters.
    InvalidManufacturerDefinition {
        manufacturer_id: String,
        reason: String,
    },
    /// Hull layout, hardpoint, or factory loadout definition is structurally invalid.
    InvalidHullDefinition { hull_id: String, reason: String },
    /// Submodule definition has invalid dimensions or parameters.
    InvalidSubmoduleDefinition {
        submodule_id: String,
        reason: String,
    },
    /// Gas definition has an invalid identifier or parameters.
    InvalidGasDefinition { gas_id: String, reason: String },
    /// Species definition has an invalid identifier, silhouette, gas threshold, or modifier.
    InvalidSpeciesDefinition { species_id: String, reason: String },
    /// Drone definition has an invalid identifier, stats, or weapon loadout.
    InvalidDroneDefinition { drone_id: String, reason: String },
    /// Flight control tuning configuration has invalid numeric bounds.
    InvalidFlightControlConfig { reason: String },
    /// Submodule or other item referenced an unknown gas ID.
    UnknownGas {
        item_kind: &'static str,
        item_id: String,
        gas_id: String,
    },
}

impl fmt::Display for DataLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAssetPath { path, reason } => {
                write!(f, "invalid asset path `{path}`: {reason}")
            }
            Self::IoError { path, message } => {
                write!(f, "failed to read asset `{path}`: {message}")
            }
            Self::ParseError { file, message } => {
                write!(f, "failed to parse RON `{file}`: {message}")
            }
            Self::DuplicateId { kind, id } => {
                write!(f, "duplicate {kind} id `{id}`")
            }
            Self::UnknownManufacturer {
                item_kind,
                item_id,
                manufacturer_id,
            } => write!(
                f,
                "{item_kind} `{item_id}` references unknown manufacturer `{manufacturer_id}`"
            ),
            Self::UnsupportedHullClass {
                hull_id,
                manufacturer_id,
                hull_class,
            } => write!(
                f,
                "hull `{hull_id}` has class `{hull_class}` unsupported by manufacturer `{manufacturer_id}`"
            ),
            Self::UnsupportedSubmoduleCategory {
                submodule_id,
                manufacturer_id,
                category,
            } => write!(
                f,
                "submodule `{submodule_id}` has category `{category}` unsupported by manufacturer `{manufacturer_id}`"
            ),
            Self::InvalidManufacturerDefinition {
                manufacturer_id,
                reason,
            } => write!(
                f,
                "invalid manufacturer definition `{manufacturer_id}`: {reason}"
            ),
            Self::InvalidHullDefinition { hull_id, reason } => {
                write!(f, "invalid hull definition `{hull_id}`: {reason}")
            }
            Self::InvalidSubmoduleDefinition {
                submodule_id,
                reason,
            } => write!(f, "invalid submodule definition `{submodule_id}`: {reason}"),
            Self::InvalidGasDefinition { gas_id, reason } => {
                write!(f, "invalid gas definition `{gas_id}`: {reason}")
            }
            Self::InvalidSpeciesDefinition { species_id, reason } => {
                write!(f, "invalid species definition `{species_id}`: {reason}")
            }
            Self::InvalidDroneDefinition { drone_id, reason } => {
                write!(f, "invalid drone definition `{drone_id}`: {reason}")
            }
            Self::InvalidFlightControlConfig { reason } => {
                write!(f, "invalid flight control config: {reason}")
            }
            Self::UnknownGas {
                item_kind,
                item_id,
                gas_id,
            } => write!(
                f,
                "{item_kind} `{item_id}` references unknown gas `{gas_id}`"
            ),
        }
    }
}

impl std::error::Error for DataLoadError {}

/// Explicit interior structural tile sprite paths per manufacturer or hull override (ADR-011).
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct TileSetPaths {
    #[serde(default)]
    pub floor: Option<String>,
    #[serde(default)]
    pub corridor: Option<String>,
    #[serde(default)]
    pub hull_wall: Option<String>,
    #[serde(default)]
    pub bulkhead_door_open: Option<String>,
    #[serde(default)]
    pub bulkhead_door_closed: Option<String>,
    #[serde(default)]
    pub airlock: Option<String>,
    #[serde(default)]
    pub hardpoint: Option<String>,
}

impl TileSetPaths {
    /// Returns all populated `(field_name, path)` pairs in deterministic order.
    pub fn populated_paths(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("floor", self.floor.as_deref()),
            ("corridor", self.corridor.as_deref()),
            ("hull_wall", self.hull_wall.as_deref()),
            ("bulkhead_door_open", self.bulkhead_door_open.as_deref()),
            ("bulkhead_door_closed", self.bulkhead_door_closed.as_deref()),
            ("airlock", self.airlock.as_deref()),
            ("hardpoint", self.hardpoint.as_deref()),
        ]
        .into_iter()
        .filter_map(|(field, path)| path.map(|p| (field, p)))
    }
}

/// Corporate or independent manufacturer specification loaded from `manufacturers.ron`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ManufacturerDef {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    pub supported_hull_classes: Vec<HullClass>,
    pub supported_categories: Vec<SubmoduleCategory>,
    #[serde(default)]
    pub cross_brand_penalty_exempt: bool,
    #[serde(default)]
    pub tile_set: Option<TileSetPaths>,
    #[serde(default)]
    pub deckplan: Option<ShipDeckplanDef>,
}

/// Recommended crew capacity metadata for a hull frame.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct CrewRecommendation {
    pub min: u16,
    pub optimal: u16,
    pub max_life_support_rating: u16,
}

/// Hardpoint mount definition within a hull catalog entry.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct HardpointDef {
    pub id: String,
    pub slot_type: HardpointSlotType,
    pub grid_pos: GridPos,
    #[serde(default)]
    pub mount_facing_deg: f32,
    #[serde(default)]
    pub max_swivel_arc_deg: f32,
    #[serde(default)]
    pub allowed_mounts: AllowedMountKind,
}

/// Pre-installed factory submodule placement on a turnkey hull.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct FactoryLoadoutEntry {
    pub submodule_id: String,
    pub grid_pos: GridPos,
    #[serde(default)]
    pub hardpoint_id: Option<String>,
}

/// Hull frame specification loaded from `hulls.ron`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct HullDef {
    pub id: String,
    pub display_name: String,
    pub manufacturer_id: String,
    pub hull_class: HullClass,
    pub recommended_crew: CrewRecommendation,
    pub base_hull_hp: f32,
    pub mass_tons: f32,
    pub grid_size: GridSize,
    pub layout: Vec<String>,
    pub hardpoints: Vec<HardpointDef>,
    pub factory_loadout: Vec<FactoryLoadoutEntry>,
    #[serde(default)]
    pub sprite_path: Option<String>,
    #[serde(default)]
    pub tile_set: Option<TileSetPaths>,
    #[serde(default)]
    pub deckplan: Option<ShipDeckplanDef>,
}

/// Same-brand synergy bonus parameters for a submodule.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct BrandSynergy {
    pub matching_manufacturer: String,
    pub bonus_description: String,
    pub efficiency_multiplier: f32,
}

/// Cross-brand integration penalty parameters for a submodule.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct NonMatchingPenalty {
    pub requires_adapter_module: bool,
    pub extra_heat_multiplier: f32,
}

impl Default for NonMatchingPenalty {
    fn default() -> Self {
        Self {
            requires_adapter_module: false,
            extra_heat_multiplier: 1.0,
        }
    }
}

/// Atmospheric gas specification loaded from `gases.ron`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct GasDef {
    pub id: String,
    pub display_name: String,
    pub supports_combustion: bool,
    pub diffusion_rate_mult: f32,
}

/// Breathable gas requirements for a crew species in `species.ron`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct BreathableGasSpec {
    pub gas_id: String,
    pub min_safe_pct: f32,
}

fn default_toxic_damage_per_sec() -> f32 {
    8.0
}

/// Toxic gas hazard threshold and damage rate for a crew species in `species.ron`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ToxicGasSpec {
    pub gas_id: String,
    pub max_safe_pct: f32,
    #[serde(default = "default_toxic_damage_per_sec")]
    pub damage_per_sec: f32,
}

/// Optional atmospheric gas emitted by a living crew member onto their occupied `ShipTile`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct GasByproductSpec {
    pub gas_id: String,
    pub emission_rate_per_sec: f32,
}

/// Crew species specification loaded from `species.ron` (ADR-005).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SpeciesDef {
    pub id: String,
    pub display_name: String,
    pub silhouette_id: String,
    #[serde(default)]
    pub breathable_gas: Option<BreathableGasSpec>,
    #[serde(default)]
    pub toxic_gases: Vec<ToxicGasSpec>,
    #[serde(default)]
    pub respiratory_byproduct: Option<GasByproductSpec>,
    #[serde(default)]
    pub modifiers: CrewStatModifiers,
    #[serde(default)]
    pub default_traits: Vec<String>,
    #[serde(default)]
    pub sprite_path: Option<String>,
    #[serde(default)]
    pub portrait_path: Option<String>,
}

/// Submodule specification loaded from `submodules.ron`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SubmoduleDef {
    pub id: String,
    pub display_name: String,
    pub manufacturer_id: String,
    pub category: SubmoduleCategory,
    pub footprint: GridSize,
    #[serde(default)]
    pub power_output_mw: f32,
    #[serde(default)]
    pub power_draw_mw: f32,
    #[serde(default)]
    pub heat_generation: f32,
    #[serde(default)]
    pub gas_generation: HashMap<String, f32>,
    #[serde(default)]
    pub gas_scrubbing: HashMap<String, f32>,
    #[serde(default)]
    pub brand_synergy: Option<BrandSynergy>,
    #[serde(default)]
    pub non_matching_penalty: NonMatchingPenalty,
    #[serde(default)]
    pub supports_automation: bool,
    #[serde(default)]
    pub thruster_spec: Option<ThrusterSpec>,
    #[serde(default)]
    pub shield_spec: Option<ShieldSpec>,
    #[serde(default)]
    pub weapon_spec: Option<WeaponSpec>,
    #[serde(default)]
    pub sprite_path: Option<String>,
}

/// Simplified weapon mount entry for an NPC/sandbox drone in `drones.ron` (ADR-008).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct DroneWeaponDef {
    pub id: String,
    pub mount_kind: MountKind,
    pub weapon_role: WeaponRole,
    #[serde(default)]
    pub mount_facing_deg: f32,
    pub swivel_arc_deg: f32,
    pub slew_rate_deg_per_sec: f32,
    pub alignment_tolerance_deg: f32,
    pub damage_profile: DamageProfile,
    pub range: f32,
    pub projectile_speed: f32,
    pub cooldown_secs: f32,
    pub damage: f32,
    pub armor_penetration: f32,
    pub scar_impulse: f32,
    pub shield_penetration_mult: f32,
    pub shield_drain_mult: f32,
    #[serde(default)]
    pub heat_per_shot: f32,
}

/// Simplified target/combat drone preset loaded from `drones.ron` (ADR-008).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct DroneDef {
    pub id: String,
    pub display_name: String,
    pub behavior: DroneBehavior,
    pub hull_hp: f32,
    #[serde(default)]
    pub shield_arc_capacity: Option<f32>,
    #[serde(default)]
    pub shield_recharge_per_sec: f32,
    pub radius: f32,
    pub max_speed: f32,
    #[serde(default)]
    pub turn_rate_deg_per_sec: f32,
    #[serde(default)]
    pub weapons: Vec<DroneWeaponDef>,
    #[serde(default)]
    pub sprite_path: Option<String>,
}

fn default_incoming_accel_reference() -> f32 {
    170.0
}

fn default_min_incoming_handle_ratio() -> f32 {
    0.25
}

fn default_max_incoming_handle_ratio() -> f32 {
    1.0
}

fn default_agility_limit_factor() -> f32 {
    1.15
}

/// Pen-tool Bezier steering tuning parameters loaded from `flight_controls.ron` (ADR-010).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct FlightControlConfig {
    /// Multiplier converting right-drag distance (world units) to target waypoint speed (units/s).
    pub drag_distance_to_speed_scale: f32,
    /// Minimum right-drag distance (world units) before creating tangent handles instead of a click waypoint.
    pub drag_deadzone: f32,
    /// Multiplier scaling drag vector length into Bezier control-handle arm length.
    pub handle_length_scale: f32,
    /// Minimum allowed target waypoint speed clamp (units/s).
    pub min_speed: f32,
    /// Maximum allowed target waypoint speed clamp (units/s).
    pub max_speed: f32,
    /// Ship linear acceleration (`u/s^2`) at which incoming buildup handle equals `100%` of the forward handle.
    #[serde(default = "default_incoming_accel_reference")]
    pub incoming_accel_reference: f32,
    /// Minimum incoming (backward) buildup handle length ratio relative to the forward handle.
    #[serde(default = "default_min_incoming_handle_ratio")]
    pub min_incoming_handle_ratio: f32,
    /// Maximum incoming (backward) buildup handle length ratio relative to the forward handle.
    #[serde(default = "default_max_incoming_handle_ratio")]
    pub max_incoming_handle_ratio: f32,
    /// Multiplier on ship linear acceleration for curve-speed agility limits (`1.15` allows 15% controlled drift envelope).
    #[serde(default = "default_agility_limit_factor")]
    pub agility_limit_factor: f32,
}

impl Default for FlightControlConfig {
    fn default() -> Self {
        Self {
            drag_distance_to_speed_scale: 2.0,
            drag_deadzone: 12.0,
            handle_length_scale: 1.0,
            min_speed: 0.0,
            max_speed: 850.0,
            incoming_accel_reference: default_incoming_accel_reference(),
            min_incoming_handle_ratio: default_min_incoming_handle_ratio(),
            max_incoming_handle_ratio: default_max_incoming_handle_ratio(),
            agility_limit_factor: default_agility_limit_factor(),
        }
    }
}

/// Validates numeric bounds of a `FlightControlConfig` without panicking.
pub fn validate_flight_control_config(config: &FlightControlConfig) -> Result<(), DataLoadError> {
    let err = |reason: String| DataLoadError::InvalidFlightControlConfig { reason };
    if !validate_non_negative_finite(config.drag_distance_to_speed_scale) {
        return Err(err(
            "drag_distance_to_speed_scale must be finite and >= 0.0".to_string(),
        ));
    }
    if !validate_non_negative_finite(config.drag_deadzone) {
        return Err(err("drag_deadzone must be finite and >= 0.0".to_string()));
    }
    if !validate_positive_finite(config.handle_length_scale) {
        return Err(err(
            "handle_length_scale must be finite and > 0.0".to_string()
        ));
    }
    if !validate_non_negative_finite(config.min_speed) {
        return Err(err("min_speed must be finite and >= 0.0".to_string()));
    }
    if !validate_non_negative_finite(config.max_speed) {
        return Err(err("max_speed must be finite and >= 0.0".to_string()));
    }
    if config.min_speed > config.max_speed {
        return Err(err("min_speed must be <= max_speed".to_string()));
    }
    if !validate_positive_finite(config.incoming_accel_reference) {
        return Err(err(
            "incoming_accel_reference must be finite and > 0.0".to_string()
        ));
    }
    if !validate_positive_finite(config.min_incoming_handle_ratio) {
        return Err(err(
            "min_incoming_handle_ratio must be finite and > 0.0".to_string()
        ));
    }
    if !validate_positive_finite(config.max_incoming_handle_ratio) {
        return Err(err(
            "max_incoming_handle_ratio must be finite and > 0.0".to_string()
        ));
    }
    if config.min_incoming_handle_ratio > config.max_incoming_handle_ratio {
        return Err(err(
            "min_incoming_handle_ratio must be <= max_incoming_handle_ratio".to_string(),
        ));
    }
    if !validate_positive_finite(config.agility_limit_factor) {
        return Err(err(
            "agility_limit_factor must be finite and > 0.0".to_string()
        ));
    }
    Ok(())
}

/// Validated in-memory catalog of manufacturers, hulls, submodules, gases, species, drones,
/// and flight control tuning parameters.
#[derive(Resource, Debug, Clone, Default)]
pub struct DataRegistry {
    pub manufacturers: HashMap<String, ManufacturerDef>,
    pub hulls: HashMap<String, HullDef>,
    pub submodules: HashMap<String, SubmoduleDef>,
    pub gases: HashMap<String, GasDef>,
    pub species: HashMap<String, SpeciesDef>,
    pub drones: HashMap<String, DroneDef>,
    pub flight_controls: FlightControlConfig,
}

impl DataRegistry {
    /// Default relative path to the starter RON catalog directory.
    pub const DEFAULT_DATA_DIR: &'static str = "assets/data";

    /// Loads and validates the starter catalog from `"assets/data"`.
    pub fn load_default() -> Result<Self, DataLoadError> {
        Self::load_from_dir(Self::DEFAULT_DATA_DIR)
    }

    /// Loads and validates the RON catalog from a relative asset directory path,
    /// enforcing lowercase `snake_case` path rules and exact on-disk filename casing.
    pub fn load_from_dir(dir: &str) -> Result<Self, DataLoadError> {
        validate_asset_path(dir)?;
        verify_relative_dir_casing(dir)?;
        let registry = Self::load_from_dir_unvalidated_root(Path::new(dir))?;
        if dir == Self::DEFAULT_DATA_DIR {
            verify_registry_sprite_paths(&registry)?;
        }
        Ok(registry)
    }

    /// Loads and validates `manufacturers.ron`, `hulls.ron`, `submodules.ron`, `gases.ron`,
    /// `species.ron`, `drones.ron`, and `flight_controls.ron` from `dir`, verifying exact
    /// on-disk filename casing.
    pub fn load_from_dir_unvalidated_root(dir: &Path) -> Result<Self, DataLoadError> {
        let mfg_ron = read_exact_filename(dir, "manufacturers.ron")?;
        let hulls_ron = read_exact_filename(dir, "hulls.ron")?;
        let subs_ron = read_exact_filename(dir, "submodules.ron")?;
        let gases_ron = read_exact_filename(dir, "gases.ron")?;
        let species_ron = read_exact_filename(dir, "species.ron")?;
        let drones_ron = read_exact_filename(dir, "drones.ron")?;
        let flight_controls_ron = read_exact_filename(dir, "flight_controls.ron")?;
        Self::from_ron_strs_with_flight_controls(
            &mfg_ron,
            &hulls_ron,
            &subs_ron,
            &gases_ron,
            &species_ron,
            &drones_ron,
            &flight_controls_ron,
        )
    }

    /// Parses and validates core catalog tables from RON strings (with empty drones and default flight controls).
    pub fn from_ron_strs(
        manufacturers_ron: &str,
        hulls_ron: &str,
        submodules_ron: &str,
        gases_ron: &str,
        species_ron: &str,
    ) -> Result<Self, DataLoadError> {
        Self::from_ron_strs_with_drones(
            manufacturers_ron,
            hulls_ron,
            submodules_ron,
            gases_ron,
            species_ron,
            "[]",
        )
    }

    /// Parses and validates all catalog tables including `drones.ron` from RON strings
    /// (using default `FlightControlConfig`), enforcing ADR-003 manufacturer specialization,
    /// ADR-004 gas references, ADR-005 species definitions, ADR-007/ADR-008 hardpoint &
    /// Phase 2 catalog rules, and Cross-Platform Invariant 1 asset paths.
    pub fn from_ron_strs_with_drones(
        manufacturers_ron: &str,
        hulls_ron: &str,
        submodules_ron: &str,
        gases_ron: &str,
        species_ron: &str,
        drones_ron: &str,
    ) -> Result<Self, DataLoadError> {
        let default_fc = FlightControlConfig::default();
        let default_fc_ron = format!(
            "(drag_distance_to_speed_scale: {}, drag_deadzone: {}, handle_length_scale: {}, min_speed: {}, max_speed: {})",
            default_fc.drag_distance_to_speed_scale,
            default_fc.drag_deadzone,
            default_fc.handle_length_scale,
            default_fc.min_speed,
            default_fc.max_speed,
        );
        Self::from_ron_strs_with_flight_controls(
            manufacturers_ron,
            hulls_ron,
            submodules_ron,
            gases_ron,
            species_ron,
            drones_ron,
            &default_fc_ron,
        )
    }

    /// Parses and validates all catalog tables including `drones.ron` and `flight_controls.ron`
    /// from RON strings, enforcing ADR-003..ADR-008, ADR-010, and Cross-Platform Invariant 1.
    pub fn from_ron_strs_with_flight_controls(
        manufacturers_ron: &str,
        hulls_ron: &str,
        submodules_ron: &str,
        gases_ron: &str,
        species_ron: &str,
        drones_ron: &str,
        flight_controls_ron: &str,
    ) -> Result<Self, DataLoadError> {
        let mfg_list: Vec<ManufacturerDef> =
            ron::from_str(manufacturers_ron).map_err(|err| DataLoadError::ParseError {
                file: "manufacturers.ron".to_string(),
                message: err.to_string(),
            })?;
        let hull_list: Vec<HullDef> =
            ron::from_str(hulls_ron).map_err(|err| DataLoadError::ParseError {
                file: "hulls.ron".to_string(),
                message: err.to_string(),
            })?;
        let submodule_list: Vec<SubmoduleDef> =
            ron::from_str(submodules_ron).map_err(|err| DataLoadError::ParseError {
                file: "submodules.ron".to_string(),
                message: err.to_string(),
            })?;
        let gas_list: Vec<GasDef> =
            ron::from_str(gases_ron).map_err(|err| DataLoadError::ParseError {
                file: "gases.ron".to_string(),
                message: err.to_string(),
            })?;
        let species_list: Vec<SpeciesDef> =
            ron::from_str(species_ron).map_err(|err| DataLoadError::ParseError {
                file: "species.ron".to_string(),
                message: err.to_string(),
            })?;
        let drone_list: Vec<DroneDef> =
            ron::from_str(drones_ron).map_err(|err| DataLoadError::ParseError {
                file: "drones.ron".to_string(),
                message: err.to_string(),
            })?;
        let flight_controls: FlightControlConfig =
            ron::from_str(flight_controls_ron).map_err(|err| DataLoadError::ParseError {
                file: "flight_controls.ron".to_string(),
                message: err.to_string(),
            })?;

        let manufacturers = build_manufacturer_map(mfg_list)?;
        let gases = build_gas_map(gas_list)?;
        let submodules = build_and_validate_submodules(submodule_list, &manufacturers, &gases)?;
        let hulls = build_and_validate_hulls(hull_list, &manufacturers, &submodules)?;
        let species = build_and_validate_species(species_list, &gases)?;
        let drones = build_and_validate_drones(drone_list)?;
        validate_flight_control_config(&flight_controls)?;

        Ok(Self {
            manufacturers,
            hulls,
            submodules,
            gases,
            species,
            drones,
            flight_controls,
        })
    }

    /// Looks up a manufacturer definition by ID.
    pub fn manufacturer(&self, id: &str) -> Option<&ManufacturerDef> {
        self.manufacturers.get(id)
    }

    /// Looks up a hull definition by ID.
    pub fn hull(&self, id: &str) -> Option<&HullDef> {
        self.hulls.get(id)
    }

    /// Looks up a submodule definition by ID.
    pub fn submodule(&self, id: &str) -> Option<&SubmoduleDef> {
        self.submodules.get(id)
    }

    /// Looks up a gas definition by ID.
    pub fn gas(&self, id: &str) -> Option<&GasDef> {
        self.gases.get(id)
    }

    /// Looks up a species definition by ID.
    pub fn species(&self, id: &str) -> Option<&SpeciesDef> {
        self.species.get(id)
    }

    /// Looks up a drone definition by ID.
    pub fn drone(&self, id: &str) -> Option<&DroneDef> {
        self.drones.get(id)
    }

    /// Returns the validated Pen-tool Bezier flight control configuration.
    pub fn flight_controls(&self) -> &FlightControlConfig {
        &self.flight_controls
    }

    /// Verifies syntax, lowercase `snake_case`, and exact on-disk filename casing/existence
    /// for every populated sprite, tile-set, and portrait path relative to `root` (ADR-011).
    pub fn verify_sprite_paths_under(&self, root: &Path) -> Result<(), DataLoadError> {
        let check_path = |path: &str| -> Result<(), DataLoadError> {
            validate_sprite_path(path)?;
            verify_relative_path_casing_under(root, path, true)
        };
        for mfg in self.manufacturers.values() {
            if let Some(tile_set) = &mfg.tile_set {
                for (_, path) in tile_set.populated_paths() {
                    check_path(path)?;
                }
            }
        }
        for hull in self.hulls.values() {
            if let Some(path) = &hull.sprite_path {
                check_path(path)?;
            }
            if let Some(tile_set) = &hull.tile_set {
                for (_, path) in tile_set.populated_paths() {
                    check_path(path)?;
                }
            }
        }
        for sub in self.submodules.values() {
            if let Some(path) = &sub.sprite_path {
                check_path(path)?;
            }
        }
        for species in self.species.values() {
            if let Some(path) = &species.sprite_path {
                check_path(path)?;
            }
            if let Some(path) = &species.portrait_path {
                check_path(path)?;
            }
        }
        for drone in self.drones.values() {
            if let Some(path) = &drone.sprite_path {
                check_path(path)?;
            }
        }
        Ok(())
    }
}

fn build_manufacturer_map(
    list: Vec<ManufacturerDef>,
) -> Result<HashMap<String, ManufacturerDef>, DataLoadError> {
    let mut map = HashMap::with_capacity(list.len());
    for mfg in list {
        if mfg.id.is_empty() {
            return Err(DataLoadError::InvalidManufacturerDefinition {
                manufacturer_id: String::new(),
                reason: "manufacturer id must not be empty".to_string(),
            });
        }
        if map.contains_key(&mfg.id) {
            return Err(DataLoadError::DuplicateId {
                kind: "manufacturer",
                id: mfg.id,
            });
        }
        if let Some(tile_set) = &mfg.tile_set {
            validate_tile_set_paths(tile_set)?;
        }
        map.insert(mfg.id.clone(), mfg);
    }
    Ok(map)
}

fn validate_species_gas_ref(
    species_id: &str,
    gas_id: &str,
    gases: &HashMap<String, GasDef>,
) -> Result<(), DataLoadError> {
    if !gases.contains_key(gas_id) {
        return Err(DataLoadError::UnknownGas {
            item_kind: "species",
            item_id: species_id.to_string(),
            gas_id: gas_id.to_string(),
        });
    }
    Ok(())
}

fn validate_species_pct(
    species_id: &str,
    field_name: &str,
    gas_id: &str,
    pct: f32,
) -> Result<(), DataLoadError> {
    if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
        return Err(DataLoadError::InvalidSpeciesDefinition {
            species_id: species_id.to_string(),
            reason: format!("{field_name} for gas `{gas_id}` must be finite and in [0.0, 100.0]"),
        });
    }
    Ok(())
}

fn validate_species_modifiers(
    species_id: &str,
    modifiers: &CrewStatModifiers,
) -> Result<(), DataLoadError> {
    let checks = [
        ("move_speed_mult", modifiers.move_speed_mult, false),
        ("gas_consumption_mult", modifiers.gas_consumption_mult, true),
        ("work_rate_mult", modifiers.work_rate_mult, false),
        (
            "firefighting_rate_mult",
            modifiers.firefighting_rate_mult,
            false,
        ),
        ("hazard_damage_mult", modifiers.hazard_damage_mult, true),
        ("max_health_mult", modifiers.max_health_mult, false),
    ];
    for (field, value, allow_zero) in checks {
        let min_bound = if allow_zero {
            MIN_CREW_NONNEG_MULT
        } else {
            MIN_CREW_POSITIVE_MULT
        };
        if !value.is_finite() || value < min_bound || value > MAX_CREW_STAT_MULT {
            return Err(DataLoadError::InvalidSpeciesDefinition {
                species_id: species_id.to_string(),
                reason: format!(
                    "modifier `{field}` must be finite and in [{min_bound}, {MAX_CREW_STAT_MULT}]"
                ),
            });
        }
    }
    Ok(())
}

fn build_and_validate_species(
    list: Vec<SpeciesDef>,
    gases: &HashMap<String, GasDef>,
) -> Result<HashMap<String, SpeciesDef>, DataLoadError> {
    let mut map = HashMap::with_capacity(list.len());
    for species in list {
        if species.id.is_empty() {
            return Err(DataLoadError::InvalidSpeciesDefinition {
                species_id: String::new(),
                reason: "species id must not be empty".to_string(),
            });
        }
        if map.contains_key(&species.id) {
            return Err(DataLoadError::DuplicateId {
                kind: "species",
                id: species.id,
            });
        }
        if species.display_name.trim().is_empty() {
            return Err(DataLoadError::InvalidSpeciesDefinition {
                species_id: species.id.clone(),
                reason: "display_name must not be empty".to_string(),
            });
        }
        if species.silhouette_id.trim().is_empty() {
            return Err(DataLoadError::InvalidSpeciesDefinition {
                species_id: species.id.clone(),
                reason: "silhouette_id must not be empty".to_string(),
            });
        }

        if let Some(breathable) = &species.breathable_gas {
            validate_species_gas_ref(&species.id, &breathable.gas_id, gases)?;
            validate_species_pct(
                &species.id,
                "breathable_gas.min_safe_pct",
                &breathable.gas_id,
                breathable.min_safe_pct,
            )?;
        }

        let mut seen_toxic = HashSet::new();
        for toxic in &species.toxic_gases {
            validate_species_gas_ref(&species.id, &toxic.gas_id, gases)?;
            if !seen_toxic.insert(toxic.gas_id.as_str()) {
                return Err(DataLoadError::InvalidSpeciesDefinition {
                    species_id: species.id.clone(),
                    reason: format!("duplicate toxic_gases entry for gas `{}`", toxic.gas_id),
                });
            }
            validate_species_pct(
                &species.id,
                "toxic_gases.max_safe_pct",
                &toxic.gas_id,
                toxic.max_safe_pct,
            )?;
            if !toxic.damage_per_sec.is_finite() || toxic.damage_per_sec < 0.0 {
                return Err(DataLoadError::InvalidSpeciesDefinition {
                    species_id: species.id.clone(),
                    reason: format!(
                        "toxic_gases.damage_per_sec for gas `{}` must be finite and >= 0.0",
                        toxic.gas_id
                    ),
                });
            }
        }

        if let Some(byproduct) = &species.respiratory_byproduct {
            validate_species_gas_ref(&species.id, &byproduct.gas_id, gases)?;
            if !byproduct.emission_rate_per_sec.is_finite() || byproduct.emission_rate_per_sec < 0.0
            {
                return Err(DataLoadError::InvalidSpeciesDefinition {
                    species_id: species.id.clone(),
                    reason: format!(
                        "respiratory_byproduct.emission_rate_per_sec for gas `{}` must be finite and >= 0.0",
                        byproduct.gas_id
                    ),
                });
            }
        }

        validate_species_modifiers(&species.id, &species.modifiers)?;
        if let Some(path) = &species.sprite_path {
            validate_sprite_path(path)?;
        }
        if let Some(path) = &species.portrait_path {
            validate_sprite_path(path)?;
        }
        map.insert(species.id.clone(), species);
    }
    Ok(map)
}

fn build_gas_map(list: Vec<GasDef>) -> Result<HashMap<String, GasDef>, DataLoadError> {
    let mut map = HashMap::with_capacity(list.len());
    for gas in list {
        if gas.id.is_empty() {
            return Err(DataLoadError::InvalidGasDefinition {
                gas_id: String::new(),
                reason: "gas id must not be empty".to_string(),
            });
        }
        if map.contains_key(&gas.id) {
            return Err(DataLoadError::DuplicateId {
                kind: "gas",
                id: gas.id,
            });
        }
        if !gas.diffusion_rate_mult.is_finite() || gas.diffusion_rate_mult < 0.0 {
            return Err(DataLoadError::InvalidGasDefinition {
                gas_id: gas.id,
                reason: "diffusion_rate_mult must be finite and >= 0.0".to_string(),
            });
        }
        map.insert(gas.id.clone(), gas);
    }
    Ok(map)
}

fn validate_gas_rate_map(
    submodule_id: &str,
    field_name: &str,
    rates: &HashMap<String, f32>,
    gases: &HashMap<String, GasDef>,
) -> Result<(), DataLoadError> {
    for (gas_id, &rate) in rates {
        if !gases.contains_key(gas_id) {
            return Err(DataLoadError::UnknownGas {
                item_kind: "submodule",
                item_id: submodule_id.to_string(),
                gas_id: gas_id.clone(),
            });
        }
        if !rate.is_finite() || rate < 0.0 {
            return Err(DataLoadError::InvalidSubmoduleDefinition {
                submodule_id: submodule_id.to_string(),
                reason: format!("{field_name} rate for gas `{gas_id}` must be finite and >= 0.0"),
            });
        }
    }
    Ok(())
}

fn validate_sprite_path(path: &str) -> Result<(), DataLoadError> {
    validate_asset_path(path)?;
    if !path.starts_with("assets/sprites/") {
        return Err(DataLoadError::InvalidAssetPath {
            path: path.to_string(),
            reason: "sprite path must reside under `assets/sprites/`".to_string(),
        });
    }
    Ok(())
}

fn validate_tile_set_paths(tile_set: &TileSetPaths) -> Result<(), DataLoadError> {
    for (_, path) in tile_set.populated_paths() {
        validate_sprite_path(path)?;
    }
    Ok(())
}

fn validate_non_negative_finite(value: f32) -> bool {
    value.is_finite() && value >= 0.0
}

fn validate_positive_finite(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

struct WeaponBoundsView {
    swivel_arc_deg: f32,
    slew_rate_deg_per_sec: f32,
    alignment_tolerance_deg: f32,
    range: f32,
    projectile_speed: f32,
    cooldown_secs: f32,
    damage: f32,
    armor_penetration: f32,
    scar_impulse: f32,
    shield_penetration_mult: f32,
    shield_drain_mult: f32,
}

fn validate_weapon_bounds(
    item_kind: &'static str,
    item_id: &str,
    bounds: WeaponBoundsView,
) -> Result<(), String> {
    if !bounds.swivel_arc_deg.is_finite() || !(0.0..=360.0).contains(&bounds.swivel_arc_deg) {
        return Err(format!(
            "{item_kind} `{item_id}` swivel_arc_deg must be finite and in [0.0, 360.0]"
        ));
    }
    if !validate_non_negative_finite(bounds.slew_rate_deg_per_sec) {
        return Err(format!(
            "{item_kind} `{item_id}` slew_rate_deg_per_sec must be finite and >= 0.0"
        ));
    }
    if !bounds.alignment_tolerance_deg.is_finite()
        || !(0.0..=180.0).contains(&bounds.alignment_tolerance_deg)
        || bounds.alignment_tolerance_deg <= 0.0
    {
        return Err(format!(
            "{item_kind} `{item_id}` alignment_tolerance_deg must be finite and in (0.0, 180.0]"
        ));
    }
    for (name, val) in [
        ("range", bounds.range),
        ("projectile_speed", bounds.projectile_speed),
        ("cooldown_secs", bounds.cooldown_secs),
        ("damage", bounds.damage),
    ] {
        if !validate_positive_finite(val) {
            return Err(format!(
                "{item_kind} `{item_id}` {name} must be finite and > 0.0"
            ));
        }
    }
    for (name, val) in [
        ("armor_penetration", bounds.armor_penetration),
        ("scar_impulse", bounds.scar_impulse),
        ("shield_penetration_mult", bounds.shield_penetration_mult),
        ("shield_drain_mult", bounds.shield_drain_mult),
    ] {
        if !validate_non_negative_finite(val) {
            return Err(format!(
                "{item_kind} `{item_id}` {name} must be finite and >= 0.0"
            ));
        }
    }
    Ok(())
}

fn validate_submodule_specs(sub: &SubmoduleDef) -> Result<(), DataLoadError> {
    let err = |reason: String| DataLoadError::InvalidSubmoduleDefinition {
        submodule_id: sub.id.clone(),
        reason,
    };

    if sub.supports_automation {
        return Err(err(
            "supports_automation must be false in Phase 2 (no-automation guard)".to_string(),
        ));
    }

    for (name, val) in [
        ("power_output_mw", sub.power_output_mw),
        ("power_draw_mw", sub.power_draw_mw),
        ("heat_generation", sub.heat_generation),
    ] {
        if !validate_non_negative_finite(val) {
            return Err(err(format!("{name} must be finite and >= 0.0")));
        }
    }

    if sub.category == SubmoduleCategory::Thruster {
        let spec = sub
            .thruster_spec
            .as_ref()
            .ok_or_else(|| err("Thruster submodule must define thruster_spec".to_string()))?;
        if !validate_positive_finite(spec.thrust_kn) {
            return Err(err(
                "thruster_spec.thrust_kn must be finite and > 0.0".to_string()
            ));
        }
        if !validate_non_negative_finite(spec.angular_torque_knm) {
            return Err(err(
                "thruster_spec.angular_torque_knm must be finite and >= 0.0".to_string(),
            ));
        }
    } else if sub.thruster_spec.is_some() {
        return Err(err(
            "only Thruster submodules may define thruster_spec".to_string()
        ));
    }

    if sub.category == SubmoduleCategory::Shield {
        let spec = sub
            .shield_spec
            .as_ref()
            .ok_or_else(|| err("Shield submodule must define shield_spec".to_string()))?;
        if !validate_positive_finite(spec.max_arc_capacity) {
            return Err(err(
                "shield_spec.max_arc_capacity must be finite and > 0.0".to_string()
            ));
        }
        if !validate_non_negative_finite(spec.recharge_per_sec) {
            return Err(err(
                "shield_spec.recharge_per_sec must be finite and >= 0.0".to_string(),
            ));
        }
        if !validate_non_negative_finite(spec.recharge_delay_secs) {
            return Err(err(
                "shield_spec.recharge_delay_secs must be finite and >= 0.0".to_string(),
            ));
        }
    } else if sub.shield_spec.is_some() {
        return Err(err(
            "only Shield submodules may define shield_spec".to_string()
        ));
    }

    if sub.category == SubmoduleCategory::Weapon {
        let spec = sub
            .weapon_spec
            .as_ref()
            .ok_or_else(|| err("Weapon submodule must define weapon_spec".to_string()))?;
        if !spec.slot_type.is_weapon_slot() {
            return Err(err(format!(
                "weapon_spec.slot_type `{:?}` must be a weapon hardpoint slot",
                spec.slot_type
            )));
        }
        validate_weapon_bounds(
            "submodule",
            &sub.id,
            WeaponBoundsView {
                swivel_arc_deg: spec.swivel_arc_deg,
                slew_rate_deg_per_sec: spec.slew_rate_deg_per_sec,
                alignment_tolerance_deg: spec.alignment_tolerance_deg,
                range: spec.range,
                projectile_speed: spec.projectile_speed,
                cooldown_secs: spec.cooldown_secs,
                damage: spec.damage,
                armor_penetration: spec.armor_penetration,
                scar_impulse: spec.scar_impulse,
                shield_penetration_mult: spec.shield_penetration_mult,
                shield_drain_mult: spec.shield_drain_mult,
            },
        )
        .map_err(err)?;
        if !validate_non_negative_finite(spec.heat_per_shot) {
            return Err(err(
                "weapon_spec.heat_per_shot must be finite and >= 0.0".to_string()
            ));
        }
    } else if sub.weapon_spec.is_some() {
        return Err(err(
            "only Weapon submodules may define weapon_spec".to_string()
        ));
    }

    Ok(())
}

fn build_and_validate_submodules(
    list: Vec<SubmoduleDef>,
    manufacturers: &HashMap<String, ManufacturerDef>,
    gases: &HashMap<String, GasDef>,
) -> Result<HashMap<String, SubmoduleDef>, DataLoadError> {
    let mut map = HashMap::with_capacity(list.len());
    for sub in list {
        if sub.id.is_empty() {
            return Err(DataLoadError::InvalidSubmoduleDefinition {
                submodule_id: String::new(),
                reason: "submodule id must not be empty".to_string(),
            });
        }
        if map.contains_key(&sub.id) {
            return Err(DataLoadError::DuplicateId {
                kind: "submodule",
                id: sub.id,
            });
        }
        let mfg = manufacturers.get(&sub.manufacturer_id).ok_or_else(|| {
            DataLoadError::UnknownManufacturer {
                item_kind: "submodule",
                item_id: sub.id.clone(),
                manufacturer_id: sub.manufacturer_id.clone(),
            }
        })?;
        if !mfg.supported_categories.contains(&sub.category) {
            return Err(DataLoadError::UnsupportedSubmoduleCategory {
                submodule_id: sub.id.clone(),
                manufacturer_id: sub.manufacturer_id.clone(),
                category: format!("{:?}", sub.category),
            });
        }
        if sub.footprint.width == 0 || sub.footprint.height == 0 {
            return Err(DataLoadError::InvalidSubmoduleDefinition {
                submodule_id: sub.id.clone(),
                reason: "footprint dimensions must be >= 1".to_string(),
            });
        }
        validate_submodule_specs(&sub)?;
        validate_gas_rate_map(&sub.id, "gas_generation", &sub.gas_generation, gases)?;
        validate_gas_rate_map(&sub.id, "gas_scrubbing", &sub.gas_scrubbing, gases)?;
        if let Some(path) = &sub.sprite_path {
            validate_sprite_path(path)?;
        }
        map.insert(sub.id.clone(), sub);
    }
    Ok(map)
}

fn build_and_validate_hulls(
    list: Vec<HullDef>,
    manufacturers: &HashMap<String, ManufacturerDef>,
    submodules: &HashMap<String, SubmoduleDef>,
) -> Result<HashMap<String, HullDef>, DataLoadError> {
    let mut map = HashMap::with_capacity(list.len());
    for hull in list {
        if hull.id.is_empty() {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: String::new(),
                reason: "hull id must not be empty".to_string(),
            });
        }
        if map.contains_key(&hull.id) {
            return Err(DataLoadError::DuplicateId {
                kind: "hull",
                id: hull.id,
            });
        }
        let mfg = manufacturers.get(&hull.manufacturer_id).ok_or_else(|| {
            DataLoadError::UnknownManufacturer {
                item_kind: "hull",
                item_id: hull.id.clone(),
                manufacturer_id: hull.manufacturer_id.clone(),
            }
        })?;
        if !mfg.supported_hull_classes.contains(&hull.hull_class) {
            return Err(DataLoadError::UnsupportedHullClass {
                hull_id: hull.id.clone(),
                manufacturer_id: hull.manufacturer_id.clone(),
                hull_class: format!("{:?}", hull.hull_class),
            });
        }
        if !validate_positive_finite(hull.base_hull_hp) {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: "base_hull_hp must be finite and > 0.0".to_string(),
            });
        }
        if !validate_positive_finite(hull.mass_tons) {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: "mass_tons must be finite and > 0.0".to_string(),
            });
        }
        if let Some(path) = &hull.sprite_path {
            validate_sprite_path(path)?;
        }
        if let Some(tile_set) = &hull.tile_set {
            validate_tile_set_paths(tile_set)?;
        }
        validate_hull_grid(&hull, submodules)?;
        if let Some(deckplan) = &hull.deckplan {
            validate_deckplan(&hull.id, deckplan, submodules)?;
        }
        map.insert(hull.id.clone(), hull);
    }
    Ok(map)
}

fn validate_hull_grid(
    hull: &HullDef,
    submodules: &HashMap<String, SubmoduleDef>,
) -> Result<(), DataLoadError> {
    let width = usize::from(hull.grid_size.width);
    let height = usize::from(hull.grid_size.height);
    if width == 0 || height == 0 {
        return Err(DataLoadError::InvalidHullDefinition {
            hull_id: hull.id.clone(),
            reason: "grid_size dimensions must be >= 1".to_string(),
        });
    }
    if hull.layout.len() != height {
        return Err(DataLoadError::InvalidHullDefinition {
            hull_id: hull.id.clone(),
            reason: format!("layout has {} rows, expected {height}", hull.layout.len()),
        });
    }

    let mut tile_kinds = Vec::with_capacity(width * height);
    for (y, row) in hull.layout.iter().enumerate() {
        let row_len = row.chars().count();
        if row_len != width {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!("layout row {y} has {row_len} tiles, expected {width}"),
            });
        }
        for (x, ch) in row.chars().enumerate() {
            let kind = TileKind::from_layout_char(ch).ok_or_else(|| {
                DataLoadError::InvalidHullDefinition {
                    hull_id: hull.id.clone(),
                    reason: format!("unknown layout symbol `{ch}` at ({x}, {y})"),
                }
            })?;
            tile_kinds.push(kind);
        }
    }

    let mut hardpoints_by_id: HashMap<&str, &HardpointDef> =
        HashMap::with_capacity(hull.hardpoints.len());
    let mut seen_hp_pos = HashSet::new();
    for hp in &hull.hardpoints {
        if hp.id.is_empty() {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: "hardpoint id must not be empty".to_string(),
            });
        }
        if hardpoints_by_id.insert(hp.id.as_str(), hp).is_some() {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!("duplicate hardpoint id `{}`", hp.id),
            });
        }
        if !seen_hp_pos.insert(hp.grid_pos) {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!(
                    "duplicate hardpoint position ({}, {})",
                    hp.grid_pos.x(),
                    hp.grid_pos.y()
                ),
            });
        }
        if !hp.mount_facing_deg.is_finite() {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!("hardpoint `{}` mount_facing_deg must be finite", hp.id),
            });
        }
        if !hp.max_swivel_arc_deg.is_finite() || !(0.0..=360.0).contains(&hp.max_swivel_arc_deg) {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!(
                    "hardpoint `{}` max_swivel_arc_deg must be finite and in [0.0, 360.0]",
                    hp.id
                ),
            });
        }
        let hx = usize::from(hp.grid_pos.x());
        let hy = usize::from(hp.grid_pos.y());
        if hx >= width || hy >= height {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!("hardpoint `{}` at ({hx}, {hy}) is out of bounds", hp.id),
            });
        }
        if tile_kinds[hy * width + hx] != TileKind::Hardpoint {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!(
                    "hardpoint `{}` at ({hx}, {hy}) must land on a Hardpoint (`H`) tile",
                    hp.id
                ),
            });
        }
    }

    let mut occupied = vec![false; width * height];
    let mut bound_hardpoints: HashSet<&str> = HashSet::new();
    for entry in &hull.factory_loadout {
        let sub = submodules.get(&entry.submodule_id).ok_or_else(|| {
            DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!(
                    "factory_loadout references unknown submodule `{}`",
                    entry.submodule_id
                ),
            }
        })?;
        let start_x = usize::from(entry.grid_pos.x());
        let start_y = usize::from(entry.grid_pos.y());
        let end_x = start_x + usize::from(sub.footprint.width);
        let end_y = start_y + usize::from(sub.footprint.height);
        if end_x > width || end_y > height {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!(
                    "factory_loadout `{}` at ({start_x}, {start_y}) exceeds grid bounds",
                    entry.submodule_id
                ),
            });
        }
        for ty in start_y..end_y {
            for tx in start_x..end_x {
                let idx = ty * width + tx;
                if tile_kinds[idx] != TileKind::Floor {
                    return Err(DataLoadError::InvalidHullDefinition {
                        hull_id: hull.id.clone(),
                        reason: format!(
                            "factory_loadout `{}` tile ({tx}, {ty}) must be Floor (`.`)",
                            entry.submodule_id
                        ),
                    });
                }
                if occupied[idx] {
                    return Err(DataLoadError::InvalidHullDefinition {
                        hull_id: hull.id.clone(),
                        reason: format!(
                            "factory_loadout `{}` overlaps another submodule at ({tx}, {ty})",
                            entry.submodule_id
                        ),
                    });
                }
                occupied[idx] = true;
            }
        }

        if sub.category == SubmoduleCategory::Weapon {
            let hp_id = entry.hardpoint_id.as_deref().ok_or_else(|| {
                DataLoadError::InvalidHullDefinition {
                    hull_id: hull.id.clone(),
                    reason: format!(
                        "Weapon factory_loadout `{}` must specify hardpoint_id",
                        entry.submodule_id
                    ),
                }
            })?;
            let hp = hardpoints_by_id.get(hp_id).copied().ok_or_else(|| {
                DataLoadError::InvalidHullDefinition {
                    hull_id: hull.id.clone(),
                    reason: format!(
                        "factory_loadout `{}` references unknown hardpoint `{hp_id}`",
                        entry.submodule_id
                    ),
                }
            })?;
            if !bound_hardpoints.insert(hp_id) {
                return Err(DataLoadError::InvalidHullDefinition {
                    hull_id: hull.id.clone(),
                    reason: format!("hardpoint `{hp_id}` is linked by multiple submodules"),
                });
            }
            if !hp.slot_type.is_weapon_slot() {
                return Err(DataLoadError::InvalidHullDefinition {
                    hull_id: hull.id.clone(),
                    reason: format!(
                        "Weapon `{}` cannot link to non-weapon hardpoint `{hp_id}` ({:?})",
                        entry.submodule_id, hp.slot_type
                    ),
                });
            }
            let weapon_spec =
                sub.weapon_spec
                    .as_ref()
                    .ok_or_else(|| DataLoadError::InvalidHullDefinition {
                        hull_id: hull.id.clone(),
                        reason: format!("Weapon `{}` missing weapon_spec", entry.submodule_id),
                    })?;
            if !hp.allowed_mounts.allows(weapon_spec.mount_kind) {
                return Err(DataLoadError::InvalidHullDefinition {
                    hull_id: hull.id.clone(),
                    reason: format!(
                        "Weapon `{}` ({:?}) violates hardpoint `{hp_id}` allowed_mounts ({:?})",
                        entry.submodule_id, weapon_spec.mount_kind, hp.allowed_mounts
                    ),
                });
            }
            if !hp.slot_type.accepts_weapon_slot(weapon_spec.slot_type) {
                return Err(DataLoadError::InvalidHullDefinition {
                    hull_id: hull.id.clone(),
                    reason: format!(
                        "Weapon `{}` slot {:?} does not fit hardpoint `{hp_id}` slot {:?}",
                        entry.submodule_id, weapon_spec.slot_type, hp.slot_type
                    ),
                });
            }
            let effective_arc = hp.max_swivel_arc_deg.min(weapon_spec.swivel_arc_deg);
            if !effective_arc.is_finite() || !(0.0..=360.0).contains(&effective_arc) {
                return Err(DataLoadError::InvalidHullDefinition {
                    hull_id: hull.id.clone(),
                    reason: format!(
                        "Weapon `{}` on `{hp_id}` has invalid effective swivel arc {effective_arc}",
                        entry.submodule_id
                    ),
                });
            }
        } else if entry.hardpoint_id.is_some() {
            return Err(DataLoadError::InvalidHullDefinition {
                hull_id: hull.id.clone(),
                reason: format!(
                    "non-Weapon factory_loadout `{}` cannot specify hardpoint_id",
                    entry.submodule_id
                ),
            });
        }
    }

    Ok(())
}

fn build_and_validate_drones(
    list: Vec<DroneDef>,
) -> Result<HashMap<String, DroneDef>, DataLoadError> {
    let mut map = HashMap::with_capacity(list.len());
    for drone in list {
        if drone.id.is_empty() {
            return Err(DataLoadError::InvalidDroneDefinition {
                drone_id: String::new(),
                reason: "drone id must not be empty".to_string(),
            });
        }
        if map.contains_key(&drone.id) {
            return Err(DataLoadError::DuplicateId {
                kind: "drone",
                id: drone.id,
            });
        }
        if drone.display_name.trim().is_empty() {
            return Err(DataLoadError::InvalidDroneDefinition {
                drone_id: drone.id.clone(),
                reason: "display_name must not be empty".to_string(),
            });
        }
        if !validate_positive_finite(drone.hull_hp) {
            return Err(DataLoadError::InvalidDroneDefinition {
                drone_id: drone.id.clone(),
                reason: "hull_hp must be finite and > 0.0".to_string(),
            });
        }
        if !validate_positive_finite(drone.radius) {
            return Err(DataLoadError::InvalidDroneDefinition {
                drone_id: drone.id.clone(),
                reason: "radius must be finite and > 0.0".to_string(),
            });
        }
        if !validate_non_negative_finite(drone.max_speed) {
            return Err(DataLoadError::InvalidDroneDefinition {
                drone_id: drone.id.clone(),
                reason: "max_speed must be finite and >= 0.0".to_string(),
            });
        }
        if matches!(
            drone.behavior,
            DroneBehavior::PatrolTurret | DroneBehavior::HostileGunship
        ) && drone.max_speed <= 0.0
        {
            return Err(DataLoadError::InvalidDroneDefinition {
                drone_id: drone.id.clone(),
                reason: "mobile drone behaviors must have max_speed > 0.0".to_string(),
            });
        }
        if !validate_non_negative_finite(drone.turn_rate_deg_per_sec) {
            return Err(DataLoadError::InvalidDroneDefinition {
                drone_id: drone.id.clone(),
                reason: "turn_rate_deg_per_sec must be finite and >= 0.0".to_string(),
            });
        }
        if let Some(cap) = drone.shield_arc_capacity
            && !validate_positive_finite(cap)
        {
            return Err(DataLoadError::InvalidDroneDefinition {
                drone_id: drone.id.clone(),
                reason: "shield_arc_capacity must be finite and > 0.0 when Some".to_string(),
            });
        }
        if !validate_non_negative_finite(drone.shield_recharge_per_sec) {
            return Err(DataLoadError::InvalidDroneDefinition {
                drone_id: drone.id.clone(),
                reason: "shield_recharge_per_sec must be finite and >= 0.0".to_string(),
            });
        }

        let mut seen_weapon_ids = HashSet::new();
        for weapon in &drone.weapons {
            if weapon.id.is_empty() {
                return Err(DataLoadError::InvalidDroneDefinition {
                    drone_id: drone.id.clone(),
                    reason: "drone weapon id must not be empty".to_string(),
                });
            }
            if !seen_weapon_ids.insert(weapon.id.as_str()) {
                return Err(DataLoadError::InvalidDroneDefinition {
                    drone_id: drone.id.clone(),
                    reason: format!("duplicate drone weapon id `{}`", weapon.id),
                });
            }
            if !weapon.mount_facing_deg.is_finite() {
                return Err(DataLoadError::InvalidDroneDefinition {
                    drone_id: drone.id.clone(),
                    reason: format!("weapon `{}` mount_facing_deg must be finite", weapon.id),
                });
            }
            validate_weapon_bounds(
                "drone weapon",
                &format!("{}:{}", drone.id, weapon.id),
                WeaponBoundsView {
                    swivel_arc_deg: weapon.swivel_arc_deg,
                    slew_rate_deg_per_sec: weapon.slew_rate_deg_per_sec,
                    alignment_tolerance_deg: weapon.alignment_tolerance_deg,
                    range: weapon.range,
                    projectile_speed: weapon.projectile_speed,
                    cooldown_secs: weapon.cooldown_secs,
                    damage: weapon.damage,
                    armor_penetration: weapon.armor_penetration,
                    scar_impulse: weapon.scar_impulse,
                    shield_penetration_mult: weapon.shield_penetration_mult,
                    shield_drain_mult: weapon.shield_drain_mult,
                },
            )
            .map_err(|reason| DataLoadError::InvalidDroneDefinition {
                drone_id: drone.id.clone(),
                reason,
            })?;
            if !validate_non_negative_finite(weapon.heat_per_shot) {
                return Err(DataLoadError::InvalidDroneDefinition {
                    drone_id: drone.id.clone(),
                    reason: format!(
                        "weapon `{}` heat_per_shot must be finite and >= 0.0",
                        weapon.id
                    ),
                });
            }
        }

        if let Some(path) = &drone.sprite_path {
            validate_sprite_path(path)?;
        }

        map.insert(drone.id.clone(), drone);
    }
    Ok(map)
}

/// Validates that an asset path uses forward slashes and lowercase `snake_case` segments
/// per Cross-Platform Invariant 1.
pub fn validate_asset_path(path: &str) -> Result<(), DataLoadError> {
    if path.is_empty() {
        return Err(DataLoadError::InvalidAssetPath {
            path: path.to_string(),
            reason: "path must not be empty".to_string(),
        });
    }
    if path.contains('\\') {
        return Err(DataLoadError::InvalidAssetPath {
            path: path.to_string(),
            reason: "backslashes are forbidden; use forward slashes `/`".to_string(),
        });
    }
    if path.starts_with('/') || path.ends_with('/') {
        return Err(DataLoadError::InvalidAssetPath {
            path: path.to_string(),
            reason: "path must be relative without leading or trailing `/`".to_string(),
        });
    }
    if path.contains(':') {
        return Err(DataLoadError::InvalidAssetPath {
            path: path.to_string(),
            reason: "drive letters and colons are forbidden".to_string(),
        });
    }

    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." || segment.contains("..") {
            return Err(DataLoadError::InvalidAssetPath {
                path: path.to_string(),
                reason: format!("invalid path segment `{segment}`"),
            });
        }
        if segment.starts_with('.') || segment.ends_with('.') {
            return Err(DataLoadError::InvalidAssetPath {
                path: path.to_string(),
                reason: format!("segment `{segment}` must not start or end with `.`"),
            });
        }
        if !segment
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.'))
        {
            return Err(DataLoadError::InvalidAssetPath {
                path: path.to_string(),
                reason: format!(
                    "segment `{segment}` must be lowercase ASCII snake_case (`a-z`, `0-9`, `_`, `.`)"
                ),
            });
        }
    }

    Ok(())
}

fn verify_relative_dir_casing(dir: &str) -> Result<(), DataLoadError> {
    verify_relative_path_casing(dir, false)
}

fn verify_relative_path_casing(path: &str, expect_file: bool) -> Result<(), DataLoadError> {
    verify_relative_path_casing_under(Path::new("."), path, expect_file)
}

fn verify_relative_path_casing_under(
    root: &Path,
    path: &str,
    expect_file: bool,
) -> Result<(), DataLoadError> {
    let mut current = root.to_path_buf();
    let segments: Vec<&str> = path.split('/').collect();
    for (idx, segment) in segments.iter().enumerate() {
        let is_last = idx + 1 == segments.len();
        let entries = fs::read_dir(&current).map_err(|err| DataLoadError::IoError {
            path: path.to_string(),
            message: err.to_string(),
        })?;
        let matched = entries
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_str() == Some(*segment));
        let Some(entry) = matched else {
            return Err(DataLoadError::IoError {
                path: path.to_string(),
                message: format!(
                    "path segment `{segment}` missing or has non-exact filename casing"
                ),
            });
        };
        if is_last && expect_file && !entry.path().is_file() {
            return Err(DataLoadError::IoError {
                path: path.to_string(),
                message: format!("expected sprite file `{path}` on disk"),
            });
        }
        current.push(segment);
    }
    Ok(())
}

fn verify_registry_sprite_paths(registry: &DataRegistry) -> Result<(), DataLoadError> {
    registry.verify_sprite_paths_under(Path::new("."))
}

fn read_exact_filename(dir: &Path, expected_name: &str) -> Result<String, DataLoadError> {
    let full_path = dir.join(expected_name);
    let display = full_path.to_string_lossy().into_owned();
    let entries = fs::read_dir(dir).map_err(|err| DataLoadError::IoError {
        path: display.clone(),
        message: err.to_string(),
    })?;
    let exact_match = entries
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_str() == Some(expected_name));
    if !exact_match {
        return Err(DataLoadError::IoError {
            path: display,
            message: format!(
                "file `{expected_name}` missing or has non-exact filename casing on disk"
            ),
        });
    }
    fs::read_to_string(&full_path).map_err(|err| DataLoadError::IoError {
        path: display,
        message: err.to_string(),
    })
}
