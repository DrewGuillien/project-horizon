//! Core ECS components for Project Horizon.
//!
//! Authoritative simulation state lives in pure `serde`-serializable components
//! decoupled from rendering and UI.

pub mod deckplan;
pub use deckplan::*;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::f32::consts::PI;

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

/// Functional categories for ship submodules (ADR-003, ADR-006).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubmoduleCategory {
    Reactor,
    LifeSupport,
    Medbay,
    Helm,
    FireControl,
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
    LargeWeapon,
    SpinalWeapon,
    MainThruster,
    UtilityPod,
}

impl HardpointSlotType {
    /// Returns `true` if this hardpoint slot accepts exterior weapons.
    #[inline]
    pub const fn is_weapon_slot(self) -> bool {
        matches!(
            self,
            Self::SmallWeapon | Self::MediumWeapon | Self::LargeWeapon | Self::SpinalWeapon
        )
    }

    /// Returns `true` if a weapon built for `weapon_slot` fits inside this hardpoint slot.
    #[inline]
    pub const fn accepts_weapon_slot(self, weapon_slot: Self) -> bool {
        matches!(
            (self, weapon_slot),
            (Self::SmallWeapon, Self::SmallWeapon)
                | (Self::MediumWeapon, Self::SmallWeapon | Self::MediumWeapon)
                | (
                    Self::LargeWeapon,
                    Self::SmallWeapon | Self::MediumWeapon | Self::LargeWeapon
                )
                | (Self::SpinalWeapon, Self::SpinalWeapon)
        )
    }
}

/// Mount compatibility constraint declared on a hull `HardpointDef` / `HardpointMount` (ADR-007).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AllowedMountKind {
    Fixed,
    Turret,
    #[default]
    Any,
}

impl AllowedMountKind {
    /// Returns `true` if `mount_kind` is allowed on this hardpoint.
    #[inline]
    pub const fn allows(self, mount_kind: MountKind) -> bool {
        match self {
            Self::Fixed => matches!(mount_kind, MountKind::Fixed),
            Self::Turret => matches!(mount_kind, MountKind::Turret),
            Self::Any => true,
        }
    }
}

/// Physical mount architecture of an exterior weapon submodule (ADR-007).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MountKind {
    Fixed,
    Turret,
}

/// Tactical weapon specialization governing slewing and `FireAtWill` priority (ADR-007).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WeaponRole {
    PointDefense,
    AntiSmallCraft,
    AntiLargeCraft,
    AllPurpose,
}

/// Damage delivery archetype determining shield, armor, thermal, and interior effects (ADR-007).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DamageProfile {
    Kinetic,
    Thermal,
}

/// Behavioral AI profile for Phase 2 target & combat drones (`assets/data/drones.ron`, ADR-008).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DroneBehavior {
    StationaryTarget,
    PatrolTurret,
    HostileGunship,
}

/// Directional flight-assist thruster capabilities (`SubmoduleCategory::Thruster`, ADR-006).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ThrusterSpec {
    pub thrust_kn: f32,
    pub angular_torque_knm: f32,
}

/// 4-arc directional shield generator capabilities (`SubmoduleCategory::Shield`, ADR-007).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ShieldSpec {
    pub max_arc_capacity: f32,
    pub recharge_per_sec: f32,
    pub recharge_delay_secs: f32,
}

/// Exterior weapon mount, slewing, and ballistic/thermal performance spec (`SubmoduleCategory::Weapon`, ADR-007).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct WeaponSpec {
    pub slot_type: HardpointSlotType,
    pub mount_kind: MountKind,
    pub weapon_role: WeaponRole,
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
    pub heat_per_shot: f32,
}

/// Unique persistent ID used across save files instead of ephemeral Bevy `Entity` IDs.
#[derive(Component, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct HardpointMount {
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

/// Default maximum thermal load threshold before a `Submodule` overheats (`ADR-007`).
pub const DEFAULT_SUBMODULE_MAX_HEAT: f32 = 100.0;

