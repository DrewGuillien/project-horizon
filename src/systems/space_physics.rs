//! Deterministic `FixedUpdate` Semi-Newtonian 2D flight physics, chained cubic Bezier
//! autopilot, 4-arc directional shields, hardpoint weapons & slewing, thermal load,
//! and drone combat AI (`ADR-006`, `ADR-007`, `ADR-008`).

use crate::components::{
    BezierFlightPlan, BezierSegment, CombatTargetState, CrewLocation, CrewMember, CrewOrder,
    DEFAULT_SUBMODULE_MAX_HEAT, DamageProfile, DeckplanSubmodulePose, DroneBehavior, FacingMode,
    GridPos, HardpointMount, HullClass, MountKind, PersistentId, Projectile, ShieldArcKind,
    ShieldArcs, ShipDeckplan, ShipHull, ShipInteriorGrid, SkillType, SpaceTransform, SpaceVelocity,
    Submodule, SubmoduleCategory, TargetDrone, ThermalState, ThrusterSpec, TileKind,
    WeaponFiringMode, WeaponHardpointState, WeaponRole, WeaponSpec, WeaponStatusFlags,
};
use crate::resources::{DataRegistry, DroneWeaponDef, GasDef, PersistentIdGenerator, SimClock};
use crate::systems::atmosphere::{
    AtmosphereFireConfig, compute_substeps, is_tile_permeable, sanitize_nonneg, sanitize_pct,
    tile_oxidizer_pct, valid_grid_dimensions,
};
use crate::systems::commands::BezierWaypoint;
use crate::systems::crew::is_tile_walkable;
use crate::systems::deckplan_penetration::{
    apply_projectile_deckplan_raycast_with_ids, deckplan_has_geometry,
    next_fallback_deckplan_node_id, segment_intersects_deckplan_bounds,
};
pub use crate::systems::power::is_submodule_powered_and_intact;
use crate::systems::power::{
    OVERHEAT_THROTTLE_MULT, apply_submodule_heat_impulse, apply_thermal_heat_impulse,
    cool_and_clear_thermal_overheat, sanitize_thermal_state, step_submodule_thermal,
    submodule_brand_synergy_multiplier, submodule_thermal_multipliers,
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;

/// World-space side length of one `ShipInteriorGrid` tile (single source of truth for sim and UI).
pub const TILE_WORLD_SIZE: f32 = 48.0;

const PD_ORDNANCE_INTERCEPT_RADIUS: f32 = 18.0;
const DRONE_PATROL_ORBIT_RADIUS: f32 = 160.0;
const GUNSHIP_ENGAGE_MIN_DIST: f32 = 340.0;
const GUNSHIP_ENGAGE_MAX_DIST: f32 = 520.0;

const MAX_RAYCAST_STEPS: usize = 4096;
pub(crate) const ARMOR_CHIP_INTEGRITY_FACTOR: f32 = 0.25;
pub(crate) const BREACH_ENERGY_SCALE: f32 = 0.025;
pub(crate) const KINETIC_BREACH_MULT: f32 = 1.0;
pub(crate) const THERMAL_BREACH_MULT: f32 = 0.75;
pub(crate) const THERMAL_FIRE_ENERGY_SCALE: f32 = 1.5;
pub(crate) const KINETIC_FIRE_ENERGY_SCALE: f32 = 0.25;
pub(crate) const KINETIC_CONDUIT_SEVER_THRESHOLD: f32 = 4.0;
pub(crate) const THERMAL_CONDUIT_SEVER_THRESHOLD: f32 = 35.0;
pub const DEFAULT_RAYCAST_SCAR_IMPULSE: f32 = 0.35;
pub(crate) const IMPACT_SCAR_MIN_ENERGY: f32 = 12.0;
pub(crate) const IMPACT_SCAR_STRESS_SCALE: f32 = 0.04;
pub(crate) const WALL_EXTERIOR_PASS_COST_BASE: f32 = 10.0;
pub(crate) const WALL_INTERIOR_PASS_COST_BASE: f32 = 10.0;
pub(crate) const SUBMODULE_PASS_COST_BASE: f32 = 8.0;
pub(crate) const EXTERIOR_PEN_COST_FACTOR: f32 = 0.60;
pub(crate) const INTERIOR_PEN_COST_FACTOR: f32 = 0.50;
pub(crate) const SHIELD_BLOCKED_HEAT_SCALE: f32 = 0.35;
pub(crate) const DEFAULT_THERMAL_HEAT_PER_ENERGY: f32 = 0.45;

const FALLBACK_THRUSTER_SPEC: ThrusterSpec = ThrusterSpec {
    thrust_kn: 400.0,
    angular_torque_knm: 240.0,
};

/// Configurable physical constants for Semi-Newtonian 2D flight and Bezier autopilot.
#[derive(Resource, Serialize, Deserialize, Debug, Clone)]
pub struct SpaceFlightConfig {
    /// Maximum simulated seconds per physics substep (`1x`–`16x` determinism).
    pub max_substep_secs: f32,
    /// Conversion scale from `thrust_kn / mass_tons` to world-space linear acceleration (units/s^2).
    pub thrust_accel_scale: f32,
    /// Conversion scale from `angular_torque_knm / mass_tons` to angular acceleration (rad/s^2).
    pub torque_accel_scale: f32,
    /// Linear damping gain (1/s) applied by flight-assist when idle with no active route.
    pub idle_linear_damping: f32,
    /// Angular damping gain (1/s) applied by flight-assist when idle with no active route.
    pub idle_angular_damping: f32,
    /// Maximum linear speed clamp (world units/s).
    pub max_linear_speed: f32,
    /// Maximum angular speed clamp (rad/s).
    pub max_angular_speed: f32,
    /// Distance threshold (world units) for considering a Bezier segment waypoint reached.
    pub waypoint_arrival_radius: f32,
    /// Default cruise speed (world units/s) when a stop waypoint specifies `target_speed == 0.0`.
    pub default_cruise_speed: f32,
    /// Multiplier on effective linear acceleration for curve cornering speed limits
    /// (synced from `FlightControlConfig::agility_limit_factor` in `space_flight_system`).
    #[serde(default = "default_curve_agility_factor")]
    pub curve_agility_factor: f32,
}

fn default_curve_agility_factor() -> f32 {
    1.15
}

impl Default for SpaceFlightConfig {
    fn default() -> Self {
        Self {
            max_substep_secs: 1.0 / 32.0,
            thrust_accel_scale: 130.0,
            torque_accel_scale: 4.0,
            idle_linear_damping: 2.5,
            idle_angular_damping: 4.5,
            max_linear_speed: 900.0,
            max_angular_speed: 6.0,
            waypoint_arrival_radius: 16.0,
            default_cruise_speed: 140.0,
            curve_agility_factor: default_curve_agility_factor(),
        }
    }
}

/// Aggregated station manning state for a single ship (`ADR-006`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShipStationManning {
    /// Whether at least one living crew member is stationed on an intact `Helm` tile.
    pub helm_manned: bool,
    /// Whether `Helm` is manned, active, intact, and powered (`supports_automation` disabled in Phase 2).
    pub helm_operational: bool,
    /// Highest `SkillType::Piloting` skill among living crew stationed at `Helm`.
    pub best_piloting_skill: f32,
    /// Whether at least one living crew member is stationed on an intact `FireControl` tile.
    pub fire_control_manned: bool,
    /// Whether `FireControl` is manned, active, intact, and powered.
    pub fire_control_operational: bool,
    /// Highest `SkillType::Gunnery` skill among living crew stationed at `FireControl`.
    pub best_gunnery_skill: f32,
    /// Map of manned `Weapon` `Submodule` `PersistentId` -> best stationed `Gunnery` skill.
    pub manned_weapon_stations: HashMap<PersistentId, f32>,
}

/// Computed thruster acceleration authority for a ship (`ShipHull.mass_tons` + active powered `Thruster`s).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ShipThrustAuthority {
    pub total_thrust_kn: f32,
    pub total_torque_knm: f32,
    pub max_linear_accel: f32,
    pub max_angular_accel: f32,
}

/// Returns `true` if `category` is a crew-mannable bridge or weapon station (`Helm`, `FireControl`, `Weapon`).
#[inline]
pub const fn is_mannable_station(category: SubmoduleCategory) -> bool {
    matches!(
        category,
        SubmoduleCategory::Helm | SubmoduleCategory::FireControl | SubmoduleCategory::Weapon
    )
}

/// Returns `true` if `tile` lies within `sub`'s clamped footprint and is walkable.
pub fn is_tile_on_submodule(grid: &ShipInteriorGrid, sub: &Submodule, tile: GridPos) -> bool {
    if valid_grid_dimensions(grid).is_none() {
        return false;
    }
    let end_x = sub
        .grid_pos
        .x()
        .saturating_add(sub.footprint.width)
        .min(grid.width);
    let end_y = sub
        .grid_pos
        .y()
        .saturating_add(sub.footprint.height)
        .min(grid.height);
    tile.x() >= sub.grid_pos.x()
        && tile.x() < end_x
        && tile.y() >= sub.grid_pos.y()
        && tile.y() < end_y
        && grid.get(tile.x(), tile.y()).is_some_and(is_tile_walkable)
}

/// Clamps a crew skill level into `[0.0, 10.0]` (`0.0` if non-finite).
#[inline]
fn sanitize_skill_level(skill_level: f32) -> f32 {
    if skill_level.is_finite() {
        skill_level.clamp(0.0, 10.0)
    } else {
        0.0
    }
}

/// Computes maneuver responsiveness multiplier from `SkillType::Piloting` skill level.
#[inline]
pub fn piloting_skill_multiplier(skill_level: f32) -> f32 {
    0.75 + 0.10 * sanitize_skill_level(skill_level)
}

/// Checks whether a living crew member is actively stationed on `sub` (`Helm`, `FireControl`, `Weapon`).
pub fn is_crew_stationed_at(
    grid: &ShipInteriorGrid,
    sub_pid: PersistentId,
    sub: &Submodule,
    member: &CrewMember,
    loc: &CrewLocation,
) -> bool {
    if !member.health.is_finite() || member.health <= 0.0 || loc.ship_id != sub.ship_id {
        return false;
    }
    if !loc.path.is_empty() || !is_tile_on_submodule(grid, sub, loc.tile) {
        return false;
    }
    match member.current_order {
        CrewOrder::ManStation(pid) => pid == sub_pid,
        CrewOrder::FollowDepartmentStance => true,
        CrewOrder::MoveToTile { .. }
        | CrewOrder::RepairTile { .. }
        | CrewOrder::FightFire { .. }
        | CrewOrder::TreatPatient(_) => false,
    }
}

fn sanitize_skill(member: &CrewMember, skill: SkillType) -> f32 {
    member
        .skills
        .get(&skill)
        .copied()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0)
}

/// Resolves mandatory station manning state across `Helm`, `FireControl`, and `Weapon` submodules.
///
/// Phase 2 (`ADR-006`) enforces `supports_automation = false`: uncrewed stations never
/// report operational regardless of `sub.supports_automation`.
pub fn resolve_station_manning(
    ship_pid: PersistentId,
    grid: &ShipInteriorGrid,
    submodules: &[(&PersistentId, &Submodule)],
    crew: &[(&CrewMember, &CrewLocation)],
) -> ShipStationManning {
    let mut manning = ShipStationManning::default();
    if valid_grid_dimensions(grid).is_none() {
        return manning;
    }

    for &(sub_pid, sub) in submodules {
        if sub.ship_id != ship_pid
            || !is_mannable_station(sub.category)
            || !sub.health.is_finite()
            || sub.health <= 0.0
        {
            continue;
        }

        let powered_and_intact = is_submodule_powered_and_intact(grid, sub);
        let mut best_skill: Option<f32> = None;

        for &(member, loc) in crew {
            if !is_crew_stationed_at(grid, *sub_pid, sub, member, loc) {
                continue;
            }
            let skill_kind = match sub.category {
                SubmoduleCategory::Helm => SkillType::Piloting,
                SubmoduleCategory::FireControl | SubmoduleCategory::Weapon => SkillType::Gunnery,
                _ => continue,
            };
            let level = sanitize_skill(member, skill_kind);
            best_skill = Some(best_skill.map_or(level, |cur| cur.max(level)));
        }

        let Some(stationed_skill) = best_skill else {
            continue;
        };

        match sub.category {
            SubmoduleCategory::Helm => {
                manning.helm_manned = true;
                manning.best_piloting_skill = manning.best_piloting_skill.max(stationed_skill);
                if powered_and_intact {
                    manning.helm_operational = true;
                }
            }
            SubmoduleCategory::FireControl => {
                manning.fire_control_manned = true;
                manning.best_gunnery_skill = manning.best_gunnery_skill.max(stationed_skill);
                if powered_and_intact {
                    manning.fire_control_operational = true;
                }
            }
            SubmoduleCategory::Weapon => {
                manning
                    .manned_weapon_stations
                    .entry(*sub_pid)
                    .and_modify(|cur| *cur = cur.max(stationed_skill))
                    .or_insert(stationed_skill);
            }
            _ => {}
        }
    }

    manning
}

/// Computes ship thrust and torque authority from `ShipHull.mass_tons` and active powered `Thruster`s,
/// applying `+15%` brand synergy when matched with a same-brand hull or active reactor.
pub fn compute_ship_thrust_authority(
    hull: &ShipHull,
    grid: &ShipInteriorGrid,
    submodules: &[&Submodule],
    registry: Option<&DataRegistry>,
    config: &SpaceFlightConfig,
) -> ShipThrustAuthority {
    if !hull.mass_tons.is_finite() || hull.mass_tons <= 0.0 || valid_grid_dimensions(grid).is_none()
    {
        return ShipThrustAuthority::default();
    }

    let mut total_thrust_kn = 0.0_f32;
    let mut total_torque_knm = 0.0_f32;

    for &sub in submodules {
        if sub.category != SubmoduleCategory::Thruster
            || !is_submodule_powered_and_intact(grid, sub)
        {
            continue;
        }

        let (spec, synergy_mult) = match registry {
            Some(reg) => {
                let Some(def) = reg.submodule(&sub.def_id) else {
                    continue;
                };
                let Some(spec) = def.thruster_spec.clone() else {
                    continue;
                };
                let synergy_mult =
                    submodule_brand_synergy_multiplier(&hull.manufacturer_id, sub, def, submodules);
                (spec, synergy_mult)
            }
            None => (FALLBACK_THRUSTER_SPEC, 1.0),
        };

        let overheat_mult = if sub.thermal.overheated {
            OVERHEAT_THROTTLE_MULT
        } else {
            1.0
        };
        total_thrust_kn += sanitize_nonneg(spec.thrust_kn) * synergy_mult * overheat_mult;
        total_torque_knm += sanitize_nonneg(spec.angular_torque_knm) * synergy_mult * overheat_mult;
    }

    let thrust_scale = sanitize_nonneg(config.thrust_accel_scale);
    let torque_scale = sanitize_nonneg(config.torque_accel_scale);
    ShipThrustAuthority {
        total_thrust_kn,
        total_torque_knm,
        max_linear_accel: (total_thrust_kn / hull.mass_tons) * thrust_scale,
        max_angular_accel: (total_torque_knm / hull.mass_tons) * torque_scale,
    }
}

#[inline]
fn sanitize_point(p: [f32; 2], fallback: [f32; 2]) -> [f32; 2] {
    [
        if p[0].is_finite() { p[0] } else { fallback[0] },
        if p[1].is_finite() { p[1] } else { fallback[1] },
    ]
}

#[inline]
fn vec_len(v: [f32; 2]) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

