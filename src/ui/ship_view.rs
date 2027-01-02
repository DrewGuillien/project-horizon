//! Procedural, colorblind-safe 2D ship interior and submodule renderer.
//!
//! All systems in this module read authoritative `ShipHull`, `ShipInteriorGrid`,
//! and `Submodule` components immutably without mutating simulation state.

use crate::components::{
    CrewLocation, CrewMember, GridPos, GridSize, HardpointMount, HardpointSlotType, MountKind,
    PersistentId, ShipDeckplan, ShipHull, ShipInteriorGrid, ShipTile, SpaceTransform, Submodule,
    SubmoduleCategory, TileKind, WeaponHardpointState, WeaponStatusFlags,
};
use crate::resources::{DataRegistry, GasDef, HullDef, SpeciesDef};
use crate::systems::{
    ShipStationManning, TILE_WORLD_SIZE, is_mannable_station, is_submodule_powered_and_intact,
    resolve_station_manning,
};
use crate::ui::camera::CameraRig;
use crate::ui::hull_cutaway::{
    CUTAWAY_HIDE_THRESHOLD, HullCutawayMaterial, HullExteriorSprite, HullRoofLayer,
    bevy_asset_path, build_hull_roof_mesh, build_hull_roof_mesh_from_polygon, hull_livery_colors,
    hull_sprite_size,
};
use crate::ui::overlays::{
    BREACH_EPICENTER_OFFSET, CRITICAL_O2_THRESHOLD_PCT, DeepScarVisualTier, FIRE_GLYPH_OFFSET,
    FireIntensityTier, GasHazardTier, OxygenVisualTier, TileOverlayVisual, VENT_DIRECTIONS,
    classify_deep_scar_tier, classify_fire_tier, classify_gas_hazard, classify_oxygen_tier,
    fire_glyph_scales, normalized_fire_intensity, normalized_o2_fill, venting_chevron_pose,
};
use bevy::ecs::entity::Entities;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use std::collections::HashMap;

/// World-space side length of one `ShipInteriorGrid` tile at orthographic `scale = 1.0`,
/// re-exported from [`TILE_WORLD_SIZE`] so simulation and UI share one authoritative constant.
pub const TILE_SIZE: f32 = TILE_WORLD_SIZE;

const Z_UNDER_HULL: f32 = 0.0;
const Z_TILE_BASE: f32 = 1.0;
const Z_TILE_DETAIL: f32 = 2.0;
const Z_CONDUIT: f32 = 2.4;
const Z_DOOR_LEAF: f32 = 2.8;
const Z_SUBMODULE: f32 = 3.2;
const Z_UNPOWERED_DIM: f32 = 3.5;
const Z_DEEP_SCAR: f32 = 3.52;
const Z_ATMOS_SHADE: f32 = 3.65;
const Z_VACUUM_FRAME: f32 = 3.70;
const Z_FIRE_SHADE: f32 = 3.75;
const Z_OVERLAY_GAUGE: f32 = 3.90;
const Z_HAZARD_OVERLAY: f32 = 4.0;
const Z_CONDUIT_BREAK: f32 = 4.08;
const Z_HULL_ROOF: f32 = 10.0;
const Z_HULL_SPRITE: f32 = 10.2;

const O2_BAR_CENTER_X: f32 = -16.5;
const O2_BAR_BOTTOM_Y: f32 = -8.0;
const O2_BAR_TRACK_CENTER_Y: f32 = -1.0;
const O2_BAR_MAX_HEIGHT: f32 = 14.0;

/// Converts authoritative `SpaceTransform` into a Bevy 2D `Transform`, falling back to `bevy_tf`
/// for minimal UI tests that spawn ships with only `Transform`.
pub fn resolve_ship_world_transform(
    space_tf: Option<&SpaceTransform>,
    bevy_tf: Option<&Transform>,
) -> Transform {
    if let Some(st) = space_tf {
        let x = if st.x.is_finite() { st.x as f32 } else { 0.0 };
        let y = if st.y.is_finite() { st.y as f32 } else { 0.0 };
        let rot = if st.rotation.is_finite() {
            st.rotation
        } else {
            0.0
        };
        Transform::from_xyz(x, y, 0.0).with_rotation(Quat::from_rotation_z(rot))
    } else {
        bevy_tf.copied().unwrap_or_default()
    }
}

/// Alert classification for a mannable bridge or weapon station (`Helm`, `FireControl`, `Weapon`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StationAlertKind {
    Operational,
    Unmanned,
    NoPower,
}

/// Pure, colorblind-safe visual badge specification for a mannable station.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StationBadgeSpec {
    pub alert: StationAlertKind,
    pub tag: &'static str,
    pub icon_label: &'static str,
    pub border_color: Color,
}

/// Classifies whether a `Helm`, `FireControl`, or `Weapon` station is `Operational`, `Unmanned`,
/// or `NoPower` (returning `None` for non-station submodules).
pub fn classify_station_alert(
    sub_pid: PersistentId,
    sub: &Submodule,
    grid: &ShipInteriorGrid,
    manning: &ShipStationManning,
    registry: Option<&DataRegistry>,
) -> Option<StationBadgeSpec> {
    if !is_mannable_station(sub.category) {
        return None;
    }

    let powered_and_intact = sub.active
        && sub.health.is_finite()
        && sub.health > 0.0
        && is_submodule_powered_and_intact(grid, sub);
    if !powered_and_intact {
        let spec = classify_station_status_badge(WeaponStatusFlags::NO_POWER, false, "MANNED");
        return Some(StationBadgeSpec {
            alert: StationAlertKind::NoPower,
            tag: spec.tag,
            icon_label: spec.icon_label,
            border_color: spec.border_color,
        });
    }

    let alert = match sub.category {
        SubmoduleCategory::Helm => {
            if manning.helm_manned {
                StationAlertKind::Operational
            } else {
                StationAlertKind::Unmanned
            }
        }
        SubmoduleCategory::FireControl => {
            if manning.fire_control_manned {
                StationAlertKind::Operational
            } else {
                StationAlertKind::Unmanned
            }
        }
        SubmoduleCategory::Weapon => {
            let mount_kind = registry
                .and_then(|r| r.submodule(&sub.def_id))
                .and_then(|d| d.weapon_spec.as_ref())
                .map(|w| w.mount_kind);
            match mount_kind {
                Some(MountKind::Fixed) => {
                    if !manning.fire_control_manned {
                        StationAlertKind::Unmanned
                    } else if !manning.fire_control_operational {
                        StationAlertKind::NoPower
                    } else {
                        StationAlertKind::Operational
                    }
                }
                Some(MountKind::Turret) | None => {
                    if manning.manned_weapon_stations.contains_key(&sub_pid) {
                        StationAlertKind::Operational
                    } else {
                        StationAlertKind::Unmanned
                    }
                }
            }
        }
        _ => return None,
    };

    let flags = match alert {
        StationAlertKind::Operational => WeaponStatusFlags::NONE,
        StationAlertKind::Unmanned => WeaponStatusFlags::UNMANNED,
        StationAlertKind::NoPower => WeaponStatusFlags::NO_POWER,
    };
    let spec = classify_station_status_badge(flags, false, "MANNED");
    Some(StationBadgeSpec {
        alert,
        tag: spec.tag,
        icon_label: spec.icon_label,
        border_color: spec.border_color,
    })
}

/// Extended operational & combat status badge kind for `Helm`, `FireControl`, and `Weapon` stations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StationStatusKind {
    Operational,
    Unmanned,
    NoPower,
    Overheated,
    OutOfArc,
    Slewing,
}

/// Pure, colorblind-safe status badge specification for `Weapon`, `FireControl`, and `Helm` overlays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StationStatusBadgeSpec {
    pub kind: StationStatusKind,
    pub tag: &'static str,
    pub icon_label: &'static str,
    pub bg_color: Color,
    pub border_color: Color,
}

/// Derives the highest-priority non-color-only station/weapon status badge from combat flags and
/// thermal overheat state (`NO POWER` > `UNMANNED` > `OVERHEAT` > `OUT OF ARC` > `SLEWING` >
/// operational).
///
/// Pass `"MANNED"` for interior station overlays or `"READY"` for tactical weapon hardpoint cards.
pub fn classify_station_status_badge(
    flags: WeaponStatusFlags,
    overheated: bool,
    operational_tag: &'static str,
) -> StationStatusBadgeSpec {
    if flags.contains(WeaponStatusFlags::NO_POWER) {
        StationStatusBadgeSpec {
            kind: StationStatusKind::NoPower,
            tag: "NO POWER",
            icon_label: "[X]",
            bg_color: Color::srgba(0.45, 0.14, 0.02, 0.95),
            border_color: palette::DOOR_CLOSED_LEAF,
        }
    } else if flags.contains(WeaponStatusFlags::UNMANNED) {
        StationStatusBadgeSpec {
            kind: StationStatusKind::Unmanned,
            tag: "UNMANNED",
            icon_label: "[!]",
            bg_color: Color::srgba(0.38, 0.32, 0.04, 0.95),
            border_color: palette::DOOR_LOCK_BAR,
        }
    } else if overheated || flags.contains(WeaponStatusFlags::OVERHEATED) {
        StationStatusBadgeSpec {
            kind: StationStatusKind::Overheated,
            tag: "OVERHEAT",
            icon_label: "[^]",
            bg_color: Color::srgba(0.52, 0.18, 0.02, 0.95),
            border_color: palette::HAZARD_FIRE,
        }
    } else if flags.contains(WeaponStatusFlags::OUT_OF_ARC) {
        StationStatusBadgeSpec {
            kind: StationStatusKind::OutOfArc,
            tag: "OUT OF ARC",
            icon_label: "[<>]",
            bg_color: Color::srgba(0.36, 0.24, 0.04, 0.95),
            border_color: palette::HARDPOINT_WEAPON,
        }
    } else if flags.contains(WeaponStatusFlags::SLEWING) {
        StationStatusBadgeSpec {
            kind: StationStatusKind::Slewing,
            tag: "SLEWING",
            icon_label: "[~]",
            bg_color: Color::srgba(0.08, 0.24, 0.36, 0.95),
            border_color: palette::CORRIDOR_RAIL,
        }
    } else {
        StationStatusBadgeSpec {
            kind: StationStatusKind::Operational,
            tag: operational_tag,
            icon_label: "[OK]",
            bg_color: Color::srgba(0.00, 0.30, 0.22, 0.92),
            border_color: palette::DOOR_OPEN_SEAL,
        }
    }
}

/// Classifies a mannable station's non-color-only badge status (`NO POWER`, `UNMANNED`,
/// `OVERHEAT`, `OUT OF ARC`, `SLEWING`, or `MANNED`).
pub fn classify_station_status_with_weapon(
    sub_pid: PersistentId,
    sub: &Submodule,
    weapon_state: Option<&WeaponHardpointState>,
    grid: &ShipInteriorGrid,
    manning: &ShipStationManning,
    registry: Option<&DataRegistry>,
) -> Option<StationStatusBadgeSpec> {
    let base = classify_station_alert(sub_pid, sub, grid, manning, registry)?;
    let mut flags = weapon_state
        .map(|w| w.status_flags)
        .unwrap_or(WeaponStatusFlags::NONE);
    flags.remove(WeaponStatusFlags::NO_POWER | WeaponStatusFlags::UNMANNED);
    match base.alert {
        StationAlertKind::NoPower => flags.insert(WeaponStatusFlags::NO_POWER),
        StationAlertKind::Unmanned => flags.insert(WeaponStatusFlags::UNMANNED),
        StationAlertKind::Operational => {}
    }

    Some(classify_station_status_badge(
        flags,
        sub.thermal.overheated,
        "MANNED",
    ))
}

/// Sanitizes an arbitrary float into `[0.0, 1.0]`, mapping non-finite values to `0.0`.
#[inline]
pub fn sanitize_unit_float(val: f32) -> f32 {
    if val.is_finite() {
        val.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Distinct procedural shape/silhouette categories for ship interior tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileSilhouette {
    ArmoredWall,
    RoomDeck,
    TransitCorridor,
    BulkheadDoorOpen,
    BulkheadDoorClosed,
    AirlockHatchOpen,
    AirlockHatchClosed,
    HardpointPylon(HardpointSlotType),
}

/// Distinct procedural shape/silhouette categories for installed submodules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmoduleSilhouette {
    ReactorCore,
    LifeSupportScrubber,
    MedbayCross,
    HelmConsole,
    FireControlConsole,
    ThrusterNozzle,
    ShieldEmitter,
    WeaponTurret,
    WeaponFixedBreech,
    WeaponTurretWell,
    CargoPallet,
    BusAdapterBridge,
    JumpDriveRing,
}

/// Conduit visual status derived from `ShipTile` power and conduit flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConduitState {
    None,
    Unpowered,
    Powered,
    Severed,
}

/// Pure, testable visual specification for a single `ShipTile`.
#[derive(Debug, Clone, PartialEq)]
pub struct TileVisualSpec {
    pub silhouette: TileSilhouette,
    pub base_color: Color,
    pub detail_color: Color,
    pub accent_color: Color,
    pub conduit_state: ConduitState,
    pub unpowered_dim: bool,
    pub oxygen_tier: OxygenVisualTier,
    pub oxygen_pct_norm: f32,
    pub low_o2: bool,
    pub gas_hazard_tier: GasHazardTier,
    pub gas_hazard_code: Option<String>,
    pub fire_tier: FireIntensityTier,
    pub fire_intensity_norm: f32,
    pub on_fire: bool,
    pub breached: bool,
    pub breach_severity: f32,
    pub has_deep_scar: bool,
    pub deep_scar_level: u8,
    pub deep_scar_tier: DeepScarVisualTier,
}

/// Pure, testable visual specification for an installed `Submodule`.
#[derive(Debug, Clone, PartialEq)]
pub struct SubmoduleVisualSpec {
    pub silhouette: SubmoduleSilhouette,
    pub chassis_color: Color,
    pub trim_color: Color,
    pub icon_color: Color,
    pub active: bool,
}

/// Colorblind-safe Okabe-Ito-inspired palette constants.
pub mod palette {
    use bevy::prelude::Color;

    pub const UNDER_HULL: Color = Color::srgb(0.06, 0.08, 0.11);
    pub const WALL_BASE: Color = Color::srgb(0.17, 0.21, 0.27);
    pub const WALL_BEVEL: Color = Color::srgb(0.27, 0.33, 0.41);
    pub const WALL_BRACE: Color = Color::srgb(0.38, 0.45, 0.55);

    pub const FLOOR_BASE: Color = Color::srgb(0.11, 0.14, 0.19);
    pub const FLOOR_MARK: Color = Color::srgb(0.18, 0.23, 0.30);