fn default_submodule_max_heat() -> f32 {
    DEFAULT_SUBMODULE_MAX_HEAT
}

/// Per-submodule thermal load tracking overheat throttling and tile fire risk (`ADR-007`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(default)]
pub struct ThermalState {
    pub heat: f32,
    #[serde(default = "default_submodule_max_heat")]
    pub max_heat: f32,
    pub overheated: bool,
}

impl Default for ThermalState {
    fn default() -> Self {
        Self {
            heat: 0.0,
            max_heat: DEFAULT_SUBMODULE_MAX_HEAT,
            overheated: false,
        }
    }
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
    #[serde(default)]
    pub supports_automation: bool,
    #[serde(default)]
    pub hardpoint_id: Option<String>,
    pub active: bool,
    /// Derived brownout flag set when connected reactor-island demand exceeds MW supply (`ADR-002`).
    ///
    /// Distinct from manual breaker state (`active == false`) and conduit disconnection
    /// (`ShipTile::power_connected == false`). Never mutates `active`.
    #[serde(default)]
    pub power_shed: bool,
    #[serde(default = "default_submodule_health")]
    pub health: f32,
    #[serde(default)]
    pub thermal: ThermalState,
}

/// Default category priority ordering (highest priority first) for `ShipPowerPolicy` (`ADR-002`).
///
/// Exact preset names and default orderings remain open for `/design` and `/playtest` tuning.
pub const DEFAULT_POWER_CATEGORY_ORDER: [SubmoduleCategory; 11] = [
    SubmoduleCategory::LifeSupport,
    SubmoduleCategory::Helm,
    SubmoduleCategory::Thruster,
    SubmoduleCategory::Shield,
    SubmoduleCategory::FireControl,
    SubmoduleCategory::Weapon,
    SubmoduleCategory::BusAdapter,
    SubmoduleCategory::Medbay,
    SubmoduleCategory::CargoBay,
    SubmoduleCategory::JumpDrive,
    SubmoduleCategory::Reactor,
];

fn default_power_category_order() -> Vec<SubmoduleCategory> {
    DEFAULT_POWER_CATEGORY_ORDER.to_vec()
}

/// Macro power-priority preset for rapid crisis MW shifting (`ADR-002`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PowerPolicyPreset {
    #[default]
    Balanced,
    Combat,
    Escape,
    EmergencyLifeSupport,
    Custom,
}

impl PowerPolicyPreset {
    /// Returns the category priority ordering (highest priority first) for this preset.
    pub fn category_order(self) -> Vec<SubmoduleCategory> {
        match self {
            Self::Balanced | Self::Custom => DEFAULT_POWER_CATEGORY_ORDER.to_vec(),
            Self::Combat => vec![
                SubmoduleCategory::Shield,
                SubmoduleCategory::FireControl,
                SubmoduleCategory::Weapon,
                SubmoduleCategory::Helm,
                SubmoduleCategory::Thruster,
                SubmoduleCategory::BusAdapter,
                SubmoduleCategory::LifeSupport,
                SubmoduleCategory::Medbay,
                SubmoduleCategory::CargoBay,
                SubmoduleCategory::JumpDrive,
                SubmoduleCategory::Reactor,
            ],
            Self::Escape => vec![
                SubmoduleCategory::Helm,
                SubmoduleCategory::Thruster,
                SubmoduleCategory::Shield,
                SubmoduleCategory::BusAdapter,
                SubmoduleCategory::LifeSupport,
                SubmoduleCategory::FireControl,
                SubmoduleCategory::Weapon,
                SubmoduleCategory::Medbay,
                SubmoduleCategory::CargoBay,
                SubmoduleCategory::JumpDrive,
                SubmoduleCategory::Reactor,
            ],
            Self::EmergencyLifeSupport => vec![
                SubmoduleCategory::LifeSupport,
                SubmoduleCategory::Medbay,
                SubmoduleCategory::Helm,
                SubmoduleCategory::BusAdapter,
                SubmoduleCategory::Thruster,
                SubmoduleCategory::Shield,
                SubmoduleCategory::FireControl,
                SubmoduleCategory::Weapon,
                SubmoduleCategory::CargoBay,
                SubmoduleCategory::JumpDrive,
                SubmoduleCategory::Reactor,
            ],
        }
    }
}