#[inline]
fn normalize_or(v: [f32; 2], fallback: [f32; 2]) -> [f32; 2] {
    let len = vec_len(v);
    if len.is_finite() && len > 1e-4 {
        [v[0] / len, v[1] / len]
    } else {
        fallback
    }
}

#[inline]
fn entry_direction(current_vel: [f32; 2], current_rotation: f32) -> [f32; 2] {
    let rot = if current_rotation.is_finite() {
        current_rotation
    } else {
        0.0
    };
    let heading = [rot.cos(), rot.sin()];
    normalize_or(current_vel, heading)
}

#[inline]
fn wrap_angle_pi(angle: f32) -> f32 {
    if !angle.is_finite() {
        return 0.0;
    }
    let wrapped = (angle + PI).rem_euclid(2.0 * PI) - PI;
    if wrapped <= -PI { PI } else { wrapped }
}

#[inline]
fn clamp_vec2_len(v: [f32; 2], max_len: f32) -> [f32; 2] {
    if max_len <= 0.0 || !max_len.is_finite() {
        return [0.0, 0.0];
    }
    let len = vec_len(v);
    if !len.is_finite() {
        return [0.0, 0.0];
    }
    if len > max_len && len > 1e-6 {
        let s = max_len / len;
        [v[0] * s, v[1] * s]
    } else {
        v
    }
}

/// Builds `C1`-continuous chained cubic Bezier segments from ship pose/velocity through `waypoints`.
pub fn build_c1_bezier_segments_from_waypoints(
    start_pos: [f32; 2],
    current_vel: [f32; 2],
    current_rotation: f32,
    waypoints: &[BezierWaypoint],
) -> Vec<BezierSegment> {
    let start = sanitize_point(start_pos, [0.0, 0.0]);
    let entry_dir = entry_direction(current_vel, current_rotation);

    let mut clean_wps: Vec<BezierWaypoint> = Vec::with_capacity(waypoints.len());
    let mut prev = start;
    for wp in waypoints {
        if !wp.pos[0].is_finite() || !wp.pos[1].is_finite() {
            continue;
        }
        let dist = vec_len([wp.pos[0] - prev[0], wp.pos[1] - prev[1]]);
        if dist < 1e-2 {
            continue;
        }
        clean_wps.push(BezierWaypoint {
            pos: wp.pos,
            target_speed: sanitize_nonneg(wp.target_speed),
        });
        prev = wp.pos;
        if clean_wps.len() >= usize::from(u16::MAX) {
            break;
        }
    }

    if clean_wps.is_empty() {
        return Vec::new();
    }

    let n = clean_wps.len();
    let mut segments = Vec::with_capacity(n);
    let mut seg_start = start;
    for wp in &clean_wps {
        let seg_end = wp.pos;
        let chord = [seg_end[0] - seg_start[0], seg_end[1] - seg_start[1]];
        let chord_len = vec_len(chord);
        let dir = normalize_or(chord, entry_dir);
        let handle = chord_len * 0.35;
        segments.push(BezierSegment {
            p0: seg_start,
            c1: [
                seg_start[0] + dir[0] * handle,
                seg_start[1] + dir[1] * handle,
            ],
            c2: [seg_end[0] - dir[0] * handle, seg_end[1] - dir[1] * handle],
            p1: seg_end,
            target_speed: wp.target_speed,
        });
        seg_start = seg_end;
    }

    // Enforce C1 entry tangent from current ship velocity on segment 0.
    let len0 = vec_len([
        segments[0].p1[0] - segments[0].p0[0],
        segments[0].p1[1] - segments[0].p0[1],
    ]);
    let handle0 = (len0 * 0.35).max(1.0);
    segments[0].c1 = [
        segments[0].p0[0] + entry_dir[0] * handle0,
        segments[0].p0[1] + entry_dir[1] * handle0,
    ];

    // Enforce C1 continuity across every interior waypoint joint.
    for i in 0..n.saturating_sub(1) {
        let p_prev = segments[i].p0;
        let p_joint = segments[i].p1;
        let p_next = segments[i + 1].p1;
        let d_in = [p_joint[0] - p_prev[0], p_joint[1] - p_prev[1]];
        let d_out = [p_next[0] - p_joint[0], p_next[1] - p_joint[1]];
        let len_in = vec_len(d_in);
        let len_out = vec_len(d_out);
        let u_in = normalize_or(d_in, entry_dir);
        let u_out = normalize_or(d_out, u_in);
        let fallback_perp = [-u_in[1], u_in[0]];
        let tangent = normalize_or([u_in[0] + u_out[0], u_in[1] + u_out[1]], fallback_perp);
        let handle = len_in.min(len_out) * 0.35;
        segments[i].c2 = [
            p_joint[0] - tangent[0] * handle,
            p_joint[1] - tangent[1] * handle,
        ];
        segments[i + 1].p0 = p_joint;
        segments[i + 1].c1 = [
            p_joint[0] + tangent[0] * handle,
            p_joint[1] + tangent[1] * handle,
        ];
    }

    // Smooth final control handle c2 of last segment using its incoming c1->p1 vector.
    let last_idx = n - 1;
    let last_chord = vec_len([
        segments[last_idx].p1[0] - segments[last_idx].p0[0],
        segments[last_idx].p1[1] - segments[last_idx].p0[1],
    ]);
    let last_dir = normalize_or(
        [
            segments[last_idx].p1[0] - segments[last_idx].c1[0],
            segments[last_idx].p1[1] - segments[last_idx].c1[1],
        ],
        entry_dir,
    );
    let last_handle = last_chord * 0.35;
    segments[last_idx].c2 = [
        segments[last_idx].p1[0] - last_dir[0] * last_handle,
        segments[last_idx].p1[1] - last_dir[1] * last_handle,
    ];

    segments
}

/// Enforces `C1` entry tangent continuity (from `current_vel`) and joint continuity on explicit segments.
pub fn enforce_c1_continuity_on_segments(
    start_pos: [f32; 2],
    current_vel: [f32; 2],
    current_rotation: f32,
    segments: &[BezierSegment],
) -> Vec<BezierSegment> {
    enforce_c1_continuity_on_segments_with_options(
        start_pos,
        current_vel,
        current_rotation,
        segments,
        false,
        false,
    )
}

/// Enforces `C1` entry and joint continuity on explicit `BezierSegment`s, optionally:
/// - `decouple_first_joint`: leaves `segments[1].c1` untouched when `segments[0].c2` is locked (#69).
/// - `preserve_handle_lengths`: enforces collinear `G1` tangent direction across joints while
///   preserving independent forward/backward handle lengths (e.g., accel-scaled buildup handles).
pub fn enforce_c1_continuity_on_segments_with_options(
    start_pos: [f32; 2],
    current_vel: [f32; 2],
    current_rotation: f32,
    segments: &[BezierSegment],
    decouple_first_joint: bool,
    preserve_handle_lengths: bool,
) -> Vec<BezierSegment> {
    if segments.is_empty() {
        return Vec::new();
    }
    let start = sanitize_point(start_pos, [0.0, 0.0]);
    let entry_dir = entry_direction(current_vel, current_rotation);
    let mut out: Vec<BezierSegment> = segments
        .iter()
        .take(usize::from(u16::MAX))
        .map(|s| {
            let p0 = sanitize_point(s.p0, start);
            let p1 = sanitize_point(s.p1, p0);
            BezierSegment {
                p0,
                c1: sanitize_point(s.c1, p0),
                c2: sanitize_point(s.c2, p1),
                p1,
                target_speed: sanitize_nonneg(s.target_speed),
            }
        })
        .collect();

    // Enforce C1 entry tangent direction from velocity if moving, else preserve/fallback.
    let chord0 = vec_len([out[0].p1[0] - out[0].p0[0], out[0].p1[1] - out[0].p0[1]]);
    let existing_h0 = vec_len([out[0].c1[0] - out[0].p0[0], out[0].c1[1] - out[0].p0[1]]);
    let h0 = if existing_h0 > 1e-2 {
        existing_h0
    } else {
        (chord0 * 0.35).max(1.0)
    };
    out[0].c1 = [
        out[0].p0[0] + entry_dir[0] * h0,
        out[0].p0[1] + entry_dir[1] * h0,
    ];

    for i in 0..out.len().saturating_sub(1) {
        let joint = out[i].p1;
        out[i + 1].p0 = joint;
        if decouple_first_joint && i == 0 {
            continue;
        }
        let out_vec = [joint[0] - out[i].c2[0], joint[1] - out[i].c2[1]];
        let out_len = vec_len(out_vec);
        if out_len > 1e-4 {
            if preserve_handle_lengths {
                let dir = [out_vec[0] / out_len, out_vec[1] / out_len];
                let existing_next_len =
                    vec_len([out[i + 1].c1[0] - joint[0], out[i + 1].c1[1] - joint[1]]);
                let h_next = if existing_next_len > 1e-2 {
                    existing_next_len
                } else {
                    out_len
                };
                out[i + 1].c1 = [joint[0] + dir[0] * h_next, joint[1] + dir[1] * h_next];
            } else {
                out[i + 1].c1 = [joint[0] + out_vec[0], joint[1] + out_vec[1]];
            }
        }
    }

    out
}

fn sanitize_flight_state(transform: &mut SpaceTransform, velocity: &mut SpaceVelocity) {
    if !transform.x.is_finite() {
        transform.x = 0.0;
    }
    if !transform.y.is_finite() {
        transform.y = 0.0;
    }
    transform.rotation = wrap_angle_pi(transform.rotation);
    if !velocity.vx.is_finite() {
        velocity.vx = 0.0;
    }
    if !velocity.vy.is_finite() {
        velocity.vy = 0.0;
    }
    if !velocity.angular_vel.is_finite() {
        velocity.angular_vel = 0.0;
    }
}

fn steer_rotation(
    current_rot: f32,
    current_omega: f32,
    desired_rot: f32,
    max_alpha: f32,
    max_omega: f32,
    dt_secs: f32,
) -> (f32, f32) {
    let err = wrap_angle_pi(desired_rot - current_rot);
    if err.abs() < 1e-3 && current_omega.abs() < 1e-3 {
        return (wrap_angle_pi(desired_rot), 0.0);
    }
    let abs_err = err.abs();
    let brake_speed = (2.0 * max_alpha * abs_err).sqrt();
    let desired_omega_mag = (6.0 * abs_err).min(brake_speed).min(max_omega);
    let desired_omega = err.signum() * desired_omega_mag;
    let alpha_cmd = (10.0 * (desired_omega - current_omega)).clamp(-max_alpha, max_alpha);
    let next_omega = (current_omega + alpha_cmd * dt_secs).clamp(-max_omega, max_omega);
    let next_rot = wrap_angle_pi(current_rot + next_omega * dt_secs);
    (next_rot, next_omega)
}

/// Evaluates the signed-magnitude-free curvature `|r' x r''| / |r'|^3` (1/world units)
/// of a cubic `BezierSegment` at `t` in `[0.0, 1.0]`. Returns `0.0` for degenerate/non-finite cases.
pub fn bezier_curvature_at(seg: &BezierSegment, t: f32) -> f32 {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        return 0.0;
    };
    let d1 = seg.derivative(t);
    let speed_sq = d1[0] * d1[0] + d1[1] * d1[1];
    if !speed_sq.is_finite() || speed_sq < 1e-3 {
        return 0.0;
    }
    let u = 1.0 - t;
    let d2x = 6.0 * u * (seg.c2[0] - 2.0 * seg.c1[0] + seg.p0[0])
        + 6.0 * t * (seg.p1[0] - 2.0 * seg.c2[0] + seg.c1[0]);
    let d2y = 6.0 * u * (seg.c2[1] - 2.0 * seg.c1[1] + seg.p0[1])
        + 6.0 * t * (seg.p1[1] - 2.0 * seg.c2[1] + seg.c1[1]);
    let cross = (d1[0] * d2y - d1[1] * d2x).abs();
    let denom = speed_sq * speed_sq.sqrt();
    let k = cross / denom;
    if k.is_finite() { k.max(0.0) } else { 0.0 }
}