    pub const CORRIDOR_MARGIN: Color = Color::srgb(0.08, 0.10, 0.14);
    pub const CORRIDOR_DECK: Color = Color::srgb(0.20, 0.27, 0.36);
    pub const CORRIDOR_RAIL: Color = Color::srgb(0.34, 0.71, 0.91); // Sky blue #56B4E9

    pub const DOOR_FRAME: Color = Color::srgb(0.22, 0.27, 0.34);
    pub const DOOR_OPEN_LEAF: Color = Color::srgb(0.34, 0.71, 0.91);
    pub const DOOR_OPEN_SEAL: Color = Color::srgb(0.00, 0.62, 0.45); // Teal #009E73
    pub const DOOR_CLOSED_LEAF: Color = Color::srgb(0.84, 0.37, 0.00); // Vermilion #D55E00
    pub const DOOR_LOCK_BAR: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442

    pub const AIRLOCK_COLLAR: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const AIRLOCK_BODY: Color = Color::srgb(0.16, 0.22, 0.29);

    pub const HARDPOINT_BASE: Color = Color::srgb(0.20, 0.25, 0.32);
    pub const HARDPOINT_THRUSTER: Color = Color::srgb(0.34, 0.71, 0.91);
    pub const HARDPOINT_WEAPON: Color = Color::srgb(0.90, 0.62, 0.00); // Amber #E69F00
    pub const HARDPOINT_UTILITY: Color = Color::srgb(0.00, 0.62, 0.45);

    pub const CONDUIT_POWERED: Color = Color::srgb(0.34, 0.71, 0.91);
    pub const CONDUIT_UNPOWERED: Color = Color::srgb(0.32, 0.38, 0.47);
    pub const CONDUIT_SEVERED: Color = Color::srgb(0.84, 0.37, 0.00);
    pub const CONDUIT_SEVERED_STUB: Color = Color::srgb(0.94, 0.89, 0.26);

    pub const UNPOWERED_DIM: Color = Color::srgba(0.02, 0.03, 0.06, 0.50);
    pub const O2_LOW_SHADE: Color = Color::srgba(0.94, 0.89, 0.26, 0.18);
    pub const O2_VACUUM_SHADE: Color = Color::srgba(0.80, 0.47, 0.65, 0.30);
    pub const FIRE_SHADE_LOW: Color = Color::srgba(0.84, 0.37, 0.00, 0.14);
    pub const FIRE_SHADE_MED: Color = Color::srgba(0.84, 0.37, 0.00, 0.24);
    pub const FIRE_SHADE_HIGH: Color = Color::srgba(0.84, 0.37, 0.00, 0.35);
    pub const GAUGE_TRACK: Color = Color::srgba(0.04, 0.06, 0.09, 0.92);

    pub const HAZARD_LOW_O2: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const HAZARD_FIRE: Color = Color::srgb(0.84, 0.37, 0.00);
    pub const FIRE_CORE: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const HAZARD_BREACH: Color = Color::srgb(0.80, 0.47, 0.65); // Reddish purple #CC79A7
    pub const BREACH_VENT: Color = Color::srgb(0.95, 0.96, 0.99);
    pub const DEEP_SCAR_SCORCH: Color = Color::srgba(0.04, 0.03, 0.03, 0.65);
    pub const DEEP_SCAR: Color = Color::srgb(0.90, 0.62, 0.00);
    pub const DEEP_SCAR_RIB: Color = Color::srgb(0.76, 0.49, 0.12);
    pub const DEEP_SCAR_WELD: Color = Color::srgb(0.94, 0.89, 0.26);

    pub const GAS_TOXIC_PATTERN: Color = Color::srgba(0.00, 0.62, 0.45, 0.86); // Bluish green #009E73
    pub const GAS_TOXIC_SHADE: Color = Color::srgba(0.00, 0.62, 0.45, 0.16);
    pub const GAS_NON_BREATHABLE_PATTERN: Color = Color::srgba(0.00, 0.45, 0.70, 0.82); // Blue #0072B2
    pub const GAS_NON_BREATHABLE_SHADE: Color = Color::srgba(0.00, 0.45, 0.70, 0.14);
    pub const GAS_BADGE_BG: Color = Color::srgba(0.04, 0.06, 0.09, 0.94);
    pub const GAS_BADGE_TEXT: Color = Color::srgb(0.96, 0.98, 1.00);

    pub const SUB_CHASSIS: Color = Color::srgb(0.13, 0.16, 0.22);
    pub const SUB_INACTIVE_TINT: Color = Color::srgb(0.35, 0.38, 0.44);
}

/// Computes the local ship-space center `(x, y)` of tile `(x, y)` in a `width x height` grid.
/// Row `y = 0` maps to the top (`+Y`) of the ship and `x = 0` maps to the stern (`-X`).
pub fn grid_to_local_center(x: u16, y: u16, width: u16, height: u16, tile_size: f32) -> Vec2 {
    let w = f32::from(width);
    let h = f32::from(height);
    Vec2::new(
        (f32::from(x) - (w - 1.0) * 0.5) * tile_size,
        ((h - 1.0) * 0.5 - f32::from(y)) * tile_size,
    )
}

/// Computes the local ship-space center of a multi-tile `Submodule` footprint.
pub fn submodule_to_local_center(
    pos: GridPos,
    footprint: GridSize,
    grid_width: u16,
    grid_height: u16,
    tile_size: f32,
) -> Vec2 {
    let top_left = grid_to_local_center(pos.x(), pos.y(), grid_width, grid_height, tile_size);
    let end_x = pos.x().saturating_add(footprint.width.saturating_sub(1));
    let end_y = pos.y().saturating_add(footprint.height.saturating_sub(1));
    let bottom_right = grid_to_local_center(end_x, end_y, grid_width, grid_height, tile_size);
    (top_left + bottom_right) * 0.5
}