/// Optional per-submodule priority override tier relative to category-level ordering (`ADR-002`).
///
/// Lower rank receives MW first during a deficit (`Critical` allocated before `Low`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PowerPriorityOverride {
    Critical,
    High,
    Normal,
    Low,
}

impl PowerPriorityOverride {
    /// Numeric sort tier (`0` highest priority, `3` lowest priority).
    #[inline]
    pub const fn tier_rank(self) -> u8 {
        match self {
            Self::Critical => 0,
            Self::High => 1,
            Self::Normal => 2,
            Self::Low => 3,
        }
    }
}

const fn fallback_category_rank(category: SubmoduleCategory) -> u16 {
    match category {
        SubmoduleCategory::LifeSupport => 0,
        SubmoduleCategory::Helm => 1,
        SubmoduleCategory::Thruster => 2,
        SubmoduleCategory::Shield => 3,
        SubmoduleCategory::FireControl => 4,
        SubmoduleCategory::Weapon => 5,
        SubmoduleCategory::BusAdapter => 6,
        SubmoduleCategory::Medbay => 7,
        SubmoduleCategory::CargoBay => 8,
        SubmoduleCategory::JumpDrive => 9,
        SubmoduleCategory::Reactor => 10,
    }
}

/// Authoritative per-ship MW power-allocation policy supporting two-tier control:
/// macro presets/category ordering plus per-submodule priority overrides (`ADR-002`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct ShipPowerPolicy {
    pub preset: PowerPolicyPreset,
    #[serde(default = "default_power_category_order")]
    pub category_order: Vec<SubmoduleCategory>,
    #[serde(default)]
    pub submodule_overrides: HashMap<PersistentId, PowerPriorityOverride>,
}

impl Default for ShipPowerPolicy {
    fn default() -> Self {
        Self::from_preset(PowerPolicyPreset::Balanced)
    }
}

impl ShipPowerPolicy {
    /// Builds a `ShipPowerPolicy` initialized to `preset`'s category ordering with no overrides.
    pub fn from_preset(preset: PowerPolicyPreset) -> Self {
        Self {
            preset,
            category_order: preset.category_order(),
            submodule_overrides: HashMap::new(),
        }
    }

    /// Returns the deterministic category rank (`0` = highest priority).
    pub fn category_rank(&self, category: SubmoduleCategory) -> u16 {
        if let Some(pos) = self.category_order.iter().position(|&c| c == category) {
            u16::try_from(pos).unwrap_or(u16::MAX)
        } else {
            let base = u16::try_from(self.category_order.len()).unwrap_or(u16::MAX);
            base.saturating_add(fallback_category_rank(category))
        }
    }

    /// Returns the total deterministic allocation sort key `(tier_rank, category_rank, persistent_id)`.
    ///
    /// Smaller keys receive MW first; larger keys are load-shed first.
    pub fn priority_key(
        &self,
        sub_pid: PersistentId,
        category: SubmoduleCategory,
    ) -> (u8, u16, u64) {
        let tier = self
            .submodule_overrides
            .get(&sub_pid)
            .copied()
            .map_or(PowerPriorityOverride::Normal.tier_rank(), |ov| {
                ov.tier_rank()
            });
        (tier, self.category_rank(category), sub_pid.0)
    }

    /// Sets or clears a per-submodule priority override (`None` restores category default).
    ///
    /// Returns `true` if the override map changed.
    pub fn set_override(
        &mut self,
        sub_pid: PersistentId,
        priority: Option<PowerPriorityOverride>,
    ) -> bool {
        match priority {
            Some(ov) => self.submodule_overrides.insert(sub_pid, ov) != Some(ov),
            None => self.submodule_overrides.remove(&sub_pid).is_some(),
        }
    }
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

