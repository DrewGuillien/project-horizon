//! Pure visual classification and presentation-only animation for diegetic
//! atmosphere, fire, vacuum breach, and power/conduit overlays.
//!
//! All systems in this module read `ShipInteriorGrid` and `SimClock` immutably
//! without mutating simulation state or embedding physics logic.

use crate::components::{
    CrewLocation, CrewMember, DEFAULT_SUBMODULE_MAX_HEAT, GridPos, MountKind, PersistentId,
    ShipHull, ShipInteriorGrid, ShipTile, Submodule, SubmoduleCategory, TileKind, WeaponFiringMode,
    WeaponHardpointState, WeaponRole, WeaponStatusFlags,
};
use crate::resources::{DataRegistry, GasDef, SimClock, SpeciesDef, SubmoduleDef};
use crate::systems::{
    ShipStationManning, has_powered_bus_adapter, is_submodule_powered_and_intact,
    resolve_station_manning, submodule_brand_synergy_multiplier, submodule_thermal_multipliers,
    tile_has_conduit, tile_has_door,
};
use crate::ui::combat_ui::weapon_status_badge;
use crate::ui::ship_view::{
    ShipVisualRoot, StationAlertKind, classify_station_alert, classify_station_status_with_weapon,
    sanitize_unit_float,
};
use bevy::prelude::*;
use std::collections::HashMap;

/// Threshold below which a pressurized tile is treated as critical vacuum.
pub const VACUUM_O2_THRESHOLD_PCT: f32 = 1.0;

/// Threshold below which a pressurized tile displays a low-O2 warning overlay.
pub const LOW_O2_THRESHOLD_PCT: f32 = 50.0;

/// Threshold below which the O2 gauge fill switches from yellow warning to vermilion critical.
pub const CRITICAL_O2_THRESHOLD_PCT: f32 = 20.0;

/// Default toxic threshold for `"carbon_dioxide"` when no `SpeciesDef` override is provided.
pub const DEFAULT_TOXIC_CO2_MAX_SAFE_PCT: f32 = 10.0;

/// Minimum non-breathable gas concentration that surfaces a stippled contamination pattern.
pub const SIGNIFICANT_NON_BREATHABLE_PCT: f32 = 25.0;

/// Three outward venting chevron unit directions radiating from the breach epicenter.
pub const VENT_DIRECTIONS: [Vec2; 3] = [
    Vec2::new(1.0, 0.0),
    Vec2::new(-0.5, 0.866_025_4),
    Vec2::new(-0.5, -0.866_025_4),
];

/// Fixed staggered phases used when `SimClock.paused == true` so venting motion indicators
/// remain clearly legible as outward streams while paused.
pub const PAUSED_VENT_PHASES: [f32; 3] = [0.22, 0.55, 0.86];

/// Local center offset of the breach epicenter inside a `48x48` tile.
pub const BREACH_EPICENTER_OFFSET: Vec2 = Vec2::new(10.0, -10.0);

/// Local center offset of the fire glyph inside a `48x48` tile.
pub const FIRE_GLYPH_OFFSET: Vec2 = Vec2::new(13.0, 13.0);

/// Atmospheric contamination tier beyond primary breathable gas tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GasHazardTier {
    /// Normal atmosphere or pure vacuum without significant non-breathable/toxic gas contamination.
    None,
    /// Significant inert/non-breathable gas contamination (e.g. `N2 >= 25%`).
    NonBreathable,
    /// Toxic gas exceeding species safety threshold (e.g. `CO2 > 10%` for Human).
    Toxic,
}

/// Pure, testable non-breathable/toxic gas hazard classification for a single `ShipTile`.
#[derive(Debug, Clone, PartialEq)]
pub struct TileGasHazardSpec {
    pub tier: GasHazardTier,
    pub dominant_gas_id: Option<String>,
    pub dominant_gas_code: Option<String>,
    pub dominant_gas_pct: f32,
}

/// Oxygen visual classification for a single `ShipTile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OxygenVisualTier {
    /// Structurally sealed tile (`HullWall`, `Hardpoint`) with no interior atmosphere.
    Sealed,
    /// Breathable atmosphere (`oxygen_pct >= 50.0`).
    Normal,
    /// Depleted oxygen (`1.0 < oxygen_pct < 50.0`).
    Low,
    /// Vacuum / unbreathable (`oxygen_pct <= 1.0`).
    Vacuum,
}

/// Pure visual severity tier for persistent `ShipTile::deep_scar_level` (`0..=3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeepScarVisualTier {
    /// No persistent scar (`deep_scar_level == 0`).
    None,
    /// `deep_scar_level == 1`: scorched plating.
    Scorched,
    /// `deep_scar_level == 2`: buckled structural ribs + hash marks.
    Buckled,
    /// `deep_scar_level >= 3`: jagged breach weld + hazard badge.
    BreachWeld,
}