/// Derives the pure visual specification (silhouette, colors, conduit, and hazard cues) for a tile
/// using optional `species` atmospheric rules and `gas_defs` abbreviations.
pub fn tile_visual_spec_for_context(
    tile: &ShipTile,
    hardpoint: Option<&HardpointMount>,
    species: Option<&SpeciesDef>,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> TileVisualSpec {
    let (silhouette, base_color, detail_color, accent_color) = match tile.kind {
        TileKind::HullWall => (
            TileSilhouette::ArmoredWall,
            palette::WALL_BASE,
            palette::WALL_BEVEL,
            palette::WALL_BRACE,
        ),
        TileKind::Floor => (
            TileSilhouette::RoomDeck,
            palette::FLOOR_BASE,
            palette::FLOOR_MARK,
            palette::FLOOR_MARK,
        ),
        TileKind::Corridor => (
            TileSilhouette::TransitCorridor,
            palette::CORRIDOR_MARGIN,
            palette::CORRIDOR_DECK,
            palette::CORRIDOR_RAIL,
        ),
        TileKind::BulkheadDoor => {
            if tile.door_open {
                (
                    TileSilhouette::BulkheadDoorOpen,
                    palette::DOOR_FRAME,
                    palette::DOOR_OPEN_LEAF,
                    palette::DOOR_OPEN_SEAL,
                )
            } else {
                (
                    TileSilhouette::BulkheadDoorClosed,
                    palette::DOOR_FRAME,
                    palette::DOOR_CLOSED_LEAF,
                    palette::DOOR_LOCK_BAR,
                )
            }
        }
        TileKind::Airlock => {
            if tile.door_open {
                (
                    TileSilhouette::AirlockHatchOpen,
                    palette::AIRLOCK_BODY,
                    palette::AIRLOCK_COLLAR,
                    palette::DOOR_OPEN_SEAL,
                )
            } else {
                (
                    TileSilhouette::AirlockHatchClosed,
                    palette::AIRLOCK_BODY,
                    palette::AIRLOCK_COLLAR,
                    palette::DOOR_CLOSED_LEAF,
                )
            }
        }
        TileKind::Hardpoint => {
            let slot = hardpoint
                .map(|hp| hp.slot_type)
                .unwrap_or(HardpointSlotType::UtilityPod);
            let accent = match slot {
                HardpointSlotType::MainThruster => palette::HARDPOINT_THRUSTER,
                HardpointSlotType::SmallWeapon
                | HardpointSlotType::MediumWeapon
                | HardpointSlotType::LargeWeapon
                | HardpointSlotType::SpinalWeapon => palette::HARDPOINT_WEAPON,
                HardpointSlotType::UtilityPod => palette::HARDPOINT_UTILITY,
            };
            (
                TileSilhouette::HardpointPylon(slot),
                palette::HARDPOINT_BASE,
                palette::WALL_BEVEL,
                accent,
            )
        }
    };

    let has_conduit_slot = tile.kind.supports_conduit();
    let conduit_state = if !has_conduit_slot {
        ConduitState::None
    } else if !tile.conduit_intact {
        ConduitState::Severed
    } else if tile.power_connected {
        ConduitState::Powered
    } else {
        ConduitState::Unpowered
    };

    let oxygen_pct = tile.gas_pct("oxygen");
    let oxygen_tier = classify_oxygen_tier(tile.kind, oxygen_pct);
    let oxygen_pct_norm = normalized_o2_fill(tile.kind, oxygen_pct);
    let gas_hazard = classify_gas_hazard(tile, species, gas_defs);
    let fire_tier = if !tile.kind.is_pressurized() {
        FireIntensityTier::None
    } else {
        classify_fire_tier(tile.fire_intensity)
    };
    let fire_intensity_norm = if fire_tier == FireIntensityTier::None {
        0.0
    } else {
        normalized_fire_intensity(tile.fire_intensity)
    };
    let breach_severity = if tile.breach_severity.is_finite() && tile.breach_severity > 0.0 {
        tile.breach_severity
    } else {
        0.0
    };

    let deep_scar_level = tile.clamped_deep_scar_level();
    let deep_scar_tier = classify_deep_scar_tier(deep_scar_level);

    TileVisualSpec {
        silhouette,
        base_color,
        detail_color,
        accent_color,
        conduit_state,
        unpowered_dim: has_conduit_slot && !tile.power_connected,
        oxygen_tier,
        oxygen_pct_norm,
        low_o2: matches!(
            oxygen_tier,
            OxygenVisualTier::Low | OxygenVisualTier::Vacuum
        ),
        gas_hazard_tier: gas_hazard.tier,
        gas_hazard_code: gas_hazard.dominant_gas_code,
        fire_tier,
        fire_intensity_norm,
        on_fire: fire_tier != FireIntensityTier::None,
        breached: breach_severity > 0.0,
        breach_severity,
        has_deep_scar: deep_scar_level > 0,
        deep_scar_level,
        deep_scar_tier,
    }
}

/// Derives the pure visual specification (silhouette, colors, conduit, and hazard cues) for a tile.
pub fn tile_visual_spec(tile: &ShipTile, hardpoint: Option<&HardpointMount>) -> TileVisualSpec {
    tile_visual_spec_for_context(tile, hardpoint, None, None)
}

/// Derives the pure visual specification (silhouette and corporate trim) for an installed `Submodule`,
/// distinguishing inline fixed breech bays (`WeaponFixedBreech`) from turret-well gunner rings
/// (`WeaponTurretWell`) when `registry` is available.
pub fn submodule_visual_spec_for_context(
    sub: &Submodule,
    registry: Option<&DataRegistry>,
) -> SubmoduleVisualSpec {
    let silhouette = match sub.category {
        SubmoduleCategory::Reactor => SubmoduleSilhouette::ReactorCore,
        SubmoduleCategory::LifeSupport => SubmoduleSilhouette::LifeSupportScrubber,
        SubmoduleCategory::Medbay => SubmoduleSilhouette::MedbayCross,
        SubmoduleCategory::Helm => SubmoduleSilhouette::HelmConsole,
        SubmoduleCategory::FireControl => SubmoduleSilhouette::FireControlConsole,
        SubmoduleCategory::Thruster => SubmoduleSilhouette::ThrusterNozzle,
        SubmoduleCategory::Shield => SubmoduleSilhouette::ShieldEmitter,
        SubmoduleCategory::Weapon => {
            let mount_kind = registry
                .and_then(|r| r.submodule(&sub.def_id))
                .and_then(|d| d.weapon_spec.as_ref())
                .map(|w| w.mount_kind);
            match mount_kind {
                Some(MountKind::Fixed) => SubmoduleSilhouette::WeaponFixedBreech,
                Some(MountKind::Turret) => SubmoduleSilhouette::WeaponTurretWell,
                None => SubmoduleSilhouette::WeaponTurret,
            }
        }
        SubmoduleCategory::CargoBay => SubmoduleSilhouette::CargoPallet,
        SubmoduleCategory::BusAdapter => SubmoduleSilhouette::BusAdapterBridge,
        SubmoduleCategory::JumpDrive => SubmoduleSilhouette::JumpDriveRing,
    };

    let (_, trim_color) = hull_livery_colors(&sub.manufacturer_id);
    let active_icon = match sub.category {
        SubmoduleCategory::Reactor => Color::srgb(0.34, 0.71, 0.91),
        SubmoduleCategory::LifeSupport => Color::srgb(0.00, 0.62, 0.45),
        SubmoduleCategory::Medbay => Color::srgb(0.95, 0.95, 0.95),
        SubmoduleCategory::Helm => Color::srgb(0.34, 0.71, 0.91),
        SubmoduleCategory::FireControl => Color::srgb(0.90, 0.62, 0.00),
        SubmoduleCategory::Thruster => Color::srgb(0.34, 0.71, 0.91),
        SubmoduleCategory::Shield => Color::srgb(0.34, 0.71, 0.91),
        SubmoduleCategory::Weapon => Color::srgb(0.90, 0.62, 0.00),
        SubmoduleCategory::CargoBay => Color::srgb(0.90, 0.62, 0.00),
        SubmoduleCategory::BusAdapter => Color::srgb(0.94, 0.89, 0.26),
        SubmoduleCategory::JumpDrive => Color::srgb(0.80, 0.47, 0.65),
    };

    SubmoduleVisualSpec {
        silhouette,
        chassis_color: palette::SUB_CHASSIS,
        trim_color: if sub.active {
            trim_color
        } else {
            palette::SUB_INACTIVE_TINT
        },
        icon_color: if sub.active {
            active_icon
        } else {
            palette::SUB_INACTIVE_TINT
        },
        active: sub.active,
    }
}

/// Derives the pure visual specification (silhouette and corporate trim) for an installed `Submodule`.
pub fn submodule_visual_spec(sub: &Submodule) -> SubmoduleVisualSpec {
    submodule_visual_spec_for_context(sub, None)
}

/// Shared procedural 2D mesh and colorblind-safe material cache for ship rendering.
#[derive(Resource, Clone)]
pub struct ShipRenderAssets {
    pub unit_square: Handle<Mesh>,
    pub octagon: Handle<Mesh>,
    pub hexagon: Handle<Mesh>,
    pub circle: Handle<Mesh>,
    pub annulus: Handle<Mesh>,
    pub rhombus: Handle<Mesh>,
    pub triangle_left: Handle<Mesh>,
    pub triangle_right: Handle<Mesh>,

    pub under_hull_mat: Handle<ColorMaterial>,
    pub wall_base_mat: Handle<ColorMaterial>,
    pub wall_bevel_mat: Handle<ColorMaterial>,
    pub wall_brace_mat: Handle<ColorMaterial>,
    pub floor_base_mat: Handle<ColorMaterial>,
    pub floor_mark_mat: Handle<ColorMaterial>,
    pub corridor_margin_mat: Handle<ColorMaterial>,
    pub corridor_deck_mat: Handle<ColorMaterial>,
    pub corridor_rail_mat: Handle<ColorMaterial>,
    pub door_frame_mat: Handle<ColorMaterial>,
    pub door_open_leaf_mat: Handle<ColorMaterial>,
    pub door_open_seal_mat: Handle<ColorMaterial>,
    pub door_closed_leaf_mat: Handle<ColorMaterial>,
    pub door_lock_bar_mat: Handle<ColorMaterial>,
    pub airlock_collar_mat: Handle<ColorMaterial>,
    pub airlock_body_mat: Handle<ColorMaterial>,
    pub hardpoint_base_mat: Handle<ColorMaterial>,
    pub hardpoint_thruster_mat: Handle<ColorMaterial>,
    pub hardpoint_weapon_mat: Handle<ColorMaterial>,
    pub hardpoint_utility_mat: Handle<ColorMaterial>,
    pub conduit_powered_mat: Handle<ColorMaterial>,
    pub conduit_unpowered_mat: Handle<ColorMaterial>,
    pub conduit_severed_mat: Handle<ColorMaterial>,
    pub conduit_severed_stub_mat: Handle<ColorMaterial>,
    pub unpowered_dim_mat: Handle<ColorMaterial>,
    pub o2_low_shade_mat: Handle<ColorMaterial>,
    pub o2_vacuum_shade_mat: Handle<ColorMaterial>,
    pub fire_shade_low_mat: Handle<ColorMaterial>,
    pub fire_shade_med_mat: Handle<ColorMaterial>,
    pub fire_shade_high_mat: Handle<ColorMaterial>,
    pub gauge_track_mat: Handle<ColorMaterial>,
    pub hazard_low_o2_mat: Handle<ColorMaterial>,
    pub hazard_fire_mat: Handle<ColorMaterial>,
    pub fire_core_mat: Handle<ColorMaterial>,
    pub hazard_breach_mat: Handle<ColorMaterial>,
    pub breach_vent_mat: Handle<ColorMaterial>,
    pub deep_scar_scorch_mat: Handle<ColorMaterial>,
    pub deep_scar_mat: Handle<ColorMaterial>,
    pub deep_scar_rib_mat: Handle<ColorMaterial>,
    pub deep_scar_weld_mat: Handle<ColorMaterial>,
    pub gas_toxic_pattern_mat: Handle<ColorMaterial>,
    pub gas_toxic_shade_mat: Handle<ColorMaterial>,
    pub gas_non_breathable_pattern_mat: Handle<ColorMaterial>,
    pub gas_non_breathable_shade_mat: Handle<ColorMaterial>,
    pub gas_badge_bg_mat: Handle<ColorMaterial>,
    pub sub_chassis_mat: Handle<ColorMaterial>,
}

impl FromWorld for ShipRenderAssets {
    fn from_world(world: &mut World) -> Self {
        let (
            unit_square,
            octagon,
            hexagon,
            circle,
            annulus,
            rhombus,
            triangle_left,
            triangle_right,
        ) = {
            let mut meshes = world.resource_mut::<Assets<Mesh>>();
            (
                meshes.add(Rectangle::new(1.0, 1.0)),
                meshes.add(RegularPolygon::new(0.5, 8)),
                meshes.add(RegularPolygon::new(0.5, 6)),
                meshes.add(Circle::new(0.5)),
                meshes.add(Annulus::new(0.30, 0.50)),
                meshes.add(Rhombus::new(1.0, 1.0)),
                meshes.add(Triangle2d::new(
                    Vec2::new(-0.5, 0.0),
                    Vec2::new(0.5, -0.45),
                    Vec2::new(0.5, 0.45),
                )),
                meshes.add(Triangle2d::new(
                    Vec2::new(0.5, 0.0),
                    Vec2::new(-0.5, 0.45),
                    Vec2::new(-0.5, -0.45),
                )),
            )
        };

        let mut materials = world.resource_mut::<Assets<ColorMaterial>>();
        Self {
            unit_square,
            octagon,
            hexagon,
            circle,
            annulus,
            rhombus,
            triangle_left,
            triangle_right,
            under_hull_mat: materials.add(ColorMaterial::from_color(palette::UNDER_HULL)),
            wall_base_mat: materials.add(ColorMaterial::from_color(palette::WALL_BASE)),
            wall_bevel_mat: materials.add(ColorMaterial::from_color(palette::WALL_BEVEL)),
            wall_brace_mat: materials.add(ColorMaterial::from_color(palette::WALL_BRACE)),
            floor_base_mat: materials.add(ColorMaterial::from_color(palette::FLOOR_BASE)),
            floor_mark_mat: materials.add(ColorMaterial::from_color(palette::FLOOR_MARK)),
            corridor_margin_mat: materials.add(ColorMaterial::from_color(palette::CORRIDOR_MARGIN)),
            corridor_deck_mat: materials.add(ColorMaterial::from_color(palette::CORRIDOR_DECK)),
            corridor_rail_mat: materials.add(ColorMaterial::from_color(palette::CORRIDOR_RAIL)),
            door_frame_mat: materials.add(ColorMaterial::from_color(palette::DOOR_FRAME)),
            door_open_leaf_mat: materials.add(ColorMaterial::from_color(palette::DOOR_OPEN_LEAF)),
            door_open_seal_mat: materials.add(ColorMaterial::from_color(palette::DOOR_OPEN_SEAL)),
            door_closed_leaf_mat: materials
                .add(ColorMaterial::from_color(palette::DOOR_CLOSED_LEAF)),
            door_lock_bar_mat: materials.add(ColorMaterial::from_color(palette::DOOR_LOCK_BAR)),
            airlock_collar_mat: materials.add(ColorMaterial::from_color(palette::AIRLOCK_COLLAR)),
            airlock_body_mat: materials.add(ColorMaterial::from_color(palette::AIRLOCK_BODY)),
            hardpoint_base_mat: materials.add(ColorMaterial::from_color(palette::HARDPOINT_BASE)),
            hardpoint_thruster_mat: materials
                .add(ColorMaterial::from_color(palette::HARDPOINT_THRUSTER)),
            hardpoint_weapon_mat: materials
                .add(ColorMaterial::from_color(palette::HARDPOINT_WEAPON)),
            hardpoint_utility_mat: materials
                .add(ColorMaterial::from_color(palette::HARDPOINT_UTILITY)),
            conduit_powered_mat: materials.add(ColorMaterial::from_color(palette::CONDUIT_POWERED)),
            conduit_unpowered_mat: materials
                .add(ColorMaterial::from_color(palette::CONDUIT_UNPOWERED)),
            conduit_severed_mat: materials.add(ColorMaterial::from_color(palette::CONDUIT_SEVERED)),
            conduit_severed_stub_mat: materials
                .add(ColorMaterial::from_color(palette::CONDUIT_SEVERED_STUB)),
            unpowered_dim_mat: materials.add(ColorMaterial::from_color(palette::UNPOWERED_DIM)),
            o2_low_shade_mat: materials.add(ColorMaterial::from_color(palette::O2_LOW_SHADE)),
            o2_vacuum_shade_mat: materials.add(ColorMaterial::from_color(palette::O2_VACUUM_SHADE)),
            fire_shade_low_mat: materials.add(ColorMaterial::from_color(palette::FIRE_SHADE_LOW)),
            fire_shade_med_mat: materials.add(ColorMaterial::from_color(palette::FIRE_SHADE_MED)),
            fire_shade_high_mat: materials.add(ColorMaterial::from_color(palette::FIRE_SHADE_HIGH)),
            gauge_track_mat: materials.add(ColorMaterial::from_color(palette::GAUGE_TRACK)),
            hazard_low_o2_mat: materials.add(ColorMaterial::from_color(palette::HAZARD_LOW_O2)),
            hazard_fire_mat: materials.add(ColorMaterial::from_color(palette::HAZARD_FIRE)),
            fire_core_mat: materials.add(ColorMaterial::from_color(palette::FIRE_CORE)),
            hazard_breach_mat: materials.add(ColorMaterial::from_color(palette::HAZARD_BREACH)),
            breach_vent_mat: materials.add(ColorMaterial::from_color(palette::BREACH_VENT)),
            deep_scar_scorch_mat: materials
                .add(ColorMaterial::from_color(palette::DEEP_SCAR_SCORCH)),
            deep_scar_mat: materials.add(ColorMaterial::from_color(palette::DEEP_SCAR)),
            deep_scar_rib_mat: materials.add(ColorMaterial::from_color(palette::DEEP_SCAR_RIB)),
            deep_scar_weld_mat: materials.add(ColorMaterial::from_color(palette::DEEP_SCAR_WELD)),
            gas_toxic_pattern_mat: materials
                .add(ColorMaterial::from_color(palette::GAS_TOXIC_PATTERN)),
            gas_toxic_shade_mat: materials.add(ColorMaterial::from_color(palette::GAS_TOXIC_SHADE)),
            gas_non_breathable_pattern_mat: materials.add(ColorMaterial::from_color(
                palette::GAS_NON_BREATHABLE_PATTERN,
            )),
            gas_non_breathable_shade_mat: materials
                .add(ColorMaterial::from_color(palette::GAS_NON_BREATHABLE_SHADE)),
            gas_badge_bg_mat: materials.add(ColorMaterial::from_color(palette::GAS_BADGE_BG)),
            sub_chassis_mat: materials.add(ColorMaterial::from_color(palette::SUB_CHASSIS)),
        }
    }
}

/// Tracks rendered ship visual roots and submodule visual entities.
#[derive(Resource, Default, Debug)]
pub struct RenderedShipRegistry {
    pub ships: HashMap<Entity, Entity>,
    pub ship_pid_to_root: HashMap<PersistentId, Entity>,
    pub submodules: HashMap<Entity, Entity>,
}

/// Visual root entity for a rendered ship, storing per-tile reactive visual entity handles.
#[derive(Component, Debug)]
pub struct ShipVisualRoot {
    pub ship_entity: Entity,
    pub ship_pid: PersistentId,
    pub tile_slots: Vec<TileVisualSlot>,
}

/// Child visual entity handles for a single `ShipTile` that react to simulation updates.
#[derive(Debug, Clone)]
pub struct TileVisualSlot {
    pub center: Vec2,
    pub open_parts: Vec<Entity>,
    pub closed_parts: Vec<Entity>,
    pub unpowered_dim: Option<Entity>,
    pub conduit: Option<Entity>,
    pub conduit_powered_node: Option<Entity>,
    pub conduit_unpowered_node: Option<Entity>,
    pub conduit_severed_parts: Vec<Entity>,
    pub conduit_severed_stubs: Vec<Entity>,
    pub o2_shade: Option<Entity>,
    pub vacuum_frame_parts: Vec<Entity>,
    pub low_o2_badge: Entity,
    pub vacuum_badge_parts: Vec<Entity>,
    pub o2_bar_track: Option<Entity>,
    pub o2_bar_fill: Option<Entity>,
    pub gas_hazard_shade: Option<Entity>,
    pub gas_hazard_hatch_parts: Vec<Entity>,
    pub gas_hazard_stipple_parts: Vec<Entity>,
    pub gas_hazard_badge_bg: Option<Entity>,
    pub gas_hazard_badge_border: Option<Entity>,
    pub gas_hazard_badge_text: Option<Entity>,
    pub fire_shade: Option<Entity>,
    pub fire_badge: Entity,
    pub fire_core: Option<Entity>,
    pub fire_intensity_pips: Vec<Entity>,
    pub breach_badge: Entity,
    pub breach_vent_chevrons: Vec<Entity>,
    pub scar_badge: Entity,
    pub scar_lv1_parts: Vec<Entity>,
    pub scar_lv2_parts: Vec<Entity>,
    pub scar_lv3_parts: Vec<Entity>,
}

/// Marker component for the rotating gunner aim indicator inside a `WeaponTurretWell` cutaway.
#[derive(Component, Debug, Clone, Copy)]
pub struct SubmoduleAimPivot;

/// Marker component and status badge handles for an installed `Submodule`'s visual root entity.
#[derive(Component, Debug, Clone)]
pub struct SubmoduleVisualRoot {
    pub submodule_entity: Entity,
    pub ship_id: PersistentId,
    pub overheat_ring: Option<Entity>,
    pub turret_well_aim_pivot: Option<Entity>,
    pub station_badge_root: Option<Entity>,
    pub station_badge_border: Option<Entity>,
    pub station_badge_text: Option<Entity>,
    pub station_unmanned_icon_parts: Vec<Entity>,
    pub station_nopower_icon_parts: Vec<Entity>,
    pub station_overheat_icon_parts: Vec<Entity>,
    pub station_out_of_arc_icon_parts: Vec<Entity>,
    pub station_slewing_icon_parts: Vec<Entity>,
}

/// Read-only query item for syncing ship visuals from authoritative simulation state.
type ShipVisualQueryItem<'a> = (
    Entity,
    &'a PersistentId,
    &'a ShipHull,
    &'a ShipInteriorGrid,
    Option<&'a ShipDeckplan>,
    Option<&'a SpaceTransform>,
    Option<&'a Transform>,
);

type OverlayTransformQuery<'w, 's> = Query<
    'w,
    's,
    &'static mut Transform,
    (
        With<TileOverlayVisual>,
        Without<ShipVisualRoot>,
        Without<ShipInteriorGrid>,
    ),
>;

/// Bundled child-overlay queries for `sync_ship_visuals_system`.
#[derive(SystemParam)]
pub struct ShipVisualOverlayQueries<'w, 's> {
    pub transforms: OverlayTransformQuery<'w, 's>,
    pub materials: Query<'w, 's, &'static mut MeshMaterial2d<ColorMaterial>>,
    pub text2d: Query<'w, 's, &'static mut Text2d>,
}