    /// Returns `true` if this tile kind holds interior atmosphere (`Floor`, `Corridor`, `BulkheadDoor`, `Airlock`).
    #[inline]
    pub const fn is_pressurized(self) -> bool {
        matches!(
            self,
            Self::Floor | Self::Corridor | Self::BulkheadDoor | Self::Airlock
        )
    }

    /// Default maximum structural integrity for this tile kind.
    #[inline]
    pub const fn default_max_integrity(self) -> f32 {
        match self {
            Self::HullWall => 120.0,
            Self::Hardpoint => 140.0,
            Self::BulkheadDoor | Self::Airlock => 80.0,
            Self::Floor | Self::Corridor => 60.0,
        }
    }

    /// Default exterior/structural armor value for this tile kind.
    #[inline]
    pub const fn default_armor(self) -> f32 {
        match self {
            Self::HullWall => 25.0,
            Self::Hardpoint => 30.0,
            Self::Airlock => 10.0,
            Self::BulkheadDoor => 5.0,
            Self::Floor | Self::Corridor => 0.0,
        }
    }
}

/// Default structural integrity used when deserializing legacy `ShipTile` RON without integrity fields.
pub const DEFAULT_TILE_MAX_INTEGRITY: f32 = 100.0;

/// Maximum persistent Deep Scar severity level (`0` = clean, `1..=3` = drydock required) (`ADR-007`).
pub const MAX_DEEP_SCAR_LEVEL: u8 = 3;

/// Effective maximum structural integrity multipliers for `deep_scar_level` `0..=3`.
pub const DEEP_SCAR_INTEGRITY_CAP_MULTS: [f32; 4] = [1.0, 0.85, 0.70, 0.50];

/// Persistent conduit reliability multipliers for `deep_scar_level` `0..=3`.
pub const DEEP_SCAR_CONDUIT_RELIABILITY_MULTS: [f32; 4] = [1.0, 0.75, 0.50, 0.25];

/// Cumulative `scar_stress` threshold required to advance one `deep_scar_level` (`0->1->2->3`).
pub const DEEP_SCAR_STRESS_THRESHOLD: f32 = 1.0;

/// Persistent slow atmospheric leak rate (% total gas / s) per unit `deep_scar_level` (`1..=3`).
pub const DEEP_SCAR_GAS_LEAK_RATE_PER_LEVEL: f32 = 1.0;

fn default_tile_max_integrity() -> f32 {
    DEFAULT_TILE_MAX_INTEGRITY
}

fn default_tile_integrity() -> f32 {
    DEFAULT_TILE_MAX_INTEGRITY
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
    #[serde(default = "default_tile_integrity")]
    pub integrity: f32,
    #[serde(default = "default_tile_max_integrity")]
    pub max_integrity: f32,
    #[serde(default)]
    pub armor: f32,
    /// Persistent fatigue accumulator toward the next `deep_scar_level` threshold (`ADR-007`).
    #[serde(default)]
    pub scar_stress: f32,
}

impl ShipTile {
    /// Creates a pristine, unpressurized tile with default structural integrity and armor for `kind`.
    pub fn new(kind: TileKind) -> Self {
        let max_integrity = kind.default_max_integrity();
        Self {
            kind,
            door_open: false,
            gases: HashMap::new(),
            fire_intensity: 0.0,
            power_connected: false,
            conduit_intact: kind.supports_conduit(),
            breach_severity: 0.0,
            deep_scar_level: 0,
            submodule_id: None,
            integrity: max_integrity,
            max_integrity,
            armor: kind.default_armor(),
            scar_stress: 0.0,
        }
    }

