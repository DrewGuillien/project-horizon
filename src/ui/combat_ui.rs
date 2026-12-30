//! Phase 2 Combat & Drone Sandbox UI:
//! - Placeholder `.png` drone sprites + distinct procedural silhouettes
//! - 4-Arc Directional Shield perimeter shells (Fore/Aft/Port/Starboard) with pips & hit flashes
//! - Fixed Cannons vs. live rotating Swivel Turrets (`current_turret_angle_deg`) by `WeaponRole`
//! - World-space firing-arc cones & Fixed centerline reticles on hover/selection/Bezier planning
//! - Kinetic tracer slugs + spall sparks vs. Thermal plasma bolts/beams + thermal flare
//! - Target drone pointer picking (`SelectCombatTarget`) + corner-bracket reticle + range/bearing
//! - RTwP Weapons & Shields Tactical Strip (`SetWeaponFiringMode`, Co-Pilot vs. Turret slots)
//!
//! Strictly decoupled from simulation mutation: reads sim components immutably and emits
//! `SelectCombatTarget` and `SetWeaponFiringMode` messages.

use crate::components::{
    CombatTargetState, CrewLocation, CrewMember, DamageProfile, DroneBehavior, HardpointMount,
    MountKind, PersistentId, Projectile, ShieldArcKind, ShieldArcs, ShipHull, ShipInteriorGrid,
    SpaceTransform, Submodule, SubmoduleCategory, TargetDrone, WeaponFiringMode,
    WeaponHardpointState, WeaponRole, WeaponStatusFlags,
};
use crate::resources::{DataRegistry, DroneDef};
use crate::systems::{
    SelectCombatTarget, SetWeaponFiringMode, ShipStationManning, effective_weapon_swivel_arc_deg,
    resolve_station_manning, wrap_deg_180,
};
use crate::ui::camera::{CameraRig, MainCamera};
use crate::ui::crew_ui::SelectedCrewState;
use crate::ui::flight_planner::FlightPlannerState;
use crate::ui::hud::hud_palette;
use crate::ui::hull_cutaway::bevy_asset_path;
use crate::ui::overlays::{
    effective_weapon_status_flags, submodule_heat_pct, weapon_mount_tag, weapon_role_tag,
};
use crate::ui::ship_view::{
    RenderedShipRegistry, ShipRenderAssets, StationAlertKind, TILE_SIZE, classify_station_alert,
    grid_to_local_center, resolve_ship_world_transform,
};
use crate::ui::tile_picker::{
    HudInputBlocker, HudPointerBlockers, SelectedTileState, primary_cursor_world_2d,
    world_to_ship_grid_pos,
};
use bevy::asset::RenderAssetUsages;
use bevy::ecs::entity::Entities;
use bevy::ecs::system::SystemParam;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Pressed};
use bevy::ui_widgets::{Activate, Button, observe};
use bevy::window::PrimaryWindow;
use std::collections::HashMap;
use std::f32::consts::PI;

const Z_DRONE_CHASSIS: f32 = 10.05;
const Z_DRONE_SPRITE: f32 = 10.15;
const Z_SHIELD_SHELL: f32 = 10.35;
const Z_WEAPON_MOUNT: f32 = 10.45;
const Z_DRONE_WEAPON: f32 = 10.45;
const Z_FIRING_ARC: f32 = 10.65;
const Z_DRONE_HP_BAR: f32 = 10.75;
const Z_TARGET_RETICLE: f32 = 11.40;
const Z_PROJECTILE: f32 = 11.80;

const SHIELD_HIT_FLASH_SECS: f32 = 0.28;
const SHIELD_ARC_SEGMENTS: usize = 4;

/// Okabe-Ito-inspired colorblind-safe tactical combat palette.
pub mod combat_palette {
    use bevy::prelude::Color;

    pub const SHIELD_HEALTHY: Color = Color::srgba(0.34, 0.71, 0.91, 0.76); // Sky blue #56B4E9
    pub const SHIELD_LOW: Color = Color::srgba(0.94, 0.89, 0.26, 0.82); // Yellow #F0E442
    pub const SHIELD_DEPLETED: Color = Color::srgba(0.30, 0.36, 0.46, 0.26);
    pub const SHIELD_FLASH: Color = Color::srgba(0.99, 0.98, 0.88, 0.96);

    pub const CONE_RAY: Color = Color::srgba(0.34, 0.71, 0.91, 0.65);
    pub const CONE_ARC: Color = Color::srgba(0.00, 0.62, 0.45, 0.52); // Teal #009E73
    pub const CONE_AIM: Color = Color::srgba(0.94, 0.89, 0.26, 0.88); // Yellow #F0E442
    pub const CONE_OUT_OF_ARC: Color = Color::srgba(0.84, 0.37, 0.00, 0.90); // Vermilion #D55E00

    pub const KINETIC_CORE: Color = Color::srgb(0.98, 0.91, 0.45);
    pub const KINETIC_TRAIL: Color = Color::srgba(0.90, 0.62, 0.00, 0.72);
    pub const KINETIC_SPARK: Color = Color::srgba(0.99, 0.97, 0.85, 0.90);

    pub const THERMAL_CORE: Color = Color::srgb(0.98, 0.99, 1.00);
    pub const THERMAL_BEAM: Color = Color::srgba(0.34, 0.82, 0.98, 0.82);
    pub const THERMAL_FLARE: Color = Color::srgba(0.84, 0.37, 0.00, 0.78);
    pub const ORDNANCE_BODY: Color = Color::srgb(0.80, 0.47, 0.65);

    pub const RETICLE_SELECT: Color = Color::srgb(0.94, 0.89, 0.26);
    pub const RETICLE_HOVER: Color = Color::srgba(0.34, 0.71, 0.91, 0.85);

    pub const DRONE_BUOY: Color = Color::srgb(0.00, 0.62, 0.45);
    pub const DRONE_PATROL: Color = Color::srgb(0.90, 0.62, 0.00);
    pub const DRONE_GUNSHIP: Color = Color::srgb(0.84, 0.37, 0.00);

    pub const WEAPON_CHASSIS: Color = Color::srgb(0.20, 0.25, 0.33);
    pub const WEAPON_BARREL: Color = Color::srgb(0.76, 0.82, 0.90);
    pub const WEAPON_CAPACITOR: Color = Color::srgb(0.34, 0.71, 0.91);
    pub const WEAPON_THERMAL_ACCENT: Color = Color::srgb(0.90, 0.62, 0.00);
    pub const WEAPON_OVERHEAT: Color = Color::srgb(0.84, 0.37, 0.00);
    pub const WEAPON_UNPOWERED: Color = Color::srgb(0.32, 0.36, 0.43);

    pub const HP_BG: Color = Color::srgba(0.05, 0.07, 0.11, 0.90);
    pub const HP_FILL: Color = Color::srgb(0.84, 0.37, 0.00);
}

/// Non-color-only weapon status badge specification shared across tactical HUD and overlays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponStatusBadgeSpec {
    pub icon: &'static str,
    pub tag: &'static str,
    pub bg_color: Color,
    pub border_color: Color,
}

/// Derives the highest-priority non-color-only status badge for a weapon hardpoint.
pub fn weapon_status_badge(flags: WeaponStatusFlags, overheated: bool) -> WeaponStatusBadgeSpec {
    if flags.contains(WeaponStatusFlags::NO_POWER) {
        WeaponStatusBadgeSpec {
            icon: "[X]",
            tag: "NO POWER",
            bg_color: Color::srgba(0.45, 0.14, 0.02, 0.95),
            border_color: Color::srgb(0.84, 0.37, 0.00),
        }
    } else if flags.contains(WeaponStatusFlags::UNMANNED) {
        WeaponStatusBadgeSpec {
            icon: "[!]",
            tag: "UNMANNED",
            bg_color: Color::srgba(0.38, 0.32, 0.04, 0.95),
            border_color: Color::srgb(0.94, 0.89, 0.26),
        }
    } else if overheated || flags.contains(WeaponStatusFlags::OVERHEATED) {
        WeaponStatusBadgeSpec {
            icon: "[^]",
            tag: "OVERHEAT",
            bg_color: Color::srgba(0.52, 0.18, 0.02, 0.95),
            border_color: Color::srgb(0.84, 0.37, 0.00),
        }
    } else if flags.contains(WeaponStatusFlags::OUT_OF_ARC) {
        WeaponStatusBadgeSpec {
            icon: "[<>]",
            tag: "OUT OF ARC",
            bg_color: Color::srgba(0.36, 0.24, 0.04, 0.95),
            border_color: Color::srgb(0.90, 0.62, 0.00),
        }
    } else if flags.contains(WeaponStatusFlags::SLEWING) {
        WeaponStatusBadgeSpec {
            icon: "[~]",
            tag: "SLEWING",
            bg_color: Color::srgba(0.08, 0.24, 0.36, 0.95),
            border_color: Color::srgb(0.34, 0.71, 0.91),
        }
    } else {
        WeaponStatusBadgeSpec {
            icon: "[OK]",
            tag: "READY",
            bg_color: Color::srgba(0.00, 0.30, 0.22, 0.92),
            border_color: Color::srgb(0.00, 0.62, 0.45),
        }
    }
}

/// Computes world-space distance and relative bearing in degrees `(-180, 180]` from `ship_tf`
/// to `target_pos`.
pub fn compute_target_range_and_bearing_deg(
    ship_tf: &SpaceTransform,
    target_pos: [f64; 2],
) -> (f32, f32) {
    let dx = (target_pos[0] - ship_tf.x) as f32;
    let dy = (target_pos[1] - ship_tf.y) as f32;
    if !dx.is_finite() || !dy.is_finite() {
        return (0.0, 0.0);
    }
    let range = (dx * dx + dy * dy).sqrt();
    let world_deg = dy.atan2(dx).to_degrees();
    let ship_deg = if ship_tf.rotation.is_finite() {
        ship_tf.rotation.to_degrees()
    } else {
        0.0
    };
    let rel_bearing = wrap_deg_180(world_deg - ship_deg);
    (range, rel_bearing)
}

/// Returns discrete lit segment count `[0, 4]` for a shield arc so charge is readable without color.
pub fn shield_arc_segment_count(current: f32, max: f32) -> usize {
    let pct = shield_arc_pct(current, max);
    if pct <= 0.0 {
        0
    } else if pct <= 25.0 {
        1
    } else if pct <= 50.0 {
        2
    } else if pct <= 75.0 {
        3
    } else {
        4
    }
}

/// Returns normalized shield arc percentage `[0.0, 100.0]`.
pub fn shield_arc_pct(current: f32, max: f32) -> f32 {
    if !current.is_finite() || !max.is_finite() || max <= 0.0 {
        return 0.0;
    }
    ((current / max) * 100.0).clamp(0.0, 100.0)
}

/// Formats a compact colorblind-safe tactical shield bar (e.g. `"FORE [####] 100%"`).
pub fn format_tactical_shield_bar(label: &str, current: f32, max: f32) -> String {
    if !max.is_finite() || max <= 0.0 {
        return format!("{label} [----] N/A");
    }
    let pct = shield_arc_pct(current, max);
    let lit = shield_arc_segment_count(current, max);
    let pips = match lit {
        4 => "####",
        3 => "###.",
        2 => "##..",
        1 => "#...",
        _ => "....",
    };
    format!("{label} [{pips}] {pct:.0}%")
}

/// Computes world-space pointer pick radius for a `TargetDrone` accounting for tactical zoom.
pub fn drone_pick_radius(drone_radius: f32, camera_scale: f32) -> f32 {
    let base = if drone_radius.is_finite() && drone_radius > 0.0 {
        drone_radius
    } else {
        24.0
    };
    let scale = if camera_scale.is_finite() && camera_scale > 0.0 {
        camera_scale.clamp(0.75, 3.0)
    } else {
        1.0
    };
    base + 12.0 * scale
}

/// Picks the closest `TargetDrone` within `drone_pick_radius` of `world_pos`.
pub fn pick_drone_at_world_pos<'a>(
    world_pos: Vec2,
    drones: impl Iterator<Item = (Entity, PersistentId, &'a TargetDrone, &'a SpaceTransform)>,
    camera_scale: f32,
) -> Option<(Entity, PersistentId)> {
    if !world_pos.is_finite() {
        return None;
    }
    let mut best: Option<(f32, u64, Entity, PersistentId)> = None;
    for (ent, pid, drone, tf) in drones {
        if drone.hull_hp <= 0.0 || !tf.x.is_finite() || !tf.y.is_finite() {
            continue;
        }
        let pos = Vec2::new(tf.x as f32, tf.y as f32);
        let r = drone_pick_radius(drone.radius, camera_scale);
        let dist_sq = pos.distance_squared(world_pos);
        if dist_sq <= r * r {
            let replace = match best {
                None => true,
                Some((best_d2, best_pid, _, _)) => {
                    dist_sq < best_d2 - 1e-3
                        || ((dist_sq - best_d2).abs() <= 1e-3 && pid.0 < best_pid)
                }
            };
            if replace {
                best = Some((dist_sq, pid.0, ent, pid));
            }
        }
    }
    best.map(|(_, _, ent, pid)| (ent, pid))
}

/// Distinct visual silhouette classification for `TargetDrone` presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DroneSilhouette {
    TargetBuoy,
    PatrolTurretHull,
    GunshipChevronHull,
}

/// Pure visual specification for a `TargetDrone`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DroneVisualSpec {
    pub silhouette: DroneSilhouette,
    pub accent_color: Color,
}

/// Derives a pure, colorblind-safe silhouette & accent specification for `behavior`.
pub const fn drone_visual_spec(behavior: DroneBehavior) -> DroneVisualSpec {
    match behavior {
        DroneBehavior::StationaryTarget => DroneVisualSpec {
            silhouette: DroneSilhouette::TargetBuoy,
            accent_color: combat_palette::DRONE_BUOY,
        },
        DroneBehavior::PatrolTurret => DroneVisualSpec {
            silhouette: DroneSilhouette::PatrolTurretHull,
            accent_color: combat_palette::DRONE_PATROL,
        },
        DroneBehavior::HostileGunship => DroneVisualSpec {
            silhouette: DroneSilhouette::GunshipChevronHull,
            accent_color: combat_palette::DRONE_GUNSHIP,
        },
    }
}

/// Distinct visual silhouette classification for in-flight `Projectile`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectileSilhouette {
    KineticTracer,
    ThermalPlasmaBolt,
    GuidedOrdnance,
}

/// Pure visual specification differentiating Kinetic tracers vs Thermal plasma bolts vs Guided Ordnance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectileVisualSpec {
    pub silhouette: ProjectileSilhouette,
    pub primary_color: Color,
    pub secondary_color: Color,
}