/// Spawns or updates ship interior, hardpoint, hazard, placeholder `.png` sprite,
/// and cutaway roof visuals (read-only on sim).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_ship_visuals_system(
    mut commands: Commands,
    assets: Res<ShipRenderAssets>,
    rig: Res<CameraRig>,
    catalog: Option<Res<DataRegistry>>,
    asset_server: Option<Res<AssetServer>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut cutaway_materials: ResMut<Assets<HullCutawayMaterial>>,
    mut registry: ResMut<RenderedShipRegistry>,
    new_or_untracked_ships: Query<ShipVisualQueryItem<'_>, Without<ShipVisualRoot>>,
    all_ship_poses: Query<
        (Entity, Option<&SpaceTransform>, Option<&Transform>),
        With<ShipInteriorGrid>,
    >,
    changed_ships: Query<(Entity, &ShipHull, &ShipInteriorGrid), Changed<ShipInteriorGrid>>,
    mut root_queries: Query<
        (&mut ShipVisualRoot, &mut Transform),
        (Without<ShipInteriorGrid>, Without<TileOverlayVisual>),
    >,
    mut overlays: ShipVisualOverlayQueries,
    mut visibility_query: Query<&mut Visibility>,
    mut removed_ships: RemovedComponents<ShipInteriorGrid>,
) {
    let material_query = &mut overlays.materials;
    let overlay_transforms = &mut overlays.transforms;
    let text2d_query = &mut overlays.text2d;
    let gas_defs = catalog.as_deref().map(|r| &r.gases);
    let default_species = catalog.as_deref().and_then(|r| r.species("human"));
    // 1. Clean up visuals for despawned ships.
    for removed_entity in removed_ships.read() {
        if let Some(root_entity) = registry.ships.remove(&removed_entity) {
            registry
                .ship_pid_to_root
                .retain(|_, &mut r| r != root_entity);
            commands.entity(root_entity).despawn();
        }
    }

    // 2. Spawn visual hierarchies for any ship entity not yet tracked.
    for (ship_entity, ship_pid, hull, grid, deckplan, space_tf, bevy_tf) in &new_or_untracked_ships
    {
        let initial_tf = resolve_ship_world_transform(space_tf, bevy_tf);
        if let Some(&root_entity) = registry.ships.get(&ship_entity) {
            if let Ok((_, mut root_transform)) = root_queries.get_mut(root_entity) {
                *root_transform = initial_tf;
            }
            continue;
        }
        let hull_def = catalog.as_deref().and_then(|r| r.hull(&hull.hull_id));
        let root_entity = spawn_ship_visual_hierarchy(
            &mut commands,
            &assets,
            asset_server.as_deref(),
            &mut meshes,
            &mut cutaway_materials,
            ship_entity,
            *ship_pid,
            hull,
            hull_def,
            grid,
            deckplan,
            initial_tf,
            rig.cutaway_alpha,
            default_species,
            gas_defs,
        );
        registry.ships.insert(ship_entity, root_entity);
        registry.ship_pid_to_root.insert(*ship_pid, root_entity);
    }

    // 2b. Continuously sync `ShipVisualRoot` world Transform (translation & rotation) from `SpaceTransform`.
    for (ship_entity, space_tf, bevy_tf) in &all_ship_poses {
        let Some(&root_entity) = registry.ships.get(&ship_entity) else {
            continue;
        };
        if let Ok((_, mut root_transform)) = root_queries.get_mut(root_entity) {
            *root_transform = resolve_ship_world_transform(space_tf, bevy_tf);
        }
    }

    // 3. Incrementally update reactive tile slots when `ShipInteriorGrid` changes.
    for (ship_entity, hull, grid) in &changed_ships {
        let Some(&root_entity) = registry.ships.get(&ship_entity) else {
            continue;
        };
        let Ok((visual_root, _)) = root_queries.get_mut(root_entity) else {
            continue;
        };

        for (idx, (tile, slot)) in grid
            .tiles
            .iter()
            .zip(visual_root.tile_slots.iter())
            .enumerate()
        {
            let x = (idx % usize::from(grid.width.max(1))) as u16;
            let y = (idx / usize::from(grid.width.max(1))) as u16;
            let hp = hull.hardpoints.iter().find(|h| h.grid_pos == GridPos(x, y));
            let spec = tile_visual_spec_for_context(tile, hp, default_species, gas_defs);

            set_entities_visibility(&mut visibility_query, &slot.open_parts, tile.door_open);
            set_entities_visibility(&mut visibility_query, &slot.closed_parts, !tile.door_open);

            if let Some(dim_e) = slot.unpowered_dim {
                set_badge_visibility(&mut visibility_query, dim_e, spec.unpowered_dim);
            }

            let is_severed = spec.conduit_state == ConduitState::Severed;
            let is_powered = spec.conduit_state == ConduitState::Powered;
            let is_unpowered_intact = spec.conduit_state == ConduitState::Unpowered;
            if let Some(conduit_e) = slot.conduit {
                set_badge_visibility(&mut visibility_query, conduit_e, !is_severed);
                if let Ok(mut mat) = material_query.get_mut(conduit_e) {
                    mat.0 = match spec.conduit_state {
                        ConduitState::Powered => assets.conduit_powered_mat.clone(),
                        ConduitState::Unpowered | ConduitState::Severed | ConduitState::None => {
                            assets.conduit_unpowered_mat.clone()
                        }
                    };
                }
            }
            if let Some(node_e) = slot.conduit_powered_node {
                set_badge_visibility(&mut visibility_query, node_e, is_powered);
            }
            if let Some(node_e) = slot.conduit_unpowered_node {
                set_badge_visibility(&mut visibility_query, node_e, is_unpowered_intact);
            }
            set_entities_visibility(
                &mut visibility_query,
                &slot.conduit_severed_parts,
                is_severed,
            );
            set_entities_visibility(
                &mut visibility_query,
                &slot.conduit_severed_stubs,
                is_severed,
            );

            // Atmosphere: Low-O2 vs Vacuum shading, perimeter frame, badge, and O2 level bar.
            let is_low_o2 = spec.oxygen_tier == OxygenVisualTier::Low;
            let is_vacuum = spec.oxygen_tier == OxygenVisualTier::Vacuum;
            let show_o2_overlay = is_low_o2 || is_vacuum;

            if let Some(shade_e) = slot.o2_shade {
                set_badge_visibility(&mut visibility_query, shade_e, show_o2_overlay);
                if show_o2_overlay && let Ok(mut mat) = material_query.get_mut(shade_e) {
                    mat.0 = if is_vacuum {
                        assets.o2_vacuum_shade_mat.clone()
                    } else {
                        assets.o2_low_shade_mat.clone()
                    };
                }
            }
            set_entities_visibility(&mut visibility_query, &slot.vacuum_frame_parts, is_vacuum);
            set_badge_visibility(&mut visibility_query, slot.low_o2_badge, is_low_o2);
            set_entities_visibility(&mut visibility_query, &slot.vacuum_badge_parts, is_vacuum);
            if let Some(track_e) = slot.o2_bar_track {
                set_badge_visibility(&mut visibility_query, track_e, show_o2_overlay);
            }
            if let Some(fill_e) = slot.o2_bar_fill {
                let show_fill = is_low_o2 && spec.oxygen_pct_norm > 0.005;
                set_badge_visibility(&mut visibility_query, fill_e, show_fill);
                if show_fill {
                    let fill_h = (spec.oxygen_pct_norm * O2_BAR_MAX_HEIGHT).max(1.5);
                    let fill_y = slot.center.y + O2_BAR_BOTTOM_Y + fill_h * 0.5;
                    if let Ok(mut tf) = overlay_transforms.get_mut(fill_e) {
                        tf.translation.y = fill_y;
                        tf.scale.y = fill_h;
                    }
                    if let Ok(mut mat) = material_query.get_mut(fill_e) {
                        let critical = spec.oxygen_pct_norm * 100.0 < CRITICAL_O2_THRESHOLD_PCT;
                        mat.0 = if critical {
                            assets.hazard_fire_mat.clone()
                        } else {
                            assets.hazard_low_o2_mat.clone()
                        };
                    }
                }
            }

            // Fire: thermal shading, distinct flame+core glyph, and 3-pip intensity meter.
            if let Some(fire_shade_e) = slot.fire_shade {
                set_badge_visibility(&mut visibility_query, fire_shade_e, spec.on_fire);
                if spec.on_fire
                    && let Ok(mut mat) = material_query.get_mut(fire_shade_e)
                {
                    mat.0 = match spec.fire_tier {
                        FireIntensityTier::Smoldering => assets.fire_shade_low_mat.clone(),
                        FireIntensityTier::Active => assets.fire_shade_med_mat.clone(),
                        FireIntensityTier::Inferno | FireIntensityTier::None => {
                            assets.fire_shade_high_mat.clone()
                        }
                    };
                }
            }
            set_badge_visibility(&mut visibility_query, slot.fire_badge, spec.on_fire);
            if let Some(core_e) = slot.fire_core {
                set_badge_visibility(&mut visibility_query, core_e, spec.on_fire);
            }
            if spec.on_fire {
                let (outer_scale, inner_scale) = fire_glyph_scales(spec.fire_tier, 0.0, true);
                if let Ok(mut tf) = overlay_transforms.get_mut(slot.fire_badge) {
                    tf.scale = outer_scale;
                }
                if let Some(core_e) = slot.fire_core
                    && let Ok(mut tf) = overlay_transforms.get_mut(core_e)
                {
                    tf.scale = inner_scale;
                }
            }
            let active_pips = spec.fire_tier.pip_count();
            for (pip_idx, &pip_e) in slot.fire_intensity_pips.iter().enumerate() {
                set_badge_visibility(&mut visibility_query, pip_e, pip_idx < active_pips);
            }

            // Vacuum breaches: epicenter ring + outward venting motion chevrons.
            set_badge_visibility(&mut visibility_query, slot.breach_badge, spec.breached);
            set_entities_visibility(
                &mut visibility_query,
                &slot.breach_vent_chevrons,
                spec.breached,
            );
            if spec.breached {
                for (i, &chevron_e) in slot.breach_vent_chevrons.iter().enumerate() {
                    let dir = VENT_DIRECTIONS[i % VENT_DIRECTIONS.len()];
                    let (xy, rot, scale) =
                        venting_chevron_pose(slot.center, dir, i, 0.0, spec.breach_severity, true);
                    if let Ok(mut tf) = overlay_transforms.get_mut(chevron_e) {
                        tf.translation.x = xy.x;
                        tf.translation.y = xy.y;
                        tf.rotation = rot;
                        tf.scale = scale;
                    }
                }
            }

            let scar_lv = spec.deep_scar_level;
            set_badge_visibility(&mut visibility_query, slot.scar_badge, scar_lv >= 1);
            set_entities_visibility(&mut visibility_query, &slot.scar_lv1_parts, scar_lv >= 1);
            set_entities_visibility(&mut visibility_query, &slot.scar_lv2_parts, scar_lv >= 2);
            set_entities_visibility(&mut visibility_query, &slot.scar_lv3_parts, scar_lv >= 3);

            // Multi-gas hazard contamination: stippled/hatched pattern + gas code badge.
            let show_toxic = spec.gas_hazard_tier == GasHazardTier::Toxic;
            let show_non_breathable = spec.gas_hazard_tier == GasHazardTier::NonBreathable;
            let show_gas_hazard = show_toxic || show_non_breathable;
            if let Some(shade_e) = slot.gas_hazard_shade {
                set_badge_visibility(&mut visibility_query, shade_e, show_gas_hazard);
                if show_gas_hazard && let Ok(mut mat) = material_query.get_mut(shade_e) {
                    mat.0 = if show_toxic {
                        assets.gas_toxic_shade_mat.clone()
                    } else {
                        assets.gas_non_breathable_shade_mat.clone()
                    };
                }
            }
            set_entities_visibility(
                &mut visibility_query,
                &slot.gas_hazard_hatch_parts,
                show_toxic,
            );
            set_entities_visibility(
                &mut visibility_query,
                &slot.gas_hazard_stipple_parts,
                show_non_breathable,
            );
            if let Some(bg_e) = slot.gas_hazard_badge_bg {
                set_badge_visibility(&mut visibility_query, bg_e, show_gas_hazard);
            }
            if let Some(border_e) = slot.gas_hazard_badge_border {
                set_badge_visibility(&mut visibility_query, border_e, show_gas_hazard);
                if show_gas_hazard && let Ok(mut mat) = material_query.get_mut(border_e) {
                    mat.0 = if show_toxic {
                        assets.gas_toxic_pattern_mat.clone()
                    } else {
                        assets.gas_non_breathable_pattern_mat.clone()
                    };
                }
            }
            if let Some(text_e) = slot.gas_hazard_badge_text {
                set_badge_visibility(&mut visibility_query, text_e, show_gas_hazard);
                if show_gas_hazard && let Ok(mut t2d) = text2d_query.get_mut(text_e) {
                    t2d.0 = gas_hazard_badge_label(&spec);
                }
            }
        }
    }
}

fn gas_hazard_badge_label(spec: &TileVisualSpec) -> String {
    let code = spec.gas_hazard_code.as_deref().unwrap_or("GAS");
    match spec.gas_hazard_tier {
        GasHazardTier::Toxic => format!("!{code}"),
        GasHazardTier::NonBreathable => code.to_string(),
        GasHazardTier::None => String::new(),
    }
}

fn visibility_from_bool(visible: bool) -> Visibility {
    if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    }
}

fn set_entities_visibility(
    visibility_query: &mut Query<&mut Visibility>,
    entities: &[Entity],
    visible: bool,
) {
    let target = visibility_from_bool(visible);
    for &entity in entities {
        if let Ok(mut vis) = visibility_query.get_mut(entity) {
            *vis = target;
        }
    }
}