    /// Returns `deep_scar_level` clamped to `0..=MAX_DEEP_SCAR_LEVEL`.
    #[inline]
    pub const fn clamped_deep_scar_level(&self) -> u8 {
        if self.deep_scar_level > MAX_DEEP_SCAR_LEVEL {
            MAX_DEEP_SCAR_LEVEL
        } else {
            self.deep_scar_level
        }
    }

    /// Returns the effective maximum structural integrity after applying persistent Deep Scar caps.
    #[inline]
    pub fn effective_max_integrity(&self) -> f32 {
        let base = if self.max_integrity.is_finite() && self.max_integrity > 0.0 {
            self.max_integrity
        } else {
            0.0
        };
        let mult = DEEP_SCAR_INTEGRITY_CAP_MULTS[usize::from(self.clamped_deep_scar_level())];
        base * mult
    }

    /// Returns the persistent conduit reliability multiplier (`1.0` clean, degraded by Deep Scars `1..=3`).
    #[inline]
    pub fn conduit_reliability(&self) -> f32 {
        DEEP_SCAR_CONDUIT_RELIABILITY_MULTS[usize::from(self.clamped_deep_scar_level())]
    }

    /// Increments `deep_scar_level` by `levels` (clamped to `MAX_DEEP_SCAR_LEVEL`),
    /// never regressing, and clamps `integrity` to the new `effective_max_integrity()`.
    ///
    /// Returns `true` if `deep_scar_level` increased.
    pub fn apply_deep_scar_increment(&mut self, levels: u8) -> bool {
        let prev = self.clamped_deep_scar_level();
        let next = prev.saturating_add(levels).min(MAX_DEEP_SCAR_LEVEL);
        self.deep_scar_level = next;
        let cap = self.effective_max_integrity();
        if !self.integrity.is_finite() || self.integrity < 0.0 {
            self.integrity = 0.0;
        } else if self.integrity > cap {
            self.integrity = cap;
        }
        next > prev
    }

    /// Accumulates `delta` structural stress toward the next Deep Scar threshold, advancing
    /// `deep_scar_level` deterministically (clamped to `MAX_DEEP_SCAR_LEVEL`).
    ///
    /// Returns the number of Deep Scar levels gained (`0..=3`).
    pub fn add_scar_stress(&mut self, delta: f32) -> u8 {
        let current = self.clamped_deep_scar_level();
        self.deep_scar_level = current;
        if current >= MAX_DEEP_SCAR_LEVEL {
            self.scar_stress = 0.0;
            let cap = self.effective_max_integrity();
            if !self.integrity.is_finite() || self.integrity < 0.0 {
                self.integrity = 0.0;
            } else if self.integrity > cap {
                self.integrity = cap;
            }
            return 0;
        }
        if !delta.is_finite() || delta <= 0.0 {
            return 0;
        }
        let prev_stress = if self.scar_stress.is_finite() && self.scar_stress > 0.0 {
            self.scar_stress
        } else {
            0.0
        };
        let mut stress = prev_stress + delta;
        let mut gained: u8 = 0;
        while stress >= DEEP_SCAR_STRESS_THRESHOLD
            && current.saturating_add(gained) < MAX_DEEP_SCAR_LEVEL
        {
            stress -= DEEP_SCAR_STRESS_THRESHOLD;
            gained = gained.saturating_add(1);
        }
        if gained > 0 {
            self.apply_deep_scar_increment(gained);
        }
        self.scar_stress = if self.deep_scar_level >= MAX_DEEP_SCAR_LEVEL {
            0.0
        } else {
            stress.clamp(0.0, DEEP_SCAR_STRESS_THRESHOLD)
        };
        gained
    }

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
    ManStation(PersistentId),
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

/// Authoritative 2D world pose for a ship or space entity (`ADR-006`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct SpaceTransform {
    pub x: f64,
    pub y: f64,
    pub rotation: f32,
}

/// Authoritative 2D linear and angular velocity for a ship or space entity (`ADR-006`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct SpaceVelocity {
    pub vx: f32,
    pub vy: f32,
    pub angular_vel: f32,
}