/// Samples peak curvature across a sub-range `[t_start, t_end]` of a cubic `BezierSegment`.
pub fn bezier_max_curvature_in_range(
    seg: &BezierSegment,
    t_start: f32,
    t_end: f32,
    samples: usize,
) -> f32 {
    let lo = if t_start.is_finite() {
        t_start.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let hi = if t_end.is_finite() {
        t_end.clamp(lo, 1.0)
    } else {
        1.0
    };
    let steps = samples.max(4);
    let mut peak = 0.0_f32;
    for i in 0..=steps {
        let frac = i as f32 / steps as f32;
        let t = lo + (hi - lo) * frac;
        let k = bezier_curvature_at(seg, t);
        if k > peak {
            peak = k;
        }
    }
    peak
}

/// Samples peak curvature across a cubic `BezierSegment` using `samples.max(4)` intervals.
pub fn bezier_max_curvature(seg: &BezierSegment, samples: usize) -> f32 {
    bezier_max_curvature_in_range(seg, 0.0, 1.0, samples)
}

/// Computes the maximum flyable speed `sqrt(lateral_accel / curvature)` clamped to `max_speed`.
pub fn max_turn_speed_for_curvature(curvature: f32, lateral_accel: f32, max_speed: f32) -> f32 {
    let cap = sanitize_nonneg(max_speed);
    if !curvature.is_finite() || curvature <= 1e-4 {
        return cap;
    }
    if !lateral_accel.is_finite() || lateral_accel <= 0.0 {
        return 0.0;
    }
    let v = (lateral_accel / curvature).sqrt();
    if v.is_finite() { v.min(cap) } else { cap }
}

fn find_nearest_segment_t(seg: &BezierSegment, pos: [f32; 2], start_t: f32) -> f32 {
    let t0 = if start_t.is_finite() {
        start_t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let t1 = (t0 + 0.50).min(1.0);
    const SAMPLES: u16 = 24;
    let mut best_t = t0;
    let mut best_dist_sq = f32::INFINITY;
    for i in 0..=SAMPLES {
        let frac = f32::from(i) / f32::from(SAMPLES);
        let t = t0 + (t1 - t0) * frac;
        let p = seg.evaluate(t);
        let dx = p[0] - pos[0];
        let dy = p[1] - pos[1];
        let d2 = dx * dx + dy * dy;
        if d2.is_finite() && d2 < best_dist_sq {
            best_dist_sq = d2;
            best_t = t;
        }
    }
    best_t
}

#[inline]
fn integrate_pose(transform: &mut SpaceTransform, velocity: &SpaceVelocity, dt_secs: f32) {
    transform.x += f64::from(velocity.vx) * f64::from(dt_secs);
    transform.y += f64::from(velocity.vy) * f64::from(dt_secs);
    transform.rotation = wrap_angle_pi(transform.rotation + velocity.angular_vel * dt_secs);
}

fn step_idle_damping(
    transform: &mut SpaceTransform,
    velocity: &mut SpaceVelocity,
    eff_linear_accel: f32,
    eff_angular_accel: f32,
    dt_secs: f32,
    config: &SpaceFlightConfig,
) {
    let lin_damp = sanitize_nonneg(config.idle_linear_damping);
    let ang_damp = sanitize_nonneg(config.idle_angular_damping);
    let a_damp = clamp_vec2_len(
        [-velocity.vx * lin_damp, -velocity.vy * lin_damp],
        eff_linear_accel,
    );
    let prev_vx = velocity.vx;
    let prev_vy = velocity.vy;
    velocity.vx += a_damp[0] * dt_secs;
    velocity.vy += a_damp[1] * dt_secs;
    if prev_vx * velocity.vx < 0.0 {
        velocity.vx = 0.0;
    }
    if prev_vy * velocity.vy < 0.0 {
        velocity.vy = 0.0;
    }
    if vec_len([velocity.vx, velocity.vy]) < 1e-2 {
        velocity.vx = 0.0;
        velocity.vy = 0.0;
    }

    let alpha_damp =
        (-velocity.angular_vel * ang_damp).clamp(-eff_angular_accel, eff_angular_accel);
    let prev_w = velocity.angular_vel;
    velocity.angular_vel += alpha_damp * dt_secs;
    if prev_w * velocity.angular_vel < 0.0 || velocity.angular_vel.abs() < 1e-3 {
        velocity.angular_vel = 0.0;
    }

    integrate_pose(transform, velocity, dt_secs);
}

fn advance_flight_plan_cursor(
    plan: &mut BezierFlightPlan,
    pos: [f32; 2],
    cur_speed: f32,
    arrival_radius: f32,
) {
    loop {
        let idx = usize::from(plan.active_segment);
        let Some(seg) = plan.segments.get(idx) else {
            plan.clear();
            break;
        };
        plan.segment_t = find_nearest_segment_t(seg, pos, plan.segment_t);
        let dist_to_p1 = vec_len([seg.p1[0] - pos[0], seg.p1[1] - pos[1]]);
        let is_fly_through = seg.target_speed > 0.0 && idx + 1 < plan.segments.len();
        let switch_radius = if is_fly_through {
            arrival_radius.max((cur_speed * 0.14).clamp(16.0, 90.0))
        } else {
            arrival_radius
        };
        let t_switch = if is_fly_through { 0.92 } else { 0.995 };
        if (dist_to_p1 <= switch_radius && plan.segment_t >= 0.7) || plan.segment_t >= t_switch {
            if idx + 1 >= plan.segments.len() {
                plan.clear();
                break;
            }
            plan.active_segment = (idx + 1) as u16;
            plan.segment_t = 0.0;
            continue;
        }
        break;
    }
}

fn resolve_desired_heading(
    facing_mode: FacingMode,
    transform: &SpaceTransform,
    tangent_dir: [f32; 2],
    target_positions: &HashMap<PersistentId, [f64; 2]>,
) -> f32 {
    let fallback = tangent_dir[1].atan2(tangent_dir[0]);
    match facing_mode {
        FacingMode::FollowTangent | FacingMode::LockTargetBearing(None) => fallback,
        FacingMode::LockTargetBearing(Some(target_pid)) => {
            let Some(&target_world) = target_positions.get(&target_pid) else {
                return fallback;
            };
            let dx = (target_world[0] - transform.x) as f32;
            let dy = (target_world[1] - transform.y) as f32;
            if dx.is_finite() && dy.is_finite() && (dx * dx + dy * dy) > 1e-6 {
                dy.atan2(dx)
            } else {
                fallback
            }
        }
    }
}

/// Advances one deterministic physics and autopilot substep (`dt_secs`) for a single ship.
#[allow(clippy::too_many_arguments)]
pub fn step_ship_space_flight(
    transform: &mut SpaceTransform,
    velocity: &mut SpaceVelocity,
    plan: &mut BezierFlightPlan,
    authority: ShipThrustAuthority,
    manning: &ShipStationManning,
    target_positions: &HashMap<PersistentId, [f64; 2]>,
    dt_secs: f32,
    config: &SpaceFlightConfig,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    sanitize_flight_state(transform, velocity);

    let thrusters_online = manning.helm_operational
        && authority.max_linear_accel.is_finite()
        && authority.max_linear_accel > 0.0;

    if !thrusters_online {
        // Active burns pause when Helm is unmanned/unpowered or Thrusters are offline;
        // ship coasts along its existing momentum.
        integrate_pose(transform, velocity, dt_secs);
        return;
    }

    let skill_mult = piloting_skill_multiplier(manning.best_piloting_skill);
    let eff_linear_accel = authority.max_linear_accel * skill_mult;
    let eff_angular_accel = authority.max_angular_accel * skill_mult;
    let max_speed = sanitize_nonneg(config.max_linear_speed).max(1.0);
    let max_omega = sanitize_nonneg(config.max_angular_speed).max(0.1);

    if !plan.is_active() {
        step_idle_damping(
            transform,
            velocity,
            eff_linear_accel,
            eff_angular_accel,
            dt_secs,
            config,
        );
        return;
    }

    let arrival_radius = sanitize_nonneg(config.waypoint_arrival_radius).max(2.0);
    let pos = [transform.x as f32, transform.y as f32];
    let pre_speed = vec_len([velocity.vx, velocity.vy]);
    advance_flight_plan_cursor(plan, pos, pre_speed, arrival_radius);

    if !plan.is_active() {
        integrate_pose(transform, velocity, dt_secs);
        return;
    }

    let idx = usize::from(plan.active_segment);
    let seg = plan.segments[idx];
    let seg_len = seg.approx_arc_length(12).max(1.0);
    let cur_speed = vec_len([velocity.vx, velocity.vy]);
    let nearest_pos = seg.evaluate(plan.segment_t);
    let cross_track = vec_len([nearest_pos[0] - pos[0], nearest_pos[1] - pos[1]]);
    let look_dist = (cur_speed * 0.65 + 48.0 + cross_track * 0.9).clamp(36.0, seg_len.max(36.0));
    let t_look = (plan.segment_t + (look_dist / seg_len).clamp(0.08, 0.65)).min(1.0);
    let target_pos = seg.evaluate(t_look);
    let to_target = [target_pos[0] - pos[0], target_pos[1] - pos[1]];
    let tangent_dir = normalize_or(
        seg.derivative(t_look),
        [transform.rotation.cos(), transform.rotation.sin()],
    );
    let move_dir = normalize_or(to_target, tangent_dir);

    let dist_to_p1 = vec_len([seg.p1[0] - pos[0], seg.p1[1] - pos[1]]);
    let a_brake = (eff_linear_accel * 0.90).max(1.0);
    let curve_factor =
        if config.curve_agility_factor.is_finite() && config.curve_agility_factor > 0.0 {
            config.curve_agility_factor
        } else {
            default_curve_agility_factor()
        };
    let a_curve = (eff_linear_accel * curve_factor).max(1.0);
    let local_k = bezier_curvature_at(&seg, plan.segment_t)
        .max(bezier_curvature_at(&seg, (plan.segment_t + t_look) * 0.5))
        .max(bezier_curvature_at(&seg, t_look));
    let v_curve = max_turn_speed_for_curvature(local_k, a_curve, max_speed).max(40.0);

    let seg_target_speed = sanitize_nonneg(seg.target_speed);
    let desired_speed = if seg_target_speed > 0.0 {
        let end_speed = seg_target_speed.min(max_speed);
        let start_speed = if idx > 0 {
            sanitize_nonneg(plan.segments[idx - 1].target_speed).min(max_speed)
        } else {
            // Starting segment: ramp smoothly from current speed toward end_speed along t_look.
            cur_speed.min(max_speed)
        };
        // Constant-acceleration velocity interpolation in normalized segment progress:
        // v(u) = sqrt(v0^2 + (v1^2 - v0^2) * u).
        let v_ramp = (start_speed * start_speed
            + (end_speed * end_speed - start_speed * start_speed) * t_look)
            .max(0.0)
            .sqrt();
        let v_brake = (end_speed * end_speed + 2.0 * a_brake * dist_to_p1).sqrt();
        let v_goal = if end_speed >= start_speed {
            v_ramp.max(cur_speed.min(end_speed))
        } else {
            v_ramp.min(v_brake)
        };
        v_goal.min(v_curve).min(max_speed)
    } else {
        // Stop waypoint: allow farther anchors to accelerate higher before braking smoothly to 0.
        let dist_peak = (a_brake * seg_len).sqrt();
        let cruise = sanitize_nonneg(config.default_cruise_speed)
            .max(dist_peak)
            .min(max_speed);
        let brake_speed = (2.0 * a_brake * dist_to_p1).sqrt();
        brake_speed.min(cruise).min(v_curve).min(max_speed)
    };

    let desired_vel = [move_dir[0] * desired_speed, move_dir[1] * desired_speed];
    let vel_err = [desired_vel[0] - velocity.vx, desired_vel[1] - velocity.vy];
    let a_cmd = clamp_vec2_len([vel_err[0] * 4.0, vel_err[1] * 4.0], eff_linear_accel);

    velocity.vx += a_cmd[0] * dt_secs;
    velocity.vy += a_cmd[1] * dt_secs;
    let clamped_vel = clamp_vec2_len([velocity.vx, velocity.vy], max_speed);
    velocity.vx = clamped_vel[0];
    velocity.vy = clamped_vel[1];

    transform.x += f64::from(velocity.vx) * f64::from(dt_secs);
    transform.y += f64::from(velocity.vy) * f64::from(dt_secs);

    // Follow the actual intercept/flight vector (`move_dir`) so off-path ships immediately turn
    // into their recovery arc back onto the spline instead of sliding sideways.
    let desired_rot =
        resolve_desired_heading(plan.facing_mode, transform, move_dir, target_positions);
    let (next_rot, next_omega) = steer_rotation(
        transform.rotation,
        velocity.angular_vel,
        desired_rot,
        eff_angular_accel,
        max_omega,
        dt_secs,
    );
    transform.rotation = next_rot;
    velocity.angular_vel = next_omega;
}

/// Wraps an angle in degrees into `(-180.0, 180.0]`.
#[inline]
pub fn wrap_deg_180(deg: f32) -> f32 {
    if !deg.is_finite() {
        return 0.0;
    }
    let wrapped = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped <= -180.0 { 180.0 } else { wrapped }
}

/// Wraps an angle in degrees into `[0.0, 360.0)`.
#[inline]
pub fn wrap_deg_360(mut deg: f32) -> f32 {
    if !deg.is_finite() {
        return 0.0;
    }
    deg = deg.rem_euclid(360.0);
    if deg >= 360.0 { 0.0 } else { deg }
}

/// Computes effective swivel arc `min(hardpoint.max_swivel_arc_deg, weapon.swivel_arc_deg)` (`ADR-007`).
#[inline]
pub fn effective_weapon_swivel_arc_deg(hp: &HardpointMount, spec: &WeaponSpec) -> f32 {
    let hp_arc = if hp.max_swivel_arc_deg.is_finite() {
        hp.max_swivel_arc_deg.clamp(0.0, 360.0)
    } else {
        0.0
    };
    let w_arc = if spec.swivel_arc_deg.is_finite() {
        spec.swivel_arc_deg.clamp(0.0, 360.0)
    } else {
        0.0
    };
    hp_arc.min(w_arc)
}

/// Computes reload-rate multiplier from `SkillType::Gunnery` skill level (`ADR-006`).
#[inline]
pub fn gunnery_reload_multiplier(skill_level: f32) -> f32 {
    1.0 + 0.08 * sanitize_skill_level(skill_level)
}

/// Computes turret slew-speed multiplier from `SkillType::Gunnery` skill level (`ADR-006`).
#[inline]
pub fn gunnery_slew_multiplier(skill_level: f32) -> f32 {
    1.0 + 0.10 * sanitize_skill_level(skill_level)
}

/// Deterministic angular dispersion in radians (smaller for `Fixed` and high `Gunnery`).
fn deterministic_gunnery_dispersion_rad(
    weapon_pid: PersistentId,
    shot_index: u64,
    skill_level: f32,
    mount_kind: MountKind,
) -> f32 {
    let clamped = sanitize_skill_level(skill_level);
    let mount_factor = match mount_kind {
        MountKind::Fixed => 0.5,
        MountKind::Turret => 1.0,
    };
    let max_spread = (0.024 * mount_factor) / (1.0 + 0.30 * clamped);
    let mut hash = weapon_pid
        .0
        .wrapping_mul(6364136223846793005)
        .wrapping_add(shot_index.wrapping_mul(1442695040888963407));
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58476d1ce4e5b9);
    hash ^= hash >> 27;
    let unit = ((hash & 0xffff) as f32) / 32767.5 - 1.0;
    unit * max_spread
}

/// Computes world-space intercept lead angle (radians) for a projectile of speed `proj_speed`.
pub fn compute_intercept_lead_angle_rad(
    shooter_pos: [f64; 2],
    proj_speed: f32,
    target_pos: [f64; 2],
    target_vel: [f32; 2],
) -> f32 {
    let rx = (target_pos[0] - shooter_pos[0]) as f32;
    let ry = (target_pos[1] - shooter_pos[1]) as f32;
    if !rx.is_finite() || !ry.is_finite() {
        return 0.0;
    }
    let dist = (rx * rx + ry * ry).sqrt();
    if dist < 1e-4 {
        return 0.0;
    }
    let vp = if proj_speed.is_finite() && proj_speed > 1.0 {
        proj_speed
    } else {
        return ry.atan2(rx);
    };
    let vx = if target_vel[0].is_finite() {
        target_vel[0]
    } else {
        0.0
    };
    let vy = if target_vel[1].is_finite() {
        target_vel[1]
    } else {
        0.0
    };

    let a = vx * vx + vy * vy - vp * vp;
    let b = 2.0 * (rx * vx + ry * vy);
    let c = rx * rx + ry * ry;

    let t = if a.abs() < 1e-3 {
        if b.abs() > 1e-3 && (-c / b) > 0.0 {
            -c / b
        } else {
            dist / vp
        }
    } else {
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            dist / vp
        } else {
            let sqrt_d = disc.sqrt();
            let t1 = (-b - sqrt_d) / (2.0 * a);
            let t2 = (-b + sqrt_d) / (2.0 * a);
            match (t1 > 0.0, t2 > 0.0) {
                (true, true) => t1.min(t2),
                (true, false) => t1,
                (false, true) => t2,
                (false, false) => dist / vp,
            }
        }
    };

    let t = t.clamp(0.0, 10.0);
    let aim_x = rx + vx * t;
    let aim_y = ry + vy * t;
    if aim_x * aim_x + aim_y * aim_y > 1e-6 {
        aim_y.atan2(aim_x)
    } else {
        ry.atan2(rx)
    }
}

/// Slews `current_deg` toward `desired_local_deg` inside `[mount_facing_deg - half_arc, mount_facing_deg + half_arc]`
/// by at most `max_slew_step_deg`, returning `(next_angle_deg, out_of_arc)`.
pub fn slew_turret_angle_deg(
    current_deg: f32,
    desired_local_deg: f32,
    mount_facing_deg: f32,
    effective_arc_deg: f32,
    max_slew_step_deg: f32,
) -> (f32, bool) {
    let clamped_arc = if effective_arc_deg.is_finite() {
        effective_arc_deg.clamp(0.0, 360.0)
    } else {
        0.0
    };
    let half_arc = clamped_arc * 0.5;
    let desired_offset = wrap_deg_180(desired_local_deg - mount_facing_deg);
    let full_circle = half_arc >= 179.9;
    let out_of_arc = !full_circle && desired_offset.abs() > half_arc + 1e-3;
    let step = sanitize_nonneg(max_slew_step_deg);

    if full_circle {
        let delta = wrap_deg_180(desired_local_deg - current_deg);
        let moved = if delta.abs() <= step {
            desired_local_deg
        } else {
            current_deg + delta.signum() * step
        };
        (wrap_deg_360(moved), false)
    } else {
        let cur_offset = wrap_deg_180(current_deg - mount_facing_deg).clamp(-half_arc, half_arc);
        let target_offset = desired_offset.clamp(-half_arc, half_arc);
        let diff = target_offset - cur_offset;
        let next_offset = if diff.abs() <= step {
            target_offset
        } else {
            cur_offset + diff.signum() * step
        };
        (wrap_deg_360(mount_facing_deg + next_offset), out_of_arc)
    }
}