impl DeepScarVisualTier {
    /// Returns the clamped numeric scar level (`0..=3`).
    pub const fn level(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Scorched => 1,
            Self::Buckled => 2,
            Self::BreachWeld => 3,
        }
    }
}

/// Classifies `deep_scar_level` into its discrete `DeepScarVisualTier` (`0..=3`).
pub const fn classify_deep_scar_tier(deep_scar_level: u8) -> DeepScarVisualTier {
    match deep_scar_level {
        0 => DeepScarVisualTier::None,
        1 => DeepScarVisualTier::Scorched,
        2 => DeepScarVisualTier::Buckled,
        _ => DeepScarVisualTier::BreachWeld,
    }
}

/// Returns the non-color-only penalty tags active for a scarred `ShipTile`.
pub fn deep_scar_penalty_tags(tile: &ShipTile) -> Vec<&'static str> {
    if tile.clamped_deep_scar_level() == 0 {
        return Vec::new();
    }
    let mut tags = vec!["Integrity Cap"];
    if tile.kind.is_pressurized() {
        tags.push("Atmo Leak");
    }
    if tile.kind.supports_conduit() && tile.conduit_reliability() < 1.0 {
        tags.push("Conduit Unstable");
    }
    tags
}

/// Formats the Deep Scar telemetry line for `TileInspectorHudRoot` and `DevToolsTelemetryText`.
pub fn format_deep_scar_telemetry(tile: &ShipTile) -> String {
    let lv = tile.clamped_deep_scar_level();
    if lv == 0 {
        return "[CLEAN] None".to_string();
    }
    let eff_max = tile.effective_max_integrity();
    let cur = if tile.integrity.is_finite() {
        tile.integrity.clamp(0.0, eff_max)
    } else {
        0.0
    };
    let tags = deep_scar_penalty_tags(tile).join(", ");
    format!("SCAR Lv.{lv} ({cur:.0}/{eff_max:.0}) [{tags}]")
}

/// Active fire intensity tier for a burning tile (`fire_intensity > 0.0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireIntensityTier {
    None,
    /// `0.0 < fire_intensity <= 33.3` (1 intensity pip).
    Smoldering,
    /// `33.3 < fire_intensity <= 66.6` (2 intensity pips).
    Active,
    /// `fire_intensity > 66.6` (3 intensity pips).
    Inferno,
}

impl FireIntensityTier {
    /// Returns the number of visible fire intensity meter pips (`0..=3`).
    pub const fn pip_count(self) -> usize {
        match self {
            Self::None => 0,
            Self::Smoldering => 1,
            Self::Active => 2,
            Self::Inferno => 3,
        }
    }

    /// Base scale multiplier for the fire hazard glyph at this tier.
    pub const fn base_scale_multiplier(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Smoldering => 0.85,
            Self::Active => 1.0,
            Self::Inferno => 1.18,
        }
    }
}

/// Marker component for world-space diegetic overlay entities whose `Transform` is managed
/// independently of `ShipVisualRoot` (e.g., O2 bar fill, venting chevrons, fire glyphs).
#[derive(Component, Debug, Clone, Copy)]
pub struct TileOverlayVisual;

/// Presentation-only animation clock for diegetic hazard motion cues.
///
/// Advances only while `SimClock.paused == false` and freezes at a crisp legible pose
/// whenever `SimClock.paused == true`.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct DiegeticOverlayState {
    pub phase: f32,
}

/// Classifies a tile's oxygen state into `Sealed`, `Normal`, `Low`, or `Vacuum`.
pub fn classify_oxygen_tier(kind: TileKind, oxygen_pct: f32) -> OxygenVisualTier {
    if !kind.is_pressurized() {
        return OxygenVisualTier::Sealed;
    }

    let pct = sanitize_unit_float(oxygen_pct / 100.0) * 100.0;
    if pct <= VACUUM_O2_THRESHOLD_PCT {
        OxygenVisualTier::Vacuum
    } else if pct < LOW_O2_THRESHOLD_PCT {
        OxygenVisualTier::Low
    } else {
        OxygenVisualTier::Normal
    }
}

/// Returns normalized oxygen fill `[0.0, 1.0]` for pressurized tiles (`0.0` for sealed tiles).
pub fn normalized_o2_fill(kind: TileKind, oxygen_pct: f32) -> f32 {
    if !kind.is_pressurized() {
        return 0.0;
    }
    sanitize_unit_float(oxygen_pct / 100.0)
}