/// Attitude control mode during Bezier autopilot execution (`ADR-006`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FacingMode {
    #[default]
    FollowTangent,
    LockTargetBearing(Option<PersistentId>),
}

/// Single cubic Bezier curve segment with a waypoint target speed (`ADR-006`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct BezierSegment {
    pub p0: [f32; 2],
    pub c1: [f32; 2],
    pub c2: [f32; 2],
    pub p1: [f32; 2],
    pub target_speed: f32,
}

impl BezierSegment {
    /// Evaluates the cubic Bezier curve position at `t` in `[0.0, 1.0]`.
    pub fn evaluate(&self, t: f32) -> [f32; 2] {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let u = 1.0 - t;
        let u2 = u * u;
        let t2 = t * t;
        let b0 = u2 * u;
        let b1 = 3.0 * u2 * t;
        let b2 = 3.0 * u * t2;
        let b3 = t2 * t;
        [
            b0 * self.p0[0] + b1 * self.c1[0] + b2 * self.c2[0] + b3 * self.p1[0],
            b0 * self.p0[1] + b1 * self.c1[1] + b2 * self.c2[1] + b3 * self.p1[1],
        ]
    }

    /// Evaluates the first derivative `B'(t)` of the cubic Bezier curve at `t` in `[0.0, 1.0]`.
    pub fn derivative(&self, t: f32) -> [f32; 2] {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let u = 1.0 - t;
        let c0 = 3.0 * u * u;
        let c1 = 6.0 * u * t;
        let c2 = 3.0 * t * t;
        [
            c0 * (self.c1[0] - self.p0[0])
                + c1 * (self.c2[0] - self.c1[0])
                + c2 * (self.p1[0] - self.c2[0]),
            c0 * (self.c1[1] - self.p0[1])
                + c1 * (self.c2[1] - self.c1[1])
                + c2 * (self.p1[1] - self.c2[1]),
        ]
    }

    /// Approximates the arc length of the Bezier segment using `samples` chords.
    pub fn approx_arc_length(&self, samples: u16) -> f32 {
        let steps = samples.max(1);
        let mut prev = self.p0;
        let mut len = 0.0_f32;
        for i in 1..=steps {
            let t = f32::from(i) / f32::from(steps);
            let cur = self.evaluate(t);
            let dx = cur[0] - prev[0];
            let dy = cur[1] - prev[1];
            let seg = (dx * dx + dy * dy).sqrt();
            if seg.is_finite() {
                len += seg;
            }
            prev = cur;
        }
        len
    }
}

/// Active chained cubic Bezier autopilot flight plan on a ship (`ADR-006`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct BezierFlightPlan {
    pub segments: Vec<BezierSegment>,
    pub facing_mode: FacingMode,
    pub active_segment: u16,
    pub segment_t: f32,
}

impl BezierFlightPlan {
    /// Returns `true` if the flight plan has an active segment remaining to fly.
    #[inline]
    pub fn is_active(&self) -> bool {
        usize::from(self.active_segment) < self.segments.len()
    }

    /// Clears all route segments and resets progress cursors.
    pub fn clear(&mut self) {
        self.segments.clear();
        self.active_segment = 0;
        self.segment_t = 0.0;
    }
}

/// Directional shield sector quadrant around a vessel (`ADR-007`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShieldArcKind {
    Fore,
    Aft,
    Port,
    Starboard,
}

/// Individual directional shield arc capacity and recharge delay state (`ADR-007`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(default)]
pub struct ShieldArc {
    pub current: f32,
    pub max: f32,
    pub recharge_delay_remaining: f32,
}

/// 4-arc directional deflector shields (`Fore`, `Aft`, `Port`, `Starboard`) (`ADR-007`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct ShieldArcs {
    pub fore: ShieldArc,
    pub aft: ShieldArc,
    pub port: ShieldArc,
    pub starboard: ShieldArc,
    pub recharge_per_sec: f32,
    pub recharge_delay_secs: f32,
}