/// Computes the world-space center of `grid_pos` on a ship at `ship_tf`.
pub fn hardpoint_world_position(
    ship_tf: &SpaceTransform,
    grid: &ShipInteriorGrid,
    grid_pos: GridPos,
) -> [f64; 2] {
    let w = f32::from(grid.width.max(1));
    let h = f32::from(grid.height.max(1));
    let lx = (f32::from(grid_pos.x()) - (w - 1.0) * 0.5) * TILE_WORLD_SIZE;
    let ly = ((h - 1.0) * 0.5 - f32::from(grid_pos.y())) * TILE_WORLD_SIZE;
    let (sin_r, cos_r) = ship_tf.rotation.sin_cos();
    [
        ship_tf.x + f64::from(lx * cos_r - ly * sin_r),
        ship_tf.y + f64::from(lx * sin_r + ly * cos_r),
    ]
}

/// Synchronizes a ship's `ShieldArcs` max capacity and recharge rate from active powered `Shield` submodules (`ADR-007`).
pub fn sync_ship_shield_arcs(
    hull: Option<&ShipHull>,
    grid: &ShipInteriorGrid,
    shields: &mut ShieldArcs,
    submodules: &[&Submodule],
    registry: Option<&DataRegistry>,
) {
    if valid_grid_dimensions(grid).is_none() {
        return;
    }

    let mut max_cap = 0.0_f32;
    let mut recharge = 0.0_f32;
    let mut delay = 0.0_f32;
    let mut active_count = 0_u32;

    for &sub in submodules {
        if sub.category != SubmoduleCategory::Shield || !is_submodule_powered_and_intact(grid, sub)
        {
            continue;
        }
        let Some(reg) = registry else {
            continue;
        };
        let Some(def) = reg.submodule(&sub.def_id) else {
            continue;
        };
        let Some(spec) = &def.shield_spec else {
            continue;
        };

        let (_, eff_mult) =
            submodule_thermal_multipliers(hull, sub, Some(def), grid, submodules, Some(reg));
        let throttle = if sub.thermal.overheated {
            OVERHEAT_THROTTLE_MULT
        } else {
            1.0
        };

        max_cap += sanitize_nonneg(spec.max_arc_capacity);
        recharge += sanitize_nonneg(spec.recharge_per_sec) * eff_mult * throttle;
        let sub_delay = sanitize_nonneg(spec.recharge_delay_secs);
        delay = if active_count == 0 {
            sub_delay
        } else {
            delay.min(sub_delay)
        };
        active_count += 1;
    }

    shields.recharge_per_sec = recharge;
    shields.recharge_delay_secs = delay;
    for kind in [
        ShieldArcKind::Fore,
        ShieldArcKind::Aft,
        ShieldArcKind::Port,
        ShieldArcKind::Starboard,
    ] {
        let arc = shields.arc_mut(kind);
        arc.max = max_cap;
        if !arc.current.is_finite() || arc.current < 0.0 {
            arc.current = 0.0;
        } else if arc.current > max_cap {
            arc.current = max_cap;
        }
    }
}

/// Advances directional shield recharge timers and regenerates depleted arcs (`ADR-007`).
pub fn step_shield_arcs(shields: &mut ShieldArcs, dt_secs: f32) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    let rate = sanitize_nonneg(shields.recharge_per_sec);
    for kind in [
        ShieldArcKind::Fore,
        ShieldArcKind::Aft,
        ShieldArcKind::Port,
        ShieldArcKind::Starboard,
    ] {
        let arc = shields.arc_mut(kind);
        if !arc.max.is_finite() || arc.max <= 0.0 {
            arc.max = 0.0;
            arc.current = 0.0;
            arc.recharge_delay_remaining = 0.0;
            continue;
        }
        if !arc.current.is_finite() || arc.current < 0.0 {
            arc.current = 0.0;
        }
        if !arc.recharge_delay_remaining.is_finite() || arc.recharge_delay_remaining < 0.0 {
            arc.recharge_delay_remaining = 0.0;
        }
        if arc.recharge_delay_remaining > 0.0 {
            if dt_secs <= arc.recharge_delay_remaining {
                arc.recharge_delay_remaining -= dt_secs;
            } else {
                let leftover = dt_secs - arc.recharge_delay_remaining;
                arc.recharge_delay_remaining = 0.0;
                if rate > 0.0 && arc.current < arc.max {
                    arc.current = (arc.current + rate * leftover).min(arc.max);
                }
            }
        } else if rate > 0.0 && arc.current < arc.max {
            arc.current = (arc.current + rate * dt_secs).min(arc.max);
        }
    }
}

/// Resolves an impact at `local_impact_angle_rad` against `shields`, draining the struck arc
/// and passing bleed-through + overflow damage to `hull_hp`.
pub fn apply_shield_and_hull_damage(
    shields: &mut ShieldArcs,
    hull_hp: &mut f32,
    local_impact_angle_rad: f32,
    raw_damage: f32,
    shield_penetration_mult: f32,
    shield_drain_mult: f32,
) -> (ShieldArcKind, f32) {
    let arc_kind = ShieldArcs::resolve_impact_arc(local_impact_angle_rad);
    let dmg = sanitize_nonneg(raw_damage);
    if dmg <= 0.0 {
        return (arc_kind, 0.0);
    }

    let bleed_ratio = if shield_penetration_mult.is_finite() {
        shield_penetration_mult.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let drain_mult = sanitize_nonneg(shield_drain_mult);
    let delay = sanitize_nonneg(shields.recharge_delay_secs);
    let arc = shields.arc_mut(arc_kind);

    let hull_dmg = if arc.current.is_finite() && arc.current > 0.0 {
        arc.recharge_delay_remaining = delay;
        let bleed = dmg * bleed_ratio;
        let absorbed_base = dmg - bleed;
        let drain_amount = absorbed_base * drain_mult;
        if drain_amount <= 0.0 {
            bleed
        } else if arc.current >= drain_amount {
            arc.current -= drain_amount;
            bleed
        } else {
            let absorbed_frac = (arc.current / drain_amount).clamp(0.0, 1.0);
            let overflow = absorbed_base * (1.0 - absorbed_frac);
            arc.current = 0.0;
            bleed + overflow
        }
    } else {
        dmg
    };

    if hull_hp.is_finite() {
        *hull_hp = (*hull_hp - hull_dmg).max(0.0);
    }
    (arc_kind, hull_dmg)
}

#[derive(Clone, Copy)]
struct TargetCandidate {
    pid: PersistentId,
    x: f64,
    y: f64,
    vx: f32,
    vy: f32,
    is_guided_ordnance: bool,
    is_small_craft: bool,
    max_hull_hp: f32,
}

#[derive(Clone, Copy)]
struct WeaponEvalSpec {
    mount_kind: MountKind,
    weapon_role: WeaponRole,
    mount_facing_deg: f32,
    effective_arc_deg: f32,
    slew_rate_deg_per_sec: f32,
    alignment_tolerance_deg: f32,
    damage_profile: DamageProfile,
    range: f32,
    projectile_speed: f32,
    cooldown_secs: f32,
    damage: f32,
    armor_penetration: f32,
    scar_impulse: f32,
    shield_penetration_mult: f32,
    shield_drain_mult: f32,
    heat_per_shot: f32,
}

fn candidate_in_arc(
    shooter_pos: [f64; 2],
    shooter_rot: f32,
    w_spec: WeaponEvalSpec,
    cand: TargetCandidate,
) -> bool {
    let half_arc = w_spec.effective_arc_deg * 0.5;
    if half_arc >= 179.9 {
        return true;
    }
    let lead_rad = compute_intercept_lead_angle_rad(
        shooter_pos,
        w_spec.projectile_speed,
        [cand.x, cand.y],
        [cand.vx, cand.vy],
    );
    let desired_local_deg = wrap_deg_360((lead_rad - shooter_rot).to_degrees());
    let diff = wrap_deg_180(desired_local_deg - w_spec.mount_facing_deg).abs();
    diff <= half_arc + 1e-3
}

fn candidate_dist_sq(shooter_pos: [f64; 2], cand: TargetCandidate) -> f64 {
    let dx = cand.x - shooter_pos[0];
    let dy = cand.y - shooter_pos[1];
    dx * dx + dy * dy
}

fn cmp_in_arc_then_closest(
    shooter_pos: [f64; 2],
    shooter_rot: f32,
    w_spec: WeaponEvalSpec,
    a: TargetCandidate,
    b: TargetCandidate,
) -> std::cmp::Ordering {
    let a_arc = candidate_in_arc(shooter_pos, shooter_rot, w_spec, a);
    let b_arc = candidate_in_arc(shooter_pos, shooter_rot, w_spec, b);
    b_arc.cmp(&a_arc).then_with(|| {
        candidate_dist_sq(shooter_pos, a).total_cmp(&candidate_dist_sq(shooter_pos, b))
    })
}

fn select_weapon_target(
    shooter_pos: [f64; 2],
    shooter_rot: f32,
    w_spec: WeaponEvalSpec,
    firing_mode: WeaponFiringMode,
    selected_target: Option<PersistentId>,
    candidates: &[TargetCandidate],
) -> Option<TargetCandidate> {
    match firing_mode {
        WeaponFiringMode::HoldFire => None,
        WeaponFiringMode::FocusTarget => {
            let pid = selected_target?;
            candidates.iter().copied().find(|c| c.pid == pid)
        }
        WeaponFiringMode::FireAtWill => {
            let range_sq = f64::from(w_spec.range) * f64::from(w_spec.range);
            let in_range = || {
                candidates
                    .iter()
                    .copied()
                    .filter(|c| candidate_dist_sq(shooter_pos, *c) <= range_sq)
            };

            match w_spec.weapon_role {
                WeaponRole::PointDefense => {
                    // 1. Interceptable Guided Ordnance first (preferring in-arc, then closest).
                    let best_ordnance =
                        in_range().filter(|c| c.is_guided_ordnance).min_by(|a, b| {
                            cmp_in_arc_then_closest(shooter_pos, shooter_rot, w_spec, *a, *b)
                        });
                    if best_ordnance.is_some() {
                        return best_ordnance;
                    }
                    // 2. Closest small craft / drone.
                    let best_small = in_range().filter(|c| c.is_small_craft).min_by(|a, b| {
                        cmp_in_arc_then_closest(shooter_pos, shooter_rot, w_spec, *a, *b)
                    });
                    if best_small.is_some() {
                        return best_small;
                    }
                }
                WeaponRole::AntiSmallCraft => {
                    let best_small = in_range().filter(|c| !c.is_guided_ordnance).min_by(|a, b| {
                        let a_arc = candidate_in_arc(shooter_pos, shooter_rot, w_spec, *a);
                        let b_arc = candidate_in_arc(shooter_pos, shooter_rot, w_spec, *b);
                        b_arc
                            .cmp(&a_arc)
                            .then_with(|| b.is_small_craft.cmp(&a.is_small_craft))
                            .then_with(|| {
                                candidate_dist_sq(shooter_pos, *a)
                                    .total_cmp(&candidate_dist_sq(shooter_pos, *b))
                            })
                    });
                    if best_small.is_some() {
                        return best_small;
                    }
                }
                WeaponRole::AntiLargeCraft => {
                    let best_large = in_range().filter(|c| !c.is_guided_ordnance).max_by(|a, b| {
                        let a_arc = candidate_in_arc(shooter_pos, shooter_rot, w_spec, *a);
                        let b_arc = candidate_in_arc(shooter_pos, shooter_rot, w_spec, *b);
                        a_arc
                            .cmp(&b_arc)
                            .then_with(|| a.max_hull_hp.total_cmp(&b.max_hull_hp))
                            .then_with(|| {
                                candidate_dist_sq(shooter_pos, *b)
                                    .total_cmp(&candidate_dist_sq(shooter_pos, *a))
                            })
                    });
                    if best_large.is_some() {
                        return best_large;
                    }
                }
                WeaponRole::AllPurpose => {
                    if let Some(sel_pid) = selected_target
                        && let Some(sel) =
                            in_range().find(|c| c.pid == sel_pid && !c.is_guided_ordnance)
                        && candidate_in_arc(shooter_pos, shooter_rot, w_spec, sel)
                    {
                        return Some(sel);
                    }
                }
            }

            // Fallback: closest non-ordnance target in range (preferring in-arc, then global selected).
            in_range()
                .filter(|c| !c.is_guided_ordnance)
                .min_by(|a, b| cmp_in_arc_then_closest(shooter_pos, shooter_rot, w_spec, *a, *b))
                .or_else(|| {
                    selected_target
                        .and_then(|pid| candidates.iter().copied().find(|c| c.pid == pid))
                })
        }
    }
}

/// Evaluates slewing, alignment, and firing for a single weapon (ship or drone), returning a newly
/// spawned `Projectile` if the shot fired this substep.
#[allow(clippy::too_many_arguments)]
fn step_weapon_mount_and_fire(
    owner_pid: PersistentId,
    weapon_pid: PersistentId,
    muzzle_pos: [f64; 2],
    owner_rot: f32,
    w_spec: WeaponEvalSpec,
    state: &mut WeaponHardpointState,
    operational: bool,
    base_flags: WeaponStatusFlags,
    gunnery_skill: f32,
    overheated: bool,
    selected_target: Option<PersistentId>,
    candidates: &[TargetCandidate],
    dt_secs: f32,
) -> Option<Projectile> {
    state.status_flags = base_flags;
    if overheated {
        state.status_flags.insert(WeaponStatusFlags::OVERHEATED);
    }

    let reload_mult = gunnery_reload_multiplier(gunnery_skill)
        * if overheated {
            OVERHEAT_THROTTLE_MULT
        } else {
            1.0
        };
    if !state.cooldown_remaining.is_finite() || state.cooldown_remaining < 0.0 {
        state.cooldown_remaining = 0.0;
    }
    if state.cooldown_remaining > 0.0 {
        state.cooldown_remaining = (state.cooldown_remaining - dt_secs * reload_mult).max(0.0);
    }

    if !operational || state.firing_mode == WeaponFiringMode::HoldFire {
        return None;
    }

    let target = select_weapon_target(
        muzzle_pos,
        owner_rot,
        w_spec,
        state.firing_mode,
        selected_target,
        candidates,
    )?;

    let lead_rad = compute_intercept_lead_angle_rad(
        muzzle_pos,
        w_spec.projectile_speed,
        [target.x, target.y],
        [target.vx, target.vy],
    );
    let desired_local_deg = wrap_deg_360((lead_rad - owner_rot).to_degrees());
    let half_arc = w_spec.effective_arc_deg * 0.5;

    let fire_local_deg =
        if w_spec.mount_kind == MountKind::Fixed && w_spec.slew_rate_deg_per_sec <= 0.0 {
            state.current_turret_angle_deg = wrap_deg_360(w_spec.mount_facing_deg);
            let diff = wrap_deg_180(desired_local_deg - w_spec.mount_facing_deg).abs();
            if diff > half_arc + 1e-3 || diff > w_spec.alignment_tolerance_deg + 1e-3 {
                state.status_flags.insert(WeaponStatusFlags::OUT_OF_ARC);
                return None;
            }
            desired_local_deg
        } else {
            let slew_rate = w_spec.slew_rate_deg_per_sec * gunnery_slew_multiplier(gunnery_skill);
            let (next_deg, out_of_arc) = slew_turret_angle_deg(
                state.current_turret_angle_deg,
                desired_local_deg,
                w_spec.mount_facing_deg,
                w_spec.effective_arc_deg,
                slew_rate * dt_secs,
            );
            state.current_turret_angle_deg = next_deg;
            if out_of_arc {
                state.status_flags.insert(WeaponStatusFlags::OUT_OF_ARC);
                return None;
            }
            let err = wrap_deg_180(desired_local_deg - state.current_turret_angle_deg).abs();
            if err > w_spec.alignment_tolerance_deg + 1e-3 {
                state.status_flags.insert(WeaponStatusFlags::SLEWING);
                return None;
            }
            state.current_turret_angle_deg
        };

    let dist = candidate_dist_sq(muzzle_pos, target).sqrt() as f32;
    if dist > w_spec.range || state.cooldown_remaining > 0.0 || !state.can_fire_when_ready() {
        return None;
    }

    let dispersion = deterministic_gunnery_dispersion_rad(
        weapon_pid,
        state.shots_fired,
        gunnery_skill,
        w_spec.mount_kind,
    );
    let fire_world_rad = owner_rot + fire_local_deg.to_radians() + dispersion;
    let (sin_f, cos_f) = fire_world_rad.sin_cos();

    state.cooldown_remaining = w_spec.cooldown_secs;
    state.shots_fired = state.shots_fired.saturating_add(1);

    let heat_impulse = match w_spec.damage_profile {
        DamageProfile::Thermal => w_spec.damage * DEFAULT_THERMAL_HEAT_PER_ENERGY,
        DamageProfile::Kinetic => 0.0,
    };

    Some(Projectile {
        owner_id: owner_pid,
        source_weapon_id: weapon_pid,
        target_id: Some(target.pid),
        damage_profile: w_spec.damage_profile,
        weapon_role: w_spec.weapon_role,
        x: muzzle_pos[0],
        y: muzzle_pos[1],
        vx: cos_f * w_spec.projectile_speed,
        vy: sin_f * w_spec.projectile_speed,
        damage: w_spec.damage,
        armor_penetration: w_spec.armor_penetration,
        scar_impulse: w_spec.scar_impulse,
        shield_penetration_mult: w_spec.shield_penetration_mult,
        shield_drain_mult: w_spec.shield_drain_mult,
        heat_impulse,
        remaining_range: w_spec.range,
        is_guided_ordnance: false,
        ordnance_hp: 0.0,
    })
}

fn drone_weapon_eval_spec(def: &DroneWeaponDef) -> WeaponEvalSpec {
    WeaponEvalSpec {
        mount_kind: def.mount_kind,
        weapon_role: def.weapon_role,
        mount_facing_deg: def.mount_facing_deg,
        effective_arc_deg: def.swivel_arc_deg.clamp(0.0, 360.0),
        slew_rate_deg_per_sec: def.slew_rate_deg_per_sec,
        alignment_tolerance_deg: def.alignment_tolerance_deg,
        damage_profile: def.damage_profile,
        range: def.range,
        projectile_speed: def.projectile_speed,
        cooldown_secs: def.cooldown_secs,
        damage: def.damage,
        armor_penetration: def.armor_penetration,
        scar_impulse: def.scar_impulse,
        shield_penetration_mult: def.shield_penetration_mult,
        shield_drain_mult: def.shield_drain_mult,
        heat_per_shot: def.heat_per_shot,
    }
}

fn ship_weapon_eval_spec(hp: &HardpointMount, spec: &WeaponSpec) -> WeaponEvalSpec {
    WeaponEvalSpec {
        mount_kind: spec.mount_kind,
        weapon_role: spec.weapon_role,
        mount_facing_deg: hp.mount_facing_deg,
        effective_arc_deg: effective_weapon_swivel_arc_deg(hp, spec),
        slew_rate_deg_per_sec: spec.slew_rate_deg_per_sec,
        alignment_tolerance_deg: spec.alignment_tolerance_deg,
        damage_profile: spec.damage_profile,
        range: spec.range,
        projectile_speed: spec.projectile_speed,
        cooldown_secs: spec.cooldown_secs,
        damage: spec.damage,
        armor_penetration: spec.armor_penetration,
        scar_impulse: spec.scar_impulse,
        shield_penetration_mult: spec.shield_penetration_mult,
        shield_drain_mult: spec.shield_drain_mult,
        heat_per_shot: spec.heat_per_shot,
    }
}

fn step_drone_flight(
    drone: &mut TargetDrone,
    tf: &mut SpaceTransform,
    vel: &mut SpaceVelocity,
    ship_targets: &[TargetCandidate],
    dt_secs: f32,
) {
    if drone.hull_hp <= 0.0 {
        vel.vx = 0.0;
        vel.vy = 0.0;
        vel.angular_vel = 0.0;
        return;
    }

    match drone.behavior {
        DroneBehavior::StationaryTarget => {
            vel.vx = 0.0;
            vel.vy = 0.0;
            vel.angular_vel = 0.0;
        }
        DroneBehavior::PatrolTurret => {
            let speed = sanitize_nonneg(drone.max_speed);
            if speed > 0.0 {
                let omega = speed / DRONE_PATROL_ORBIT_RADIUS;
                drone.patrol_phase_rad = wrap_angle_pi(drone.patrol_phase_rad + omega * dt_secs);
                let target_x = drone.patrol_anchor[0]
                    + f64::from(DRONE_PATROL_ORBIT_RADIUS * drone.patrol_phase_rad.cos());
                let target_y = drone.patrol_anchor[1]
                    + f64::from(DRONE_PATROL_ORBIT_RADIUS * drone.patrol_phase_rad.sin());
                let dx = (target_x - tf.x) as f32;
                let dy = (target_y - tf.y) as f32;
                let desired_dir = normalize_or(
                    [dx, dy],
                    [-drone.patrol_phase_rad.sin(), drone.patrol_phase_rad.cos()],
                );
                vel.vx = desired_dir[0] * speed;
                vel.vy = desired_dir[1] * speed;
                tf.x += f64::from(vel.vx) * f64::from(dt_secs);
                tf.y += f64::from(vel.vy) * f64::from(dt_secs);
                let desired_rot = desired_dir[1].atan2(desired_dir[0]);
                let max_turn = sanitize_nonneg(drone.turn_rate_deg_per_sec).to_radians() * dt_secs;
                let err = wrap_angle_pi(desired_rot - tf.rotation);
                tf.rotation = wrap_angle_pi(tf.rotation + err.clamp(-max_turn, max_turn));
            }
        }
        DroneBehavior::HostileGunship => {
            let nearest = ship_targets.iter().copied().min_by(|a, b| {
                candidate_dist_sq([tf.x, tf.y], *a).total_cmp(&candidate_dist_sq([tf.x, tf.y], *b))
            });
            let Some(target) = nearest else {
                vel.vx = 0.0;
                vel.vy = 0.0;
                return;
            };
            let dx = (target.x - tf.x) as f32;
            let dy = (target.y - tf.y) as f32;
            let dist = (dx * dx + dy * dy).sqrt();
            let to_target = normalize_or([dx, dy], [1.0, 0.0]);
            let strafe = [-to_target[1], to_target[0]];
            let move_dir = if dist > GUNSHIP_ENGAGE_MAX_DIST {
                normalize_or(
                    [
                        to_target[0] + strafe[0] * 0.35,
                        to_target[1] + strafe[1] * 0.35,
                    ],
                    to_target,
                )
            } else if dist < GUNSHIP_ENGAGE_MIN_DIST {
                normalize_or(
                    [
                        strafe[0] - to_target[0] * 0.4,
                        strafe[1] - to_target[1] * 0.4,
                    ],
                    strafe,
                )
            } else {
                strafe
            };

            let speed = sanitize_nonneg(drone.max_speed);
            vel.vx = move_dir[0] * speed;
            vel.vy = move_dir[1] * speed;
            tf.x += f64::from(vel.vx) * f64::from(dt_secs);
            tf.y += f64::from(vel.vy) * f64::from(dt_secs);

            let desired_rot = dy.atan2(dx);
            let max_turn = sanitize_nonneg(drone.turn_rate_deg_per_sec).to_radians() * dt_secs;
            let err = wrap_angle_pi(desired_rot - tf.rotation);
            tf.rotation = wrap_angle_pi(tf.rotation + err.clamp(-max_turn, max_turn));
        }
    }
}

/// Summary of tile, submodule, breach, fire, and conduit effects from a penetrating raycast.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PenetrationReport {
    pub tiles_hit: Vec<GridPos>,
    pub submodules_damaged: Vec<PersistentId>,
    pub remaining_energy: f32,
    pub total_tile_damage: f32,
    pub total_submodule_damage: f32,
    pub breaches_caused: u32,
    pub fires_ignited: u32,
    pub conduits_severed: u32,
    pub scars_inflicted: u32,
}

