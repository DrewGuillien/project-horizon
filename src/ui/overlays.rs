//! Pure visual classification and presentation-only animation for diegetic
//! atmosphere, fire, vacuum breach, and power/conduit overlays.
//!
//! All systems in this module read `ShipInteriorGrid` and `SimClock` immutably
//! without mutating simulation state or embedding physics logic.

use crate::components::{GridPos, ShipInteriorGrid, ShipTile, TileKind};
use crate::resources::{GasDef, SimClock, SpeciesDef};
use crate::systems::{tile_has_conduit, tile_has_door};
use crate::ui::ship_view::{ShipVisualRoot, sanitize_unit_float};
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
    let is_pressurized = matches!(
        kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Airlock
    );
    if !is_pressurized {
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
    if matches!(kind, TileKind::HullWall | TileKind::Hardpoint) {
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

/// Classifies non-breathable and toxic gas contamination on `tile` for `species`
/// (defaulting to Human `"oxygen"` breathable / `"carbon_dioxide" > 10%` toxic when `species` is `None`).
pub fn classify_gas_hazard(
    tile: &ShipTile,
    species: Option<&SpeciesDef>,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> TileGasHazardSpec {
    let is_pressurized = matches!(
        tile.kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Airlock
    );
    if !is_pressurized {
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
                let replace = best_toxic.is_none_or(|(best_id, best_pct)| {
                    pct > best_pct + 1e-4
                        || ((pct - best_pct).abs() <= 1e-4 && toxic.gas_id.as_str() < best_id)
                });
                if replace {
                    best_toxic = Some((toxic.gas_id.as_str(), pct));
                }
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
            let replace = best_non_breathable.is_none_or(|(best_id, best_pct)| {
                pct > best_pct + 1e-4
                    || ((pct - best_pct).abs() <= 1e-4 && gas_id.as_str() < best_id)
            });
            if replace {
                best_non_breathable = Some((gas_id.as_str(), pct));
            }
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
        return if matches!(tile.kind, TileKind::HullWall | TileKind::Hardpoint) {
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
    let o2_badge = if matches!(tile.kind, TileKind::HullWall | TileKind::Hardpoint) {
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

    format!(
        "Tile ({}, {}) | {kind_str}\n\
         Door:    {door_str}\n\
         Oxygen:  {o2:.1}% {o2_badge}\n\
         Gases:   {gases_str}{gas_hazard_badge}\n\
         Fire:    {fire:.1}% {fire_badge}\n\
         Breach:  {breach:.1} {breach_badge}\n\
         Conduit: {conduit_str}",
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