impl ShieldArcs {
    /// Creates a `ShieldArcs` with uniform capacity across all 4 directional quadrants.
    pub fn uniform(max_arc_capacity: f32, recharge_per_sec: f32, recharge_delay_secs: f32) -> Self {
        let cap = if max_arc_capacity.is_finite() {
            max_arc_capacity.max(0.0)
        } else {
            0.0
        };
        let arc = ShieldArc {
            current: cap,
            max: cap,
            recharge_delay_remaining: 0.0,
        };
        Self {
            fore: arc,
            aft: arc,
            port: arc,
            starboard: arc,
            recharge_per_sec: if recharge_per_sec.is_finite() {
                recharge_per_sec.max(0.0)
            } else {
                0.0
            },
            recharge_delay_secs: if recharge_delay_secs.is_finite() {
                recharge_delay_secs.max(0.0)
            } else {
                0.0
            },
        }
    }

    /// Resolves a ship-local impact angle (radians, `0` = `+X` Fore, `+PI/2` = `+Y` Port)
    /// into the struck `ShieldArcKind`.
    pub fn resolve_impact_arc(local_angle_rad: f32) -> ShieldArcKind {
        let a = if local_angle_rad.is_finite() {
            (local_angle_rad + PI).rem_euclid(2.0 * PI) - PI
        } else {
            0.0
        };
        let q = PI * 0.25;
        let q3 = PI * 0.75;
        if (-q..=q).contains(&a) {
            ShieldArcKind::Fore
        } else if a > q && a < q3 {
            ShieldArcKind::Port
        } else if a < -q && a > -q3 {
            ShieldArcKind::Starboard
        } else {
            ShieldArcKind::Aft
        }
    }

    /// Returns a shared reference to the specified directional `ShieldArc`.
    #[inline]
    pub const fn arc(&self, kind: ShieldArcKind) -> &ShieldArc {
        match kind {
            ShieldArcKind::Fore => &self.fore,
            ShieldArcKind::Aft => &self.aft,
            ShieldArcKind::Port => &self.port,
            ShieldArcKind::Starboard => &self.starboard,
        }
    }

    /// Returns a mutable reference to the specified directional `ShieldArc`.
    #[inline]
    pub fn arc_mut(&mut self, kind: ShieldArcKind) -> &mut ShieldArc {
        match kind {
            ShieldArcKind::Fore => &mut self.fore,
            ShieldArcKind::Aft => &mut self.aft,
            ShieldArcKind::Port => &mut self.port,
            ShieldArcKind::Starboard => &mut self.starboard,
        }
    }

    /// Returns sum of `current` across all 4 shield arcs.
    pub fn total_current(&self) -> f32 {
        self.fore.current + self.aft.current + self.port.current + self.starboard.current
    }

    /// Returns sum of `max` across all 4 shield arcs.
    pub fn total_max(&self) -> f32 {
        self.fore.max + self.aft.max + self.port.max + self.starboard.max
    }
}

/// Player-configurable firing stance for an exterior weapon hardpoint (`ADR-007`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WeaponFiringMode {
    HoldFire,
    #[default]
    FireAtWill,
    FocusTarget,
}

/// Primary hostile contact selected by the player or AI on a vessel (`ADR-007`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(default)]
pub struct CombatTargetState {
    pub selected_target: Option<PersistentId>,
}

/// Bitmask status flags reporting why a weapon cannot currently fire or is throttled (`ADR-007`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[serde(default)]
pub struct WeaponStatusFlags(pub u8);

impl WeaponStatusFlags {
    pub const NONE: Self = Self(0);
    pub const UNMANNED: Self = Self(1 << 0);
    pub const NO_POWER: Self = Self(1 << 1);
    pub const OVERHEATED: Self = Self(1 << 2);
    pub const OUT_OF_ARC: Self = Self(1 << 3);
    pub const SLEWING: Self = Self(1 << 4);