fn slab_intersect_aabb(
    origin: [f32; 2],
    dir: [f32; 2],
    min_b: [f32; 2],
    max_b: [f32; 2],
    t_min_init: f32,
    t_max_init: f32,
) -> Option<(f32, f32)> {
    let mut t_min = t_min_init;
    let mut t_max = t_max_init;
    for axis in 0..2 {
        let o = origin[axis];
        let d = dir[axis];
        let lo = min_b[axis];
        let hi = max_b[axis];
        if d.abs() <= 1e-8 {
            if o < lo || o > hi {
                return None;
            }
        } else {
            let inv_d = 1.0 / d;
            let mut t1 = (lo - o) * inv_d;
            let mut t2 = (hi - o) * inv_d;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            t_min = t_min.max(t1);
            t_max = t_max.min(t2);
            if t_min > t_max {
                return None;
            }
        }
    }
    if t_min.is_finite() && t_max.is_finite() {
        Some((t_min, t_max))
    } else {
        None
    }
}

/// Converts a world-space point and direction into ship-local continuous `ShipInteriorGrid`
/// coordinates (`tile (x, y)` spans `[x, x + 1) x [y, y + 1)`), inverting ship translation and rotation.
pub fn world_to_grid_ray(
    world_point: [f64; 2],
    world_dir: [f32; 2],
    ship_tf: &SpaceTransform,
    grid: &ShipInteriorGrid,
) -> Option<([f32; 2], [f32; 2])> {
    if valid_grid_dimensions(grid).is_none()
        || !ship_tf.x.is_finite()
        || !ship_tf.y.is_finite()
        || !ship_tf.rotation.is_finite()
        || !world_point[0].is_finite()
        || !world_point[1].is_finite()
        || !world_dir[0].is_finite()
        || !world_dir[1].is_finite()
    {
        return None;
    }

    let dir_len = (world_dir[0] * world_dir[0] + world_dir[1] * world_dir[1]).sqrt();
    if !dir_len.is_finite() || dir_len <= 1e-6 {
        return None;
    }
    let ndx = world_dir[0] / dir_len;
    let ndy = world_dir[1] / dir_len;

    let dx = (world_point[0] - ship_tf.x) as f32;
    let dy = (world_point[1] - ship_tf.y) as f32;
    let (sin_r, cos_r) = ship_tf.rotation.sin_cos();

    let lx = dx * cos_r + dy * sin_r;
    let ly = -dx * sin_r + dy * cos_r;
    let dlx = ndx * cos_r + ndy * sin_r;
    let dly = -ndx * sin_r + ndy * cos_r;

    let gx = lx / TILE_WORLD_SIZE + f32::from(grid.width) * 0.5;
    let gy = f32::from(grid.height) * 0.5 - ly / TILE_WORLD_SIZE;
    let dgx = dlx;
    let dgy = -dly;

    if !gx.is_finite() || !gy.is_finite() || !dgx.is_finite() || !dgy.is_finite() {
        return None;
    }
    Some(([gx, gy], [dgx, dgy]))
}

/// Traverses grid cells along a ray using bounded Amanatides-Woo DDA.
/// Returns cells in deterministic entry-to-exit order, clamped to `width`/`height` with finite/NaN guards.
pub fn raycast_grid_cells(
    origin: [f32; 2],
    dir: [f32; 2],
    width: u16,
    height: u16,
) -> Vec<GridPos> {
    if width == 0
        || height == 0
        || !origin[0].is_finite()
        || !origin[1].is_finite()
        || !dir[0].is_finite()
        || !dir[1].is_finite()
    {
        return Vec::new();
    }

    let len = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
    if !len.is_finite() || len <= 1e-6 {
        return Vec::new();
    }
    let dx = dir[0] / len;
    let dy = dir[1] / len;

    let wf = f32::from(width);
    let hf = f32::from(height);
    let Some((t_enter, t_exit)) =
        slab_intersect_aabb(origin, [dx, dy], [0.0, 0.0], [wf, hf], 0.0, f32::INFINITY)
    else {
        return Vec::new();
    };

    let eps = if t_exit > t_enter {
        1e-4_f32.min((t_exit - t_enter) * 0.25)
    } else {
        0.0
    };
    let t_start = t_enter + eps;
    let start_x = origin[0] + dx * t_start;
    let start_y = origin[1] + dy * t_start;

    let wi = i32::from(width);
    let hi = i32::from(height);
    let mut cx = (start_x.floor() as i32).clamp(0, wi - 1);
    let mut cy = (start_y.floor() as i32).clamp(0, hi - 1);

    let (step_x, mut t_max_x, t_delta_x) = if dx > 1e-7 {
        let next_bound = (cx + 1) as f32;
        (1, (next_bound - start_x) / dx, 1.0 / dx)
    } else if dx < -1e-7 {
        let next_bound = cx as f32;
        (-1, (next_bound - start_x) / dx, -1.0 / dx)
    } else {
        (0, f32::INFINITY, f32::INFINITY)
    };

    let (step_y, mut t_max_y, t_delta_y) = if dy > 1e-7 {
        let next_bound = (cy + 1) as f32;
        (1, (next_bound - start_y) / dy, 1.0 / dy)
    } else if dy < -1e-7 {
        let next_bound = cy as f32;
        (-1, (next_bound - start_y) / dy, -1.0 / dy)
    } else {
        (0, f32::INFINITY, f32::INFINITY)
    };

    if t_max_x.is_nan() {
        t_max_x = f32::INFINITY;
    }
    if t_max_y.is_nan() {
        t_max_y = f32::INFINITY;
    }

    let max_steps = usize::from(width)
        .saturating_add(usize::from(height))
        .min(MAX_RAYCAST_STEPS);
    let mut visited = Vec::with_capacity(max_steps.min(32));

    for _ in 0..max_steps {
        if cx < 0 || cy < 0 || cx >= wi || cy >= hi {
            break;
        }
        visited.push(GridPos(cx as u16, cy as u16));

        if !t_max_x.is_finite() && !t_max_y.is_finite() {
            break;
        }
        if t_max_x <= t_max_y {
            if step_x == 0 {
                break;
            }
            cx += step_x;
            t_max_x += t_delta_x;
        } else {
            if step_y == 0 {
                break;
            }
            cy += step_y;
            t_max_y += t_delta_y;
        }
    }

    visited
}

/// Applies exterior-to-interior projectile penetration across `ShipInteriorGrid` tiles and submodules
/// using a default `scar_impulse` (`0.35`).
#[allow(clippy::too_many_arguments)]
pub fn apply_projectile_interior_raycast(
    ship_pid: PersistentId,
    grid: &mut ShipInteriorGrid,
    ship_tf: &SpaceTransform,
    world_impact_point: [f64; 2],
    world_dir: [f32; 2],
    penetrating_energy: f32,
    armor_penetration: f32,
    damage_profile: DamageProfile,
    submodules: &mut [(&PersistentId, &mut Submodule)],
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_fire_oxidizer_pct: f32,
) -> PenetrationReport {
    apply_projectile_interior_raycast_with_scar(
        ship_pid,
        grid,
        ship_tf,
        world_impact_point,
        world_dir,
        penetrating_energy,
        armor_penetration,
        DEFAULT_RAYCAST_SCAR_IMPULSE,
        damage_profile,
        submodules,
        gas_defs,
        min_fire_oxidizer_pct,
    )
}