/// Derives a pure visual specification for a `Projectile`.
pub const fn projectile_visual_spec(proj: &Projectile) -> ProjectileVisualSpec {
    if proj.is_guided_ordnance {
        ProjectileVisualSpec {
            silhouette: ProjectileSilhouette::GuidedOrdnance,
            primary_color: combat_palette::ORDNANCE_BODY,
            secondary_color: combat_palette::RETICLE_SELECT,
        }
    } else {
        match proj.damage_profile {
            DamageProfile::Kinetic => ProjectileVisualSpec {
                silhouette: ProjectileSilhouette::KineticTracer,
                primary_color: combat_palette::KINETIC_CORE,
                secondary_color: combat_palette::KINETIC_TRAIL,
            },
            DamageProfile::Thermal => ProjectileVisualSpec {
                silhouette: ProjectileSilhouette::ThermalPlasmaBolt,
                primary_color: combat_palette::THERMAL_CORE,
                secondary_color: combat_palette::THERMAL_BEAM,
            },
        }
    }
}

/// Distinct exterior weapon mount silhouette per `MountKind` + `WeaponRole`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponMountSilhouette {
    FixedRailCannon,
    TurretPointDefenseRotary,
    TurretAntiSmallTwin,
    TurretAntiLargeHeavy,
    TurretAllPurposeMedium,
}

/// Pure visual specification for an exterior ship weapon mount assembly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponMountVisualSpec {
    pub silhouette: WeaponMountSilhouette,
    pub accent_color: Color,
}

/// Derives the exterior weapon mount silhouette from `mount_kind`, `weapon_role`, and `damage_profile`.
pub const fn weapon_mount_visual_spec(
    mount_kind: MountKind,
    weapon_role: WeaponRole,
    damage_profile: DamageProfile,
) -> WeaponMountVisualSpec {
    let silhouette = match mount_kind {
        MountKind::Fixed => WeaponMountSilhouette::FixedRailCannon,
        MountKind::Turret => match weapon_role {
            WeaponRole::PointDefense => WeaponMountSilhouette::TurretPointDefenseRotary,
            WeaponRole::AntiSmallCraft => WeaponMountSilhouette::TurretAntiSmallTwin,
            WeaponRole::AntiLargeCraft => WeaponMountSilhouette::TurretAntiLargeHeavy,
            WeaponRole::AllPurpose => WeaponMountSilhouette::TurretAllPurposeMedium,
        },
    };
    let accent_color = match damage_profile {
        DamageProfile::Kinetic => combat_palette::WEAPON_CAPACITOR,
        DamageProfile::Thermal => combat_palette::WEAPON_THERMAL_ACCENT,
    };
    WeaponMountVisualSpec {
        silhouette,
        accent_color,
    }
}