/// Derives a compact gas code abbreviation (`"O2"`, `"N2"`, `"CO2"`, etc.) from an optional
/// `GasDef.display_name` parenthesized suffix (e.g. `"Oxygen (O2)"` -> `"O2"`) or `gas_id`.
pub fn gas_abbreviation(gas_id: &str, gas_def: Option<&GasDef>) -> String {
    if let Some(def) = gas_def
        && let Some(open_idx) = def.display_name.rfind('(')
        && let Some(close_rel) = def.display_name[open_idx + 1..].find(')')
    {
        let code = def.display_name[open_idx + 1..open_idx + 1 + close_rel].trim();
        if !code.is_empty() && code.len() <= 8 && code.chars().all(|c| c.is_ascii_alphanumeric()) {
            return code.to_string();
        }
    }

    match gas_id.trim().to_ascii_lowercase().as_str() {
        "oxygen" => "O2".to_string(),
        "nitrogen" => "N2".to_string(),
        "carbon_dioxide" => "CO2".to_string(),
        "methane" => "CH4".to_string(),
        "hydrogen" => "H2".to_string(),
        "helium" => "He".to_string(),
        "argon" => "Ar".to_string(),
        other => {
            let compact: String = other
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(6)
                .collect::<String>()
                .to_ascii_uppercase();
            if compact.is_empty() {
                "GAS".to_string()
            } else {
                compact
            }
        }
    }
}

/// Returns non-zero finite gases on `tile` as `(gas_id, abbreviation, pct)` sorted by
/// descending percentage with ascending `gas_id` tie-breaking.
pub fn sorted_nonzero_tile_gases(
    tile: &ShipTile,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> Vec<(String, String, f32)> {
    let mut entries: Vec<(String, String, f32)> = tile
        .gases
        .iter()
        .filter_map(|(gas_id, &raw_pct)| {
            if !raw_pct.is_finite() {
                return None;
            }
            let pct = raw_pct.clamp(0.0, 100.0);
            if pct <= 0.0 {
                return None;
            }
            let abbr =
                gas_abbreviation(gas_id, gas_defs.and_then(|defs| defs.get(gas_id.as_str())));
            Some((gas_id.clone(), abbr, pct))
        })
        .collect();

    entries.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    entries
}

fn pick_higher_gas_concentration<'a>(best: &mut Option<(&'a str, f32)>, gas_id: &'a str, pct: f32) {
    let replace = best.is_none_or(|(best_id, best_pct)| {
        pct > best_pct + 1e-4 || ((pct - best_pct).abs() <= 1e-4 && gas_id < best_id)
    });
    if replace {
        *best = Some((gas_id, pct));
    }
}