fn set_badge_visibility(
    visibility_query: &mut Query<&mut Visibility>,
    entity: Entity,
    visible: bool,
) {
    if let Ok(mut vis) = visibility_query.get_mut(entity) {
        *vis = visibility_from_bool(visible);
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_ship_visual_hierarchy(
    commands: &mut Commands,
    assets: &ShipRenderAssets,
    asset_server: Option<&AssetServer>,
    meshes: &mut Assets<Mesh>,
    cutaway_materials: &mut Assets<HullCutawayMaterial>,
    ship_entity: Entity,
    ship_pid: PersistentId,
    hull: &ShipHull,
    hull_def: Option<&HullDef>,
    grid: &ShipInteriorGrid,
    deckplan: Option<&ShipDeckplan>,
    initial_transform: Transform,
    cutaway_alpha: f32,
    default_species: Option<&SpeciesDef>,
    gas_defs: Option<&HashMap<String, GasDef>>,
) -> Entity {
    let total_w = f32::from(grid.width) * TILE_SIZE;
    let total_h = f32::from(grid.height) * TILE_SIZE;

    let hull_polygon = deckplan
        .map(|dp| dp.hull_polygon.as_slice())
        .filter(|poly| poly.len() >= 3)
        .or_else(|| {
            hull_def
                .and_then(|def| def.deckplan.as_ref())
                .map(|dp| dp.hull_polygon.as_slice())
                .filter(|poly| poly.len() >= 3)
        });
    let (roof_mesh_data, roof_mat_data) = match hull_polygon.and_then(|poly| {
        build_hull_roof_mesh_from_polygon(poly).map(|mesh| {
            (
                mesh,
                HullCutawayMaterial::for_hull_polygon(hull, poly, cutaway_alpha),
            )
        })
    }) {
        Some(pair) => pair,
        None => (
            build_hull_roof_mesh(grid, TILE_SIZE),
            HullCutawayMaterial::for_ship(hull, grid, cutaway_alpha),
        ),
    };
    let roof_mesh = meshes.add(roof_mesh_data);
    let roof_mat = cutaway_materials.add(roof_mat_data);
    let roof_visibility = if cutaway_alpha <= CUTAWAY_HIDE_THRESHOLD {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    let sprite_path = hull_def.and_then(|def| def.sprite_path.clone());
    let sprite_size = hull_sprite_size(&hull.hull_id, total_w, total_h);

    let mut tile_slots = Vec::with_capacity(grid.tiles.len());

    let root_entity = commands
        .spawn((initial_transform, Visibility::default()))
        .with_children(|parent| {
            // Under-hull silhouette plate.
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.under_hull_mat.clone()),
                Transform::from_xyz(0.0, 0.0, Z_UNDER_HULL).with_scale(Vec3::new(
                    total_w + 6.0,
                    total_h + 6.0,
                    1.0,
                )),
            ));

            // Exterior hull roof layer driven by `hull_cutaway.wgsl`.
            parent.spawn((
                HullRoofLayer { ship_entity },
                Mesh2d(roof_mesh),
                MeshMaterial2d(roof_mat),
                Transform::from_xyz(0.0, 0.0, Z_HULL_ROOF),
                roof_visibility,
            ));

            // Placeholder exterior hull `.png` sprite layered cleanly with `hull_cutaway.wgsl`
            // (or lightweight metadata fallback when `AssetServer` is absent in minimal tests).
            if let (Some(server), Some(path)) = (asset_server, sprite_path.as_deref()) {
                let image: Handle<Image> = server.load(bevy_asset_path(path).to_string());
                parent.spawn((
                    HullExteriorSprite {
                        ship_entity,
                        sprite_path: Some(path.to_string()),
                        loaded_via_asset_server: true,
                    },
                    Sprite {
                        image,
                        custom_size: Some(sprite_size),
                        color: Color::srgba(1.0, 1.0, 1.0, cutaway_alpha.clamp(0.0, 1.0)),
                        ..default()
                    },
                    Transform::from_xyz(0.0, 0.0, Z_HULL_SPRITE),
                    roof_visibility,
                ));
            } else {
                parent.spawn((
                    HullExteriorSprite {
                        ship_entity,
                        sprite_path: sprite_path.clone(),
                        loaded_via_asset_server: false,
                    },
                    Transform::from_xyz(0.0, 0.0, Z_HULL_SPRITE),
                    roof_visibility,
                ));
            }

            // Individual interior tiles + distinct procedural silhouettes + hazard badges.
            for y in 0..grid.height {
                for x in 0..grid.width {
                    let Some(tile) = grid.get(x, y) else {
                        continue;
                    };
                    let center = grid_to_local_center(x, y, grid.width, grid.height, TILE_SIZE);
                    let hp = hull.hardpoints.iter().find(|h| h.grid_pos == GridPos(x, y));
                    let spec = tile_visual_spec_for_context(tile, hp, default_species, gas_defs);
                    let slot = spawn_tile_visuals(parent, assets, center, tile, &spec);
                    tile_slots.push(slot);
                }
            }
        })
        .id();

    commands.entity(root_entity).insert(ShipVisualRoot {
        ship_entity,
        ship_pid,
        tile_slots,
    });

    root_entity
}