/// Applies exterior-to-interior projectile penetration across `ShipInteriorGrid` tiles and submodules,
/// accumulating persistent Deep Scar stress modulated by `post_armor_energy * scar_impulse`.
#[allow(clippy::too_many_arguments)]
pub fn apply_projectile_interior_raycast_with_scar(
    ship_pid: PersistentId,
    grid: &mut ShipInteriorGrid,
    ship_tf: &SpaceTransform,
    world_impact_point: [f64; 2],
    world_dir: [f32; 2],
    penetrating_energy: f32,
    armor_penetration: f32,
    scar_impulse: f32,
    damage_profile: DamageProfile,
    submodules: &mut [(&PersistentId, &mut Submodule)],
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_fire_oxidizer_pct: f32,
) -> PenetrationReport {
    apply_projectile_interior_raycast_impl(
        grid,
        ship_tf,
        world_impact_point,
        world_dir,
        penetrating_energy,
        armor_penetration,
        scar_impulse,
        damage_profile,
        gas_defs,
        min_fire_oxidizer_pct,
        &mut |tile_sub_pid, tile_damage| {
            let (_, sub) = submodules
                .iter_mut()
                .find(|(pid, s)| s.ship_id == ship_pid && **pid == tile_sub_pid)?;
            let cur_hp = sanitize_nonneg(sub.health);
            let next_hp = (cur_hp - tile_damage).max(0.0);
            sub.health = next_hp;
            Some(cur_hp - next_hp)
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn apply_projectile_interior_raycast_impl(
    grid: &mut ShipInteriorGrid,
    ship_tf: &SpaceTransform,
    world_impact_point: [f64; 2],
    world_dir: [f32; 2],
    penetrating_energy: f32,
    armor_penetration: f32,
    scar_impulse: f32,
    damage_profile: DamageProfile,
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_fire_oxidizer_pct: f32,
    damage_submodule: &mut impl FnMut(PersistentId, f32) -> Option<f32>,
) -> PenetrationReport {
    let mut report = PenetrationReport::default();
    let mut energy = sanitize_nonneg(penetrating_energy);
    if energy <= 0.0 {
        return report;
    }

    let Some((origin, dir)) = world_to_grid_ray(world_impact_point, world_dir, ship_tf, grid)
    else {
        return report;
    };

    let cells = raycast_grid_cells(origin, dir, grid.width, grid.height);
    if cells.is_empty() {
        return report;
    }

    let pen = if armor_penetration.is_finite() {
        armor_penetration.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let impulse = sanitize_nonneg(scar_impulse);
    let min_ox = sanitize_pct(min_fire_oxidizer_pct);

    for pos in cells {
        if energy <= 0.0 {
            break;
        }
        let Some(tile) = grid.get_mut(pos.x(), pos.y()) else {
            continue;
        };

        let cur_integrity = sanitize_nonneg(tile.integrity);
        let max_integrity = sanitize_nonneg(tile.max_integrity);
        let base_armor = sanitize_nonneg(tile.armor);
        let integrity_ratio = if max_integrity > 0.0 {
            (cur_integrity / max_integrity).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let effective_armor = base_armor * integrity_ratio * (1.0 - pen);
        let absorbed_by_armor = energy.min(effective_armor);
        let post_armor_energy = (energy - absorbed_by_armor).max(0.0);

        let pass_through_cost = match tile.kind {
            TileKind::HullWall | TileKind::Hardpoint => {
                WALL_EXTERIOR_PASS_COST_BASE * (1.0 - pen * EXTERIOR_PEN_COST_FACTOR)
            }
            TileKind::Airlock | TileKind::BulkheadDoor => {
                WALL_INTERIOR_PASS_COST_BASE * (1.0 - pen * INTERIOR_PEN_COST_FACTOR)
            }
            TileKind::Floor | TileKind::Corridor => {
                SUBMODULE_PASS_COST_BASE * (1.0 - pen * INTERIOR_PEN_COST_FACTOR)
            }
        };
        let tile_damage = post_armor_energy.min(pass_through_cost);
        let armor_chip = absorbed_by_armor * ARMOR_CHIP_INTEGRITY_FACTOR;
        let total_loss = tile_damage + armor_chip;

        tile.integrity = (cur_integrity - total_loss).max(0.0);
        report.tiles_hit.push(pos);
        report.total_tile_damage += total_loss;
        energy = (post_armor_energy - tile_damage).max(0.0);

        if post_armor_energy > 0.0 {
            // Breach severity (clamped 0.0..=1.0).
            let breach_mult = match damage_profile {
                DamageProfile::Kinetic => KINETIC_BREACH_MULT,
                DamageProfile::Thermal => THERMAL_BREACH_MULT,
            };
            let prev_breach = if tile.breach_severity.is_finite() {
                tile.breach_severity.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let breach_delta =
                (post_armor_energy * BREACH_ENERGY_SCALE * breach_mult).clamp(0.0, 1.0);
            if breach_delta > 0.0 {
                tile.breach_severity = (prev_breach + breach_delta).clamp(0.0, 1.0);
                report.breaches_caused += 1;
            }

            // Fire ignition (amplified for Thermal, gated on permeable tiles & oxidizer threshold).
            if is_tile_permeable(tile) && tile_oxidizer_pct(tile, gas_defs) >= min_ox {
                let fire_scale = match damage_profile {
                    DamageProfile::Thermal => THERMAL_FIRE_ENERGY_SCALE,
                    DamageProfile::Kinetic => KINETIC_FIRE_ENERGY_SCALE,
                };
                let fire_delta = (post_armor_energy * fire_scale).clamp(0.0, 100.0);
                if fire_delta > 0.0 {
                    let prev_fire = sanitize_pct(tile.fire_intensity);
                    tile.fire_intensity = (prev_fire + fire_delta).clamp(0.0, 100.0);
                    report.fires_ignited += 1;
                }
            }

            // Conduit severing (amplified for Kinetic and weakened by persistent Deep Scars).
            if tile.kind.supports_conduit() && tile.conduit_intact {
                let base_threshold = match damage_profile {
                    DamageProfile::Kinetic => KINETIC_CONDUIT_SEVER_THRESHOLD,
                    DamageProfile::Thermal => THERMAL_CONDUIT_SEVER_THRESHOLD,
                };
                let sever_threshold = base_threshold * tile.conduit_reliability();
                if post_armor_energy >= sever_threshold {
                    tile.conduit_intact = false;
                    report.conduits_severed += 1;
                }
            }

            // Deep Scar structural stress on heavy penetrating hits modulated by `scar_impulse`.
            if impulse > 0.0 && post_armor_energy >= IMPACT_SCAR_MIN_ENERGY {
                let scar_delta = post_armor_energy * impulse * IMPACT_SCAR_STRESS_SCALE;
                let gained = tile.add_scar_stress(scar_delta);
                report.scars_inflicted = report.scars_inflicted.saturating_add(u32::from(gained));
            }

            // Damage installed submodule on traversed tile.
            if let Some(tile_sub_pid) = tile.submodule_id
                && tile_damage > 0.0
                && let Some(applied) = damage_submodule(tile_sub_pid, tile_damage)
            {
                report.total_submodule_damage += applied;
                if !report.submodules_damaged.contains(&tile_sub_pid) {
                    report.submodules_damaged.push(tile_sub_pid);
                }
            }
        }
    }

    report.remaining_energy = energy;
    report
}

fn segment_intersects_circle(
    p0: [f64; 2],
    p1: [f64; 2],
    center: [f64; 2],
    radius: f32,
) -> Option<[f64; 2]> {
    let r = f64::from(radius.max(1.0));
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq <= 1e-9 {
        0.0
    } else {
        (((center[0] - p0[0]) * dx + (center[1] - p0[1]) * dy) / len_sq).clamp(0.0, 1.0)
    };
    let cx = p0[0] + dx * t;
    let cy = p0[1] + dy * t;
    let dist_sq = (cx - center[0]).powi(2) + (cy - center[1]).powi(2);
    if dist_sq <= r * r {
        Some([cx, cy])
    } else {
        None
    }
}

struct ShipObbHit {
    world_entry: [f64; 2],
    local_impact_angle_rad: f32,
}

fn segment_intersects_ship_obb(
    p0: [f64; 2],
    p1: [f64; 2],
    ship_tf: &SpaceTransform,
    grid: &ShipInteriorGrid,
) -> Option<ShipObbHit> {
    if valid_grid_dimensions(grid).is_none()
        || !ship_tf.x.is_finite()
        || !ship_tf.y.is_finite()
        || !ship_tf.rotation.is_finite()
        || !p0[0].is_finite()
        || !p0[1].is_finite()
        || !p1[0].is_finite()
        || !p1[1].is_finite()
    {
        return None;
    }
    let half_w = (f32::from(grid.width) * TILE_WORLD_SIZE * 0.5).max(24.0);
    let half_h = (f32::from(grid.height) * TILE_WORLD_SIZE * 0.5).max(24.0);
    let (sin_r, cos_r) = ship_tf.rotation.sin_cos();

    let dx0 = (p0[0] - ship_tf.x) as f32;
    let dy0 = (p0[1] - ship_tf.y) as f32;
    let lx0 = dx0 * cos_r + dy0 * sin_r;
    let ly0 = -dx0 * sin_r + dy0 * cos_r;

    let dx1 = (p1[0] - ship_tf.x) as f32;
    let dy1 = (p1[1] - ship_tf.y) as f32;
    let lx1 = dx1 * cos_r + dy1 * sin_r;
    let ly1 = -dx1 * sin_r + dy1 * cos_r;

    let seg_dir = [lx1 - lx0, ly1 - ly0];
    let (t_enter, _) = slab_intersect_aabb(
        [lx0, ly0],
        seg_dir,
        [-half_w, -half_h],
        [half_w, half_h],
        0.0,
        1.0,
    )?;
    let t_hit = t_enter.clamp(0.0, 1.0);
    let hit_lx = lx0 + seg_dir[0] * t_hit;
    let hit_ly = ly0 + seg_dir[1] * t_hit;
    let world_entry = [
        p0[0] + (p1[0] - p0[0]) * f64::from(t_hit),
        p0[1] + (p1[1] - p0[1]) * f64::from(t_hit),
    ];
    Some(ShipObbHit {
        world_entry,
        local_impact_angle_rad: hit_ly.atan2(hit_lx),
    })
}

type ShipRow<'a> = (
    &'a PersistentId,
    Mut<'a, ShipHull>,
    Option<Mut<'a, ShipInteriorGrid>>,
    Option<Mut<'a, ShipDeckplan>>,
    Mut<'a, SpaceTransform>,
    Mut<'a, SpaceVelocity>,
    Mut<'a, BezierFlightPlan>,
    Option<Mut<'a, ShieldArcs>>,
    Option<&'a CombatTargetState>,
);

type DroneRow<'a> = (
    Entity,
    &'a PersistentId,
    Mut<'a, TargetDrone>,
    Mut<'a, SpaceTransform>,
    Mut<'a, SpaceVelocity>,
    Mut<'a, ShieldArcs>,
);

type SubmoduleRow<'a> = (
    &'a PersistentId,
    Mut<'a, Submodule>,
    Option<Mut<'a, WeaponHardpointState>>,
    Option<&'a DeckplanSubmodulePose>,
);

type ExistingProjRow<'a> = (Entity, &'a PersistentId, Mut<'a, Projectile>);

#[derive(Default)]
struct SpaceSubstepScratch {
    ship_candidates: Vec<TargetCandidate>,
    drone_candidates: Vec<TargetCandidate>,
    ship_weapon_candidates: Vec<TargetCandidate>,
    ship_manning: Vec<ShipStationManning>,
    thermal_params: Vec<(f32, f32, bool)>,
    expired_existing_flags: Vec<bool>,
    pending_expired: Vec<bool>,
}

struct ProjectileStep {
    owner_id: PersistentId,
    damage: f32,
    is_guided_ordnance: bool,
    weapon_role: WeaponRole,
    p0: [f64; 2],
    p1: [f64; 2],
}

fn begin_projectile_step(proj: &mut Projectile, step_dt: f32) -> Option<ProjectileStep> {
    let speed = (proj.vx * proj.vx + proj.vy * proj.vy).sqrt();
    if !speed.is_finite()
        || speed <= 0.0
        || proj.remaining_range <= 0.0
        || (proj.is_guided_ordnance && proj.ordnance_hp <= 0.0)
    {
        return None;
    }

    let p0 = [proj.x, proj.y];
    let p1 = [
        proj.x + f64::from(proj.vx) * f64::from(step_dt),
        proj.y + f64::from(proj.vy) * f64::from(step_dt),
    ];
    proj.x = p1[0];
    proj.y = p1[1];
    proj.remaining_range -= speed * step_dt;

    Some(ProjectileStep {
        owner_id: proj.owner_id,
        damage: proj.damage,
        is_guided_ordnance: proj.is_guided_ordnance,
        weapon_role: proj.weapon_role,
        p0,
        p1,
    })
}

#[inline]
fn try_pd_intercept<'a>(
    proj_owner: PersistentId,
    proj_damage: f32,
    p0: [f64; 2],
    p1: [f64; 2],
    targets: impl Iterator<Item = (&'a mut Projectile, &'a mut bool)>,
    skip_idx: Option<usize>,
) -> bool {
    for (j, (other, expired)) in targets.enumerate() {
        if skip_idx == Some(j)
            || *expired
            || !other.is_guided_ordnance
            || other.ordnance_hp <= 0.0
            || other.owner_id == proj_owner
        {
            continue;
        }
        if segment_intersects_circle(p0, p1, [other.x, other.y], PD_ORDNANCE_INTERCEPT_RADIUS)
            .is_some()
        {
            other.ordnance_hp = (other.ordnance_hp - proj_damage).max(0.0);
            if other.ordnance_hp <= 0.0 {
                *expired = true;
            }
            return true;
        }
    }
    false
}

fn collect_step_candidates(
    ship_items: &[ShipRow<'_>],
    drone_items: &[DroneRow<'_>],
    existing_proj_items: &[ExistingProjRow<'_>],
    pending_projectiles: &[(PersistentId, Projectile)],
    target_positions: &mut HashMap<PersistentId, [f64; 2]>,
    scratch: &mut SpaceSubstepScratch,
) {
    for (pid, _, _, _, tf, _, _, _, _) in ship_items {
        target_positions.insert(**pid, [tf.x, tf.y]);
    }
    for (_, pid, drone, tf, _, _) in drone_items {
        if drone.hull_hp > 0.0 {
            target_positions.insert(**pid, [tf.x, tf.y]);
        }
    }

    scratch.ship_candidates.clear();
    scratch.ship_candidates.extend(
        ship_items
            .iter()
            .filter(|(_, hull, _, _, _, _, _, _, _)| hull.current_hull_hp > 0.0)
            .map(|(pid, hull, _, _, tf, vel, _, _, _)| TargetCandidate {
                pid: **pid,
                x: tf.x,
                y: tf.y,
                vx: vel.vx,
                vy: vel.vy,
                is_guided_ordnance: false,
                is_small_craft: matches!(hull.hull_class, HullClass::LightCourier),
                max_hull_hp: hull.base_hull_hp,
            }),
    );

    scratch.drone_candidates.clear();
    scratch.drone_candidates.extend(
        drone_items
            .iter()
            .filter(|(_, _, d, _, _, _)| d.hull_hp > 0.0)
            .map(|(_, pid, d, tf, vel, _)| TargetCandidate {
                pid: **pid,
                x: tf.x,
                y: tf.y,
                vx: vel.vx,
                vy: vel.vy,
                is_guided_ordnance: false,
                is_small_craft: !matches!(d.behavior, DroneBehavior::HostileGunship),
                max_hull_hp: d.max_hull_hp,
            }),
    );

    let mut push_ordnance = |pid: PersistentId, proj: &Projectile| {
        if proj.is_guided_ordnance && proj.ordnance_hp > 0.0 {
            scratch.drone_candidates.push(TargetCandidate {
                pid,
                x: proj.x,
                y: proj.y,
                vx: proj.vx,
                vy: proj.vy,
                is_guided_ordnance: true,
                is_small_craft: true,
                max_hull_hp: proj.ordnance_hp,
            });
        }
    };
    for ((_, pid, proj), expired) in existing_proj_items
        .iter()
        .zip(scratch.expired_existing_flags.iter())
    {
        if !*expired {
            push_ordnance(**pid, proj);
        }
    }
    for (pid, proj) in pending_projectiles {
        push_ordnance(*pid, proj);
    }
}

#[allow(clippy::too_many_arguments)]
fn step_ships_substep(
    ship_items: &mut [ShipRow<'_>],
    sub_items: &mut [SubmoduleRow<'_>],
    sub_indices_by_ship: &HashMap<PersistentId, Vec<usize>>,
    crew_by_ship: &HashMap<PersistentId, Vec<(&CrewMember, &CrewLocation)>>,
    scratch: &mut SpaceSubstepScratch,
    target_positions: &mut HashMap<PersistentId, [f64; 2]>,
    pending_projectiles: &mut Vec<(PersistentId, Projectile)>,
    registry: Option<&DataRegistry>,
    effective_cfg: &SpaceFlightConfig,
    atmo_config: &AtmosphereFireConfig,
    id_gen: &mut dyn FnMut() -> PersistentId,
    step_dt: f32,
) {
    scratch.ship_manning.clear();
    scratch.thermal_params.clear();

    // Pass 1 (immutable `sub_items`): resolve manning, thrust, shields, flight, and thermal params
    // while reusing a single pair of slice buffers across all ships in this substep.
    let mut ship_station_subs: Vec<(&PersistentId, &Submodule)> = Vec::new();
    let mut ship_subs_only: Vec<&Submodule> = Vec::new();
    for (ship_pid, hull, grid_opt, _, tf, vel, plan, shields_opt, _) in ship_items.iter_mut() {
        let ship_crew: &[(&CrewMember, &CrewLocation)] = crew_by_ship
            .get(*ship_pid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let ship_sub_indices: &[usize] = sub_indices_by_ship
            .get(*ship_pid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let Some(grid) = grid_opt.as_deref() else {
            target_positions.insert(**ship_pid, [tf.x, tf.y]);
            if let Some(shields) = shields_opt.as_deref_mut() {
                step_shield_arcs(shields, step_dt);
            }
            for _ in ship_sub_indices {
                scratch.thermal_params.push((0.0, 1.0, false));
            }
            scratch.ship_manning.push(ShipStationManning::default());
            continue;
        };

        ship_station_subs.clear();
        ship_subs_only.clear();
        for &sub_idx in ship_sub_indices {
            let (pid, sub, _, _) = &sub_items[sub_idx];
            ship_station_subs.push((*pid, &**sub));
            ship_subs_only.push(&**sub);
        }

        let manning = resolve_station_manning(**ship_pid, grid, &ship_station_subs, ship_crew);
        let authority =
            compute_ship_thrust_authority(hull, grid, &ship_subs_only, registry, effective_cfg);
        if let Some(shields) = shields_opt.as_deref_mut() {
            sync_ship_shield_arcs(Some(hull), grid, shields, &ship_subs_only, registry);
        }

        step_ship_space_flight(
            tf,
            vel,
            plan,
            authority,
            &manning,
            target_positions,
            step_dt,
            effective_cfg,
        );
        target_positions.insert(**ship_pid, [tf.x, tf.y]);

        if let Some(shields) = shields_opt.as_deref_mut() {
            step_shield_arcs(shields, step_dt);
        }

        for &sub_idx in ship_sub_indices {
            let (_, s, _, _) = &sub_items[sub_idx];
            let def = registry.and_then(|r| r.submodule(&s.def_id));
            let base_heat = def.map_or(0.0, |d| d.heat_generation);
            let (heat_mult, _) =
                submodule_thermal_multipliers(Some(hull), s, def, grid, &ship_subs_only, registry);
            let is_generating = match s.category {
                SubmoduleCategory::Reactor => s.active && s.health.is_finite() && s.health > 0.0,
                _ => is_submodule_powered_and_intact(grid, s),
            };
            scratch
                .thermal_params
                .push((base_heat, heat_mult, is_generating));
        }

        scratch.ship_manning.push(manning);
    }
    drop(ship_subs_only);
    drop(ship_station_subs);

    // Pass 2 (mutable `sub_items`): step submodule thermal load and weapon mounts/firing.
    let mut thermal_cursor = 0_usize;
    for (ship_idx, (ship_pid, hull, grid_opt, _, tf, _, _, _, target_state_opt)) in
        ship_items.iter_mut().enumerate()
    {
        let ship_sub_indices: &[usize] = sub_indices_by_ship
            .get(*ship_pid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let Some(grid) = grid_opt.as_deref_mut() else {
            thermal_cursor += ship_sub_indices.len();
            for &sub_idx in ship_sub_indices {
                let (_, sub, _, _) = &mut sub_items[sub_idx];
                let max_heat = sanitize_thermal_state(&mut sub.thermal);
                if sub.thermal.heat >= max_heat {
                    sub.thermal.overheated = true;
                }
                cool_and_clear_thermal_overheat(&mut sub.thermal, max_heat, step_dt);
            }
            continue;
        };
        let manning = &scratch.ship_manning[ship_idx];
        let ship_thermal =
            &scratch.thermal_params[thermal_cursor..thermal_cursor + ship_sub_indices.len()];
        thermal_cursor += ship_sub_indices.len();

        let selected_target = target_state_opt.and_then(|t| t.selected_target);
        scratch.ship_weapon_candidates.clear();
        scratch
            .ship_weapon_candidates
            .extend_from_slice(&scratch.drone_candidates);
        if let Some(sel_pid) = selected_target
            && !scratch
                .ship_weapon_candidates
                .iter()
                .any(|c| c.pid == sel_pid)
            && let Some(&other_ship) = scratch
                .ship_candidates
                .iter()
                .find(|c| c.pid == sel_pid && c.pid != **ship_pid)
        {
            scratch.ship_weapon_candidates.push(other_ship);
        }

        for (local_idx, &sub_idx) in ship_sub_indices.iter().enumerate() {
            let (sub_pid, sub, weapon_state_opt, _) = &mut sub_items[sub_idx];
            let (base_heat, heat_mult, is_generating) = ship_thermal[local_idx];

            step_submodule_thermal(
                sub,
                grid,
                base_heat,
                heat_mult,
                is_generating,
                step_dt,
                atmo_config,
                registry.map(|r| &r.gases),
            );

            if sub.category != SubmoduleCategory::Weapon {
                continue;
            }
            let Some(w_state) = weapon_state_opt.as_deref_mut() else {
                continue;
            };
            let Some(sub_def) = registry.and_then(|r| r.submodule(&sub.def_id)) else {
                continue;
            };
            let Some(w_spec_def) = &sub_def.weapon_spec else {
                continue;
            };
            let Some(hp) = sub
                .hardpoint_id
                .as_deref()
                .and_then(|id| hull.hardpoints.iter().find(|h| h.id == id))
            else {
                continue;
            };

            let mut base_flags = WeaponStatusFlags::NONE;
            let powered = is_submodule_powered_and_intact(grid, sub);
            if !powered {
                base_flags.insert(WeaponStatusFlags::NO_POWER);
            }
            let (manned, station_powered, gunnery_skill) = match w_spec_def.mount_kind {
                MountKind::Fixed => (
                    manning.fire_control_manned,
                    manning.fire_control_operational,
                    manning.best_gunnery_skill,
                ),
                MountKind::Turret => match manning.manned_weapon_stations.get(*sub_pid) {
                    Some(&skill) => (true, true, skill),
                    None => (false, true, 0.0),
                },
            };
            if !manned {
                base_flags.insert(WeaponStatusFlags::UNMANNED);
            } else if !station_powered {
                base_flags.insert(WeaponStatusFlags::NO_POWER);
            }

            let operational = powered && manned && station_powered;
            let muzzle_pos = hardpoint_world_position(tf, grid, hp.grid_pos);
            let eval_spec = ship_weapon_eval_spec(hp, w_spec_def);

            if let Some(proj) = step_weapon_mount_and_fire(
                **ship_pid,
                **sub_pid,
                muzzle_pos,
                tf.rotation,
                eval_spec,
                w_state,
                operational,
                base_flags,
                gunnery_skill,
                sub.thermal.overheated,
                selected_target,
                &scratch.ship_weapon_candidates,
                step_dt,
            ) {
                apply_submodule_heat_impulse(sub, eval_spec.heat_per_shot * heat_mult);
                pending_projectiles.push((id_gen(), proj));
            }
        }
    }
}

fn apply_drone_heat_impulse(drone: &mut TargetDrone, impulse: f32) {
    let mut thermal = ThermalState {
        heat: drone.thermal_heat,
        max_heat: DEFAULT_SUBMODULE_MAX_HEAT,
        overheated: drone.thermal_overheated,
    };
    apply_thermal_heat_impulse(&mut thermal, DEFAULT_SUBMODULE_MAX_HEAT, impulse);
    drone.thermal_heat = thermal.heat;
    drone.thermal_overheated = thermal.overheated;
}

fn step_drone_thermal(drone: &mut TargetDrone, dt_secs: f32) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    let mut thermal = ThermalState {
        heat: drone.thermal_heat,
        max_heat: DEFAULT_SUBMODULE_MAX_HEAT,
        overheated: drone.thermal_overheated,
    };
    let max_heat = sanitize_thermal_state(&mut thermal);
    if thermal.heat >= max_heat {
        thermal.overheated = true;
    }
    cool_and_clear_thermal_overheat(&mut thermal, max_heat, dt_secs);
    drone.thermal_heat = thermal.heat;
    drone.thermal_overheated = thermal.overheated;
}

#[allow(clippy::too_many_arguments)]
fn step_drones_substep(
    drone_items: &mut [DroneRow<'_>],
    destroyed_drones: &HashSet<Entity>,
    ship_candidates: &[TargetCandidate],
    target_positions: &mut HashMap<PersistentId, [f64; 2]>,
    pending_projectiles: &mut Vec<(PersistentId, Projectile)>,
    registry: Option<&DataRegistry>,
    id_gen: &mut dyn FnMut() -> PersistentId,
    step_dt: f32,
) {
    for (drone_ent, drone_pid, drone, tf, vel, shields) in drone_items {
        if destroyed_drones.contains(drone_ent) || drone.hull_hp <= 0.0 {
            continue;
        }
        step_drone_flight(drone, tf, vel, ship_candidates, step_dt);
        target_positions.insert(**drone_pid, [tf.x, tf.y]);
        step_shield_arcs(shields, step_dt);
        step_drone_thermal(drone, step_dt);

        let Some(drone_def) = registry.and_then(|r| r.drone(&drone.drone_def_id)) else {
            continue;
        };

        let weapon_count = drone_def.weapons.len().min(drone.weapon_states.len());
        for idx in 0..weapon_count {
            let eval_spec = drone_weapon_eval_spec(&drone_def.weapons[idx]);
            let overheated = drone.thermal_overheated;
            let w_state = &mut drone.weapon_states[idx];
            if let Some(proj) = step_weapon_mount_and_fire(
                **drone_pid,
                **drone_pid,
                [tf.x, tf.y],
                tf.rotation,
                eval_spec,
                w_state,
                true,
                WeaponStatusFlags::NONE,
                1.0,
                overheated,
                None,
                ship_candidates,
                step_dt,
            ) {
                apply_drone_heat_impulse(drone, eval_spec.heat_per_shot);
                pending_projectiles.push((id_gen(), proj));
            }
        }
    }
}

fn apply_projectile_shield_and_hull_damage(
    s_shields_opt: &mut Option<Mut<'_, ShieldArcs>>,
    hull: &mut ShipHull,
    local_impact_angle_rad: f32,
    proj: &Projectile,
) -> f32 {
    if let Some(s_shields) = s_shields_opt.as_deref_mut() {
        let (_, hd) = apply_shield_and_hull_damage(
            s_shields,
            &mut hull.current_hull_hp,
            local_impact_angle_rad,
            proj.damage,
            proj.shield_penetration_mult,
            proj.shield_drain_mult,
        );
        hd
    } else {
        let dmg = sanitize_nonneg(proj.damage);
        hull.current_hull_hp = (hull.current_hull_hp - dmg).max(0.0);
        dmg
    }
}

#[allow(clippy::too_many_arguments)]
fn step_projectile_against_targets(
    proj: &Projectile,
    p0: [f64; 2],
    p1: [f64; 2],
    drone_items: &mut [DroneRow<'_>],
    destroyed_drones: &mut HashSet<Entity>,
    ship_items: &mut [ShipRow<'_>],
    sub_items: &mut [SubmoduleRow<'_>],
    sub_indices_by_ship: &HashMap<PersistentId, Vec<usize>>,
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_fire_oxidizer_pct: f32,
    next_id: &mut dyn FnMut() -> PersistentId,
) -> bool {
    for (drone_ent, drone_pid, drone, d_tf, _, d_shields) in drone_items {
        if destroyed_drones.contains(drone_ent)
            || drone.hull_hp <= 0.0
            || **drone_pid == proj.owner_id
        {
            continue;
        }
        if let Some(hit_pt) = segment_intersects_circle(p0, p1, [d_tf.x, d_tf.y], drone.radius) {
            let world_ang = ((hit_pt[1] - d_tf.y) as f32).atan2((hit_pt[0] - d_tf.x) as f32);
            let local_ang = wrap_angle_pi(world_ang - d_tf.rotation);
            apply_shield_and_hull_damage(
                d_shields,
                &mut drone.hull_hp,
                local_ang,
                proj.damage,
                proj.shield_penetration_mult,
                proj.shield_drain_mult,
            );
            apply_drone_heat_impulse(drone, proj.heat_impulse);
            if drone.hull_hp <= 0.0 {
                destroyed_drones.insert(*drone_ent);
            }
            return false;
        }
    }

    for (ship_pid, hull, grid_opt, deckplan_opt, s_tf, _, _, s_shields_opt, _) in ship_items {
        if hull.current_hull_hp <= 0.0 || **ship_pid == proj.owner_id {
            continue;
        }
        let ship_sub_indices: &[usize] = sub_indices_by_ship
            .get(*ship_pid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        if let Some(deckplan) = deckplan_opt.as_deref_mut()
            && deckplan_has_geometry(deckplan)
        {
            let extra_pts: Vec<[f32; 2]> = ship_sub_indices
                .iter()
                .filter_map(|&idx| {
                    sub_items[idx]
                        .3
                        .filter(|pose| pose.ship_id == **ship_pid)
                        .map(|pose| pose.pos)
                })
                .collect();
            let hit_opt = segment_intersects_deckplan_bounds(p0, p1, s_tf, deckplan, &extra_pts);
            let Some((_world_entry, local_impact_angle_rad)) = hit_opt else {
                continue;
            };
            let hull_dmg = apply_projectile_shield_and_hull_damage(
                s_shields_opt,
                hull,
                local_impact_angle_rad,
                proj,
            );

            let mut ray_spiked_heat = false;
            if hull_dmg > 0.0 {
                let target_ship_pid = **ship_pid;
                let mut targets: Vec<(PersistentId, &DeckplanSubmodulePose, &mut Submodule)> =
                    Vec::with_capacity(ship_sub_indices.len());
                // Borrow disjoint `sub_items` entries cleanly via split-sorted indices.
                let mut sorted_sub_idxs: Vec<usize> = ship_sub_indices.to_vec();
                sorted_sub_idxs.sort_unstable();
                sorted_sub_idxs.dedup();
                let mut tail: &mut [SubmoduleRow<'_>] = sub_items;
                let mut base = 0_usize;
                for abs_idx in sorted_sub_idxs {
                    let rel = abs_idx - base;
                    let (_, rest) = tail.split_at_mut(rel);
                    let Some((item, after)) = rest.split_first_mut() else {
                        break;
                    };
                    if let Some(pose) = item.3
                        && item.1.ship_id == target_ship_pid
                        && pose.ship_id == target_ship_pid
                    {
                        targets.push((*item.0, pose, item.1.as_mut()));
                    }
                    tail = after;
                    base = abs_idx + 1;
                }
                // Cast from `p0` (strictly prior to hull entry along the exact same ray) so
                // `f64 -> f32 -> f64 -> f32` round-trip truncation on `world_entry` can never
                // skip the entry exterior `WallSegment`.
                let report = apply_projectile_deckplan_raycast_with_ids(
                    target_ship_pid,
                    deckplan,
                    s_tf,
                    p0,
                    [proj.vx, proj.vy],
                    hull_dmg,
                    proj.armor_penetration,
                    proj.scar_impulse,
                    proj.heat_impulse,
                    proj.damage_profile,
                    &mut targets,
                    gas_defs,
                    min_fire_oxidizer_pct,
                    &mut || next_id(),
                );
                ray_spiked_heat = report.heat_applied > 0.0;
            }
            if proj.heat_impulse > 0.0 && !ray_spiked_heat {
                let heat_scale = if hull_dmg > 0.0 {
                    1.0
                } else {
                    SHIELD_BLOCKED_HEAT_SCALE
                };
                let impulse = proj.heat_impulse * heat_scale;
                if let Some(sub_idx) = ship_sub_indices.iter().copied().find(|&idx| {
                    let s = &sub_items[idx].1;
                    s.ship_id == **ship_pid && s.active && s.health > 0.0
                }) {
                    apply_submodule_heat_impulse(&mut sub_items[sub_idx].1, impulse);
                }
            }
            return false;
        }

        let Some(grid) = grid_opt.as_deref_mut() else {
            continue;
        };
        if let Some(obb_hit) = segment_intersects_ship_obb(p0, p1, s_tf, grid) {
            let hull_dmg = apply_projectile_shield_and_hull_damage(
                s_shields_opt,
                hull,
                obb_hit.local_impact_angle_rad,
                proj,
            );
            if hull_dmg > 0.0 {
                let target_ship_pid = **ship_pid;
                apply_projectile_interior_raycast_impl(
                    grid,
                    s_tf,
                    obb_hit.world_entry,
                    [proj.vx, proj.vy],
                    hull_dmg,
                    proj.armor_penetration,
                    proj.scar_impulse,
                    proj.damage_profile,
                    gas_defs,
                    min_fire_oxidizer_pct,
                    &mut |tile_sub_pid, tile_damage| {
                        let sub_idx = ship_sub_indices.iter().copied().find(|&idx| {
                            let (pid, s, _, _) = &sub_items[idx];
                            s.ship_id == target_ship_pid && **pid == tile_sub_pid
                        })?;
                        let sub = &mut sub_items[sub_idx].1;
                        let cur_hp = sanitize_nonneg(sub.health);
                        let next_hp = (cur_hp - tile_damage).max(0.0);
                        sub.health = next_hp;
                        Some(cur_hp - next_hp)
                    },
                );
            }
            if proj.heat_impulse > 0.0 {
                let heat_scale = if hull_dmg > 0.0 {
                    1.0
                } else {
                    SHIELD_BLOCKED_HEAT_SCALE
                };
                let impulse = proj.heat_impulse * heat_scale;
                if let Some(sub_idx) = ship_sub_indices.iter().copied().find(|&idx| {
                    let s = &sub_items[idx].1;
                    s.ship_id == **ship_pid && s.active && s.health > 0.0
                }) {
                    apply_submodule_heat_impulse(&mut sub_items[sub_idx].1, impulse);
                }
            }
            return false;
        }
    }

    proj.remaining_range > 0.0 && (!proj.is_guided_ordnance || proj.ordnance_hp > 0.0)
}

#[allow(clippy::too_many_arguments)]
fn step_projectiles_substep(
    existing_proj_items: &mut [ExistingProjRow<'_>],
    expired_existing_flags: &mut [bool],
    pending_projectiles: &mut Vec<(PersistentId, Projectile)>,
    pending_expired: &mut Vec<bool>,
    drone_items: &mut [DroneRow<'_>],
    destroyed_drones: &mut HashSet<Entity>,
    ship_items: &mut [ShipRow<'_>],
    sub_items: &mut [SubmoduleRow<'_>],
    sub_indices_by_ship: &HashMap<PersistentId, Vec<usize>>,
    gas_defs: Option<&HashMap<String, GasDef>>,
    min_fire_oxidizer_pct: f32,
    next_id: &mut dyn FnMut() -> PersistentId,
    step_dt: f32,
) {
    pending_expired.clear();
    pending_expired.resize(pending_projectiles.len(), false);

    // Process existing projectiles first (already sorted by PersistentId), then pending spawns,
    // mutating in place without cloning any Projectile structs.
    for idx in 0..existing_proj_items.len() {
        if expired_existing_flags[idx] {
            continue;
        }
        let Some(step) = begin_projectile_step(&mut existing_proj_items[idx].2, step_dt) else {
            expired_existing_flags[idx] = true;
            continue;
        };

        let intercepted_ordnance =
            !step.is_guided_ordnance && step.weapon_role == WeaponRole::PointDefense && {
                try_pd_intercept(
                    step.owner_id,
                    step.damage,
                    step.p0,
                    step.p1,
                    existing_proj_items
                        .iter_mut()
                        .zip(expired_existing_flags.iter_mut())
                        .map(|((_, _, p), e)| (&mut **p, e)),
                    Some(idx),
                ) || try_pd_intercept(
                    step.owner_id,
                    step.damage,
                    step.p0,
                    step.p1,
                    pending_projectiles
                        .iter_mut()
                        .zip(pending_expired.iter_mut())
                        .map(|((_, p), e)| (p, e)),
                    None,
                )
            };

        let alive = if intercepted_ordnance {
            false
        } else {
            step_projectile_against_targets(
                &existing_proj_items[idx].2,
                step.p0,
                step.p1,
                drone_items,
                destroyed_drones,
                ship_items,
                sub_items,
                sub_indices_by_ship,
                gas_defs,
                min_fire_oxidizer_pct,
                next_id,
            )
        };
        let proj = &existing_proj_items[idx].2;
        if !(alive && (!proj.is_guided_ordnance || proj.ordnance_hp > 0.0)) {
            expired_existing_flags[idx] = true;
        }
    }

    for idx in 0..pending_projectiles.len() {
        if pending_expired[idx] {
            continue;
        }
        let Some(step) = begin_projectile_step(&mut pending_projectiles[idx].1, step_dt) else {
            pending_expired[idx] = true;
            continue;
        };

        let intercepted_ordnance =
            !step.is_guided_ordnance && step.weapon_role == WeaponRole::PointDefense && {
                try_pd_intercept(
                    step.owner_id,
                    step.damage,
                    step.p0,
                    step.p1,
                    existing_proj_items
                        .iter_mut()
                        .zip(expired_existing_flags.iter_mut())
                        .map(|((_, _, p), e)| (&mut **p, e)),
                    None,
                ) || try_pd_intercept(
                    step.owner_id,
                    step.damage,
                    step.p0,
                    step.p1,
                    pending_projectiles
                        .iter_mut()
                        .zip(pending_expired.iter_mut())
                        .map(|((_, p), e)| (p, e)),
                    Some(idx),
                )
            };

        let alive = if intercepted_ordnance {
            false
        } else {
            step_projectile_against_targets(
                &pending_projectiles[idx].1,
                step.p0,
                step.p1,
                drone_items,
                destroyed_drones,
                ship_items,
                sub_items,
                sub_indices_by_ship,
                gas_defs,
                min_fire_oxidizer_pct,
                next_id,
            )
        };
        let proj = &pending_projectiles[idx].1;
        if !(alive && (!proj.is_guided_ordnance || proj.ordnance_hp > 0.0)) {
            pending_expired[idx] = true;
        }
    }

    let mut keep_idx = 0;
    pending_projectiles.retain(|_| {
        let keep = !pending_expired[keep_idx];
        keep_idx += 1;
        keep
    });
}

/// `FixedUpdate` system simulating Semi-Newtonian 2D flight, Bezier autopilot, 4-arc shields,
/// weapon slewing/firing, per-submodule thermal load, projectiles, and drone combat AI
/// inside a unified lockstep substep loop (`ADR-006`, `ADR-007`, `ADR-008`).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn space_flight_system(
    mut commands: Commands,
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    config: Res<SpaceFlightConfig>,
    atmo_config: Option<Res<AtmosphereFireConfig>>,
    registry: Option<Res<DataRegistry>>,
    mut id_gen: Option<ResMut<PersistentIdGenerator>>,
    mut ships: Query<
        (
            &PersistentId,
            &mut ShipHull,
            Option<&mut ShipInteriorGrid>,
            Option<&mut ShipDeckplan>,
            &mut SpaceTransform,
            &mut SpaceVelocity,
            &mut BezierFlightPlan,
            Option<&mut ShieldArcs>,
            Option<&CombatTargetState>,
        ),
        Or<(With<ShipInteriorGrid>, With<ShipDeckplan>)>,
    >,
    mut drones: Query<
        (
            Entity,
            &PersistentId,
            &mut TargetDrone,
            &mut SpaceTransform,
            &mut SpaceVelocity,
            &mut ShieldArcs,
        ),
        Without<ShipHull>,
    >,
    other_targets: Query<
        (&PersistentId, &SpaceTransform),
        (Without<ShipHull>, Without<TargetDrone>),
    >,
    mut submodules: Query<(
        &PersistentId,
        &mut Submodule,
        Option<&mut WeaponHardpointState>,
        Option<&DeckplanSubmodulePose>,
    )>,
    crew: Query<(&CrewMember, &CrewLocation)>,
    mut projectiles: Query<(Entity, &PersistentId, &mut Projectile)>,
) {
    let Some((total_steps, step_dt)) =
        compute_substeps(time.delta_secs_f64(), &clock, config.max_substep_secs)
    else {
        return;
    };

    let mut target_positions: HashMap<PersistentId, [f64; 2]> = HashMap::new();
    for (pid, tf) in &other_targets {
        target_positions.insert(*pid, [tf.x, tf.y]);
    }

    let mut crew_by_ship: HashMap<PersistentId, Vec<(&CrewMember, &CrewLocation)>> = HashMap::new();
    for (member, loc) in &crew {
        crew_by_ship
            .entry(loc.ship_id)
            .or_default()
            .push((member, loc));
    }

    let mut ship_items: Vec<_> = ships.iter_mut().collect();
    ship_items.sort_by_key(|(pid, _, _, _, _, _, _, _, _)| pid.0);

    let mut drone_items: Vec<_> = drones.iter_mut().collect();
    drone_items.sort_by_key(|(_, pid, _, _, _, _)| pid.0);

    let mut sub_items: Vec<_> = submodules.iter_mut().collect();
    sub_items.sort_by_key(|(pid, _, _, _)| pid.0);

    let mut sub_indices_by_ship: HashMap<PersistentId, Vec<usize>> = HashMap::new();
    for (idx, (_, sub, _, _)) in sub_items.iter().enumerate() {
        sub_indices_by_ship
            .entry(sub.ship_id)
            .or_default()
            .push(idx);
    }

    let mut existing_proj_items: Vec<_> = projectiles.iter_mut().collect();
    existing_proj_items.sort_by_key(|(_, pid, _)| pid.0);

    let mut fallback_next_pid = 0_u64;
    if id_gen.is_none() {
        for (pid, _, _, dp_opt, _, _, _, _, _) in &ship_items {
            fallback_next_pid = fallback_next_pid.max(pid.0);
            if let Some(dp) = dp_opt {
                fallback_next_pid =
                    fallback_next_pid.max(next_fallback_deckplan_node_id(dp).saturating_sub(1));
            }
        }
        for (_, pid, _, _, _, _) in &drone_items {
            fallback_next_pid = fallback_next_pid.max(pid.0);
        }
        for (pid, _, _, _) in &sub_items {
            fallback_next_pid = fallback_next_pid.max(pid.0);
        }
        for (_, pid, _) in &existing_proj_items {
            fallback_next_pid = fallback_next_pid.max(pid.0);
        }
        fallback_next_pid = fallback_next_pid.saturating_add(1);
    }
    let mut alloc_id = || match id_gen.as_deref_mut() {
        Some(generator) => generator.allocate(),
        None => {
            let id = PersistentId(fallback_next_pid);
            fallback_next_pid = fallback_next_pid.saturating_add(1);
            id
        }
    };

    let mut scratch = SpaceSubstepScratch {
        expired_existing_flags: vec![false; existing_proj_items.len()],
        ..Default::default()
    };
    let mut pending_projectiles: Vec<(PersistentId, Projectile)> = Vec::new();
    let mut destroyed_drones: HashSet<Entity> = HashSet::new();

    let default_atmo_config = AtmosphereFireConfig::default();
    let atmo_cfg = atmo_config.as_deref().unwrap_or(&default_atmo_config);
    let mut effective_cfg = config.clone();
    if let Some(reg) = registry.as_deref() {
        let fc_factor = reg.flight_controls().agility_limit_factor;
        if fc_factor.is_finite() && fc_factor > 0.0 {
            effective_cfg.curve_agility_factor = fc_factor;
        }
    }

    for _ in 0..total_steps {
        collect_step_candidates(
            &ship_items,
            &drone_items,
            &existing_proj_items,
            &pending_projectiles,
            &mut target_positions,
            &mut scratch,
        );

        step_ships_substep(
            &mut ship_items,
            &mut sub_items,
            &sub_indices_by_ship,
            &crew_by_ship,
            &mut scratch,
            &mut target_positions,
            &mut pending_projectiles,
            registry.as_deref(),
            &effective_cfg,
            atmo_cfg,
            &mut alloc_id,
            step_dt,
        );

        step_drones_substep(
            &mut drone_items,
            &destroyed_drones,
            &scratch.ship_candidates,
            &mut target_positions,
            &mut pending_projectiles,
            registry.as_deref(),
            &mut alloc_id,
            step_dt,
        );

        step_projectiles_substep(
            &mut existing_proj_items,
            &mut scratch.expired_existing_flags,
            &mut pending_projectiles,
            &mut scratch.pending_expired,
            &mut drone_items,
            &mut destroyed_drones,
            &mut ship_items,
            &mut sub_items,
            &sub_indices_by_ship,
            registry.as_deref().map(|r| &r.gases),
            atmo_cfg.fire_combustion_min_o2_pct,
            &mut alloc_id,
            step_dt,
        );
    }

    for (idx, (ent, _, _)) in existing_proj_items.iter().enumerate() {
        if scratch.expired_existing_flags[idx] {
            commands.entity(*ent).despawn();
        }
    }
    for (pid, proj) in pending_projectiles {
        if !proj.is_guided_ordnance || proj.ordnance_hp > 0.0 {
            commands.spawn((pid, proj));
        }
    }
    for drone_ent in destroyed_drones {
        commands.entity(drone_ent).despawn();
    }
}