/// Classifies non-breathable and toxic gas contamination on `tile` for `species`
/// (defaulting to Human `"oxygen"` breathable / `"carbon_dioxide" > 10%` toxic when `species` is `None`).
pub fn classify_gas_hazard(
    tile: &ShipTile,
    species: Option<&SpeciesDef>,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> TileGasHazardSpec {
    if !tile.kind.is_pressurized() {
        return TileGasHazardSpec {
            tier: GasHazardTier::None,
            dominant_gas_id: None,
            dominant_gas_code: None,
            dominant_gas_pct: 0.0,
        };
    }

    // 1. Check toxic gases first (highest concentration wins, deterministic ID tie-break).
    let mut best_toxic: Option<(&str, f32)> = None;
    if let Some(spec) = species {
        for toxic in &spec.toxic_gases {
            let pct = tile.gas_pct(&toxic.gas_id);
            let max_safe = if toxic.max_safe_pct.is_finite() {
                toxic.max_safe_pct.clamp(0.0, 100.0)
            } else {
                0.0
            };
            if pct > max_safe {
                pick_higher_gas_concentration(&mut best_toxic, toxic.gas_id.as_str(), pct);
            }
        }
    } else {
        let co2_pct = tile.gas_pct("carbon_dioxide");
        if co2_pct > DEFAULT_TOXIC_CO2_MAX_SAFE_PCT {
            best_toxic = Some(("carbon_dioxide", co2_pct));
        }
    }

    if let Some((gas_id, pct)) = best_toxic {
        let abbr = gas_abbreviation(gas_id, gas_defs.and_then(|defs| defs.get(gas_id)));
        return TileGasHazardSpec {
            tier: GasHazardTier::Toxic,
            dominant_gas_id: Some(gas_id.to_string()),
            dominant_gas_code: Some(abbr),
            dominant_gas_pct: pct,
        };
    }

    // 2. Otherwise check significant non-breathable gas contamination.
    let breathable_id = species
        .and_then(|s| s.breathable_gas.as_ref())
        .map_or("oxygen", |b| b.gas_id.as_str());
    let mut best_non_breathable: Option<(&str, f32)> = None;
    for (gas_id, raw_pct) in &tile.gases {
        if gas_id == breathable_id || !raw_pct.is_finite() {
            continue;
        }
        let pct = raw_pct.clamp(0.0, 100.0);
        if pct >= SIGNIFICANT_NON_BREATHABLE_PCT {
            pick_higher_gas_concentration(&mut best_non_breathable, gas_id.as_str(), pct);
        }
    }

    if let Some((gas_id, pct)) = best_non_breathable {
        let abbr = gas_abbreviation(gas_id, gas_defs.and_then(|defs| defs.get(gas_id)));
        return TileGasHazardSpec {
            tier: GasHazardTier::NonBreathable,
            dominant_gas_id: Some(gas_id.to_string()),
            dominant_gas_code: Some(abbr),
            dominant_gas_pct: pct,
        };
    }

    TileGasHazardSpec {
        tier: GasHazardTier::None,
        dominant_gas_id: None,
        dominant_gas_code: None,
        dominant_gas_pct: 0.0,
    }
}

/// Formats all non-zero gases in `tile.gases` using gas abbreviations and percentages.
pub fn format_tile_gases_breakdown(
    tile: &ShipTile,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> String {
    let entries = sorted_nonzero_tile_gases(tile, gas_defs);
    if entries.is_empty() {
        return if !tile.kind.is_pressurized() {
            "[SEALED]".to_string()
        } else {
            "None (0.0% Vacuum)".to_string()
        };
    }

    entries
        .into_iter()
        .map(|(_, abbr, pct)| format!("{abbr} {pct:.1}%"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Formats high-contrast, colorblind-safe telemetry text (numeric + ASCII badge cues),
/// including full non-zero per-gas percentages from `tile.gases` for `species` and `gas_defs`.
pub fn format_tile_telemetry_with_context(
    pos: GridPos,
    tile: &ShipTile,
    species: Option<&SpeciesDef>,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> String {
    let kind_str = match tile.kind {
        TileKind::HullWall => "HullWall",
        TileKind::Floor => "Floor",
        TileKind::Corridor => "Corridor",
        TileKind::BulkheadDoor => "BulkheadDoor",
        TileKind::Airlock => "Airlock",
        TileKind::Hardpoint => "Hardpoint",
    };

    let door_str = if tile_has_door(tile.kind) {
        if tile.door_open {
            "[OPEN] Open"
        } else {
            "[SEALED] Closed"
        }
    } else {
        "N/A"
    };

    let o2 = tile.gas_pct("oxygen");
    let o2_badge = if !tile.kind.is_pressurized() {
        "[SEAL]"
    } else if o2 <= 1.0 {
        "[X] VACUUM"
    } else if o2 < 50.0 {
        "[!] LOW"
    } else {
        "[OK]"
    };

    let gases_str = format_tile_gases_breakdown(tile, gas_defs);
    let gas_hazard = classify_gas_hazard(tile, species, gas_defs);
    let gas_hazard_badge = match (&gas_hazard.tier, &gas_hazard.dominant_gas_code) {
        (GasHazardTier::Toxic, Some(code)) => format!(" [!] TOXIC {code}"),
        (GasHazardTier::NonBreathable, Some(code)) => format!(" [~] {code}"),
        _ => String::new(),
    };

    let fire = if tile.fire_intensity.is_finite() {
        tile.fire_intensity.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let fire_badge = if fire > 0.0 { "[^] BURNING" } else { "[SAFE]" };

    let breach = if tile.breach_severity.is_finite() {
        tile.breach_severity.max(0.0)
    } else {
        0.0
    };
    let breach_badge = if breach > 0.0 {
        "[O] VENTING"
    } else {
        "[INTACT]"
    };

    let conduit_str = if !tile_has_conduit(tile.kind) {
        "N/A"
    } else if !tile.conduit_intact {
        "[X] SEVERED"
    } else if tile.power_connected {
        "[+] POWERED"
    } else {
        "[-] UNPOWERED"
    };

    let scar_str = format_deep_scar_telemetry(tile);

    format!(
        "Tile ({}, {}) | {kind_str}\n\
         Door:    {door_str}\n\
         Oxygen:  {o2:.1}% {o2_badge}\n\
         Gases:   {gases_str}{gas_hazard_badge}\n\
         Fire:    {fire:.1}% {fire_badge}\n\
         Breach:  {breach:.1} {breach_badge}\n\
         Conduit: {conduit_str}\n\
         Scar:    {scar_str}",
        pos.x(),
        pos.y()
    )
}

/// Formats tile telemetry using optional `gas_defs` for gas abbreviations and default Human thresholds.
pub fn format_tile_telemetry_with_gases(
    pos: GridPos,
    tile: &ShipTile,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> String {
    format_tile_telemetry_with_context(pos, tile, None, gas_defs)
}

/// Formats high-contrast, colorblind-safe telemetry text for `tile` with fallback gas abbreviations.
pub fn format_tile_telemetry(pos: GridPos, tile: &ShipTile) -> String {
    format_tile_telemetry_with_context(pos, tile, None, None)
}

/// Returns the compact colorblind-safe tactical tag for a `WeaponRole`.
pub const fn weapon_role_tag(role: WeaponRole) -> &'static str {
    match role {
        WeaponRole::PointDefense => "PD",
        WeaponRole::AntiSmallCraft => "ANTI-SM",
        WeaponRole::AntiLargeCraft => "ANTI-LG",
        WeaponRole::AllPurpose => "MULTI",
    }
}

/// Returns the compact mount tag distinguishing Bridge Co-Pilot fixed guns from independent turrets.
pub const fn weapon_mount_tag(mount: MountKind) -> &'static str {
    match mount {
        MountKind::Fixed => "[CO-PILOT FIXED]",
        MountKind::Turret => "[TURRET]",
    }
}

/// Returns a clear human-readable label for a `WeaponFiringMode`.
pub const fn weapon_firing_mode_label(mode: WeaponFiringMode) -> &'static str {
    match mode {
        WeaponFiringMode::HoldFire => "Hold Fire",
        WeaponFiringMode::FireAtWill => "Fire at Will",
        WeaponFiringMode::FocusTarget => "Focus Target",
    }
}

/// Computes normalized submodule heat percentage `[0.0, 100.0]`.
pub fn submodule_heat_pct(sub: &Submodule) -> f32 {
    let max_heat = if sub.thermal.max_heat.is_finite() && sub.thermal.max_heat > 0.0 {
        sub.thermal.max_heat
    } else {
        DEFAULT_SUBMODULE_MAX_HEAT
    };
    let heat = if sub.thermal.heat.is_finite() && sub.thermal.heat >= 0.0 {
        sub.thermal.heat
    } else {
        0.0
    };
    ((heat / max_heat) * 100.0).clamp(0.0, 100.0)
}

fn short_manufacturer_label(manufacturer_id: &str, registry: Option<&DataRegistry>) -> String {
    match manufacturer_id {
        "helios_dynamics" => "Helios".to_string(),
        "aegis_vanguard" => "Aegis".to_string(),
        "freeport_syndicate" => "Freeport".to_string(),
        "civilian_contractors" => "Civilian".to_string(),
        other => registry
            .and_then(|r| r.manufacturer(other))
            .and_then(|m| m.display_name.split_whitespace().next())
            .map(ToString::to_string)
            .unwrap_or_else(|| other.to_string()),
    }
}

/// Formats brand synergy, cross-brand mismatch penalty (`1.20x`), or `BusAdapter` mitigation
/// for an installed `Submodule` using authoritative `power` helpers.
pub fn format_brand_status_label(
    hull: Option<&ShipHull>,
    sub: &Submodule,
    def: Option<&SubmoduleDef>,
    grid: &ShipInteriorGrid,
    ship_submodules: &[&Submodule],
    registry: Option<&DataRegistry>,
) -> String {
    let hull_mfg = hull.map_or(sub.manufacturer_id.as_str(), |h| h.manufacturer_id.as_str());
    let is_exempt = registry
        .and_then(|r| r.manufacturer(&sub.manufacturer_id))
        .is_some_and(|m| m.cross_brand_penalty_exempt);
    let mismatched = !is_exempt && sub.manufacturer_id != hull_mfg;
    let has_adapter = has_powered_bus_adapter(grid, ship_submodules);

    if mismatched {
        if has_adapter {
            return "BusAdapter (Mitigated)".to_string();
        }
        let (heat_mult, _) =
            submodule_thermal_multipliers(hull, sub, def, grid, ship_submodules, registry);
        return format!("Mismatch {heat_mult:.2}x");
    }

    if let Some(def) = def {
        let synergy = submodule_brand_synergy_multiplier(hull_mfg, sub, def, ship_submodules);
        if synergy > 1.0 {
            let mfg = short_manufacturer_label(&sub.manufacturer_id, registry);
            let bonus_pct = (synergy - 1.0) * 100.0;
            return format!("{mfg} +{bonus_pct:.0}%");
        }
    }

    if sub.category == SubmoduleCategory::BusAdapter && is_submodule_powered_and_intact(grid, sub) {
        return "BusAdapter (Active)".to_string();
    }

    "Standard (1.00x)".to_string()
}

/// Resolves the first `Submodule` occupying `pos` on `grid` (via `tile.submodule_id` or footprint).
pub fn find_submodule_on_tile<'a>(
    pos: GridPos,
    tile: &ShipTile,
    ship_submodules: &[(&'a PersistentId, &'a Submodule)],
) -> Option<(&'a PersistentId, &'a Submodule)> {
    if let Some(sub_pid) = tile.submodule_id
        && let Some(&found) = ship_submodules.iter().find(|(pid, _)| **pid == sub_pid)
    {
        return Some(found);
    }
    ship_submodules
        .iter()
        .find(|(_, sub)| {
            pos.x() >= sub.grid_pos.x()
                && pos.x() < sub.grid_pos.x().saturating_add(sub.footprint.width)
                && pos.y() >= sub.grid_pos.y()
                && pos.y() < sub.grid_pos.y().saturating_add(sub.footprint.height)
        })
        .copied()
}

/// Merges live `classify_station_alert` power/manning state into `WeaponStatusFlags` so weapon
/// badges stay accurate even while `SimClock` is paused between fixed ticks.
pub fn effective_weapon_status_flags(
    sub_pid: PersistentId,
    sub: &Submodule,
    raw_flags: WeaponStatusFlags,
    grid: &ShipInteriorGrid,
    manning: &ShipStationManning,
    registry: Option<&DataRegistry>,
) -> WeaponStatusFlags {
    let mut flags = raw_flags;
    if let Some(spec) = classify_station_alert(sub_pid, sub, grid, manning, registry) {
        flags.remove(WeaponStatusFlags::NO_POWER | WeaponStatusFlags::UNMANNED);
        match spec.alert {
            StationAlertKind::NoPower => flags.insert(WeaponStatusFlags::NO_POWER),
            StationAlertKind::Unmanned => flags.insert(WeaponStatusFlags::UNMANNED),
            StationAlertKind::Operational => {}
        }
    }
    flags
}

/// Formats non-color-only submodule `Heat %`, brand status (`Helios +15%` / `Mismatch 1.20x` /
/// `BusAdapter`), and station/weapon readiness telemetry.
#[allow(clippy::too_many_arguments)]
pub fn format_submodule_telemetry(
    hull: Option<&ShipHull>,
    sub_pid: PersistentId,
    sub: &Submodule,
    weapon_state: Option<&WeaponHardpointState>,
    manning: Option<&ShipStationManning>,
    grid: &ShipInteriorGrid,
    ship_submodules: &[&Submodule],
    registry: Option<&DataRegistry>,
) -> String {
    let def = registry.and_then(|r| r.submodule(&sub.def_id));
    let heat_pct = submodule_heat_pct(sub);
    let heat_badge = if sub.thermal.overheated {
        "[^] OVERHEAT"
    } else {
        "[OK]"
    };
    let brand_label = format_brand_status_label(hull, sub, def, grid, ship_submodules, registry);

    let mut lines = vec![
        format!("Sub:     {} ({:?})", sub.display_name, sub.category),
        format!("Heat:    {heat_pct:.0}% {heat_badge}"),
        format!("Brand:   {brand_label}"),
    ];

    if sub.category == SubmoduleCategory::Weapon {
        if let Some(w_spec) = def.and_then(|d| d.weapon_spec.as_ref()) {
            lines.push(format!(
                "Mount:   {} [{}]",
                weapon_mount_tag(w_spec.mount_kind),
                weapon_role_tag(w_spec.weapon_role)
            ));
        }
        if let Some(ws) = weapon_state {
            let eff_flags = if let Some(m) = manning {
                effective_weapon_status_flags(sub_pid, sub, ws.status_flags, grid, m, registry)
            } else {
                ws.status_flags
            };
            let badge = weapon_status_badge(eff_flags, sub.thermal.overheated);
            lines.push(format!(
                "Weapon:  {} | {} {}",
                weapon_firing_mode_label(ws.firing_mode),
                badge.icon,
                badge.tag
            ));
        }
    } else if matches!(
        sub.category,
        SubmoduleCategory::Helm | SubmoduleCategory::FireControl
    ) && let Some(m) = manning
        && let Some(spec) =
            classify_station_status_with_weapon(sub_pid, sub, None, grid, m, registry)
    {
        let role_note = if sub.category == SubmoduleCategory::FireControl {
            "Co-Pilot (Fixed Guns)"
        } else {
            "Flight Helm"
        };
        lines.push(format!(
            "Station: {role_note} | {} {}",
            spec.icon_label, spec.tag
        ));
    }

    lines.join("\n")
}

/// Formats combined tile atmosphere/hazard telemetry plus installed submodule `Heat %` & brand
/// telemetry for `TileInspectorHudRoot` and `DevToolsTelemetryText`.
#[allow(clippy::too_many_arguments)]
pub fn format_tile_and_submodule_telemetry(
    pos: GridPos,
    tile: &ShipTile,
    hull: Option<&ShipHull>,
    grid: &ShipInteriorGrid,
    ship_submodules: &[(&PersistentId, &Submodule)],
    weapon_states: &HashMap<PersistentId, &WeaponHardpointState>,
    manning: Option<&ShipStationManning>,
    registry: Option<&DataRegistry>,
) -> String {
    let gas_defs = registry.map(|r| &r.gases);
    let default_species = registry.and_then(|r| r.species("human"));
    let mut text = format_tile_telemetry_with_context(pos, tile, default_species, gas_defs);

    if let Some((sub_pid, sub)) = find_submodule_on_tile(pos, tile, ship_submodules) {
        let subs_only: Vec<&Submodule> = ship_submodules.iter().map(|(_, s)| *s).collect();
        let ws = weapon_states.get(sub_pid).copied();
        let sub_text = format_submodule_telemetry(
            hull, *sub_pid, sub, ws, manning, grid, &subs_only, registry,
        );
        text.push_str("\n---\n");
        text.push_str(&sub_text);
    }

    text
}

/// Collects ship-scoped submodules, weapon states, and crew manning for a tile query and formats
/// the combined tile + submodule telemetry block.
#[allow(clippy::too_many_arguments)]
pub fn resolve_tile_and_submodule_telemetry<'a>(
    pos: GridPos,
    tile: &ShipTile,
    ship_pid_opt: Option<&PersistentId>,
    hull_opt: Option<&ShipHull>,
    grid: &ShipInteriorGrid,
    submodules: impl IntoIterator<
        Item = (
            &'a PersistentId,
            &'a Submodule,
            Option<&'a WeaponHardpointState>,
        ),
    >,
    crew: impl IntoIterator<Item = (&'a CrewMember, &'a CrewLocation)>,
    registry: Option<&DataRegistry>,
) -> String {
    let mut ship_subs: Vec<(&PersistentId, &Submodule)> = Vec::new();
    let mut weapon_map: HashMap<PersistentId, &WeaponHardpointState> = HashMap::new();
    let mut ship_crew: Vec<(&CrewMember, &CrewLocation)> = Vec::new();
    let manning = ship_pid_opt.map(|ship_pid| {
        for (pid, sub, ws_opt) in submodules {
            if sub.ship_id == *ship_pid {
                ship_subs.push((pid, sub));
                if let Some(ws) = ws_opt {
                    weapon_map.insert(*pid, ws);
                }
            }
        }
        for (m, l) in crew {
            if l.ship_id == *ship_pid {
                ship_crew.push((m, l));
            }
        }
        resolve_station_manning(*ship_pid, grid, &ship_subs, &ship_crew)
    });

    format_tile_and_submodule_telemetry(
        pos,
        tile,
        hull_opt,
        grid,
        &ship_subs,
        &weapon_map,
        manning.as_ref(),
        registry,
    )
}

/// Classifies `fire_intensity` into discrete intensity tiers for gauge pips and glyph scaling.
pub fn classify_fire_tier(fire_intensity: f32) -> FireIntensityTier {
    if !fire_intensity.is_finite() || fire_intensity <= 0.0 {
        return FireIntensityTier::None;
    }
    let clamped = fire_intensity.clamp(0.0, 100.0);
    if clamped <= 33.3 {
        FireIntensityTier::Smoldering
    } else if clamped <= 66.6 {
        FireIntensityTier::Active
    } else {
        FireIntensityTier::Inferno
    }
}

/// Returns normalized fire intensity `[0.0, 1.0]`.
pub fn normalized_fire_intensity(fire_intensity: f32) -> f32 {
    if !fire_intensity.is_finite() || fire_intensity <= 0.0 {
        return 0.0;
    }
    (fire_intensity / 100.0).clamp(0.0, 1.0)
}

/// Computes `(local_xy, rotation, scale)` for a single venting motion chevron radiating
/// outward from `tile_center + BREACH_EPICENTER_OFFSET` along `dir`.
///
/// Ensures scale is always strictly positive and clearly legible even when `paused == true`.
pub fn venting_chevron_pose(
    tile_center: Vec2,
    dir: Vec2,
    index: usize,
    anim_phase: f32,
    breach_severity: f32,
    paused: bool,
) -> (Vec2, Quat, Vec3) {
    let safe_dir = dir.try_normalize().unwrap_or(Vec2::X);
    let safe_phase = if anim_phase.is_finite() {
        anim_phase
    } else {
        0.0
    };
    let p = if paused {
        PAUSED_VENT_PHASES[index % PAUSED_VENT_PHASES.len()]
    } else {
        (safe_phase + (index as f32) / (VENT_DIRECTIONS.len() as f32)).rem_euclid(1.0)
    };

    let severity_boost = if breach_severity.is_finite() && breach_severity > 0.0 {
        (0.9 + breach_severity.min(2.0) * 0.15).clamp(0.9, 1.2)
    } else {
        1.0
    };

    let radius = 5.5 + p * 7.5;
    let pos = tile_center + BREACH_EPICENTER_OFFSET + safe_dir * radius;
    let rot = Quat::from_rotation_z(safe_dir.y.atan2(safe_dir.x));

    // Keep scale >= 0.72 throughout the cycle so paused and moving frames stay crisp.
    let pulse = 0.75 + 0.35 * (1.0 - (p - 0.5).abs() * 2.0).clamp(0.0, 1.0);
    let scale = Vec3::new(
        7.5 * pulse * severity_boost,
        6.0 * pulse * severity_boost,
        1.0,
    );
    (pos, rot, scale)
}

/// Computes the scale of the fire hazard glyph (`fire_badge`) and core (`fire_core`).
///
/// Holds a steady, legible base scale while `paused == true` and pulses subtly while unpaused.
pub fn fire_glyph_scales(tier: FireIntensityTier, anim_phase: f32, paused: bool) -> (Vec3, Vec3) {
    let base_mult = tier.base_scale_multiplier().max(0.85);
    let flicker = if paused || !anim_phase.is_finite() {
        1.0
    } else {
        let wave = (anim_phase * std::f32::consts::TAU).sin();
        1.0 + 0.10 * wave
    };
    let outer = Vec3::new(13.0 * base_mult * flicker, 15.5 * base_mult * flicker, 1.0);
    let inner = Vec3::new(6.5 * base_mult * flicker, 8.0 * base_mult * flicker, 1.0);
    (outer, inner)
}

/// Presentation-only `Update` system driving venting motion chevrons and active fire glyph
/// legibility across both running and `SimClock.paused == true` states.
pub fn animate_diegetic_overlays_system(
    time: Res<Time>,
    clock: Option<Res<SimClock>>,
    mut anim_state: ResMut<DiegeticOverlayState>,
    visual_roots: Query<&ShipVisualRoot>,
    grids: Query<&ShipInteriorGrid>,
    mut overlay_transforms: Query<&mut Transform, With<TileOverlayVisual>>,
) {
    let paused = clock.as_ref().is_some_and(|c| c.paused);
    if !paused {
        let dt = time.delta_secs();
        if dt.is_finite() && dt > 0.0 {
            anim_state.phase = (anim_state.phase + dt * 1.35).rem_euclid(1.0);
        }
    }

    let phase = anim_state.phase;
    for visual_root in &visual_roots {
        let Ok(grid) = grids.get(visual_root.ship_entity) else {
            continue;
        };
        for (tile, slot) in grid.tiles.iter().zip(visual_root.tile_slots.iter()) {
            if tile.breach_severity > 0.0 {
                for (i, &chevron_entity) in slot.breach_vent_chevrons.iter().enumerate() {
                    let dir = VENT_DIRECTIONS[i % VENT_DIRECTIONS.len()];
                    let (xy, rot, scale) = venting_chevron_pose(
                        slot.center,
                        dir,
                        i,
                        phase,
                        tile.breach_severity,
                        paused,
                    );
                    if let Ok(mut transform) = overlay_transforms.get_mut(chevron_entity) {
                        transform.translation.x = xy.x;
                        transform.translation.y = xy.y;
                        transform.rotation = rot;
                        transform.scale = scale;
                    }
                }
            }

            if tile.fire_intensity > 0.0 {
                let tier = classify_fire_tier(tile.fire_intensity);
                let (outer_scale, inner_scale) = fire_glyph_scales(tier, phase, paused);
                if let Ok(mut transform) = overlay_transforms.get_mut(slot.fire_badge) {
                    transform.scale = outer_scale;
                }
                if let Some(core_entity) = slot.fire_core
                    && let Ok(mut transform) = overlay_transforms.get_mut(core_entity)
                {
                    transform.scale = inner_scale;
                }
            }
        }
    }
}