fn spawn_tile_visuals(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    center: Vec2,
    tile: &ShipTile,
    spec: &TileVisualSpec,
) -> TileVisualSlot {
    let mut open_parts = Vec::new();
    let mut closed_parts = Vec::new();

    // Base & silhouette geometry per TileSilhouette.
    match spec.silhouette {
        TileSilhouette::ArmoredWall => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.wall_base_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE)
                    .with_scale(Vec3::new(TILE_SIZE, TILE_SIZE, 1.0)),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.wall_bevel_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL).with_scale(Vec3::new(
                    TILE_SIZE - 10.0,
                    TILE_SIZE - 10.0,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(assets.wall_brace_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL + 0.1)
                    .with_scale(Vec3::new(14.0, 14.0, 1.0)),
            ));
        }
        TileSilhouette::RoomDeck => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.floor_base_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 3.0,
                    TILE_SIZE - 3.0,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.floor_mark_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL)
                    .with_scale(Vec3::new(16.0, 16.0, 1.0)),
            ));
        }
        TileSilhouette::TransitCorridor => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.corridor_margin_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 2.0,
                    TILE_SIZE - 2.0,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.corridor_deck_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL).with_scale(Vec3::new(
                    TILE_SIZE - 4.0,
                    TILE_SIZE * 0.54,
                    1.0,
                )),
            ));
            // Twin high-contrast guide rails differentiating corridors from Floor rooms.
            for offset_y in [-11.0_f32, 11.0_f32] {
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.corridor_rail_mat.clone()),
                    Transform::from_xyz(center.x, center.y + offset_y, Z_TILE_DETAIL + 0.1)
                        .with_scale(Vec3::new(TILE_SIZE - 8.0, 2.5, 1.0)),
                ));
            }
        }
        TileSilhouette::BulkheadDoorOpen | TileSilhouette::BulkheadDoorClosed => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.floor_base_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 2.0,
                    TILE_SIZE - 2.0,
                    1.0,
                )),
            ));
            // Heavy doorway jambs.
            for offset_x in [-19.0_f32, 19.0_f32] {
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.door_frame_mat.clone()),
                    Transform::from_xyz(center.x + offset_x, center.y, Z_TILE_DETAIL)
                        .with_scale(Vec3::new(8.0, TILE_SIZE - 2.0, 1.0)),
                ));
            }

            let open_vis = if tile.door_open {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            let closed_vis = if tile.door_open {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };

            // Open state: retracted side door leaves + open passage ring.
            for offset_x in [-13.5_f32, 13.5_f32] {
                open_parts.push(
                    parent
                        .spawn((
                            Mesh2d(assets.unit_square.clone()),
                            MeshMaterial2d(assets.door_open_leaf_mat.clone()),
                            Transform::from_xyz(center.x + offset_x, center.y, Z_DOOR_LEAF)
                                .with_scale(Vec3::new(5.0, 32.0, 1.0)),
                            open_vis,
                        ))
                        .id(),
                );
            }
            open_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.annulus.clone()),
                        MeshMaterial2d(assets.door_open_seal_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF)
                            .with_scale(Vec3::new(14.0, 14.0, 1.0)),
                        open_vis,
                    ))
                    .id(),
            );

            // Closed state: interlocking blast barrier + lock bar + diamond seal.
            closed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.door_closed_leaf_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF)
                            .with_scale(Vec3::new(32.0, 20.0, 1.0)),
                        closed_vis,
                    ))
                    .id(),
            );
            closed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.door_lock_bar_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF + 0.1)
                            .with_scale(Vec3::new(32.0, 4.0, 1.0)),
                        closed_vis,
                    ))
                    .id(),
            );
            closed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.rhombus.clone()),
                        MeshMaterial2d(assets.door_lock_bar_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF + 0.2)
                            .with_scale(Vec3::new(10.0, 10.0, 1.0)),
                        closed_vis,
                    ))
                    .id(),
            );
        }
        TileSilhouette::AirlockHatchOpen | TileSilhouette::AirlockHatchClosed => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.airlock_body_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 2.0,
                    TILE_SIZE - 2.0,
                    1.0,
                )),
            ));
            // Distinct octagonal yellow docking collar.
            parent.spawn((
                Mesh2d(assets.octagon.clone()),
                MeshMaterial2d(assets.airlock_collar_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL)
                    .with_scale(Vec3::new(38.0, 38.0, 1.0)),
            ));
            parent.spawn((
                Mesh2d(assets.octagon.clone()),
                MeshMaterial2d(assets.airlock_body_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL + 0.1)
                    .with_scale(Vec3::new(30.0, 30.0, 1.0)),
            ));

            let open_vis = if tile.door_open {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            let closed_vis = if tile.door_open {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };

            open_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.annulus.clone()),
                        MeshMaterial2d(assets.door_open_seal_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF)
                            .with_scale(Vec3::new(20.0, 20.0, 1.0)),
                        open_vis,
                    ))
                    .id(),
            );
            closed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.octagon.clone()),
                        MeshMaterial2d(assets.door_closed_leaf_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_DOOR_LEAF)
                            .with_scale(Vec3::new(22.0, 22.0, 1.0)),
                        closed_vis,
                    ))
                    .id(),
            );
        }
        TileSilhouette::HardpointPylon(slot_type) => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.hardpoint_base_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_BASE).with_scale(Vec3::new(
                    TILE_SIZE - 2.0,
                    TILE_SIZE - 2.0,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.hexagon.clone()),
                MeshMaterial2d(assets.wall_bevel_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL)
                    .with_scale(Vec3::new(38.0, 38.0, 1.0)),
            ));

            match slot_type {
                HardpointSlotType::MainThruster => {
                    // Flared stern-facing engine bell nozzle.
                    parent.spawn((
                        Mesh2d(assets.triangle_right.clone()),
                        MeshMaterial2d(assets.hardpoint_thruster_mat.clone()),
                        Transform::from_xyz(center.x - 4.0, center.y, Z_TILE_DETAIL + 0.1)
                            .with_scale(Vec3::new(24.0, 26.0, 1.0)),
                    ));
                }
                HardpointSlotType::SmallWeapon
                | HardpointSlotType::MediumWeapon
                | HardpointSlotType::LargeWeapon
                | HardpointSlotType::SpinalWeapon => {
                    // Turret ring + forward gun barrel scaled by weapon slot tier.
                    let barrel_len = match slot_type {
                        HardpointSlotType::SmallWeapon => 16.0,
                        HardpointSlotType::MediumWeapon => 22.0,
                        HardpointSlotType::LargeWeapon => 26.0,
                        HardpointSlotType::SpinalWeapon => 30.0,
                        _ => 16.0,
                    };
                    parent.spawn((
                        Mesh2d(assets.circle.clone()),
                        MeshMaterial2d(assets.hardpoint_weapon_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL + 0.1)
                            .with_scale(Vec3::new(18.0, 18.0, 1.0)),
                    ));
                    parent.spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.hardpoint_weapon_mat.clone()),
                        Transform::from_xyz(
                            center.x + barrel_len * 0.45,
                            center.y,
                            Z_TILE_DETAIL + 0.2,
                        )
                        .with_scale(Vec3::new(barrel_len, 6.0, 1.0)),
                    ));
                }
                HardpointSlotType::UtilityPod => {
                    parent.spawn((
                        Mesh2d(assets.annulus.clone()),
                        MeshMaterial2d(assets.hardpoint_utility_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_TILE_DETAIL + 0.1)
                            .with_scale(Vec3::new(22.0, 22.0, 1.0)),
                    ));
                }
            }
        }
    }

    // Unpowered room dimming veil + conduit status markers.
    let has_conduit_slot = spec.conduit_state != ConduitState::None;
    let unpowered_dim =
        if has_conduit_slot {
            Some(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.unpowered_dim_mat.clone()),
                        Transform::from_xyz(center.x, center.y, Z_UNPOWERED_DIM)
                            .with_scale(Vec3::new(TILE_SIZE - 2.0, TILE_SIZE - 2.0, 1.0)),
                        visibility_from_bool(spec.unpowered_dim),
                    ))
                    .id(),
            )
        } else {
            None
        };

    // Conduit indicator strip at bottom-left of tile:
    // - Powered: bright sky-blue bar + solid node
    // - Unpowered (intact): dim slate bar + hollow ring node
    // - Severed: hidden intact bar, retracted yellow stubs, prominent angled X-break marker
    let mut conduit_severed_parts = Vec::new();
    let mut conduit_severed_stubs = Vec::new();
    let (conduit, conduit_powered_node, conduit_unpowered_node) = if has_conduit_slot {
        let is_severed = spec.conduit_state == ConduitState::Severed;
        let is_powered = spec.conduit_state == ConduitState::Powered;
        let is_unpowered_intact = spec.conduit_state == ConduitState::Unpowered;
        let mat = match spec.conduit_state {
            ConduitState::Powered => assets.conduit_powered_mat.clone(),
            ConduitState::Unpowered | ConduitState::Severed | ConduitState::None => {
                assets.conduit_unpowered_mat.clone()
            }
        };
        let conduit_center = Vec2::new(center.x - 13.0, center.y - 16.0);
        let intact_entity = parent
            .spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(mat),
                Transform::from_xyz(conduit_center.x, conduit_center.y, Z_CONDUIT)
                    .with_scale(Vec3::new(12.0, 3.5, 1.0)),
                visibility_from_bool(!is_severed),
            ))
            .id();

        let powered_node = parent
            .spawn((
                Mesh2d(assets.circle.clone()),
                MeshMaterial2d(assets.conduit_powered_mat.clone()),
                Transform::from_xyz(conduit_center.x + 8.0, conduit_center.y, Z_CONDUIT + 0.05)
                    .with_scale(Vec3::new(5.5, 5.5, 1.0)),
                visibility_from_bool(is_powered),
            ))
            .id();

        let unpowered_node = parent
            .spawn((
                Mesh2d(assets.annulus.clone()),
                MeshMaterial2d(assets.conduit_unpowered_mat.clone()),
                Transform::from_xyz(conduit_center.x + 8.0, conduit_center.y, Z_CONDUIT + 0.05)
                    .with_scale(Vec3::new(6.5, 6.5, 1.0)),
                visibility_from_bool(is_unpowered_intact),
            ))
            .id();

        for offset_x in [-7.5_f32, 7.5_f32] {
            conduit_severed_stubs.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.conduit_severed_stub_mat.clone()),
                        Transform::from_xyz(
                            conduit_center.x + offset_x,
                            conduit_center.y,
                            Z_CONDUIT_BREAK - 0.02,
                        )
                        .with_scale(Vec3::new(4.0, 3.5, 1.0)),
                        visibility_from_bool(is_severed),
                    ))
                    .id(),
            );
        }

        for angle in [std::f32::consts::FRAC_PI_4, -std::f32::consts::FRAC_PI_4] {
            conduit_severed_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.conduit_severed_mat.clone()),
                        Transform::from_xyz(conduit_center.x, conduit_center.y, Z_CONDUIT_BREAK)
                            .with_rotation(Quat::from_rotation_z(angle))
                            .with_scale(Vec3::new(11.5, 2.8, 1.0)),
                        visibility_from_bool(is_severed),
                    ))
                    .id(),
            );
        }

        (
            Some(intact_entity),
            Some(powered_node),
            Some(unpowered_node),
        )
    } else {
        (None, None, None)
    };

    // Atmosphere overlays (pressurized tiles): shading, vacuum perimeter frame, badges, and O2 bar.
    let is_pressurized = spec.oxygen_tier != OxygenVisualTier::Sealed;
    let is_low_o2 = spec.oxygen_tier == OxygenVisualTier::Low;
    let is_vacuum = spec.oxygen_tier == OxygenVisualTier::Vacuum;
    let show_o2_overlay = is_low_o2 || is_vacuum;

    let mut vacuum_frame_parts = Vec::new();
    let mut vacuum_badge_parts = Vec::new();
    let (o2_shade, o2_bar_track, o2_bar_fill) = if is_pressurized {
        let shade_mat = if is_vacuum {
            assets.o2_vacuum_shade_mat.clone()
        } else {
            assets.o2_low_shade_mat.clone()
        };
        let shade = parent
            .spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(shade_mat),
                Transform::from_xyz(center.x, center.y, Z_ATMOS_SHADE).with_scale(Vec3::new(
                    TILE_SIZE - 3.0,
                    TILE_SIZE - 3.0,
                    1.0,
                )),
                visibility_from_bool(show_o2_overlay),
            ))
            .id();

        let frame_half = (TILE_SIZE - 8.5) * 0.5;
        let frame_vis = visibility_from_bool(is_vacuum);
        for sign_y in [-1.0_f32, 1.0_f32] {
            vacuum_frame_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.hazard_breach_mat.clone()),
                        Transform::from_xyz(
                            center.x,
                            center.y + sign_y * frame_half,
                            Z_VACUUM_FRAME,
                        )
                        .with_scale(Vec3::new(TILE_SIZE - 6.0, 2.5, 1.0)),
                        frame_vis,
                    ))
                    .id(),
            );
        }
        for sign_x in [-1.0_f32, 1.0_f32] {
            vacuum_frame_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.hazard_breach_mat.clone()),
                        Transform::from_xyz(
                            center.x + sign_x * frame_half,
                            center.y,
                            Z_VACUUM_FRAME,
                        )
                        .with_scale(Vec3::new(2.5, TILE_SIZE - 11.0, 1.0)),
                        frame_vis,
                    ))
                    .id(),
            );
        }

        // Distinct Vacuum X-inside-Octagon glyph at top-left.
        let vac_pos = Vec2::new(center.x - 14.0, center.y + 14.0);
        vacuum_badge_parts.push(
            parent
                .spawn((
                    Mesh2d(assets.octagon.clone()),
                    MeshMaterial2d(assets.hazard_breach_mat.clone()),
                    Transform::from_xyz(vac_pos.x, vac_pos.y, Z_HAZARD_OVERLAY)
                        .with_scale(Vec3::new(12.0, 12.0, 1.0)),
                    frame_vis,
                ))
                .id(),
        );
        for angle in [std::f32::consts::FRAC_PI_4, -std::f32::consts::FRAC_PI_4] {
            vacuum_badge_parts.push(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.breach_vent_mat.clone()),
                        Transform::from_xyz(vac_pos.x, vac_pos.y, Z_HAZARD_OVERLAY + 0.03)
                            .with_rotation(Quat::from_rotation_z(angle))
                            .with_scale(Vec3::new(8.5, 2.0, 1.0)),
                        frame_vis,
                    ))
                    .id(),
            );
        }

        let track = parent
            .spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.gauge_track_mat.clone()),
                Transform::from_xyz(
                    center.x + O2_BAR_CENTER_X,
                    center.y + O2_BAR_TRACK_CENTER_Y,
                    Z_OVERLAY_GAUGE,
                )
                .with_scale(Vec3::new(5.2, 16.0, 1.0)),
                visibility_from_bool(show_o2_overlay),
            ))
            .id();

        let show_fill = is_low_o2 && spec.oxygen_pct_norm > 0.005;
        let fill_h = (spec.oxygen_pct_norm * O2_BAR_MAX_HEIGHT).max(1.5);
        let fill_y = center.y + O2_BAR_BOTTOM_Y + fill_h * 0.5;
        let fill_mat = if spec.oxygen_pct_norm * 100.0 < CRITICAL_O2_THRESHOLD_PCT {
            assets.hazard_fire_mat.clone()
        } else {
            assets.hazard_low_o2_mat.clone()
        };
        let fill = parent
            .spawn((
                TileOverlayVisual,
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(fill_mat),
                Transform::from_xyz(center.x + O2_BAR_CENTER_X, fill_y, Z_OVERLAY_GAUGE + 0.02)
                    .with_scale(Vec3::new(3.2, fill_h, 1.0)),
                visibility_from_bool(show_fill),
            ))
            .id();

        (Some(shade), Some(track), Some(fill))
    } else {
        (None, None, None)
    };

    let low_o2_badge = parent
        .spawn((
            Mesh2d(assets.triangle_left.clone()),
            MeshMaterial2d(assets.hazard_low_o2_mat.clone()),
            Transform::from_xyz(center.x - 14.0, center.y + 14.0, Z_HAZARD_OVERLAY)
                .with_scale(Vec3::new(11.0, 11.0, 1.0)),
            visibility_from_bool(is_low_o2),
        ))
        .id();

    // Fire overlays: thermal tint, distinct flame + core glyph, and 3-pip intensity meter.
    let can_burn = tile.kind.is_pressurized();
    let fire_shade =
        if can_burn {
            let shade_mat = match spec.fire_tier {
                FireIntensityTier::Smoldering => assets.fire_shade_low_mat.clone(),
                FireIntensityTier::Active => assets.fire_shade_med_mat.clone(),
                FireIntensityTier::Inferno | FireIntensityTier::None => {
                    assets.fire_shade_high_mat.clone()
                }
            };
            Some(
                parent
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(shade_mat),
                        Transform::from_xyz(center.x, center.y, Z_FIRE_SHADE)
                            .with_scale(Vec3::new(TILE_SIZE - 4.0, TILE_SIZE - 4.0, 1.0)),
                        visibility_from_bool(spec.on_fire),
                    ))
                    .id(),
            )
        } else {
            None
        };

    let (fire_outer_scale, fire_inner_scale) = fire_glyph_scales(spec.fire_tier, 0.0, true);
    let fire_pos = center + FIRE_GLYPH_OFFSET;
    let fire_badge = parent
        .spawn((
            TileOverlayVisual,
            Mesh2d(assets.rhombus.clone()),
            MeshMaterial2d(assets.hazard_fire_mat.clone()),
            Transform::from_xyz(fire_pos.x, fire_pos.y, Z_HAZARD_OVERLAY)
                .with_scale(fire_outer_scale),
            visibility_from_bool(spec.on_fire),
        ))
        .id();

    let fire_core = Some(
        parent
            .spawn((
                TileOverlayVisual,
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(assets.fire_core_mat.clone()),
                Transform::from_xyz(fire_pos.x, fire_pos.y, Z_HAZARD_OVERLAY + 0.02)
                    .with_scale(fire_inner_scale),
                visibility_from_bool(spec.on_fire),
            ))
            .id(),
    );

    let active_pips = spec.fire_tier.pip_count();
    let mut fire_intensity_pips = Vec::with_capacity(3);
    for pip_idx in 0..3 {
        // Keep the top pip cleanly below the Inferno flame glyph's lowest pulsing tip (+2.94).
        let pip_y = center.y - 6.0 + (pip_idx as f32) * 3.5;
        let pip_mat = if pip_idx == 2 {
            assets.fire_core_mat.clone()
        } else {
            assets.hazard_fire_mat.clone()
        };
        fire_intensity_pips.push(
            parent
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(pip_mat),
                    Transform::from_xyz(center.x + 15.5, pip_y, Z_HAZARD_OVERLAY + 0.04)
                        .with_scale(Vec3::new(7.5, 2.2, 1.0)),
                    visibility_from_bool(pip_idx < active_pips),
                ))
                .id(),
        );
    }

    // Breach ring + 3 outward venting motion chevrons.
    let breach_pos = center + BREACH_EPICENTER_OFFSET;
    let breach_badge = parent
        .spawn((
            Mesh2d(assets.annulus.clone()),
            MeshMaterial2d(assets.hazard_breach_mat.clone()),
            Transform::from_xyz(breach_pos.x, breach_pos.y, Z_HAZARD_OVERLAY)
                .with_scale(Vec3::new(12.0, 12.0, 1.0)),
            visibility_from_bool(spec.breached),
        ))
        .id();

    let mut breach_vent_chevrons = Vec::with_capacity(VENT_DIRECTIONS.len());
    for (i, &dir) in VENT_DIRECTIONS.iter().enumerate() {
        let (xy, rot, scale) =
            venting_chevron_pose(center, dir, i, 0.0, spec.breach_severity, true);
        breach_vent_chevrons.push(
            parent
                .spawn((
                    TileOverlayVisual,
                    Mesh2d(assets.triangle_right.clone()),
                    MeshMaterial2d(assets.breach_vent_mat.clone()),
                    Transform::from_xyz(xy.x, xy.y, Z_HAZARD_OVERLAY + 0.05)
                        .with_rotation(rot)
                        .with_scale(scale),
                    visibility_from_bool(spec.breached),
                ))
                .id(),
        );
    }

    // Persistent Deep Scar progression (Lv.1–3, non-color-only geometry inside tile bounds):
    // - Layering (`docs/ART_BIBLE.md` §8): strictly above `Z_SUBMODULE`/`Z_UNPOWERED_DIM` (3.2/3.5)
    //   and strictly below `Z_ATMOS_SHADE` (3.65) and active hazard overlays (4.0+).
    // - Lv.1: scorched plating (darkened soot patch + angled seam + dual scorch notches)
    // - Lv.2: buckled structural ribs + 3 perpendicular hash marks
    // - Lv.3: jagged breach weld seam + weld rivets + hazard badge ('!S3' + warning marker)
    let scar_lv = spec.deep_scar_level;
    let scar_badge = parent
        .spawn((
            Mesh2d(assets.unit_square.clone()),
            MeshMaterial2d(assets.deep_scar_mat.clone()),
            Transform::from_xyz(center.x, center.y, Z_DEEP_SCAR + 0.01)
                .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4))
                .with_scale(Vec3::new(32.0, 3.0, 1.0)),
            visibility_from_bool(scar_lv >= 1),
        ))
        .id();

    let mut scar_lv1_parts = Vec::with_capacity(3);
    // Darkened angled scorch plating strip beneath the seam.
    scar_lv1_parts.push(
        parent
            .spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.deep_scar_scorch_mat.clone()),
                Transform::from_xyz(center.x, center.y, Z_DEEP_SCAR)
                    .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4))
                    .with_scale(Vec3::new(34.0, 11.0, 1.0)),
                visibility_from_bool(scar_lv >= 1),
            ))
            .id(),
    );
    // Dual angled scorch notch marks flanking the primary seam.
    for (ox, oy) in [(-8.0_f32, -4.0_f32), (8.0_f32, 4.0_f32)] {
        scar_lv1_parts.push(
            parent
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.deep_scar_mat.clone()),
                    Transform::from_xyz(center.x + ox, center.y + oy, Z_DEEP_SCAR + 0.015)
                        .with_rotation(Quat::from_rotation_z(-std::f32::consts::FRAC_PI_4))
                        .with_scale(Vec3::new(9.0, 2.2, 1.0)),
                    visibility_from_bool(scar_lv >= 1),
                ))
                .id(),
        );
    }

    let mut scar_lv2_parts = Vec::with_capacity(5);
    // Divergent buckled structural rib beams.
    for (ox, oy, angle_deg) in [
        (-5.0_f32, 6.0_f32, -18.0_f32),
        (5.0_f32, -6.0_f32, 16.0_f32),
    ] {
        scar_lv2_parts.push(
            parent
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.deep_scar_rib_mat.clone()),
                    Transform::from_xyz(center.x + ox, center.y + oy, Z_DEEP_SCAR + 0.025)
                        .with_rotation(Quat::from_rotation_z(angle_deg.to_radians()))
                        .with_scale(Vec3::new(26.0, 3.2, 1.0)),
                    visibility_from_bool(scar_lv >= 2),
                ))
                .id(),
        );
    }
    // Three perpendicular hash marks across the diagonal structural crease.
    for offset in [-6.4_f32, 0.0_f32, 6.4_f32] {
        scar_lv2_parts.push(
            parent
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.deep_scar_mat.clone()),
                    Transform::from_xyz(center.x + offset, center.y + offset, Z_DEEP_SCAR + 0.03)
                        .with_rotation(Quat::from_rotation_z(-std::f32::consts::FRAC_PI_4))
                        .with_scale(Vec3::new(11.0, 2.4, 1.0)),
                    visibility_from_bool(scar_lv >= 2),
                ))
                .id(),
        );
    }

    let mut scar_lv3_parts = Vec::with_capacity(11);
    // 4-segment jagged breach weld seam running diagonally across the tile.
    for (ox, oy, angle_deg) in [
        (-11.0_f32, -7.0_f32, 55.0_f32),
        (-4.0_f32, -2.5_f32, -35.0_f32),
        (3.5_f32, 2.5_f32, 55.0_f32),
        (10.5_f32, 7.0_f32, -35.0_f32),
    ] {
        scar_lv3_parts.push(
            parent
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.deep_scar_weld_mat.clone()),
                    Transform::from_xyz(center.x + ox, center.y + oy, Z_DEEP_SCAR + 0.04)
                        .with_rotation(Quat::from_rotation_z(angle_deg.to_radians()))
                        .with_scale(Vec3::new(11.0, 3.4, 1.0)),
                    visibility_from_bool(scar_lv >= 3),
                ))
                .id(),
        );
    }
    // Three riveted weld-bead dots along the jagged seam joints.
    for (ox, oy) in [(-7.5_f32, -5.0_f32), (0.0_f32, 0.0_f32), (7.0_f32, 4.5_f32)] {
        scar_lv3_parts.push(
            parent
                .spawn((
                    Mesh2d(assets.rhombus.clone()),
                    MeshMaterial2d(assets.hazard_fire_mat.clone()),
                    Transform::from_xyz(center.x + ox, center.y + oy, Z_DEEP_SCAR + 0.05)
                        .with_scale(Vec3::new(5.2, 5.2, 1.0)),
                    visibility_from_bool(scar_lv >= 3),
                ))
                .id(),
        );
    }
    // High-contrast Lv.3 hazard badge pill ('!S3') + warning diamond marker inside bottom edge.
    let scar_badge_pos = Vec2::new(center.x - 7.0, center.y - 15.5);
    scar_lv3_parts.push(
        parent
            .spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.hazard_fire_mat.clone()),
                Transform::from_xyz(scar_badge_pos.x, scar_badge_pos.y, Z_DEEP_SCAR + 0.06)
                    .with_scale(Vec3::new(20.0, 9.5, 1.0)),
                visibility_from_bool(scar_lv >= 3),
            ))
            .id(),
    );
    scar_lv3_parts.push(
        parent
            .spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.gas_badge_bg_mat.clone()),
                Transform::from_xyz(scar_badge_pos.x, scar_badge_pos.y, Z_DEEP_SCAR + 0.07)
                    .with_scale(Vec3::new(17.5, 7.5, 1.0)),
                visibility_from_bool(scar_lv >= 3),
            ))
            .id(),
    );
    scar_lv3_parts.push(
        parent
            .spawn((
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(assets.deep_scar_weld_mat.clone()),
                Transform::from_xyz(
                    scar_badge_pos.x - 10.5,
                    scar_badge_pos.y,
                    Z_DEEP_SCAR + 0.08,
                )
                .with_scale(Vec3::new(6.0, 6.0, 1.0)),
                visibility_from_bool(scar_lv >= 3),
            ))
            .id(),
    );
    scar_lv3_parts.push(
        parent
            .spawn((
                Text2d::new("!S3"),
                TextFont {
                    font_size: FontSize::Px(7.0),
                    weight: FontWeight::BOLD,
                    ..default()
                },
                TextColor(palette::DEEP_SCAR_WELD),
                Transform::from_xyz(scar_badge_pos.x + 1.0, scar_badge_pos.y, Z_DEEP_SCAR + 0.09),
                visibility_from_bool(scar_lv >= 3),
            ))
            .id(),
    );

    // Multi-gas hazard contamination overlays (pressurized tiles):
    // - Toxic gas: diagonal hatched stripe pattern + !CODE badge
    // - Significant non-breathable gas: staggered stipple dot pattern + CODE badge
    let show_toxic = spec.gas_hazard_tier == GasHazardTier::Toxic;
    let show_non_breathable = spec.gas_hazard_tier == GasHazardTier::NonBreathable;
    let show_gas_hazard = show_toxic || show_non_breathable;
    let mut gas_hazard_hatch_parts = Vec::new();
    let mut gas_hazard_stipple_parts = Vec::new();
    let (gas_hazard_shade, gas_hazard_badge_bg, gas_hazard_badge_border, gas_hazard_badge_text) =
        if is_pressurized {
            let shade_mat = if show_toxic {
                assets.gas_toxic_shade_mat.clone()
            } else {
                assets.gas_non_breathable_shade_mat.clone()
            };
            let shade = parent
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(shade_mat),
                    Transform::from_xyz(center.x, center.y, Z_ATMOS_SHADE + 0.04)
                        .with_scale(Vec3::new(TILE_SIZE - 4.0, TILE_SIZE - 4.0, 1.0)),
                    visibility_from_bool(show_gas_hazard),
                ))
                .id();

            // Diagonal hatched bars for toxic gas contamination.
            for (offset_xy, len) in [
                (Vec2::new(-9.0, 9.0), 22.0_f32),
                (Vec2::new(-3.0, 3.0), 36.0_f32),
                (Vec2::new(3.0, -3.0), 36.0_f32),
                (Vec2::new(9.0, -9.0), 22.0_f32),
            ] {
                gas_hazard_hatch_parts.push(
                    parent
                        .spawn((
                            Mesh2d(assets.unit_square.clone()),
                            MeshMaterial2d(assets.gas_toxic_pattern_mat.clone()),
                            Transform::from_xyz(
                                center.x + offset_xy.x,
                                center.y + offset_xy.y,
                                Z_ATMOS_SHADE + 0.06,
                            )
                            .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4))
                            .with_scale(Vec3::new(len, 2.0, 1.0)),
                            visibility_from_bool(show_toxic),
                        ))
                        .id(),
                );
            }

            // Staggered stipple dot grid for non-breathable gas contamination.
            for (sx, sy) in [
                (-11.0_f32, 10.0_f32),
                (0.0, 12.0),
                (11.0, 10.0),
                (-10.0, -8.0),
                (0.0, -10.0),
                (10.0, -8.0),
            ] {
                gas_hazard_stipple_parts.push(
                    parent
                        .spawn((
                            Mesh2d(assets.rhombus.clone()),
                            MeshMaterial2d(assets.gas_non_breathable_pattern_mat.clone()),
                            Transform::from_xyz(center.x + sx, center.y + sy, Z_ATMOS_SHADE + 0.06)
                                .with_scale(Vec3::new(5.0, 5.0, 1.0)),
                            visibility_from_bool(show_non_breathable),
                        ))
                        .id(),
                );
            }

            let badge_pos = Vec2::new(center.x, center.y + 2.0);
            let border_mat = if show_toxic {
                assets.gas_toxic_pattern_mat.clone()
            } else {
                assets.gas_non_breathable_pattern_mat.clone()
            };
            let badge_border = parent
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(border_mat),
                    Transform::from_xyz(badge_pos.x, badge_pos.y, Z_HAZARD_OVERLAY + 0.05)
                        .with_scale(Vec3::new(22.0, 11.5, 1.0)),
                    visibility_from_bool(show_gas_hazard),
                ))
                .id();
            let badge_bg = parent
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.gas_badge_bg_mat.clone()),
                    Transform::from_xyz(badge_pos.x, badge_pos.y, Z_HAZARD_OVERLAY + 0.06)
                        .with_scale(Vec3::new(19.5, 9.0, 1.0)),
                    visibility_from_bool(show_gas_hazard),
                ))
                .id();
            let badge_text = parent
                .spawn((
                    Text2d::new(gas_hazard_badge_label(spec)),
                    TextFont {
                        font_size: FontSize::Px(8.0),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(palette::GAS_BADGE_TEXT),
                    Transform::from_xyz(badge_pos.x, badge_pos.y, Z_HAZARD_OVERLAY + 0.08),
                    visibility_from_bool(show_gas_hazard),
                ))
                .id();

            (
                Some(shade),
                Some(badge_bg),
                Some(badge_border),
                Some(badge_text),
            )
        } else {
            (None, None, None, None)
        };

    TileVisualSlot {
        center,
        open_parts,
        closed_parts,
        unpowered_dim,
        conduit,
        conduit_powered_node,
        conduit_unpowered_node,
        conduit_severed_parts,
        conduit_severed_stubs,
        o2_shade,
        vacuum_frame_parts,
        low_o2_badge,
        vacuum_badge_parts,
        o2_bar_track,
        o2_bar_fill,
        gas_hazard_shade,
        gas_hazard_hatch_parts,
        gas_hazard_stipple_parts,
        gas_hazard_badge_bg,
        gas_hazard_badge_border,
        gas_hazard_badge_text,
        fire_shade,
        fire_badge,
        fire_core,
        fire_intensity_pips,
        breach_badge,
        breach_vent_chevrons,
        scar_badge,
        scar_lv1_parts,
        scar_lv2_parts,
        scar_lv3_parts,
    }
}