fn build_arc_segment_mesh(start_rad: f32, end_rad: f32, inner_r: f32, outer_r: f32) -> Mesh {
    const STEPS: usize = 6;
    let mut positions = Vec::with_capacity((STEPS + 1) * 2);
    let mut normals = Vec::with_capacity((STEPS + 1) * 2);
    let mut uvs = Vec::with_capacity((STEPS + 1) * 2);
    let mut indices = Vec::with_capacity(STEPS * 6);

    for i in 0..=STEPS {
        let frac = (i as f32) / (STEPS as f32);
        let theta = start_rad + (end_rad - start_rad) * frac;
        let (sin_t, cos_t) = theta.sin_cos();
        positions.push([cos_t * inner_r, sin_t * inner_r, 0.0]);
        positions.push([cos_t * outer_r, sin_t * outer_r, 0.0]);
        normals.push([0.0, 0.0, 1.0]);
        normals.push([0.0, 0.0, 1.0]);
        uvs.push([frac, 0.0]);
        uvs.push([frac, 1.0]);
    }

    for i in 0..STEPS {
        let base = (i * 2) as u32;
        indices.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn quadrant_center_deg(kind: ShieldArcKind) -> f32 {
    match kind {
        ShieldArcKind::Fore => 0.0,
        ShieldArcKind::Port => 90.0,
        ShieldArcKind::Aft => 180.0,
        ShieldArcKind::Starboard => -90.0,
    }
}

/// Shared cached meshes and `ColorMaterial` handles for all combat overlays, shields, projectiles,
/// drones, and exterior weapon mounts (zero per-frame `materials.add` calls).
#[derive(Resource, Clone)]
pub struct CombatRenderAssets {
    /// 4 quadrants × 4 segmented arc meshes in normalized unit-circle coordinates.
    pub shield_arc_meshes: [[Handle<Mesh>; SHIELD_ARC_SEGMENTS]; 4],

    pub shield_healthy_mat: Handle<ColorMaterial>,
    pub shield_low_mat: Handle<ColorMaterial>,
    pub shield_depleted_mat: Handle<ColorMaterial>,
    pub shield_flash_mat: Handle<ColorMaterial>,

    pub cone_ray_mat: Handle<ColorMaterial>,
    pub cone_arc_mat: Handle<ColorMaterial>,
    pub cone_aim_mat: Handle<ColorMaterial>,
    pub cone_out_of_arc_mat: Handle<ColorMaterial>,

    pub kinetic_core_mat: Handle<ColorMaterial>,
    pub kinetic_trail_mat: Handle<ColorMaterial>,
    pub kinetic_spark_mat: Handle<ColorMaterial>,
    pub thermal_core_mat: Handle<ColorMaterial>,
    pub thermal_beam_mat: Handle<ColorMaterial>,
    pub thermal_flare_mat: Handle<ColorMaterial>,
    pub ordnance_body_mat: Handle<ColorMaterial>,

    pub reticle_select_mat: Handle<ColorMaterial>,
    pub reticle_hover_mat: Handle<ColorMaterial>,

    pub drone_buoy_mat: Handle<ColorMaterial>,
    pub drone_patrol_mat: Handle<ColorMaterial>,
    pub drone_gunship_mat: Handle<ColorMaterial>,

    pub weapon_chassis_mat: Handle<ColorMaterial>,
    pub weapon_barrel_mat: Handle<ColorMaterial>,
    pub weapon_capacitor_mat: Handle<ColorMaterial>,
    pub weapon_thermal_accent_mat: Handle<ColorMaterial>,
    pub weapon_overheat_mat: Handle<ColorMaterial>,
    pub weapon_unpowered_mat: Handle<ColorMaterial>,

    pub hp_bg_mat: Handle<ColorMaterial>,
    pub hp_fill_mat: Handle<ColorMaterial>,
}

impl FromWorld for CombatRenderAssets {
    fn from_world(world: &mut World) -> Self {
        let shield_arc_meshes = {
            let mut meshes = world.resource_mut::<Assets<Mesh>>();
            let kinds = [
                ShieldArcKind::Fore,
                ShieldArcKind::Aft,
                ShieldArcKind::Port,
                ShieldArcKind::Starboard,
            ];
            let mut out: [[Handle<Mesh>; SHIELD_ARC_SEGMENTS]; 4] = Default::default();
            for (q_idx, kind) in kinds.into_iter().enumerate() {
                let center = quadrant_center_deg(kind);
                let total_span = 80.0_f32;
                let seg_span = 17.5_f32;
                let start_base = center - total_span * 0.5;
                let step = (total_span - seg_span) / ((SHIELD_ARC_SEGMENTS - 1) as f32);
                for (s_idx, slot) in out[q_idx].iter_mut().enumerate() {
                    let s_deg = start_base + (s_idx as f32) * step;
                    let e_deg = s_deg + seg_span;
                    *slot = meshes.add(build_arc_segment_mesh(
                        s_deg.to_radians(),
                        e_deg.to_radians(),
                        0.91,
                        1.00,
                    ));
                }
            }
            out
        };

        let mut materials = world.resource_mut::<Assets<ColorMaterial>>();
        Self {
            shield_arc_meshes,
            shield_healthy_mat: materials
                .add(ColorMaterial::from_color(combat_palette::SHIELD_HEALTHY)),
            shield_low_mat: materials.add(ColorMaterial::from_color(combat_palette::SHIELD_LOW)),
            shield_depleted_mat: materials
                .add(ColorMaterial::from_color(combat_palette::SHIELD_DEPLETED)),
            shield_flash_mat: materials
                .add(ColorMaterial::from_color(combat_palette::SHIELD_FLASH)),
            cone_ray_mat: materials.add(ColorMaterial::from_color(combat_palette::CONE_RAY)),
            cone_arc_mat: materials.add(ColorMaterial::from_color(combat_palette::CONE_ARC)),
            cone_aim_mat: materials.add(ColorMaterial::from_color(combat_palette::CONE_AIM)),
            cone_out_of_arc_mat: materials
                .add(ColorMaterial::from_color(combat_palette::CONE_OUT_OF_ARC)),
            kinetic_core_mat: materials
                .add(ColorMaterial::from_color(combat_palette::KINETIC_CORE)),
            kinetic_trail_mat: materials
                .add(ColorMaterial::from_color(combat_palette::KINETIC_TRAIL)),
            kinetic_spark_mat: materials
                .add(ColorMaterial::from_color(combat_palette::KINETIC_SPARK)),
            thermal_core_mat: materials
                .add(ColorMaterial::from_color(combat_palette::THERMAL_CORE)),
            thermal_beam_mat: materials
                .add(ColorMaterial::from_color(combat_palette::THERMAL_BEAM)),
            thermal_flare_mat: materials
                .add(ColorMaterial::from_color(combat_palette::THERMAL_FLARE)),
            ordnance_body_mat: materials
                .add(ColorMaterial::from_color(combat_palette::ORDNANCE_BODY)),
            reticle_select_mat: materials
                .add(ColorMaterial::from_color(combat_palette::RETICLE_SELECT)),
            reticle_hover_mat: materials
                .add(ColorMaterial::from_color(combat_palette::RETICLE_HOVER)),
            drone_buoy_mat: materials.add(ColorMaterial::from_color(combat_palette::DRONE_BUOY)),
            drone_patrol_mat: materials
                .add(ColorMaterial::from_color(combat_palette::DRONE_PATROL)),
            drone_gunship_mat: materials
                .add(ColorMaterial::from_color(combat_palette::DRONE_GUNSHIP)),
            weapon_chassis_mat: materials
                .add(ColorMaterial::from_color(combat_palette::WEAPON_CHASSIS)),
            weapon_barrel_mat: materials
                .add(ColorMaterial::from_color(combat_palette::WEAPON_BARREL)),
            weapon_capacitor_mat: materials
                .add(ColorMaterial::from_color(combat_palette::WEAPON_CAPACITOR)),
            weapon_thermal_accent_mat: materials.add(ColorMaterial::from_color(
                combat_palette::WEAPON_THERMAL_ACCENT,
            )),
            weapon_overheat_mat: materials
                .add(ColorMaterial::from_color(combat_palette::WEAPON_OVERHEAT)),
            weapon_unpowered_mat: materials
                .add(ColorMaterial::from_color(combat_palette::WEAPON_UNPOWERED)),
            hp_bg_mat: materials.add(ColorMaterial::from_color(combat_palette::HP_BG)),
            hp_fill_mat: materials.add(ColorMaterial::from_color(combat_palette::HP_FILL)),
        }
    }
}

/// Tracks rendered combat visual hierarchies across frames for clean spawn/sync/despawn.
#[derive(Resource, Default, Debug)]
pub struct RenderedCombatRegistry {
    pub drones: HashMap<Entity, Entity>,
    pub projectiles: HashMap<Entity, Entity>,
    pub ship_shields: HashMap<Entity, Entity>,
    pub ship_weapon_mounts: HashMap<Entity, Entity>,
}

/// Presentation-only tracker triggering directional shield hit flashes when shield charge drops.
#[derive(Resource, Default, Debug)]
pub struct ShieldFlashTracker {
    pub prev_charge: HashMap<(Entity, ShieldArcKind), f32>,
    pub flash_remaining: HashMap<(Entity, ShieldArcKind), f32>,
}

impl ShieldFlashTracker {
    fn update_and_query(
        &mut self,
        entity: Entity,
        shields: &ShieldArcs,
        dt_secs: f32,
    ) -> [bool; 4] {
        let kinds = [
            ShieldArcKind::Fore,
            ShieldArcKind::Aft,
            ShieldArcKind::Port,
            ShieldArcKind::Starboard,
        ];
        let mut flashes = [false; 4];
        for (idx, kind) in kinds.into_iter().enumerate() {
            let key = (entity, kind);
            let cur = shields.arc(kind).current;
            let prev = self.prev_charge.insert(key, cur).unwrap_or(cur);
            if prev - cur > 0.05 && cur.is_finite() {
                self.flash_remaining.insert(key, SHIELD_HIT_FLASH_SECS);
            } else if let Some(rem) = self.flash_remaining.get_mut(&key) {
                *rem = (*rem - dt_secs).max(0.0);
                if *rem <= 0.0 {
                    self.flash_remaining.remove(&key);
                }
            }
            flashes[idx] = self.flash_remaining.contains_key(&key);
        }
        flashes
    }

    fn remove_entity(&mut self, entity: Entity) {
        self.prev_charge.retain(|(e, _), _| *e != entity);
        self.flash_remaining.retain(|(e, _), _| *e != entity);
    }
}

/// Presentation-only state for drone target hovering and weapon hardpoint firing-arc inspection.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct WeaponCombatUiState {
    pub hovered_drone: Option<(Entity, PersistentId)>,
    pub hovered_weapon: Option<PersistentId>,
    pub selected_weapon: Option<PersistentId>,
    pub consumed_left_click: bool,
}

/// Marker and metadata component attached to a drone's placeholder `.png` exterior sprite entity.
#[derive(Component, Debug, Clone)]
pub struct DroneExteriorSprite {
    pub drone_entity: Entity,
    pub sprite_path: Option<String>,
    pub loaded_via_asset_server: bool,
}

#[derive(Component, Debug)]
pub struct DroneVisualRoot {
    pub drone_entity: Entity,
    pub drone_pid: PersistentId,
    pub weapon_pivots: Vec<(usize, MountKind, Entity)>,
    pub hp_bar_fill: Entity,
    pub hp_bar_width: f32,
    pub shield_root: Entity,
}

#[derive(Component, Debug, Clone)]
pub struct ShieldArcVisualRoot {
    pub owner_entity: Entity,
    /// Per-quadrant `[Fore, Aft, Port, Starboard]` segment entities.
    pub quadrant_segments: [[Entity; SHIELD_ARC_SEGMENTS]; 4],
    pub base_scale: Vec2,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct ShieldArcSegment;

#[derive(Component, Debug, Clone, Copy)]
pub struct DroneHpFill;

#[derive(Component, Debug, Clone, Copy)]
pub struct DroneWeaponPivot;

#[derive(Component, Debug)]
pub struct WeaponMountVisualRoot {
    pub submodule_entity: Entity,
    pub submodule_id: PersistentId,
    pub ship_entity: Entity,
    pub mount_kind: MountKind,
    pub mount_facing_deg: f32,
    pub damage_profile: DamageProfile,
    pub barrel_pivot: Entity,
    pub recoil_body: Entity,
    pub capacitor_accent: Entity,
    pub arc_cone_root: Entity,
    pub aim_line_pivot: Entity,
    pub aim_line_bar: Entity,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponBarrelPivot;

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponRecoilBody;

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponCapacitorAccent;

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponFiringArcRoot;

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponAimLinePivot;

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponAimLineBar;

#[derive(Component, Debug, Clone, Copy)]
pub struct ProjectileVisualRoot {
    pub projectile_entity: Entity,
}

#[derive(Component, Debug)]
pub struct TargetSelectionReticle {
    pub brackets: Vec<Entity>,
    pub label: Entity,
}

#[derive(Component, Debug)]
pub struct TargetHoverReticle {
    pub brackets: Vec<Entity>,
}

/// Marker component for the bottom-center RTwP Weapons & Shields Tactical Strip.
#[derive(Component, Debug, Clone, Copy)]
pub struct TacticalCombatHudRoot;

#[derive(Component, Debug, Clone, Copy)]
pub struct ShieldHudBarText {
    pub kind: ShieldArcKind,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct ShieldHudBarFill {
    pub kind: ShieldArcKind,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct CombatTargetHudText;

#[derive(Component, Debug, Clone, Copy)]
pub struct ClearCombatTargetButton;

#[derive(Component, Debug, Clone, Copy)]
pub struct CoPilotStatusHudPill;

#[derive(Component, Debug, Clone, Copy)]
pub struct CoPilotStatusHudText;

#[derive(Component, Default, Debug, Clone)]
pub struct WeaponSlotsContainer {
    pub populated_weapon_pids: Vec<PersistentId>,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponSlotCard {
    pub submodule_id: PersistentId,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponSlotInspectButton {
    pub submodule_id: PersistentId,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponSlotHeaderText {
    pub submodule_id: PersistentId,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponSlotStatusBadge {
    pub submodule_id: PersistentId,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponSlotStatusText {
    pub submodule_id: PersistentId,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponModeButton {
    pub submodule_id: PersistentId,
    pub mode: WeaponFiringMode,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct WeaponModeButtonText {
    pub submodule_id: PersistentId,
    pub mode: WeaponFiringMode,
}

/// Handles pointer hovering and left-click target designation on `TargetDrone` entities
/// outside `ShipInteriorGrid` bounds, emitting `SelectCombatTarget` cleanly without colliding
/// with HUD blockers, Bezier handle drags, or crew selection.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn combat_target_picking_system(
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &Transform, &GlobalTransform), With<MainCamera>>,
    rig: Res<CameraRig>,
    hud_blockers: HudPointerBlockers,
    planner_state: Option<Res<FlightPlannerState>>,
    selected_crew: Option<Res<SelectedCrewState>>,
    ships: Query<
        (
            Entity,
            Option<&ShipInteriorGrid>,
            Option<&SpaceTransform>,
            Option<&Transform>,
        ),
        With<ShipHull>,
    >,
    drones: Query<(Entity, &PersistentId, &TargetDrone, &SpaceTransform)>,
    mut combat_ui: ResMut<WeaponCombatUiState>,
    mut target_writer: MessageWriter<SelectCombatTarget>,
) {
    combat_ui.consumed_left_click = false;

    if let Some((ent, _)) = combat_ui.hovered_drone
        && drones.get(ent).is_err()
    {
        combat_ui.hovered_drone = None;
    }

    if hud_blockers.is_blocked() {
        combat_ui.hovered_drone = None;
        return;
    }

    let Some(world_pos) = primary_cursor_world_2d(&windows, &cameras, &rig) else {
        combat_ui.hovered_drone = None;
        return;
    };

    // Inside ShipInteriorGrid bounds, yield pointer input to interior crew/tile selection.
    let inside_ship_bounds = ships.iter().any(|(_, maybe_grid, st, bt)| {
        let Some(grid) = maybe_grid else {
            return false;
        };
        let tf = resolve_ship_world_transform(st, bt);
        world_to_ship_grid_pos(world_pos, &tf, grid.width, grid.height, TILE_SIZE).is_some()
    });
    if inside_ship_bounds {
        combat_ui.hovered_drone = None;
        return;
    }

    let hovered = pick_drone_at_world_pos(
        world_pos,
        drones.iter().map(|(e, pid, d, tf)| (e, *pid, d, tf)),
        rig.current_scale,
    );
    combat_ui.hovered_drone = hovered;

    let left_consumed = planner_state
        .as_deref()
        .is_some_and(|p| p.consumed_left_click)
        || selected_crew.is_some_and(|c| c.consumed_left_click);
    if mouse_buttons.just_pressed(MouseButton::Left)
        && !left_consumed
        && let Some((_, drone_pid)) = hovered
        && let Some((ship_entity, _, _, _)) = ships.iter().next()
    {
        target_writer.write(SelectCombatTarget {
            ship_entity,
            target_id: Some(drone_pid),
        });
        combat_ui.consumed_left_click = true;
    }
}

fn spawn_shield_shell_children(
    parent: &mut ChildSpawnerCommands<'_>,
    combat_assets: &CombatRenderAssets,
    owner_entity: Entity,
    base_scale: Vec2,
    initial_visible: bool,
) -> Entity {
    let kinds = [
        ShieldArcKind::Fore,
        ShieldArcKind::Aft,
        ShieldArcKind::Port,
        ShieldArcKind::Starboard,
    ];
    let mut quadrant_segments: [[Entity; SHIELD_ARC_SEGMENTS]; 4] =
        [[Entity::PLACEHOLDER; SHIELD_ARC_SEGMENTS]; 4];

    let shield_root = parent
        .spawn((
            Transform::from_xyz(0.0, 0.0, Z_SHIELD_SHELL).with_scale(Vec3::new(
                base_scale.x,
                base_scale.y,
                1.0,
            )),
            if initial_visible {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            },
        ))
        .with_children(|shell| {
            for (q_idx, _) in kinds.into_iter().enumerate() {
                for s_idx in 0..SHIELD_ARC_SEGMENTS {
                    quadrant_segments[q_idx][s_idx] = shell
                        .spawn((
                            ShieldArcSegment,
                            Mesh2d(combat_assets.shield_arc_meshes[q_idx][s_idx].clone()),
                            MeshMaterial2d(combat_assets.shield_healthy_mat.clone()),
                            Transform::from_xyz(0.0, 0.0, 0.0),
                            Visibility::Inherited,
                        ))
                        .id();
                }
            }
        })
        .id();

    parent
        .commands()
        .entity(shield_root)
        .insert(ShieldArcVisualRoot {
            owner_entity,
            quadrant_segments,
            base_scale,
        });
    shield_root
}

type ShieldSegTransformQuery<'w, 's> = Query<
    'w,
    's,
    &'static mut Transform,
    (
        With<ShieldArcSegment>,
        Without<ShieldArcVisualRoot>,
        Without<ShipHull>,
        Without<TargetDrone>,
        Without<DroneVisualRoot>,
        Without<DroneWeaponPivot>,
        Without<DroneHpFill>,
    ),
>;

#[allow(clippy::too_many_arguments)]
fn update_shield_shell_visuals(
    root: &ShieldArcVisualRoot,
    shields: &ShieldArcs,
    flashes: [bool; 4],
    combat_assets: &CombatRenderAssets,
    seg_transforms: &mut ShieldSegTransformQuery<'_, '_>,
    materials: &mut Query<&mut MeshMaterial2d<ColorMaterial>>,
    visibilities: &mut Query<&mut Visibility>,
) {
    let has_shields = shields.total_max().is_finite() && shields.total_max() > 0.0;
    let kinds = [
        ShieldArcKind::Fore,
        ShieldArcKind::Aft,
        ShieldArcKind::Port,
        ShieldArcKind::Starboard,
    ];

    for (q_idx, kind) in kinds.into_iter().enumerate() {
        let arc = shields.arc(kind);
        let pct = shield_arc_pct(arc.current, arc.max);
        let lit_count = shield_arc_segment_count(arc.current, arc.max);
        let is_flash = flashes[q_idx];

        let active_mat = if is_flash {
            combat_assets.shield_flash_mat.clone()
        } else if pct < 35.0 {
            combat_assets.shield_low_mat.clone()
        } else {
            combat_assets.shield_healthy_mat.clone()
        };
        let active_scale = if is_flash {
            1.04
        } else {
            0.98 + 0.05 * (pct / 100.0)
        };

        for (s_idx, &seg_ent) in root.quadrant_segments[q_idx].iter().enumerate() {
            if let Ok(mut vis) = visibilities.get_mut(seg_ent) {
                *vis = if has_shields {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                };
            }
            if !has_shields {
                continue;
            }
            let is_lit = s_idx < lit_count;
            if let Ok(mut mat) = materials.get_mut(seg_ent) {
                mat.0 = if is_lit || is_flash {
                    active_mat.clone()
                } else {
                    combat_assets.shield_depleted_mat.clone()
                };
            }
            if let Ok(mut tf) = seg_transforms.get_mut(seg_ent) {
                let s = if is_lit || is_flash {
                    active_scale
                } else {
                    0.95
                };
                tf.scale = Vec3::new(s, s, 1.0);
            }
        }
    }
}

/// Spawns and synchronizes 4-Arc Directional Shield perimeter shells around crewed ships.
#[allow(clippy::too_many_arguments)]
pub fn sync_ship_shield_visuals_system(
    mut commands: Commands,
    time: Res<Time>,
    entities: &Entities,
    combat_assets: Res<CombatRenderAssets>,
    ship_registry: Res<RenderedShipRegistry>,
    mut combat_registry: ResMut<RenderedCombatRegistry>,
    mut flash_tracker: ResMut<ShieldFlashTracker>,
    ships: Query<(Entity, &ShipInteriorGrid, &ShieldArcs), With<ShipHull>>,
    shield_roots: Query<&ShieldArcVisualRoot>,
    mut seg_transforms: ShieldSegTransformQuery<'_, '_>,
    mut materials: Query<&mut MeshMaterial2d<ColorMaterial>>,
    mut visibilities: Query<&mut Visibility>,
    mut removed_ships: RemovedComponents<ShieldArcs>,
) {
    for removed in removed_ships.read() {
        flash_tracker.remove_entity(removed);
        if let Some(root_ent) = combat_registry.ship_shields.remove(&removed)
            && entities.contains(root_ent)
        {
            commands.entity(root_ent).despawn();
        }
    }

    let dt = time.delta_secs();
    for (ship_entity, grid, shields) in &ships {
        let Some(&ship_vis_root) = ship_registry.ships.get(&ship_entity) else {
            continue;
        };

        let shield_root_ent =
            if let Some(&existing) = combat_registry.ship_shields.get(&ship_entity) {
                if entities.contains(existing) {
                    existing
                } else {
                    combat_registry.ship_shields.remove(&ship_entity);
                    continue;
                }
            } else {
                let rx = f32::from(grid.width.max(1)) * TILE_SIZE * 0.62;
                let ry = f32::from(grid.height.max(1)) * TILE_SIZE * 0.72;
                let has_shields = shields.total_max() > 0.0;
                let mut created = Entity::PLACEHOLDER;
                commands.entity(ship_vis_root).with_children(|parent| {
                    created = spawn_shield_shell_children(
                        parent,
                        &combat_assets,
                        ship_entity,
                        Vec2::new(rx, ry),
                        has_shields,
                    );
                });
                combat_registry.ship_shields.insert(ship_entity, created);
                created
            };

        if let Ok(mut vis) = visibilities.get_mut(shield_root_ent) {
            *vis = if shields.total_max() > 0.0 {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }

        let flashes = flash_tracker.update_and_query(ship_entity, shields, dt);
        if let Ok(root) = shield_roots.get(shield_root_ent) {
            update_shield_shell_visuals(
                root,
                shields,
                flashes,
                &combat_assets,
                &mut seg_transforms,
                &mut materials,
                &mut visibilities,
            );
        }
    }
}

type DroneRootTransformQuery<'w, 's> = Query<
    'w,
    's,
    (&'static DroneVisualRoot, &'static mut Transform),
    (
        Without<TargetDrone>,
        Without<DroneWeaponPivot>,
        Without<DroneHpFill>,
        Without<ShieldArcVisualRoot>,
        Without<ShieldArcSegment>,
    ),
>;

type DronePivotTransformQuery<'w, 's> = Query<
    'w,
    's,
    &'static mut Transform,
    (
        With<DroneWeaponPivot>,
        Without<DroneVisualRoot>,
        Without<DroneHpFill>,
        Without<ShieldArcVisualRoot>,
        Without<ShieldArcSegment>,
    ),
>;

type DroneHpTransformQuery<'w, 's> = Query<
    'w,
    's,
    &'static mut Transform,
    (
        With<DroneHpFill>,
        Without<DroneVisualRoot>,
        Without<DroneWeaponPivot>,
        Without<ShieldArcVisualRoot>,
        Without<ShieldArcSegment>,
    ),
>;

/// Bundled transform/material/visibility queries for `sync_drone_visuals_system`.
#[derive(SystemParam)]
pub struct DroneRenderQueries<'w, 's> {
    pub drone_roots: DroneRootTransformQuery<'w, 's>,
    pub pivot_transforms: DronePivotTransformQuery<'w, 's>,
    pub hp_transforms: DroneHpTransformQuery<'w, 's>,
    pub shield_roots: Query<'w, 's, &'static ShieldArcVisualRoot>,
    pub seg_transforms: ShieldSegTransformQuery<'w, 's>,
    pub materials: Query<'w, 's, &'static mut MeshMaterial2d<ColorMaterial>>,
    pub visibilities: Query<'w, 's, &'static mut Visibility>,
}

/// Spawns and updates placeholder `.png` drone sprites, distinct procedural silhouettes,
/// live rotating drone turrets, HP micro-bars, and drone 4-arc shields.
#[allow(clippy::too_many_arguments)]
pub fn sync_drone_visuals_system(
    mut commands: Commands,
    time: Res<Time>,
    entities: &Entities,
    ship_assets: Res<ShipRenderAssets>,
    combat_assets: Res<CombatRenderAssets>,
    catalog: Option<Res<DataRegistry>>,
    asset_server: Option<Res<AssetServer>>,
    mut combat_registry: ResMut<RenderedCombatRegistry>,
    mut flash_tracker: ResMut<ShieldFlashTracker>,
    drones: Query<(
        Entity,
        &PersistentId,
        &TargetDrone,
        &SpaceTransform,
        &ShieldArcs,
    )>,
    mut rq: DroneRenderQueries,
    mut removed_drones: RemovedComponents<TargetDrone>,
) {
    for removed in removed_drones.read() {
        flash_tracker.remove_entity(removed);
        if let Some(vis_root) = combat_registry.drones.remove(&removed)
            && entities.contains(vis_root)
        {
            commands.entity(vis_root).despawn();
        }
    }

    let dt = time.delta_secs();
    for (drone_ent, drone_pid, drone, tf, shields) in &drones {
        let vis_root = if let Some(&existing) = combat_registry.drones.get(&drone_ent) {
            if entities.contains(existing) {
                existing
            } else {
                combat_registry.drones.remove(&drone_ent);
                continue;
            }
        } else {
            let drone_def = catalog
                .as_deref()
                .and_then(|r| r.drone(&drone.drone_def_id));
            let spawned = spawn_drone_visual_hierarchy(
                &mut commands,
                &ship_assets,
                &combat_assets,
                asset_server.as_deref(),
                drone_ent,
                *drone_pid,
                drone,
                drone_def,
                tf,
                shields,
            );
            combat_registry.drones.insert(drone_ent, spawned);
            spawned
        };

        if let Ok((d_root, mut root_tf)) = rq.drone_roots.get_mut(vis_root) {
            *root_tf = resolve_ship_world_transform(Some(tf), None);
            for (idx, mount_kind, pivot_ent) in &d_root.weapon_pivots {
                if *mount_kind == MountKind::Turret
                    && let Some(ws) = drone.weapon_states.get(*idx)
                    && let Ok(mut p_tf) = rq.pivot_transforms.get_mut(*pivot_ent)
                {
                    p_tf.rotation = Quat::from_rotation_z(ws.current_turret_angle_deg.to_radians());
                }
            }

            let hp_ratio = if drone.max_hull_hp.is_finite() && drone.max_hull_hp > 0.0 {
                (drone.hull_hp / drone.max_hull_hp).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if let Ok(mut hp_tf) = rq.hp_transforms.get_mut(d_root.hp_bar_fill) {
                let w = (d_root.hp_bar_width * hp_ratio).max(0.01);
                hp_tf.scale.x = w;
                hp_tf.translation.x = -(d_root.hp_bar_width - w) * 0.5;
            }

            if let Ok(mut vis) = rq.visibilities.get_mut(d_root.shield_root) {
                *vis = if shields.total_max() > 0.0 {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                };
            }
            let flashes = flash_tracker.update_and_query(drone_ent, shields, dt);
            if let Ok(s_root) = rq.shield_roots.get(d_root.shield_root) {
                update_shield_shell_visuals(
                    s_root,
                    shields,
                    flashes,
                    &combat_assets,
                    &mut rq.seg_transforms,
                    &mut rq.materials,
                    &mut rq.visibilities,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_drone_visual_hierarchy(
    commands: &mut Commands,
    ship_assets: &ShipRenderAssets,
    combat_assets: &CombatRenderAssets,
    asset_server: Option<&AssetServer>,
    drone_entity: Entity,
    drone_pid: PersistentId,
    drone: &TargetDrone,
    drone_def: Option<&DroneDef>,
    tf: &SpaceTransform,
    shields: &ShieldArcs,
) -> Entity {
    let initial_tf = resolve_ship_world_transform(Some(tf), None);
    let r = drone.radius.max(16.0);
    let spec = drone_visual_spec(drone.behavior);
    let accent_mat = match drone.behavior {
        DroneBehavior::StationaryTarget => combat_assets.drone_buoy_mat.clone(),
        DroneBehavior::PatrolTurret => combat_assets.drone_patrol_mat.clone(),
        DroneBehavior::HostileGunship => combat_assets.drone_gunship_mat.clone(),
    };
    let sprite_path = drone_def.and_then(|d| d.sprite_path.clone());
    let hp_bar_width = (r * 1.45).max(32.0);

    let mut weapon_pivots: Vec<(usize, MountKind, Entity)> = Vec::new();
    let mut hp_bar_fill = Entity::PLACEHOLDER;
    let mut shield_root = Entity::PLACEHOLDER;

    let root_ent =
        commands
            .spawn((initial_tf, Visibility::default()))
            .with_children(|parent| {
                // Optional placeholder `.png` drone sprite via `AssetServer` (or clean headless fallback).
                if let (Some(server), Some(path)) = (asset_server, sprite_path.as_deref()) {
                    let image: Handle<Image> = server.load(bevy_asset_path(path).to_string());
                    parent.spawn((
                        DroneExteriorSprite {
                            drone_entity,
                            sprite_path: Some(path.to_string()),
                            loaded_via_asset_server: true,
                        },
                        Sprite {
                            image,
                            custom_size: Some(Vec2::splat(r * 2.15)),
                            ..default()
                        },
                        Transform::from_xyz(0.0, 0.0, Z_DRONE_SPRITE),
                    ));
                } else {
                    parent.spawn((
                        DroneExteriorSprite {
                            drone_entity,
                            sprite_path: sprite_path.clone(),
                            loaded_via_asset_server: false,
                        },
                        Transform::from_xyz(0.0, 0.0, Z_DRONE_SPRITE),
                    ));
                }

                // Compact geometric drone hull silhouette distinct from multi-tile crewed ships.
                match spec.silhouette {
                    DroneSilhouette::TargetBuoy => {
                        parent.spawn((
                            Mesh2d(ship_assets.octagon.clone()),
                            MeshMaterial2d(combat_assets.weapon_chassis_mat.clone()),
                            Transform::from_xyz(0.0, 0.0, Z_DRONE_CHASSIS)
                                .with_scale(Vec3::splat(r * 1.55)),
                        ));
                        parent.spawn((
                            Mesh2d(ship_assets.annulus.clone()),
                            MeshMaterial2d(accent_mat.clone()),
                            Transform::from_xyz(0.0, 0.0, Z_DRONE_CHASSIS + 0.04)
                                .with_scale(Vec3::splat(r * 1.70)),
                        ));
                        for angle in [0.0_f32, PI * 0.5] {
                            parent.spawn((
                                Mesh2d(ship_assets.unit_square.clone()),
                                MeshMaterial2d(accent_mat.clone()),
                                Transform::from_xyz(0.0, 0.0, Z_DRONE_CHASSIS + 0.06)
                                    .with_rotation(Quat::from_rotation_z(angle))
                                    .with_scale(Vec3::new(r * 1.45, 3.0, 1.0)),
                            ));
                        }
                    }
                    DroneSilhouette::PatrolTurretHull => {
                        parent.spawn((
                            Mesh2d(ship_assets.hexagon.clone()),
                            MeshMaterial2d(combat_assets.weapon_chassis_mat.clone()),
                            Transform::from_xyz(0.0, 0.0, Z_DRONE_CHASSIS)
                                .with_scale(Vec3::splat(r * 1.75)),
                        ));
                        parent.spawn((
                            Mesh2d(ship_assets.annulus.clone()),
                            MeshMaterial2d(accent_mat.clone()),
                            Transform::from_xyz(0.0, 0.0, Z_DRONE_CHASSIS + 0.04)
                                .with_scale(Vec3::splat(r * 1.30)),
                        ));
                    }
                    DroneSilhouette::GunshipChevronHull => {
                        parent.spawn((
                            Mesh2d(ship_assets.triangle_right.clone()),
                            MeshMaterial2d(combat_assets.weapon_chassis_mat.clone()),
                            Transform::from_xyz(0.0, 0.0, Z_DRONE_CHASSIS).with_scale(Vec3::new(
                                r * 2.1,
                                r * 1.75,
                                1.0,
                            )),
                        ));
                        parent.spawn((
                            Mesh2d(ship_assets.rhombus.clone()),
                            MeshMaterial2d(accent_mat.clone()),
                            Transform::from_xyz(-r * 0.12, 0.0, Z_DRONE_CHASSIS + 0.04)
                                .with_scale(Vec3::new(r * 1.15, r * 0.72, 1.0)),
                        ));
                    }
                }

                // Drone weapon barrels synced to `drone.weapon_states`.
                if let Some(def) = drone_def {
                    for (idx, w_def) in def.weapons.iter().enumerate() {
                        let initial_deg = drone
                            .weapon_states
                            .get(idx)
                            .map_or(w_def.mount_facing_deg, |ws| ws.current_turret_angle_deg);
                        let pivot = parent
                            .spawn((
                                DroneWeaponPivot,
                                Transform::from_xyz(0.0, 0.0, Z_DRONE_WEAPON)
                                    .with_rotation(Quat::from_rotation_z(initial_deg.to_radians())),
                                Visibility::Inherited,
                            ))
                            .with_children(|p| {
                                if w_def.mount_kind == MountKind::Fixed {
                                    p.spawn((
                                        Mesh2d(ship_assets.unit_square.clone()),
                                        MeshMaterial2d(
                                            combat_assets.weapon_thermal_accent_mat.clone(),
                                        ),
                                        Transform::from_xyz(r * 0.65, 0.0, 0.02)
                                            .with_scale(Vec3::new(r * 0.85, 5.5, 1.0)),
                                    ));
                                } else {
                                    p.spawn((
                                        Mesh2d(ship_assets.circle.clone()),
                                        MeshMaterial2d(accent_mat.clone()),
                                        Transform::from_xyz(0.0, 0.0, 0.0)
                                            .with_scale(Vec3::splat(r * 0.56)),
                                    ));
                                    p.spawn((
                                        Mesh2d(ship_assets.unit_square.clone()),
                                        MeshMaterial2d(combat_assets.weapon_barrel_mat.clone()),
                                        Transform::from_xyz(r * 0.45, 0.0, 0.03)
                                            .with_scale(Vec3::new(r * 0.75, 4.0, 1.0)),
                                    ));
                                }
                            })
                            .id();
                        weapon_pivots.push((idx, w_def.mount_kind, pivot));
                    }
                }

                // World-space hull HP micro-bar above drone.
                let bar_y = r + 10.0;
                parent.spawn((
                    Mesh2d(ship_assets.unit_square.clone()),
                    MeshMaterial2d(combat_assets.hp_bg_mat.clone()),
                    Transform::from_xyz(0.0, bar_y, Z_DRONE_HP_BAR).with_scale(Vec3::new(
                        hp_bar_width + 2.0,
                        6.0,
                        1.0,
                    )),
                ));
                hp_bar_fill = parent
                    .spawn((
                        DroneHpFill,
                        Mesh2d(ship_assets.unit_square.clone()),
                        MeshMaterial2d(combat_assets.hp_fill_mat.clone()),
                        Transform::from_xyz(0.0, bar_y, Z_DRONE_HP_BAR + 0.02)
                            .with_scale(Vec3::new(hp_bar_width, 3.8, 1.0)),
                    ))
                    .id();

                // 4-Arc shield shell around shielded drones.
                let shield_r = r * 1.28;
                shield_root = spawn_shield_shell_children(
                    parent,
                    combat_assets,
                    drone_entity,
                    Vec2::splat(shield_r),
                    shields.total_max() > 0.0,
                );
            })
            .id();

    commands.entity(root_ent).insert(DroneVisualRoot {
        drone_entity,
        drone_pid,
        weapon_pivots,
        hp_bar_fill,
        hp_bar_width,
        shield_root,
    });

    root_ent
}

#[allow(clippy::too_many_arguments)]
fn spawn_weapon_mount_and_arc_hierarchy(
    commands: &mut Commands,
    ship_root: Entity,
    ship_entity: Entity,
    sub_entity: Entity,
    sub_pid: PersistentId,
    local_pos: Vec2,
    hp: &HardpointMount,
    mount_kind: MountKind,
    weapon_role: WeaponRole,
    damage_profile: DamageProfile,
    effective_arc_deg: f32,
    range: f32,
    initial_angle_deg: f32,
    ship_assets: &ShipRenderAssets,
    combat_assets: &CombatRenderAssets,
) -> Entity {
    let spec = weapon_mount_visual_spec(mount_kind, weapon_role, damage_profile);
    let accent_mat = match damage_profile {
        DamageProfile::Kinetic => combat_assets.weapon_capacitor_mat.clone(),
        DamageProfile::Thermal => combat_assets.weapon_thermal_accent_mat.clone(),
    };
    let cone_len = range.clamp(140.0, 680.0);

    let mut barrel_pivot = Entity::PLACEHOLDER;
    let mut recoil_body = Entity::PLACEHOLDER;
    let mut capacitor_accent = Entity::PLACEHOLDER;
    let mut arc_cone_root = Entity::PLACEHOLDER;
    let mut aim_line_pivot = Entity::PLACEHOLDER;
    let mut aim_line_bar = Entity::PLACEHOLDER;

    let root_ent = commands
        .spawn((
            ChildOf(ship_root),
            Transform::from_xyz(local_pos.x, local_pos.y, Z_WEAPON_MOUNT),
            Visibility::Inherited,
        ))
        .with_children(|mount| {
            // 1. Exterior Fixed Cannon vs Swivel Turret barrel assembly.
            let initial_rot = match mount_kind {
                MountKind::Fixed => Quat::from_rotation_z(hp.mount_facing_deg.to_radians()),
                MountKind::Turret => Quat::from_rotation_z(initial_angle_deg.to_radians()),
            };

            barrel_pivot = mount
                .spawn((
                    WeaponBarrelPivot,
                    Transform::from_xyz(0.0, 0.0, 0.05).with_rotation(initial_rot),
                    Visibility::Inherited,
                ))
                .with_children(|pivot| {
                    recoil_body = pivot
                        .spawn((
                            WeaponRecoilBody,
                            Transform::from_xyz(0.0, 0.0, 0.0),
                            Visibility::Inherited,
                        ))
                        .with_children(|body| {
                            match spec.silhouette {
                                WeaponMountSilhouette::FixedRailCannon => {
                                    // Hull-integrated elongated fixed cannon rails + capacitor feed.
                                    body.spawn((
                                        Mesh2d(ship_assets.unit_square.clone()),
                                        MeshMaterial2d(combat_assets.weapon_chassis_mat.clone()),
                                        Transform::from_xyz(4.0, 0.0, 0.0)
                                            .with_scale(Vec3::new(26.0, 14.0, 1.0)),
                                    ));
                                    for side_y in [-5.5_f32, 5.5_f32] {
                                        body.spawn((
                                            Mesh2d(ship_assets.unit_square.clone()),
                                            MeshMaterial2d(combat_assets.weapon_barrel_mat.clone()),
                                            Transform::from_xyz(17.0, side_y, 0.02)
                                                .with_scale(Vec3::new(26.0, 3.2, 1.0)),
                                        ));
                                    }
                                    body.spawn((
                                        Mesh2d(ship_assets.unit_square.clone()),
                                        MeshMaterial2d(combat_assets.weapon_barrel_mat.clone()),
                                        Transform::from_xyz(20.0, 0.0, 0.03)
                                            .with_scale(Vec3::new(24.0, 4.4, 1.0)),
                                    ));
                                    capacitor_accent = body
                                        .spawn((
                                            WeaponCapacitorAccent,
                                            Mesh2d(ship_assets.unit_square.clone()),
                                            MeshMaterial2d(accent_mat.clone()),
                                            Transform::from_xyz(2.0, 0.0, 0.04)
                                                .with_scale(Vec3::new(14.0, 5.2, 1.0)),
                                        ))
                                        .id();
                                }
                                WeaponMountSilhouette::TurretPointDefenseRotary => {
                                    // Compact circular turret ring + 3-barrel rotary cluster.
                                    body.spawn((
                                        Mesh2d(ship_assets.circle.clone()),
                                        MeshMaterial2d(combat_assets.weapon_chassis_mat.clone()),
                                        Transform::from_xyz(0.0, 0.0, 0.0)
                                            .with_scale(Vec3::splat(20.0)),
                                    ));
                                    capacitor_accent = body
                                        .spawn((
                                            WeaponCapacitorAccent,
                                            Mesh2d(ship_assets.annulus.clone()),
                                            MeshMaterial2d(accent_mat.clone()),
                                            Transform::from_xyz(0.0, 0.0, 0.02)
                                                .with_scale(Vec3::splat(22.0)),
                                        ))
                                        .id();
                                    for bar_y in [-3.4_f32, 0.0, 3.4_f32] {
                                        body.spawn((
                                            Mesh2d(ship_assets.unit_square.clone()),
                                            MeshMaterial2d(combat_assets.weapon_barrel_mat.clone()),
                                            Transform::from_xyz(12.0, bar_y, 0.03)
                                                .with_scale(Vec3::new(18.0, 1.9, 1.0)),
                                        ));
                                    }
                                    body.spawn((
                                        Mesh2d(ship_assets.unit_square.clone()),
                                        MeshMaterial2d(combat_assets.weapon_chassis_mat.clone()),
                                        Transform::from_xyz(16.0, 0.0, 0.04)
                                            .with_scale(Vec3::new(3.5, 9.5, 1.0)),
                                    ));
                                }
                                WeaponMountSilhouette::TurretAntiSmallTwin => {
                                    // Octagonal turret ring + twin rapid-fire barrels.
                                    body.spawn((
                                        Mesh2d(ship_assets.octagon.clone()),
                                        MeshMaterial2d(combat_assets.weapon_chassis_mat.clone()),
                                        Transform::from_xyz(0.0, 0.0, 0.0)
                                            .with_scale(Vec3::splat(23.0)),
                                    ));
                                    capacitor_accent = body
                                        .spawn((
                                            WeaponCapacitorAccent,
                                            Mesh2d(ship_assets.annulus.clone()),
                                            MeshMaterial2d(accent_mat.clone()),
                                            Transform::from_xyz(0.0, 0.0, 0.02)
                                                .with_scale(Vec3::splat(24.0)),
                                        ))
                                        .id();
                                    for bar_y in [-3.5_f32, 3.5_f32] {
                                        body.spawn((
                                            Mesh2d(ship_assets.unit_square.clone()),
                                            MeshMaterial2d(combat_assets.weapon_barrel_mat.clone()),
                                            Transform::from_xyz(14.0, bar_y, 0.03)
                                                .with_scale(Vec3::new(22.0, 2.8, 1.0)),
                                        ));
                                    }
                                }
                                WeaponMountSilhouette::TurretAntiLargeHeavy => {
                                    // Heavy-bore armored octagonal turret housing + wide heavy barrel.
                                    body.spawn((
                                        Mesh2d(ship_assets.octagon.clone()),
                                        MeshMaterial2d(combat_assets.weapon_chassis_mat.clone()),
                                        Transform::from_xyz(0.0, 0.0, 0.0)
                                            .with_scale(Vec3::splat(28.0)),
                                    ));
                                    capacitor_accent = body
                                        .spawn((
                                            WeaponCapacitorAccent,
                                            Mesh2d(ship_assets.hexagon.clone()),
                                            MeshMaterial2d(accent_mat.clone()),
                                            Transform::from_xyz(-2.0, 0.0, 0.02)
                                                .with_scale(Vec3::splat(16.0)),
                                        ))
                                        .id();
                                    body.spawn((
                                        Mesh2d(ship_assets.unit_square.clone()),
                                        MeshMaterial2d(combat_assets.weapon_barrel_mat.clone()),
                                        Transform::from_xyz(16.0, 0.0, 0.03)
                                            .with_scale(Vec3::new(26.0, 6.2, 1.0)),
                                    ));
                                }
                                WeaponMountSilhouette::TurretAllPurposeMedium => {
                                    // Balanced medium gimbal turret ring + stepped barrel.
                                    body.spawn((
                                        Mesh2d(ship_assets.octagon.clone()),
                                        MeshMaterial2d(combat_assets.weapon_chassis_mat.clone()),
                                        Transform::from_xyz(0.0, 0.0, 0.0)
                                            .with_scale(Vec3::splat(24.0)),
                                    ));
                                    capacitor_accent = body
                                        .spawn((
                                            WeaponCapacitorAccent,
                                            Mesh2d(ship_assets.annulus.clone()),
                                            MeshMaterial2d(accent_mat.clone()),
                                            Transform::from_xyz(0.0, 0.0, 0.02)
                                                .with_scale(Vec3::splat(25.0)),
                                        ))
                                        .id();
                                    body.spawn((
                                        Mesh2d(ship_assets.unit_square.clone()),
                                        MeshMaterial2d(combat_assets.weapon_barrel_mat.clone()),
                                        Transform::from_xyz(14.5, 0.0, 0.03)
                                            .with_scale(Vec3::new(23.0, 4.4, 1.0)),
                                    ));
                                }
                            }
                        })
                        .id();
                })
                .id();

            // 2. World-space firing-arc cone (or Fixed centerline reticle) + live barrel aim-line.
            arc_cone_root = mount
                .spawn((
                    WeaponFiringArcRoot,
                    Transform::from_xyz(0.0, 0.0, Z_FIRING_ARC - Z_WEAPON_MOUNT),
                    Visibility::Hidden,
                ))
                .with_children(|cone| {
                    let half_arc = effective_arc_deg.clamp(0.0, 360.0) * 0.5;
                    let facing = hp.mount_facing_deg;
                    if mount_kind == MountKind::Fixed {
                        // Crisp narrow centerline reticle + small alignment ticks.
                        let facing_rad = facing.to_radians();
                        let (sin_f, cos_f) = facing_rad.sin_cos();
                        cone.spawn((
                            Mesh2d(ship_assets.unit_square.clone()),
                            MeshMaterial2d(combat_assets.cone_ray_mat.clone()),
                            Transform::from_xyz(
                                cos_f * cone_len * 0.5,
                                sin_f * cone_len * 0.5,
                                0.0,
                            )
                            .with_rotation(Quat::from_rotation_z(facing_rad))
                            .with_scale(Vec3::new(cone_len, 2.2, 1.0)),
                        ));
                        // Crossbar ticks near tip to make ship-turning alignment unmistakable.
                        cone.spawn((
                            Mesh2d(ship_assets.unit_square.clone()),
                            MeshMaterial2d(combat_assets.cone_arc_mat.clone()),
                            Transform::from_xyz(cos_f * cone_len, sin_f * cone_len, 0.02)
                                .with_rotation(Quat::from_rotation_z(facing_rad + PI * 0.5))
                                .with_scale(Vec3::new(26.0, 2.5, 1.0)),
                        ));
                    } else if half_arc >= 179.9 {
                        // 360-degree full swivel ring.
                        let segs = 24_usize;
                        for i in 0..segs {
                            let a0 = (i as f32) * (2.0 * PI / (segs as f32));
                            let a1 = ((i as f32) + 0.72) * (2.0 * PI / (segs as f32));
                            let amid = (a0 + a1) * 0.5;
                            let chord = 2.0 * cone_len * ((a1 - a0) * 0.5).sin();
                            cone.spawn((
                                Mesh2d(ship_assets.unit_square.clone()),
                                MeshMaterial2d(combat_assets.cone_arc_mat.clone()),
                                Transform::from_xyz(
                                    amid.cos() * cone_len,
                                    amid.sin() * cone_len,
                                    0.0,
                                )
                                .with_rotation(Quat::from_rotation_z(amid + PI * 0.5))
                                .with_scale(Vec3::new(
                                    chord.max(4.0),
                                    2.2,
                                    1.0,
                                )),
                            ));
                        }
                    } else {
                        // Sector boundary rays at facing ± effective_arc/2.
                        for boundary_deg in [facing - half_arc, facing + half_arc] {
                            let rad = boundary_deg.to_radians();
                            let (sin_b, cos_b) = rad.sin_cos();
                            cone.spawn((
                                Mesh2d(ship_assets.unit_square.clone()),
                                MeshMaterial2d(combat_assets.cone_ray_mat.clone()),
                                Transform::from_xyz(
                                    cos_b * cone_len * 0.5,
                                    sin_b * cone_len * 0.5,
                                    0.0,
                                )
                                .with_rotation(Quat::from_rotation_z(rad))
                                .with_scale(Vec3::new(cone_len, 2.2, 1.0)),
                            ));
                        }
                        // Curved outer arc chord segments.
                        let segs = ((effective_arc_deg / 15.0).ceil() as usize).clamp(4, 24);
                        let start_rad = (facing - half_arc).to_radians();
                        let total_rad = effective_arc_deg.to_radians();
                        for i in 0..segs {
                            let a0 = start_rad + (i as f32) * (total_rad / (segs as f32));
                            let a1 = start_rad + ((i as f32) + 0.80) * (total_rad / (segs as f32));
                            let amid = (a0 + a1) * 0.5;
                            let chord = 2.0 * cone_len * ((a1 - a0) * 0.5).sin();
                            cone.spawn((
                                Mesh2d(ship_assets.unit_square.clone()),
                                MeshMaterial2d(combat_assets.cone_arc_mat.clone()),
                                Transform::from_xyz(
                                    amid.cos() * cone_len,
                                    amid.sin() * cone_len,
                                    0.01,
                                )
                                .with_rotation(Quat::from_rotation_z(amid + PI * 0.5))
                                .with_scale(Vec3::new(
                                    chord.max(4.0),
                                    2.5,
                                    1.0,
                                )),
                            ));
                        }
                    }

                    // Live barrel aim-line tracking `current_turret_angle_deg`.
                    aim_line_pivot = cone
                        .spawn((
                            WeaponAimLinePivot,
                            Transform::from_xyz(0.0, 0.0, 0.04).with_rotation(
                                Quat::from_rotation_z(initial_angle_deg.to_radians()),
                            ),
                            Visibility::Inherited,
                        ))
                        .with_children(|aim| {
                            let aim_len = cone_len * 0.92;
                            aim_line_bar = aim
                                .spawn((
                                    WeaponAimLineBar,
                                    Mesh2d(ship_assets.unit_square.clone()),
                                    MeshMaterial2d(combat_assets.cone_aim_mat.clone()),
                                    Transform::from_xyz(aim_len * 0.5, 0.0, 0.0)
                                        .with_scale(Vec3::new(aim_len, 2.8, 1.0)),
                                ))
                                .id();
                        })
                        .id();
                })
                .id();
        })
        .id();

    commands.entity(root_ent).insert(WeaponMountVisualRoot {
        submodule_entity: sub_entity,
        submodule_id: sub_pid,
        ship_entity,
        mount_kind,
        mount_facing_deg: hp.mount_facing_deg,
        damage_profile,
        barrel_pivot,
        recoil_body,
        capacitor_accent,
        arc_cone_root,
        aim_line_pivot,
        aim_line_bar,
    });

    root_ent
}

fn tile_matches_weapon_submodule(
    tile_target: Option<crate::ui::tile_picker::TileTarget>,
    ship_entity: Entity,
    hp: &HardpointMount,
    sub: &Submodule,
) -> bool {
    let Some(t) = tile_target else {
        return false;
    };
    if t.ship_entity != ship_entity {
        return false;
    }
    if t.pos == hp.grid_pos {
        return true;
    }
    t.pos.x() >= sub.grid_pos.x()
        && t.pos.x() < sub.grid_pos.x().saturating_add(sub.footprint.width)
        && t.pos.y() >= sub.grid_pos.y()
        && t.pos.y() < sub.grid_pos.y().saturating_add(sub.footprint.height)
}

type WeaponBarrelPivotQuery<'w, 's> = Query<
    'w,
    's,
    &'static mut Transform,
    (
        With<WeaponBarrelPivot>,
        Without<WeaponRecoilBody>,
        Without<WeaponAimLinePivot>,
    ),
>;

type WeaponRecoilBodyQuery<'w, 's> = Query<
    'w,
    's,
    &'static mut Transform,
    (
        With<WeaponRecoilBody>,
        Without<WeaponBarrelPivot>,
        Without<WeaponAimLinePivot>,
    ),
>;

type WeaponAimLinePivotQuery<'w, 's> = Query<
    'w,
    's,
    &'static mut Transform,
    (
        With<WeaponAimLinePivot>,
        Without<WeaponBarrelPivot>,
        Without<WeaponRecoilBody>,
    ),
>;

/// Bundled transform/material/visibility queries for `sync_ship_weapon_mounts_system`.
#[derive(SystemParam)]
pub struct WeaponMountRenderQueries<'w, 's> {
    pub mount_roots: Query<'w, 's, &'static WeaponMountVisualRoot>,
    pub pivot_transforms: WeaponBarrelPivotQuery<'w, 's>,
    pub recoil_transforms: WeaponRecoilBodyQuery<'w, 's>,
    pub aim_transforms: WeaponAimLinePivotQuery<'w, 's>,
    pub materials: Query<'w, 's, &'static mut MeshMaterial2d<ColorMaterial>>,
    pub visibilities: Query<'w, 's, &'static mut Visibility>,
}

/// Spawns and updates exterior Fixed Cannon vs. rotating Swivel Turret weapon assemblies
/// and world-space firing-arc cones on hover, selection, or active Bezier route planning.
#[allow(clippy::too_many_arguments)]
pub fn sync_ship_weapon_mounts_system(
    mut commands: Commands,
    entities: &Entities,
    ship_assets: Res<ShipRenderAssets>,
    combat_assets: Res<CombatRenderAssets>,
    catalog: Option<Res<DataRegistry>>,
    ship_registry: Res<RenderedShipRegistry>,
    mut combat_registry: ResMut<RenderedCombatRegistry>,
    selected_tile: Res<SelectedTileState>,
    planner_state: Option<Res<FlightPlannerState>>,
    rig: Option<Res<CameraRig>>,
    combat_ui: Res<WeaponCombatUiState>,
    ships: Query<(Entity, &PersistentId, &ShipHull, &ShipInteriorGrid)>,
    submodules: Query<(Entity, &PersistentId, &Submodule, &WeaponHardpointState)>,
    mut wq: WeaponMountRenderQueries,
    mut removed_submodules: RemovedComponents<Submodule>,
) {
    for removed in removed_submodules.read() {
        if let Some(vis) = combat_registry.ship_weapon_mounts.remove(&removed)
            && entities.contains(vis)
        {
            commands.entity(vis).despawn();
        }
    }

    let mut ships_by_pid: HashMap<PersistentId, (Entity, &ShipHull, &ShipInteriorGrid)> =
        HashMap::new();
    for (ent, pid, hull, grid) in &ships {
        ships_by_pid.insert(*pid, (ent, hull, grid));
    }

    let dragging_bezier = planner_state.as_deref().is_some_and(|p| {
        p.active_drag.is_some() || p.pen_drag.is_some_and(|d| d.exceeded_deadzone)
    }) || rig
        .as_deref()
        .is_some_and(|r| r.right_drag_exceeded_deadzone);

    for (sub_entity, sub_pid, sub, w_state) in &submodules {
        if sub.category != SubmoduleCategory::Weapon {
            continue;
        }
        let Some(&(ship_entity, hull, grid)) = ships_by_pid.get(&sub.ship_id) else {
            continue;
        };
        let Some(&ship_vis_root) = ship_registry.ships.get(&ship_entity) else {
            continue;
        };
        let Some(hp) = sub
            .hardpoint_id
            .as_deref()
            .and_then(|id| hull.hardpoints.iter().find(|h| h.id == id))
        else {
            continue;
        };
        let Some(w_spec) = catalog
            .as_deref()
            .and_then(|r| r.submodule(&sub.def_id))
            .and_then(|d| d.weapon_spec.as_ref())
        else {
            continue;
        };

        let mount_vis_ent =
            if let Some(&existing) = combat_registry.ship_weapon_mounts.get(&sub_entity) {
                if entities.contains(existing) {
                    existing
                } else {
                    combat_registry.ship_weapon_mounts.remove(&sub_entity);
                    continue;
                }
            } else {
                let local_pos = grid_to_local_center(
                    hp.grid_pos.x(),
                    hp.grid_pos.y(),
                    grid.width,
                    grid.height,
                    TILE_SIZE,
                );
                let eff_arc = effective_weapon_swivel_arc_deg(hp, w_spec);
                let created = spawn_weapon_mount_and_arc_hierarchy(
                    &mut commands,
                    ship_vis_root,
                    ship_entity,
                    sub_entity,
                    *sub_pid,
                    local_pos,
                    hp,
                    w_spec.mount_kind,
                    w_spec.weapon_role,
                    w_spec.damage_profile,
                    eff_arc,
                    w_spec.range,
                    w_state.current_turret_angle_deg,
                    &ship_assets,
                    &combat_assets,
                );
                combat_registry
                    .ship_weapon_mounts
                    .insert(sub_entity, created);
                created
            };

        let Ok(m_root) = wq.mount_roots.get(mount_vis_ent) else {
            continue;
        };

        let angle_deg = match m_root.mount_kind {
            MountKind::Fixed => m_root.mount_facing_deg,
            MountKind::Turret => w_state.current_turret_angle_deg,
        };
        if let Ok(mut p_tf) = wq.pivot_transforms.get_mut(m_root.barrel_pivot) {
            p_tf.rotation = Quat::from_rotation_z(angle_deg.to_radians());
        }

        let recoil_frac = if w_spec.cooldown_secs > 0.0 {
            (w_state.cooldown_remaining / w_spec.cooldown_secs).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if let Ok(mut r_tf) = wq.recoil_transforms.get_mut(m_root.recoil_body) {
            r_tf.translation.x = -recoil_frac * 4.5;
        }

        if let Ok(mut cap_mat) = wq.materials.get_mut(m_root.capacitor_accent) {
            cap_mat.0 = if sub.thermal.overheated
                || w_state.status_flags.contains(WeaponStatusFlags::OVERHEATED)
            {
                combat_assets.weapon_overheat_mat.clone()
            } else if w_state.status_flags.contains(WeaponStatusFlags::NO_POWER) || !sub.active {
                combat_assets.weapon_unpowered_mat.clone()
            } else {
                match m_root.damage_profile {
                    DamageProfile::Kinetic => combat_assets.weapon_capacitor_mat.clone(),
                    DamageProfile::Thermal => combat_assets.weapon_thermal_accent_mat.clone(),
                }
            };
        }

        let show_arc = dragging_bezier
            || combat_ui.hovered_weapon == Some(*sub_pid)
            || combat_ui.selected_weapon == Some(*sub_pid)
            || tile_matches_weapon_submodule(selected_tile.hovered, ship_entity, hp, sub)
            || tile_matches_weapon_submodule(selected_tile.selected, ship_entity, hp, sub);

        if let Ok(mut vis) = wq.visibilities.get_mut(m_root.arc_cone_root) {
            *vis = if show_arc {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }

        if show_arc {
            if let Ok(mut a_tf) = wq.aim_transforms.get_mut(m_root.aim_line_pivot) {
                a_tf.rotation =
                    Quat::from_rotation_z(w_state.current_turret_angle_deg.to_radians());
            }
            if let Ok(mut bar_mat) = wq.materials.get_mut(m_root.aim_line_bar) {
                bar_mat.0 = if w_state.status_flags.contains(WeaponStatusFlags::OUT_OF_ARC) {
                    combat_assets.cone_out_of_arc_mat.clone()
                } else {
                    combat_assets.cone_aim_mat.clone()
                };
            }
        }
    }
}

/// Spawns and updates Kinetic tracer slugs + spall sparks vs. Thermal plasma bolts + thermal flares.
#[allow(clippy::too_many_arguments)]
pub fn sync_projectile_visuals_system(
    mut commands: Commands,
    entities: &Entities,
    ship_assets: Res<ShipRenderAssets>,
    combat_assets: Res<CombatRenderAssets>,
    mut combat_registry: ResMut<RenderedCombatRegistry>,
    projectiles: Query<(Entity, &Projectile)>,
    mut proj_roots: Query<&mut Transform, With<ProjectileVisualRoot>>,
    mut removed_projectiles: RemovedComponents<Projectile>,
) {
    for removed in removed_projectiles.read() {
        if let Some(vis) = combat_registry.projectiles.remove(&removed)
            && entities.contains(vis)
        {
            commands.entity(vis).despawn();
        }
    }

    for (proj_ent, proj) in &projectiles {
        let angle = proj.vy.atan2(proj.vx);
        let tf = Transform::from_xyz(proj.x as f32, proj.y as f32, Z_PROJECTILE)
            .with_rotation(Quat::from_rotation_z(angle));

        let vis_ent = if let Some(&existing) = combat_registry.projectiles.get(&proj_ent) {
            if entities.contains(existing) {
                existing
            } else {
                combat_registry.projectiles.remove(&proj_ent);
                continue;
            }
        } else {
            let spec = projectile_visual_spec(proj);
            let created = commands
                .spawn((
                    ProjectileVisualRoot {
                        projectile_entity: proj_ent,
                    },
                    tf,
                    Visibility::default(),
                ))
                .with_children(|parent| match spec.silhouette {
                    ProjectileSilhouette::KineticTracer => {
                        // Crisp metallic tracer slug + trailing streak + angled spall sparks.
                        parent.spawn((
                            Mesh2d(ship_assets.unit_square.clone()),
                            MeshMaterial2d(combat_assets.kinetic_trail_mat.clone()),
                            Transform::from_xyz(-10.0, 0.0, 0.0)
                                .with_scale(Vec3::new(22.0, 2.6, 1.0)),
                        ));
                        parent.spawn((
                            Mesh2d(ship_assets.unit_square.clone()),
                            MeshMaterial2d(combat_assets.kinetic_core_mat.clone()),
                            Transform::from_xyz(2.0, 0.0, 0.02)
                                .with_scale(Vec3::new(10.0, 3.6, 1.0)),
                        ));
                        for (sx, sy) in [(-4.0_f32, 3.2_f32), (-8.0, -3.2)] {
                            parent.spawn((
                                Mesh2d(ship_assets.rhombus.clone()),
                                MeshMaterial2d(combat_assets.kinetic_spark_mat.clone()),
                                Transform::from_xyz(sx, sy, 0.03)
                                    .with_scale(Vec3::new(4.2, 2.8, 1.0)),
                            ));
                        }
                    }
                    ProjectileSilhouette::ThermalPlasmaBolt => {
                        // Luminous plasma bolt + beam aura + cross thermal flare.
                        parent.spawn((
                            Mesh2d(ship_assets.unit_square.clone()),
                            MeshMaterial2d(combat_assets.thermal_beam_mat.clone()),
                            Transform::from_xyz(-6.0, 0.0, 0.0)
                                .with_scale(Vec3::new(26.0, 7.2, 1.0)),
                        ));
                        parent.spawn((
                            Mesh2d(ship_assets.circle.clone()),
                            MeshMaterial2d(combat_assets.thermal_flare_mat.clone()),
                            Transform::from_xyz(2.0, 0.0, 0.02).with_scale(Vec3::splat(13.0)),
                        ));
                        parent.spawn((
                            Mesh2d(ship_assets.rhombus.clone()),
                            MeshMaterial2d(combat_assets.thermal_core_mat.clone()),
                            Transform::from_xyz(2.0, 0.0, 0.04)
                                .with_scale(Vec3::new(12.0, 6.0, 1.0)),
                        ));
                    }
                    ProjectileSilhouette::GuidedOrdnance => {
                        parent.spawn((
                            Mesh2d(ship_assets.octagon.clone()),
                            MeshMaterial2d(combat_assets.ordnance_body_mat.clone()),
                            Transform::from_xyz(0.0, 0.0, 0.02).with_scale(Vec3::splat(11.0)),
                        ));
                        parent.spawn((
                            Mesh2d(ship_assets.triangle_right.clone()),
                            MeshMaterial2d(combat_assets.reticle_select_mat.clone()),
                            Transform::from_xyz(6.0, 0.0, 0.04).with_scale(Vec3::splat(8.0)),
                        ));
                    }
                })
                .id();
            combat_registry.projectiles.insert(proj_ent, created);
            created
        };

        if let Ok(mut root_tf) = proj_roots.get_mut(vis_ent) {
            *root_tf = tf;
        }
    }
}

fn spawn_corner_bracket_reticle(
    commands: &mut Commands,
    quad: Handle<Mesh>,
    mat: Handle<ColorMaterial>,
    z: f32,
    with_label: bool,
) -> (Entity, Vec<Entity>, Option<Entity>) {
    let mut brackets = Vec::with_capacity(8);
    let mut label = None;

    let root = commands
        .spawn((Transform::from_xyz(0.0, 0.0, z), Visibility::Hidden))
        .with_children(|parent| {
            for _ in 0..8 {
                brackets.push(
                    parent
                        .spawn((
                            Mesh2d(quad.clone()),
                            MeshMaterial2d(mat.clone()),
                            Transform::default(),
                        ))
                        .id(),
                );
            }
            if with_label {
                label = Some(
                    parent
                        .spawn((
                            Text2d::new(""),
                            TextFont {
                                font_size: FontSize::Px(11.0),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(combat_palette::RETICLE_SELECT),
                            Transform::from_xyz(0.0, -48.0, 0.05),
                        ))
                        .id(),
                );
            }
        })
        .id();

    (root, brackets, label)
}

fn position_corner_brackets(
    brackets: &[Entity],
    half_extent: f32,
    transforms: &mut Query<
        &mut Transform,
        (Without<TargetSelectionReticle>, Without<TargetHoverReticle>),
    >,
) {
    let arm_len = (half_extent * 0.42).clamp(10.0, 24.0);
    let thick = 3.0_f32;
    let corners = [(-1.0_f32, 1.0_f32), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)];
    for (idx, (sx, sy)) in corners.into_iter().enumerate() {
        let h_ent = brackets.get(idx * 2).copied();
        let v_ent = brackets.get(idx * 2 + 1).copied();
        if let Some(e) = h_ent
            && let Ok(mut tf) = transforms.get_mut(e)
        {
            tf.translation = Vec3::new(sx * (half_extent - arm_len * 0.5), sy * half_extent, 0.0);
            tf.scale = Vec3::new(arm_len, thick, 1.0);
        }
        if let Some(e) = v_ent
            && let Ok(mut tf) = transforms.get_mut(e)
        {
            tf.translation = Vec3::new(sx * half_extent, sy * (half_extent - arm_len * 0.5), 0.0);
            tf.scale = Vec3::new(thick, arm_len, 1.0);
        }
    }
}

/// Spawns and updates high-contrast corner-bracket targeting reticles with range & bearing readout.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_target_reticle_system(
    mut commands: Commands,
    ship_assets: Res<ShipRenderAssets>,
    combat_assets: Res<CombatRenderAssets>,
    combat_ui: Res<WeaponCombatUiState>,
    ships: Query<(&SpaceTransform, &CombatTargetState), With<ShipHull>>,
    drones: Query<(Entity, &PersistentId, &TargetDrone, &SpaceTransform)>,
    mut select_reticles: Query<
        (
            Entity,
            &TargetSelectionReticle,
            &mut Transform,
            &mut Visibility,
        ),
        Without<TargetHoverReticle>,
    >,
    mut hover_reticles: Query<
        (Entity, &TargetHoverReticle, &mut Transform, &mut Visibility),
        Without<TargetSelectionReticle>,
    >,
    mut child_transforms: Query<
        &mut Transform,
        (Without<TargetSelectionReticle>, Without<TargetHoverReticle>),
    >,
    mut text2d_query: Query<&mut Text2d>,
) {
    if select_reticles.is_empty() {
        let (root, brackets, label) = spawn_corner_bracket_reticle(
            &mut commands,
            ship_assets.unit_square.clone(),
            combat_assets.reticle_select_mat.clone(),
            Z_TARGET_RETICLE,
            true,
        );
        commands.entity(root).insert(TargetSelectionReticle {
            brackets,
            label: label.unwrap_or(Entity::PLACEHOLDER),
        });
    }
    if hover_reticles.is_empty() {
        let (root, brackets, _) = spawn_corner_bracket_reticle(
            &mut commands,
            ship_assets.unit_square.clone(),
            combat_assets.reticle_hover_mat.clone(),
            Z_TARGET_RETICLE - 0.05,
            false,
        );
        commands
            .entity(root)
            .insert(TargetHoverReticle { brackets });
    }

    let active_ship = ships.iter().next();
    let selected_info = active_ship.and_then(|(ship_tf, tgt_state)| {
        let tgt_pid = tgt_state.selected_target?;
        drones
            .iter()
            .find(|(_, pid, d, _)| **pid == tgt_pid && d.hull_hp > 0.0)
            .map(|(_, _, d, d_tf)| (ship_tf, d, d_tf))
    });

    for (_, reticle, mut tf, mut vis) in &mut select_reticles {
        if let Some((ship_tf, drone, d_tf)) = selected_info {
            let extent = drone.radius.max(20.0) + 14.0;
            tf.translation = Vec3::new(d_tf.x as f32, d_tf.y as f32, Z_TARGET_RETICLE);
            *vis = Visibility::Visible;
            position_corner_brackets(&reticle.brackets, extent, &mut child_transforms);

            let (range, bearing) = compute_target_range_and_bearing_deg(ship_tf, [d_tf.x, d_tf.y]);
            if let Ok(mut lbl_tf) = child_transforms.get_mut(reticle.label) {
                lbl_tf.translation.y = -(extent + 14.0);
            }
            if let Ok(mut text) = text2d_query.get_mut(reticle.label) {
                text.0 = format!("[TGT] {range:.0}u | {bearing:+.0}°");
            }
        } else {
            *vis = Visibility::Hidden;
        }
    }

    let hovered_info = combat_ui
        .hovered_drone
        .and_then(|(ent, _)| drones.get(ent).ok())
        .filter(|(_, _, d, _)| d.hull_hp > 0.0);

    for (_, reticle, mut tf, mut vis) in &mut hover_reticles {
        if let Some((_, _, drone, d_tf)) = hovered_info {
            let extent = drone.radius.max(20.0) + 10.0;
            tf.translation = Vec3::new(d_tf.x as f32, d_tf.y as f32, Z_TARGET_RETICLE - 0.05);
            *vis = Visibility::Visible;
            position_corner_brackets(&reticle.brackets, extent, &mut child_transforms);
        } else {
            *vis = Visibility::Hidden;
        }
    }
}

/// Spawns the bottom-center RTwP Weapons & Shields Tactical Strip on `Startup`.
pub fn spawn_tactical_combat_hud_system(
    mut commands: Commands,
    existing: Query<(), With<TacticalCombatHudRoot>>,
) {
    if !existing.is_empty() {
        return;
    }

    commands
        .spawn(Node {
            position_type: PositionType::Absolute,
            bottom: Val::Px(12.0),
            left: Val::Px(376.0),
            right: Val::Px(316.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::FlexEnd,
            ..default()
        })
        .with_children(|wrapper| {
            wrapper
                .spawn((
                    TacticalCombatHudRoot,
                    HudInputBlocker,
                    Hovered::default(),
                    FocusPolicy::Block,
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(5.0),
                        padding: UiRect::axes(Val::Px(10.0), Val::Px(7.0)),
                        border: UiRect::all(Val::Px(2.0)),
                        border_radius: BorderRadius::all(Val::Px(6.0)),
                        max_width: Val::Px(580.0),
                        ..default()
                    },
                    BackgroundColor(hud_palette::PANEL_BG),
                    BorderColor::all(hud_palette::PANEL_BORDER),
                ))
                .with_children(|panel| {
                    // Row 1: 4-Arc Shields, Active Target & Hull, Co-Pilot FireControl Pill.
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            flex_wrap: FlexWrap::Wrap,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(8.0),
                            row_gap: Val::Px(4.0),
                            ..default()
                        })
                        .with_children(|top_row| {
                            // 4-Arc Shield Mini-Bars
                            top_row
                                .spawn(Node {
                                    flex_direction: FlexDirection::Row,
                                    column_gap: Val::Px(4.0),
                                    align_items: AlignItems::Center,
                                    ..default()
                                })
                                .with_children(|shd_row| {
                                    for (kind, short_lbl) in [
                                        (ShieldArcKind::Fore, "FORE"),
                                        (ShieldArcKind::Port, "PORT"),
                                        (ShieldArcKind::Starboard, "STBD"),
                                        (ShieldArcKind::Aft, "AFT"),
                                    ] {
                                        shd_row
                                            .spawn((
                                                Node {
                                                    flex_direction: FlexDirection::Column,
                                                    row_gap: Val::Px(2.0),
                                                    padding: UiRect::axes(
                                                        Val::Px(5.0),
                                                        Val::Px(2.0),
                                                    ),
                                                    border: UiRect::all(Val::Px(1.0)),
                                                    border_radius: BorderRadius::all(Val::Px(3.0)),
                                                    min_width: Val::Px(54.0),
                                                    ..default()
                                                },
                                                BackgroundColor(Color::srgba(
                                                    0.06, 0.09, 0.13, 0.95,
                                                )),
                                                BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                                            ))
                                            .with_children(|cell| {
                                                cell.spawn((
                                                    ShieldHudBarText { kind },
                                                    Text::new(format_tactical_shield_bar(
                                                        short_lbl, 100.0, 100.0,
                                                    )),
                                                    TextFont {
                                                        font_size: FontSize::Px(10.0),
                                                        weight: FontWeight::BOLD,
                                                        ..default()
                                                    },
                                                    TextColor(hud_palette::TEXT_PRIMARY),
                                                ));
                                                cell.spawn((
                                                    Node {
                                                        width: Val::Percent(100.0),
                                                        height: Val::Px(4.0),
                                                        ..default()
                                                    },
                                                    BackgroundColor(Color::srgb(0.04, 0.05, 0.08)),
                                                ))
                                                .with_children(|track| {
                                                    track.spawn((
                                                        ShieldHudBarFill { kind },
                                                        Node {
                                                            width: Val::Percent(100.0),
                                                            height: Val::Percent(100.0),
                                                            ..default()
                                                        },
                                                        BackgroundColor(
                                                            combat_palette::SHIELD_HEALTHY,
                                                        ),
                                                    ));
                                                });
                                            });
                                    }
                                });

                            // Co-Pilot FireControl pill
                            top_row
                                .spawn((
                                    CoPilotStatusHudPill,
                                    Node {
                                        padding: UiRect::axes(Val::Px(6.0), Val::Px(3.0)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        border_radius: BorderRadius::all(Val::Px(4.0)),
                                        ..default()
                                    },
                                    BackgroundColor(hud_palette::BTN_IDLE_BG),
                                    BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                                ))
                                .with_children(|pill| {
                                    pill.spawn((
                                        CoPilotStatusHudText,
                                        Text::new("CO-PILOT (FC): [!] UNMANNED"),
                                        TextFont {
                                            font_size: FontSize::Px(10.5),
                                            weight: FontWeight::BOLD,
                                            ..default()
                                        },
                                        TextColor(hud_palette::TEXT_PRIMARY),
                                    ));
                                });

                            // Active target + Clear button
                            top_row.spawn((
                                CombatTargetHudText,
                                Text::new("HULL 100% | TGT: NONE"),
                                TextFont {
                                    font_size: FontSize::Px(11.0),
                                    weight: FontWeight::MEDIUM,
                                    ..default()
                                },
                                TextColor(hud_palette::TEXT_PRIMARY),
                            ));

                            top_row
                                .spawn((
                                    Button,
                                    Hovered::default(),
                                    ClearCombatTargetButton,
                                    Node {
                                        display: Display::None,
                                        padding: UiRect::axes(Val::Px(5.0), Val::Px(2.0)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        border_radius: BorderRadius::all(Val::Px(3.0)),
                                        ..default()
                                    },
                                    BackgroundColor(hud_palette::BTN_IDLE_BG),
                                    BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                                    observe(
                                        |_activate: On<Activate>,
                                         ships: Query<Entity, With<ShipHull>>,
                                         mut writer: MessageWriter<SelectCombatTarget>| {
                                            if let Some(ship_entity) = ships.iter().next() {
                                                writer.write(SelectCombatTarget {
                                                    ship_entity,
                                                    target_id: None,
                                                });
                                            }
                                        },
                                    ),
                                ))
                                .with_children(|btn| {
                                    btn.spawn((
                                        Text::new("Clear TGT"),
                                        TextFont {
                                            font_size: FontSize::Px(10.0),
                                            weight: FontWeight::BOLD,
                                            ..default()
                                        },
                                        TextColor(hud_palette::TEXT_PRIMARY),
                                    ));
                                });
                        });

                    // Row 2: Per-hardpoint Weapons Strip container
                    panel.spawn((
                        WeaponSlotsContainer::default(),
                        Node {
                            flex_direction: FlexDirection::Row,
                            flex_wrap: FlexWrap::Wrap,
                            column_gap: Val::Px(6.0),
                            row_gap: Val::Px(4.0),
                            ..default()
                        },
                    ));
                });
        });
}

const WEAPON_MODE_BUTTONS: [(WeaponFiringMode, &str); 3] = [
    (WeaponFiringMode::HoldFire, "HOLD"),
    (WeaponFiringMode::FireAtWill, "AUTO"),
    (WeaponFiringMode::FocusTarget, "FOCUS"),
];

fn weapon_mode_short_label(mode: WeaponFiringMode) -> &'static str {
    match mode {
        WeaponFiringMode::HoldFire => "HOLD",
        WeaponFiringMode::FireAtWill => "AUTO",
        WeaponFiringMode::FocusTarget => "FOCUS",
    }
}

fn weapon_mode_button_text(mode: WeaponFiringMode, active: bool) -> String {
    let short = weapon_mode_short_label(mode);
    if active {
        format!("*{short}")
    } else {
        short.to_string()
    }
}

fn format_weapon_slot_header(
    weapon_role: WeaponRole,
    mount_kind: MountKind,
    display_name: &str,
    heat_pct: f32,
    selected: bool,
) -> String {
    let role_tag = weapon_role_tag(weapon_role);
    let mount_tag = weapon_mount_tag(mount_kind);
    let short_name: String = display_name.chars().take(16).collect();
    let sel_mark = if selected { "* " } else { "" };
    format!("{sel_mark}[{role_tag}] {mount_tag} {short_name} | {heat_pct:.0}%")
}

fn populate_weapon_slot_cards(
    commands: &mut Commands,
    container_entity: Entity,
    weapons: &[(
        PersistentId,
        &Submodule,
        &WeaponHardpointState,
        MountKind,
        WeaponRole,
    )],
) {
    commands.entity(container_entity).despawn_children();
    commands.entity(container_entity).with_children(|list| {
        for &(sub_pid, sub, ws, mount_kind, weapon_role) in weapons {
            let header_label = format_weapon_slot_header(
                weapon_role,
                mount_kind,
                &sub.display_name,
                submodule_heat_pct(sub),
                false,
            );
            list.spawn((
                WeaponSlotCard {
                    submodule_id: sub_pid,
                },
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(3.0),
                    padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: BorderRadius::all(Val::Px(4.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.07, 0.10, 0.15, 0.96)),
                BorderColor::all(hud_palette::BTN_IDLE_BORDER),
            ))
            .with_children(|card| {
                // Header button: hover/click to preview firing-arc cone.
                card.spawn((
                    Button,
                    Hovered::default(),
                    WeaponSlotInspectButton {
                        submodule_id: sub_pid,
                    },
                    Node {
                        padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                        border: UiRect::all(Val::Px(1.0)),
                        border_radius: BorderRadius::all(Val::Px(3.0)),
                        ..default()
                    },
                    BackgroundColor(hud_palette::BTN_IDLE_BG),
                    BorderColor::all(hud_palette::BTN_IDLE_BORDER),
                    observe(
                        move |_activate: On<Activate>, mut ui: ResMut<WeaponCombatUiState>| {
                            if ui.selected_weapon == Some(sub_pid) {
                                ui.selected_weapon = None;
                            } else {
                                ui.selected_weapon = Some(sub_pid);
                            }
                        },
                    ),
                ))
                .with_children(|hdr| {
                    hdr.spawn((
                        WeaponSlotHeaderText {
                            submodule_id: sub_pid,
                        },
                        Text::new(header_label),
                        TextFont {
                            font_size: FontSize::Px(10.0),
                            weight: FontWeight::BOLD,
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_PRIMARY),
                    ));
                });

                // Status badge + firing mode buttons row.
                card.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(3.0),
                    ..default()
                })
                .with_children(|row| {
                    let badge = weapon_status_badge(ws.status_flags, sub.thermal.overheated);
                    row.spawn((
                        WeaponSlotStatusBadge {
                            submodule_id: sub_pid,
                        },
                        Node {
                            padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(3.0)),
                            ..default()
                        },
                        BackgroundColor(badge.bg_color),
                        BorderColor::all(badge.border_color),
                    ))
                    .with_children(|b| {
                        b.spawn((
                            WeaponSlotStatusText {
                                submodule_id: sub_pid,
                            },
                            Text::new(format!("{} {}", badge.icon, badge.tag)),
                            TextFont {
                                font_size: FontSize::Px(9.5),
                                weight: FontWeight::BOLD,
                                ..default()
                            },
                            TextColor(hud_palette::TEXT_PRIMARY),
                        ));
                    });

                    for (mode, _) in WEAPON_MODE_BUTTONS {
                        let active = ws.firing_mode == mode;
                        row.spawn((
                            Button,
                            Hovered::default(),
                            WeaponModeButton {
                                submodule_id: sub_pid,
                                mode,
                            },
                            Node {
                                padding: UiRect::axes(Val::Px(5.0), Val::Px(2.0)),
                                border: UiRect::all(Val::Px(1.0)),
                                border_radius: BorderRadius::all(Val::Px(3.0)),
                                ..default()
                            },
                            BackgroundColor(if active {
                                hud_palette::SPEED_1X_BG
                            } else {
                                hud_palette::BTN_IDLE_BG
                            }),
                            BorderColor::all(if active {
                                hud_palette::SPEED_1X_BORDER
                            } else {
                                hud_palette::BTN_IDLE_BORDER
                            }),
                            observe(
                                move |_activate: On<Activate>,
                                      mut writer: MessageWriter<SetWeaponFiringMode>| {
                                    writer.write(SetWeaponFiringMode {
                                        submodule_id: sub_pid,
                                        firing_mode: mode,
                                    });
                                },
                            ),
                        ))
                        .with_children(|btn| {
                            btn.spawn((
                                WeaponModeButtonText {
                                    submodule_id: sub_pid,
                                    mode,
                                },
                                Text::new(weapon_mode_button_text(mode, active)),
                                TextFont {
                                    font_size: FontSize::Px(9.5),
                                    weight: if active {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::NORMAL
                                    },
                                    ..default()
                                },
                                TextColor(hud_palette::TEXT_PRIMARY),
                            ));
                        });
                    }
                });
            });
        }
    });
}

type ShieldTextQuery<'w, 's> = Query<
    'w,
    's,
    (&'static ShieldHudBarText, &'static mut Text),
    (
        Without<CoPilotStatusHudText>,
        Without<CombatTargetHudText>,
        Without<WeaponSlotHeaderText>,
        Without<WeaponSlotStatusText>,
        Without<WeaponModeButtonText>,
    ),
>;

type CoPilotPillQuery<'w, 's> = Query<
    'w,
    's,
    (&'static mut BackgroundColor, &'static mut BorderColor),
    (
        With<CoPilotStatusHudPill>,
        Without<ShieldHudBarFill>,
        Without<WeaponSlotStatusBadge>,
        Without<WeaponSlotInspectButton>,
        Without<WeaponModeButton>,
    ),
>;

type WeaponInspectBtnQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static WeaponSlotInspectButton,
        &'static Hovered,
        Has<Pressed>,
        &'static mut BackgroundColor,
        &'static mut BorderColor,
    ),
    (
        Without<CoPilotStatusHudPill>,
        Without<ShieldHudBarFill>,
        Without<WeaponSlotStatusBadge>,
        Without<WeaponModeButton>,
    ),
>;

type WeaponModeBtnQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static WeaponModeButton,
        &'static Hovered,
        Has<Pressed>,
        &'static mut BackgroundColor,
        &'static mut BorderColor,
    ),
    (
        Without<CoPilotStatusHudPill>,
        Without<ShieldHudBarFill>,
        Without<WeaponSlotStatusBadge>,
        Without<WeaponSlotInspectButton>,
    ),
>;

type WeaponBadgeStyleQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static WeaponSlotStatusBadge,
        &'static mut BackgroundColor,
        &'static mut BorderColor,
    ),
    (
        Without<CoPilotStatusHudPill>,
        Without<ShieldHudBarFill>,
        Without<WeaponModeButton>,
        Without<WeaponSlotInspectButton>,
    ),
>;

type TacticalHudTextSets<'w, 's> = ParamSet<
    'w,
    's,
    (
        Query<'w, 's, &'static mut Text, With<CoPilotStatusHudText>>,
        Query<'w, 's, &'static mut Text, With<CombatTargetHudText>>,
        Query<'w, 's, (&'static WeaponSlotHeaderText, &'static mut Text)>,
        Query<'w, 's, (&'static WeaponSlotStatusText, &'static mut Text)>,
        Query<
            'w,
            's,
            (
                &'static WeaponModeButtonText,
                &'static mut Text,
                &'static mut TextFont,
            ),
        >,
    ),
>;

/// Bundled UI queries for `sync_tactical_combat_hud_system`.
#[derive(SystemParam)]
pub struct TacticalHudQueries<'w, 's> {
    pub container_q: Query<'w, 's, (Entity, &'static mut WeaponSlotsContainer)>,
    pub shield_text_q: ShieldTextQuery<'w, 's>,
    pub shield_fill_q: Query<
        'w,
        's,
        (
            &'static ShieldHudBarFill,
            &'static mut Node,
            &'static mut BackgroundColor,
        ),
    >,
    pub copilot_pill_q: CoPilotPillQuery<'w, 's>,
    pub clear_btn_q: Query<
        'w,
        's,
        &'static mut Node,
        (With<ClearCombatTargetButton>, Without<ShieldHudBarFill>),
    >,
    pub inspect_btn_q: WeaponInspectBtnQuery<'w, 's>,
    pub mode_btn_q: WeaponModeBtnQuery<'w, 's>,
    pub badge_q: WeaponBadgeStyleQuery<'w, 's>,
    pub text_sets: TacticalHudTextSets<'w, 's>,
}

/// Synchronizes the bottom-center Weapons & Shields Tactical Strip from authoritative ship,
/// shield, weapon, crew manning, and target state (strictly read-only on sim).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_tactical_combat_hud_system(
    mut commands: Commands,
    catalog: Option<Res<DataRegistry>>,
    mut combat_ui: ResMut<WeaponCombatUiState>,
    ships: Query<(
        &PersistentId,
        &ShipHull,
        &ShipInteriorGrid,
        Option<&SpaceTransform>,
        Option<&ShieldArcs>,
        Option<&CombatTargetState>,
    )>,
    drones: Query<(&PersistentId, &TargetDrone, &SpaceTransform)>,
    submodules: Query<(&PersistentId, &Submodule, Option<&WeaponHardpointState>)>,
    crew: Query<(&CrewMember, &CrewLocation)>,
    mut hq: TacticalHudQueries,
) {
    // Sync hovered weapon and button styling from tactical strip inspect buttons.
    combat_ui.hovered_weapon = hq
        .inspect_btn_q
        .iter()
        .find_map(|(btn, hov, ..)| hov.get().then_some(btn.submodule_id));

    let Some((ship_pid, hull, grid, st_opt, shields_opt, target_opt)) = ships.iter().next() else {
        return;
    };

    // 1. Sync 4-Arc Shield Mini-Bars.
    for (bar_txt, mut text) in &mut hq.shield_text_q {
        let short = match bar_txt.kind {
            ShieldArcKind::Fore => "FORE",
            ShieldArcKind::Port => "PORT",
            ShieldArcKind::Starboard => "STBD",
            ShieldArcKind::Aft => "AFT",
        };
        if let Some(shields) = shields_opt
            && shields.arc(bar_txt.kind).max > 0.0
        {
            let arc = shields.arc(bar_txt.kind);
            text.0 = format_tactical_shield_bar(short, arc.current, arc.max);
        } else {
            text.0 = format!("{short} [----] N/A");
        }
    }
    for (fill, mut node, mut bg) in &mut hq.shield_fill_q {
        if let Some(shields) = shields_opt
            && shields.arc(fill.kind).max > 0.0
        {
            let arc = shields.arc(fill.kind);
            let pct = shield_arc_pct(arc.current, arc.max);
            node.width = Val::Percent(pct);
            bg.0 = if pct <= 0.0 {
                combat_palette::SHIELD_DEPLETED
            } else if pct < 35.0 {
                combat_palette::SHIELD_LOW
            } else {
                combat_palette::SHIELD_HEALTHY
            };
        } else {
            node.width = Val::Percent(0.0);
            bg.0 = combat_palette::SHIELD_DEPLETED;
        }
    }

    // 2. Collect ship submodules & crew manning.
    let ship_subs: Vec<(&PersistentId, &Submodule)> = submodules
        .iter()
        .filter(|(_, s, _)| s.ship_id == *ship_pid)
        .map(|(pid, s, _)| (pid, s))
        .collect();
    let ship_crew: Vec<(&CrewMember, &CrewLocation)> = crew
        .iter()
        .filter(|(_, loc)| loc.ship_id == *ship_pid)
        .collect();
    let manning: ShipStationManning =
        resolve_station_manning(*ship_pid, grid, &ship_subs, &ship_crew);

    // Bridge FireControl Co-Pilot status.
    let fc_sub = ship_subs
        .iter()
        .find(|(_, s)| s.category == SubmoduleCategory::FireControl);
    let fc_spec = fc_sub
        .and_then(|(pid, s)| classify_station_alert(**pid, s, grid, &manning, catalog.as_deref()));
    let (fc_label, fc_bg, fc_border) = match fc_spec {
        Some(s) if s.alert == StationAlertKind::Operational => (
            format!("CO-PILOT (FC): {} MANNED", s.icon_label),
            Color::srgba(0.00, 0.30, 0.22, 0.92),
            s.border_color,
        ),
        Some(s) if s.alert == StationAlertKind::NoPower => (
            format!("CO-PILOT (FC): {} NO POWER", s.icon_label),
            Color::srgba(0.45, 0.14, 0.02, 0.95),
            s.border_color,
        ),
        Some(s) => (
            format!("CO-PILOT (FC): {} UNMANNED", s.icon_label),
            Color::srgba(0.38, 0.32, 0.04, 0.95),
            s.border_color,
        ),
        None => (
            "CO-PILOT (FC): [--] NONE".to_string(),
            hud_palette::BTN_IDLE_BG,
            hud_palette::BTN_IDLE_BORDER,
        ),
    };
    for (mut bg, mut border) in &mut hq.copilot_pill_q {
        bg.0 = fc_bg;
        *border = BorderColor::all(fc_border);
    }
    for mut t in &mut hq.text_sets.p0() {
        t.0 = fc_label.clone();
    }

    // 3. Hull + Active Target readout.
    let hull_pct = if hull.base_hull_hp > 0.0 {
        ((hull.current_hull_hp / hull.base_hull_hp) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let selected_tgt = target_opt.and_then(|t| t.selected_target).and_then(|pid| {
        drones
            .iter()
            .find(|(d_pid, d, _)| **d_pid == pid && d.hull_hp > 0.0)
    });
    let tgt_text = if let (Some(ship_tf), Some((_, d, d_tf))) = (st_opt, selected_tgt) {
        let (rng, brg) = compute_target_range_and_bearing_deg(ship_tf, [d_tf.x, d_tf.y]);
        format!(
            "HULL {hull_pct:.0}% | TGT: {} ({rng:.0}u {brg:+.0}°)",
            d.display_name
        )
    } else {
        format!("HULL {hull_pct:.0}% | TGT: NONE")
    };
    for mut t in &mut hq.text_sets.p1() {
        t.0 = tgt_text.clone();
    }
    for mut node in &mut hq.clear_btn_q {
        node.display = if selected_tgt.is_some() {
            Display::Flex
        } else {
            Display::None
        };
    }

    // 4. Collect sorted ship weapons and rebuild container only if weapon list changed.
    let mut ship_weapons: Vec<(
        PersistentId,
        &Submodule,
        &WeaponHardpointState,
        MountKind,
        WeaponRole,
    )> = submodules
        .iter()
        .filter_map(|(pid, sub, ws_opt)| {
            if sub.ship_id != *ship_pid || sub.category != SubmoduleCategory::Weapon {
                return None;
            }
            let ws = ws_opt?;
            let w_spec = catalog
                .as_deref()
                .and_then(|r| r.submodule(&sub.def_id))
                .and_then(|d| d.weapon_spec.as_ref());
            let mount_kind = w_spec.map_or(MountKind::Turret, |w| w.mount_kind);
            let weapon_role = w_spec.map_or(WeaponRole::AllPurpose, |w| w.weapon_role);
            Some((*pid, sub, ws, mount_kind, weapon_role))
        })
        .collect();
    ship_weapons.sort_by_key(|(pid, _, _, _, _)| pid.0);

    let desired_pids: Vec<PersistentId> = ship_weapons.iter().map(|(p, _, _, _, _)| *p).collect();
    if let Some(sel_wpn) = combat_ui.selected_weapon
        && !desired_pids.contains(&sel_wpn)
    {
        combat_ui.selected_weapon = None;
    }

    for (container_ent, mut container) in &mut hq.container_q {
        if container.populated_weapon_pids != desired_pids {
            container.populated_weapon_pids = desired_pids.clone();
            populate_weapon_slot_cards(&mut commands, container_ent, &ship_weapons);
        }
    }

    // 5. Update per-weapon header, status badge, inspect button, and mode buttons.
    let weapon_map: HashMap<
        PersistentId,
        (
            &Submodule,
            WeaponStatusFlags,
            WeaponFiringMode,
            MountKind,
            WeaponRole,
        ),
    > = ship_weapons
        .iter()
        .map(|&(pid, sub, ws, mk, wr)| {
            let eff_flags = effective_weapon_status_flags(
                pid,
                sub,
                ws.status_flags,
                grid,
                &manning,
                catalog.as_deref(),
            );
            (pid, (sub, eff_flags, ws.firing_mode, mk, wr))
        })
        .collect();

    for (hdr, mut text) in &mut hq.text_sets.p2() {
        if let Some(&(sub, _, _, mount_kind, weapon_role)) = weapon_map.get(&hdr.submodule_id) {
            text.0 = format_weapon_slot_header(
                weapon_role,
                mount_kind,
                &sub.display_name,
                submodule_heat_pct(sub),
                combat_ui.selected_weapon == Some(hdr.submodule_id),
            );
        }
    }

    for (btn, hovered, pressed, mut bg, mut border) in &mut hq.inspect_btn_q {
        let selected = combat_ui.selected_weapon == Some(btn.submodule_id);
        let (next_bg, next_border) = if selected {
            (hud_palette::SPEED_1X_BG, hud_palette::SPEED_1X_BORDER)
        } else if pressed {
            (hud_palette::BTN_PRESSED_BG, hud_palette::BTN_HOVER_BORDER)
        } else if hovered.get() {
            (hud_palette::BTN_HOVER_BG, hud_palette::BTN_HOVER_BORDER)
        } else {
            (hud_palette::BTN_IDLE_BG, hud_palette::BTN_IDLE_BORDER)
        };
        bg.0 = next_bg;
        *border = BorderColor::all(next_border);
    }

    for (badge_comp, mut bg, mut border) in &mut hq.badge_q {
        if let Some(&(sub, eff_flags, ..)) = weapon_map.get(&badge_comp.submodule_id) {
            let spec = weapon_status_badge(eff_flags, sub.thermal.overheated);
            bg.0 = spec.bg_color;
            *border = BorderColor::all(spec.border_color);
        }
    }
    for (badge_txt, mut text) in &mut hq.text_sets.p3() {
        if let Some(&(sub, eff_flags, ..)) = weapon_map.get(&badge_txt.submodule_id) {
            let spec = weapon_status_badge(eff_flags, sub.thermal.overheated);
            text.0 = format!("{} {}", spec.icon, spec.tag);
        }
    }

    for (btn, hovered, pressed, mut bg, mut border) in &mut hq.mode_btn_q {
        if let Some(&(_, _, firing_mode, ..)) = weapon_map.get(&btn.submodule_id) {
            let active = firing_mode == btn.mode;
            if active {
                bg.0 = hud_palette::SPEED_1X_BG;
                *border = BorderColor::all(hud_palette::SPEED_1X_BORDER);
            } else if pressed {
                bg.0 = hud_palette::BTN_PRESSED_BG;
                *border = BorderColor::all(hud_palette::BTN_HOVER_BORDER);
            } else if hovered.get() {
                bg.0 = hud_palette::BTN_HOVER_BG;
                *border = BorderColor::all(hud_palette::BTN_HOVER_BORDER);
            } else {
                bg.0 = hud_palette::BTN_IDLE_BG;
                *border = BorderColor::all(hud_palette::BTN_IDLE_BORDER);
            }
        }
    }
    for (btn_txt, mut text, mut font) in &mut hq.text_sets.p4() {
        if let Some(&(_, _, firing_mode, ..)) = weapon_map.get(&btn_txt.submodule_id) {
            let active = firing_mode == btn_txt.mode;
            text.0 = weapon_mode_button_text(btn_txt.mode, active);
            font.weight = if active {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            };
        }
    }
}