    /// Returns `true` if all bits in `other` are set.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Sets all bits in `other`.
    #[inline]
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Clears all bits in `other`.
    #[inline]
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    /// Returns `true` if no status flags are set.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for WeaponStatusFlags {
    type Output = Self;

    #[inline]
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for WeaponStatusFlags {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Live weapon turret orientation, cooldown, firing mode, and operational flags (`ADR-007`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct WeaponHardpointState {
    pub hardpoint_id: String,
    pub submodule_id: PersistentId,
    pub current_turret_angle_deg: f32,
    pub cooldown_remaining: f32,
    pub firing_mode: WeaponFiringMode,
    pub status_flags: WeaponStatusFlags,
    pub shots_fired: u64,
}

impl WeaponHardpointState {
    /// Returns `true` when the weapon has no blocking status flags (`Unmanned | NoPower | OutOfArc | Slewing`).
    #[inline]
    pub const fn can_fire_when_ready(&self) -> bool {
        let blocking = WeaponStatusFlags::UNMANNED.0
            | WeaponStatusFlags::NO_POWER.0
            | WeaponStatusFlags::OUT_OF_ARC.0
            | WeaponStatusFlags::SLEWING.0;
        (self.status_flags.0 & blocking) == 0
    }
}

/// In-flight ballistic, thermal, or interceptable guided ordnance projectile (`ADR-007`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Projectile {
    pub owner_id: PersistentId,
    pub source_weapon_id: PersistentId,
    pub target_id: Option<PersistentId>,
    pub damage_profile: DamageProfile,
    pub weapon_role: WeaponRole,
    pub x: f64,
    pub y: f64,
    pub vx: f32,
    pub vy: f32,
    pub damage: f32,
    pub armor_penetration: f32,
    pub scar_impulse: f32,
    pub shield_penetration_mult: f32,
    pub shield_drain_mult: f32,
    pub heat_impulse: f32,
    pub remaining_range: f32,
    /// Phase 3+ interceptable Guided Ordnance hook prioritized by `PointDefense` under `FireAtWill`.
    pub is_guided_ordnance: bool,
    pub ordnance_hp: f32,
}

impl Default for Projectile {
    fn default() -> Self {
        Self {
            owner_id: PersistentId(0),
            source_weapon_id: PersistentId(0),
            target_id: None,
            damage_profile: DamageProfile::Kinetic,
            weapon_role: WeaponRole::AllPurpose,
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            damage: 10.0,
            armor_penetration: 0.3,
            scar_impulse: 0.1,
            shield_penetration_mult: 0.2,
            shield_drain_mult: 1.0,
            heat_impulse: 0.0,
            remaining_range: 500.0,
            is_guided_ordnance: false,
            ordnance_hp: 0.0,
        }
    }
}

/// Simplified Phase 2 target or combat drone spawned from `assets/data/drones.ron` (`ADR-008`).
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct TargetDrone {
    pub drone_def_id: String,
    pub display_name: String,
    pub behavior: DroneBehavior,
    pub hull_hp: f32,
    pub max_hull_hp: f32,
    pub radius: f32,
    pub max_speed: f32,
    pub turn_rate_deg_per_sec: f32,
    pub patrol_anchor: [f64; 2],
    pub patrol_phase_rad: f32,
    pub thermal_heat: f32,
    pub thermal_overheated: bool,
    pub weapon_states: Vec<WeaponHardpointState>,
}

impl Default for TargetDrone {
    fn default() -> Self {
        Self {
            drone_def_id: String::new(),
            display_name: String::new(),
            behavior: DroneBehavior::StationaryTarget,
            hull_hp: 100.0,
            max_hull_hp: 100.0,
            radius: 24.0,
            max_speed: 0.0,
            turn_rate_deg_per_sec: 0.0,
            patrol_anchor: [0.0, 0.0],
            patrol_phase_rad: 0.0,
            thermal_heat: 0.0,
            thermal_overheated: false,
            weapon_states: Vec::new(),
        }
    }
}