struct StationBadgeEntities {
    root: Option<Entity>,
    border: Option<Entity>,
    text: Option<Entity>,
    unmanned_icon_parts: Vec<Entity>,
    nopower_icon_parts: Vec<Entity>,
    overheat_icon_parts: Vec<Entity>,
    out_of_arc_icon_parts: Vec<Entity>,
    slewing_icon_parts: Vec<Entity>,
}

fn spawn_station_alert_badge(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    is_station: bool,
) -> StationBadgeEntities {
    if !is_station {
        return StationBadgeEntities {
            root: None,
            border: None,
            text: None,
            unmanned_icon_parts: Vec::new(),
            nopower_icon_parts: Vec::new(),
            overheat_icon_parts: Vec::new(),
            out_of_arc_icon_parts: Vec::new(),
            slewing_icon_parts: Vec::new(),
        };
    }

    let badge_y = -15.5_f32;
    let badge_z = 0.90_f32;
    let mut border = Entity::PLACEHOLDER;
    let mut text = Entity::PLACEHOLDER;
    let mut unmanned_icon_parts = Vec::with_capacity(2);
    let mut nopower_icon_parts = Vec::with_capacity(2);
    let mut overheat_icon_parts = Vec::with_capacity(2);
    let mut out_of_arc_icon_parts = Vec::with_capacity(2);
    let mut slewing_icon_parts = Vec::with_capacity(2);

    let root = parent
        .spawn((
            Transform::from_xyz(0.0, badge_y, badge_z),
            Visibility::Hidden,
        ))
        .with_children(|badge| {
            border = badge
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.door_lock_bar_mat.clone()),
                    Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(46.0, 12.0, 1.0)),
                ))
                .id();
            badge.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.gas_badge_bg_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.02).with_scale(Vec3::new(43.5, 9.5, 1.0)),
            ));

            // Distinct UNMANNED icon: hollow seat ring + diagonal slash.
            let icon_x = -16.5_f32;
            unmanned_icon_parts.push(
                badge
                    .spawn((
                        Mesh2d(assets.annulus.clone()),
                        MeshMaterial2d(assets.door_lock_bar_mat.clone()),
                        Transform::from_xyz(icon_x, 0.0, 0.05).with_scale(Vec3::new(7.5, 7.5, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );
            unmanned_icon_parts.push(
                badge
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.door_lock_bar_mat.clone()),
                        Transform::from_xyz(icon_x, 0.0, 0.07)
                            .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4))
                            .with_scale(Vec3::new(8.0, 1.8, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );

            // Distinct NO POWER icon: rhombus + severed power bar.
            nopower_icon_parts.push(
                badge
                    .spawn((
                        Mesh2d(assets.rhombus.clone()),
                        MeshMaterial2d(assets.door_closed_leaf_mat.clone()),
                        Transform::from_xyz(icon_x, 0.0, 0.05).with_scale(Vec3::new(7.5, 7.5, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );
            nopower_icon_parts.push(
                badge
                    .spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(assets.breach_vent_mat.clone()),
                        Transform::from_xyz(icon_x, 0.0, 0.07).with_scale(Vec3::new(6.0, 1.8, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );

            // Distinct OVERHEAT icon: thermal flame diamond + bright core.
            overheat_icon_parts.push(
                badge
                    .spawn((
                        Mesh2d(assets.rhombus.clone()),
                        MeshMaterial2d(assets.hazard_fire_mat.clone()),
                        Transform::from_xyz(icon_x, 0.0, 0.05).with_scale(Vec3::new(7.8, 8.5, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );
            overheat_icon_parts.push(
                badge
                    .spawn((
                        Mesh2d(assets.rhombus.clone()),
                        MeshMaterial2d(assets.fire_core_mat.clone()),
                        Transform::from_xyz(icon_x, 0.0, 0.07).with_scale(Vec3::new(3.8, 4.4, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );

            // Distinct OUT OF ARC icon: split V-sector bracket bars.
            for angle in [0.55_f32, -0.55_f32] {
                out_of_arc_icon_parts.push(
                    badge
                        .spawn((
                            Mesh2d(assets.unit_square.clone()),
                            MeshMaterial2d(assets.hardpoint_weapon_mat.clone()),
                            Transform::from_xyz(icon_x, 0.0, 0.06)
                                .with_rotation(Quat::from_rotation_z(angle))
                                .with_scale(Vec3::new(7.5, 1.8, 1.0)),
                            Visibility::Hidden,
                        ))
                        .id(),
                );
            }

            // Distinct SLEWING icon: directional rotation chevron.
            slewing_icon_parts.push(
                badge
                    .spawn((
                        Mesh2d(assets.annulus.clone()),
                        MeshMaterial2d(assets.corridor_rail_mat.clone()),
                        Transform::from_xyz(icon_x, 0.0, 0.05).with_scale(Vec3::new(7.2, 7.2, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );
            slewing_icon_parts.push(
                badge
                    .spawn((
                        Mesh2d(assets.triangle_right.clone()),
                        MeshMaterial2d(assets.corridor_rail_mat.clone()),
                        Transform::from_xyz(icon_x + 2.0, 0.0, 0.07)
                            .with_scale(Vec3::new(4.2, 4.2, 1.0)),
                        Visibility::Hidden,
                    ))
                    .id(),
            );

            text = badge
                .spawn((
                    Text2d::new("UNMANNED"),
                    TextFont {
                        font_size: FontSize::Px(6.2),
                        weight: FontWeight::BOLD,
                        ..default()
                    },
                    TextColor(palette::GAS_BADGE_TEXT),
                    Transform::from_xyz(4.5, 0.0, 0.09),
                ))
                .id();
        })
        .id();

    StationBadgeEntities {
        root: Some(root),
        border: Some(border),
        text: Some(text),
        unmanned_icon_parts,
        nopower_icon_parts,
        overheat_icon_parts,
        out_of_arc_icon_parts,
        slewing_icon_parts,
    }
}

/// Spawns and maintains `Submodule` footprint overlays and station `UNMANNED`/`NO POWER`/
/// `OVERHEAT`/`OUT OF ARC`/`SLEWING` badges linked to their parent ship via `PersistentId`.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_submodule_visuals_system(
    mut commands: Commands,
    entities: &Entities,
    assets: Res<ShipRenderAssets>,
    catalog: Option<Res<DataRegistry>>,
    mut color_materials: ResMut<Assets<ColorMaterial>>,
    mut registry: ResMut<RenderedShipRegistry>,
    ships: Query<(&PersistentId, &ShipInteriorGrid)>,
    submodules: Query<(
        Entity,
        &PersistentId,
        &Submodule,
        Option<&WeaponHardpointState>,
    )>,
    crew: Query<(&CrewMember, &CrewLocation)>,
    mut sub_roots: Query<&mut SubmoduleVisualRoot>,
    mut pivot_transforms: Query<&mut Transform, With<SubmoduleAimPivot>>,
    mut visibility_query: Query<&mut Visibility>,
    mut material_query: Query<&mut MeshMaterial2d<ColorMaterial>>,
    mut text2d_query: Query<&mut Text2d>,
    mut removed_submodules: RemovedComponents<Submodule>,
) {
    for removed_entity in removed_submodules.read() {
        if let Some(vis_root) = registry.submodules.remove(&removed_entity)
            && entities.contains(vis_root)
        {
            commands.entity(vis_root).despawn();
        }
    }

    let mut ship_grids: HashMap<PersistentId, &ShipInteriorGrid> = HashMap::new();
    for (pid, grid) in &ships {
        ship_grids.insert(*pid, grid);
    }

    for (sub_entity, _, sub, _) in &submodules {
        if registry.submodules.contains_key(&sub_entity) {
            continue;
        }
        let Some(&ship_root) = registry.ship_pid_to_root.get(&sub.ship_id) else {
            continue;
        };
        let Some(&grid) = ship_grids.get(&sub.ship_id) else {
            continue;
        };

        let center = submodule_to_local_center(
            sub.grid_pos,
            sub.footprint,
            grid.width,
            grid.height,
            TILE_SIZE,
        );
        let footprint_w = f32::from(sub.footprint.width) * TILE_SIZE - 8.0;
        let footprint_h = f32::from(sub.footprint.height) * TILE_SIZE - 8.0;
        let spec = submodule_visual_spec_for_context(sub, catalog.as_deref());

        let trim_mat = color_materials.add(ColorMaterial::from_color(spec.trim_color));
        let icon_mat = color_materials.add(ColorMaterial::from_color(spec.icon_color));
        let mut badge_entities = StationBadgeEntities {
            root: None,
            border: None,
            text: None,
            unmanned_icon_parts: Vec::new(),
            nopower_icon_parts: Vec::new(),
            overheat_icon_parts: Vec::new(),
            out_of_arc_icon_parts: Vec::new(),
            slewing_icon_parts: Vec::new(),
        };
        let mut overheat_ring = None;
        let mut turret_well_aim_pivot = None;

        let vis_root = commands
            .spawn((
                ChildOf(ship_root),
                Transform::from_xyz(center.x, center.y, Z_SUBMODULE),
                Visibility::default(),
            ))
            .with_children(|parent| {
                // Outer manufacturer-trimmed border plate.
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(trim_mat),
                    Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(
                        footprint_w,
                        footprint_h,
                        1.0,
                    )),
                ));
                // Inner dark equipment chassis.
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(assets.sub_chassis_mat.clone()),
                    Transform::from_xyz(0.0, 0.0, 0.1).with_scale(Vec3::new(
                        (footprint_w - 6.0).max(8.0),
                        (footprint_h - 6.0).max(8.0),
                        1.0,
                    )),
                ));

                // Thermal overheat ring indicator for any overheating submodule.
                overheat_ring = Some(
                    parent
                        .spawn((
                            Mesh2d(assets.annulus.clone()),
                            MeshMaterial2d(assets.hazard_fire_mat.clone()),
                            Transform::from_xyz(0.0, 0.0, 0.72).with_scale(Vec3::new(
                                footprint_w * 0.92,
                                footprint_h * 0.92,
                                1.0,
                            )),
                            visibility_from_bool(sub.thermal.overheated),
                        ))
                        .id(),
                );

                turret_well_aim_pivot = spawn_submodule_icon(
                    parent,
                    &assets,
                    icon_mat,
                    spec.silhouette,
                    footprint_w.min(footprint_h),
                );
                badge_entities =
                    spawn_station_alert_badge(parent, &assets, is_mannable_station(sub.category));
            })
            .id();

        commands.entity(vis_root).insert(SubmoduleVisualRoot {
            submodule_entity: sub_entity,
            ship_id: sub.ship_id,
            overheat_ring,
            turret_well_aim_pivot,
            station_badge_root: badge_entities.root,
            station_badge_border: badge_entities.border,
            station_badge_text: badge_entities.text,
            station_unmanned_icon_parts: badge_entities.unmanned_icon_parts,
            station_nopower_icon_parts: badge_entities.nopower_icon_parts,
            station_overheat_icon_parts: badge_entities.overheat_icon_parts,
            station_out_of_arc_icon_parts: badge_entities.out_of_arc_icon_parts,
            station_slewing_icon_parts: badge_entities.slewing_icon_parts,
        });

        registry.submodules.insert(sub_entity, vis_root);
    }

    // Group submodules and crew by ship_id to evaluate mandatory station manning alerts.
    let mut subs_by_ship: HashMap<PersistentId, Vec<(&PersistentId, &Submodule)>> = HashMap::new();
    let mut sub_lookup: HashMap<
        Entity,
        (&PersistentId, &Submodule, Option<&WeaponHardpointState>),
    > = HashMap::new();
    for (ent, pid, sub, ws_opt) in &submodules {
        subs_by_ship
            .entry(sub.ship_id)
            .or_default()
            .push((pid, sub));
        sub_lookup.insert(ent, (pid, sub, ws_opt));
    }

    let mut crew_by_ship: HashMap<PersistentId, Vec<(&CrewMember, &CrewLocation)>> = HashMap::new();
    for (member, loc) in &crew {
        crew_by_ship
            .entry(loc.ship_id)
            .or_default()
            .push((member, loc));
    }

    let mut manning_by_ship: HashMap<PersistentId, ShipStationManning> = HashMap::new();
    for (&ship_pid, &grid) in &ship_grids {
        let ship_subs = subs_by_ship
            .get(&ship_pid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let ship_crew = crew_by_ship
            .get(&ship_pid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        manning_by_ship.insert(
            ship_pid,
            resolve_station_manning(ship_pid, grid, ship_subs, ship_crew),
        );
    }

    for sub_root in &mut sub_roots {
        let Some(&(sub_pid, sub, ws_opt)) = sub_lookup.get(&sub_root.submodule_entity) else {
            continue;
        };
        if let Some(ring_e) = sub_root.overheat_ring {
            set_badge_visibility(&mut visibility_query, ring_e, sub.thermal.overheated);
        }
        if let (Some(pivot_e), Some(ws)) = (sub_root.turret_well_aim_pivot, ws_opt)
            && let Ok(mut tf) = pivot_transforms.get_mut(pivot_e)
        {
            tf.rotation = Quat::from_rotation_z(ws.current_turret_angle_deg.to_radians());
        }

        let Some(badge_root) = sub_root.station_badge_root else {
            continue;
        };
        let Some(&grid) = ship_grids.get(&sub.ship_id) else {
            continue;
        };
        let Some(manning) = manning_by_ship.get(&sub.ship_id) else {
            continue;
        };
        let Some(spec) = classify_station_status_with_weapon(
            *sub_pid,
            sub,
            ws_opt,
            grid,
            manning,
            catalog.as_deref(),
        ) else {
            set_badge_visibility(&mut visibility_query, badge_root, false);
            continue;
        };

        let show_alert = spec.kind != StationStatusKind::Operational;
        set_badge_visibility(&mut visibility_query, badge_root, show_alert);
        if !show_alert {
            continue;
        }

        set_entities_visibility(
            &mut visibility_query,
            &sub_root.station_unmanned_icon_parts,
            spec.kind == StationStatusKind::Unmanned,
        );
        set_entities_visibility(
            &mut visibility_query,
            &sub_root.station_nopower_icon_parts,
            spec.kind == StationStatusKind::NoPower,
        );
        set_entities_visibility(
            &mut visibility_query,
            &sub_root.station_overheat_icon_parts,
            spec.kind == StationStatusKind::Overheated,
        );
        set_entities_visibility(
            &mut visibility_query,
            &sub_root.station_out_of_arc_icon_parts,
            spec.kind == StationStatusKind::OutOfArc,
        );
        set_entities_visibility(
            &mut visibility_query,
            &sub_root.station_slewing_icon_parts,
            spec.kind == StationStatusKind::Slewing,
        );
        if let Some(border_e) = sub_root.station_badge_border
            && let Ok(mut mat) = material_query.get_mut(border_e)
        {
            mat.0 = match spec.kind {
                StationStatusKind::Unmanned => assets.door_lock_bar_mat.clone(),
                StationStatusKind::NoPower => assets.door_closed_leaf_mat.clone(),
                StationStatusKind::Overheated => assets.hazard_fire_mat.clone(),
                StationStatusKind::OutOfArc => assets.hardpoint_weapon_mat.clone(),
                StationStatusKind::Slewing => assets.corridor_rail_mat.clone(),
                StationStatusKind::Operational => assets.door_open_seal_mat.clone(),
            };
        }
        if let Some(text_e) = sub_root.station_badge_text
            && let Ok(mut text2d) = text2d_query.get_mut(text_e)
        {
            text2d.0 = spec.tag.to_string();
        }
    }
}

fn spawn_submodule_icon(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    icon_mat: Handle<ColorMaterial>,
    silhouette: SubmoduleSilhouette,
    min_dim: f32,
) -> Option<Entity> {
    let icon_size = (min_dim * 0.58).max(12.0);
    match silhouette {
        SubmoduleSilhouette::ReactorCore => {
            parent.spawn((
                Mesh2d(assets.annulus.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(icon_size, icon_size, 1.0)),
            ));
            parent.spawn((
                Mesh2d(assets.hexagon.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.48,
                    icon_size * 0.48,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::LifeSupportScrubber => {
            for offset_x in [-icon_size * 0.24, icon_size * 0.24] {
                parent.spawn((
                    Mesh2d(assets.circle.clone()),
                    MeshMaterial2d(icon_mat.clone()),
                    Transform::from_xyz(offset_x, 0.0, 0.2).with_scale(Vec3::new(
                        icon_size * 0.42,
                        icon_size * 0.42,
                        1.0,
                    )),
                ));
            }
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.72,
                    3.0,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::MedbayCross => {
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.75,
                    icon_size * 0.26,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.26,
                    icon_size * 0.75,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::HelmConsole => {
            parent.spawn((
                Mesh2d(assets.annulus.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.85,
                    icon_size * 0.85,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.triangle_right.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(icon_size * 0.08, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.42,
                    icon_size * 0.42,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::FireControlConsole => {
            // Bridge Co-Pilot tactical console: dual-wing frame, central targeting diamond, link bar.
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.corridor_rail_mat.clone()),
                Transform::from_xyz(-icon_size * 0.28, 0.0, 0.18).with_scale(Vec3::new(
                    icon_size * 0.22,
                    icon_size * 0.78,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(icon_size * 0.08, 0.0, 0.22).with_scale(Vec3::new(
                    icon_size * 0.68,
                    icon_size * 0.68,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(icon_size * 0.08, 0.0, 0.26).with_scale(Vec3::new(
                    icon_size * 0.85,
                    2.4,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::CargoPallet => {
            for offset_y in [-icon_size * 0.26, 0.0, icon_size * 0.26] {
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(icon_mat.clone()),
                    Transform::from_xyz(0.0, offset_y, 0.2).with_scale(Vec3::new(
                        icon_size * 0.85,
                        icon_size * 0.16,
                        1.0,
                    )),
                ));
            }
            None
        }
        SubmoduleSilhouette::BusAdapterBridge => {
            parent.spawn((
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.65,
                    icon_size * 0.65,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.95,
                    3.5,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::ThrusterNozzle => {
            parent.spawn((
                Mesh2d(assets.triangle_right.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.8,
                    icon_size * 0.8,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::ShieldEmitter => {
            parent.spawn((
                Mesh2d(assets.annulus.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.9,
                    icon_size * 0.9,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.circle.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.35,
                    icon_size * 0.35,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::WeaponTurret => {
            parent.spawn((
                Mesh2d(assets.circle.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(-icon_size * 0.12, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.55,
                    icon_size * 0.55,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(icon_size * 0.22, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.55,
                    icon_size * 0.2,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::WeaponFixedBreech => {
            // Walkable inline fixed breech bay: twin longitudinal recoil rails + capacitor feed.
            for offset_y in [-icon_size * 0.26, icon_size * 0.26] {
                parent.spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(icon_mat.clone()),
                    Transform::from_xyz(0.0, offset_y, 0.2).with_scale(Vec3::new(
                        icon_size * 0.95,
                        icon_size * 0.16,
                        1.0,
                    )),
                ));
            }
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(assets.corridor_rail_mat.clone()),
                Transform::from_xyz(-icon_size * 0.15, 0.0, 0.24).with_scale(Vec3::new(
                    icon_size * 0.44,
                    icon_size * 0.30,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.triangle_right.clone()),
                MeshMaterial2d(icon_mat),
                Transform::from_xyz(icon_size * 0.26, 0.0, 0.26).with_scale(Vec3::new(
                    icon_size * 0.34,
                    icon_size * 0.32,
                    1.0,
                )),
            ));
            None
        }
        SubmoduleSilhouette::WeaponTurretWell => {
            // Walkable circular gunner turret-well ring + rotating gunner aim indicator.
            parent.spawn((
                Mesh2d(assets.annulus.clone()),
                MeshMaterial2d(assets.corridor_rail_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.96,
                    icon_size * 0.96,
                    1.0,
                )),
            ));
            let pivot = parent
                .spawn((
                    SubmoduleAimPivot,
                    Transform::from_xyz(0.0, 0.0, 0.25),
                    Visibility::Inherited,
                ))
                .with_children(|p| {
                    p.spawn((
                        Mesh2d(assets.circle.clone()),
                        MeshMaterial2d(icon_mat.clone()),
                        Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(
                            icon_size * 0.34,
                            icon_size * 0.34,
                            1.0,
                        )),
                    ));
                    p.spawn((
                        Mesh2d(assets.unit_square.clone()),
                        MeshMaterial2d(icon_mat),
                        Transform::from_xyz(icon_size * 0.26, 0.0, 0.02).with_scale(Vec3::new(
                            icon_size * 0.42,
                            icon_size * 0.14,
                            1.0,
                        )),
                    ));
                })
                .id();
            Some(pivot)
        }
        SubmoduleSilhouette::JumpDriveRing => {
            parent.spawn((
                Mesh2d(assets.octagon.clone()),
                MeshMaterial2d(icon_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.2).with_scale(Vec3::new(
                    icon_size * 0.9,
                    icon_size * 0.9,
                    1.0,
                )),
            ));
            parent.spawn((
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(assets.sub_chassis_mat.clone()),
                Transform::from_xyz(0.0, 0.0, 0.25).with_scale(Vec3::new(
                    icon_size * 0.45,
                    icon_size * 0.45,
                    1.0,
                )),
            ));
            None
        }
    }
}
