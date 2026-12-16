//! RON catalog definitions, cross-reference validation, and asset path enforcement.

use crate::components::{
    CrewStatModifiers, GridPos, GridSize, HardpointSlotType, HullClass, MAX_CREW_STAT_MULT,
    MIN_CREW_NONNEG_MULT, MIN_CREW_POSITIVE_MULT, SubmoduleCategory, TileKind,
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
}

/// Recommended crew capacity metadata for a hull frame.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct CrewRecommendation {
    pub min: u16,
    pub optimal: u16,
    pub max_life_support_rating: u16,
}

/// Hardpoint mount definition within a hull catalog entry.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct HardpointDef {
    pub id: String,
    pub slot_type: HardpointSlotType,
    pub grid_pos: GridPos,
}

/// Pre-installed factory submodule placement on a turnkey hull.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct FactoryLoadoutEntry {
    pub submodule_id: String,
    pub grid_pos: GridPos,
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
    pub sprite_path: Option<String>,
}

/// Validated in-memory catalog of manufacturers, hulls, submodules, gases, and species.
#[derive(Resource, Debug, Clone, Default)]
pub struct DataRegistry {
    pub manufacturers: HashMap<String, ManufacturerDef>,
    pub hulls: HashMap<String, HullDef>,
    pub submodules: HashMap<String, SubmoduleDef>,
    pub gases: HashMap<String, GasDef>,
    pub species: HashMap<String, SpeciesDef>,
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
        Self::load_from_dir_unvalidated_root(Path::new(dir))
    }

    /// Loads and validates `manufacturers.ron`, `hulls.ron`, `submodules.ron`, `gases.ron`,
    /// and `species.ron` from `dir`, verifying exact on-disk filename casing for each catalog file.
    pub fn load_from_dir_unvalidated_root(dir: &Path) -> Result<Self, DataLoadError> {
        let mfg_ron = read_exact_filename(dir, "manufacturers.ron")?;
        let hulls_ron = read_exact_filename(dir, "hulls.ron")?;
        let subs_ron = read_exact_filename(dir, "submodules.ron")?;
        let gases_ron = read_exact_filename(dir, "gases.ron")?;
        let species_ron = read_exact_filename(dir, "species.ron")?;
        Self::from_ron_strs(&mfg_ron, &hulls_ron, &subs_ron, &gases_ron, &species_ron)
    }

    /// Parses and validates all catalog tables from RON strings, enforcing ADR-003
    /// manufacturer specialization, ADR-004 gas references, ADR-005 species definitions,
    /// and Cross-Platform Invariant 1 asset paths.
    pub fn from_ron_strs(
        manufacturers_ron: &str,
        hulls_ron: &str,
        submodules_ron: &str,
        gases_ron: &str,
        species_ron: &str,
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

        let manufacturers = build_manufacturer_map(mfg_list)?;
        let gases = build_gas_map(gas_list)?;
        let submodules = build_and_validate_submodules(submodule_list, &manufacturers, &gases)?;
        let hulls = build_and_validate_hulls(hull_list, &manufacturers, &submodules)?;
        let species = build_and_validate_species(species_list, &gases)?;

        Ok(Self {
            manufacturers,
            hulls,
            submodules,
            gases,
            species,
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

fn build_and_validate_submodules(
    list: Vec<SubmoduleDef>,
    manufacturers: &HashMap<String, ManufacturerDef>,
    gases: &HashMap<String, GasDef>,
) -> Result<HashMap<String, SubmoduleDef>, DataLoadError> {
    let mut map = HashMap::with_capacity(list.len());
    for sub in list {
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
        validate_gas_rate_map(&sub.id, "gas_generation", &sub.gas_generation, gases)?;
        validate_gas_rate_map(&sub.id, "gas_scrubbing", &sub.gas_scrubbing, gases)?;
        if let Some(path) = &sub.sprite_path {
            validate_asset_path(path)?;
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
        if let Some(path) = &hull.sprite_path {
            validate_asset_path(path)?;
        }
        validate_hull_grid(&hull, submodules)?;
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

    let mut seen_hp_ids = HashSet::new();
    let mut seen_hp_pos = HashSet::new();
    for hp in &hull.hardpoints {
        if !seen_hp_ids.insert(hp.id.as_str()) {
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
    }

    Ok(())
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
    let mut current = std::path::PathBuf::from(".");
    for segment in dir.split('/') {
        let entries = fs::read_dir(&current).map_err(|err| DataLoadError::IoError {
            path: dir.to_string(),
            message: err.to_string(),
        })?;
        let found = entries
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_str() == Some(segment));
        if !found {
            return Err(DataLoadError::IoError {
                path: dir.to_string(),
                message: format!(
                    "directory segment `{segment}` missing or has non-exact filename casing"
                ),
            });
        }
        current.push(segment);
    }
    Ok(())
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
