//! Deterministic `FixedUpdate` Semi-Newtonian 2D flight physics, chained cubic Bezier
//! autopilot, and mandatory `Helm` / `FireControl` / `Weapon` station manning (`ADR-006`).

use crate::components::{
    BezierFlightPlan, BezierSegment, CrewLocation, CrewMember, CrewOrder, FacingMode, GridPos,
    PersistentId, ShipHull, ShipInteriorGrid, SkillType, SpaceTransform, SpaceVelocity, Submodule,
    SubmoduleCategory, ThrusterSpec,
};
use crate::resources::{DataRegistry, SimClock};
use crate::systems::atmosphere::{compute_substeps, sanitize_nonneg, valid_grid_dimensions};
use crate::systems::commands::BezierWaypoint;
use crate::systems::crew::is_tile_walkable;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::f32::consts::PI;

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
}

impl Default for SpaceFlightConfig {
    fn default() -> Self {
        Self {
            max_substep_secs: 1.0 / 32.0,
            thrust_accel_scale: 50.0,
            torque_accel_scale: 2.0,
            idle_linear_damping: 2.5,
            idle_angular_damping: 4.5,
            max_linear_speed: 450.0,
            max_angular_speed: 4.0,
            waypoint_arrival_radius: 16.0,
            default_cruise_speed: 140.0,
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

/// Returns `true` if `sub` is active, has positive finite health, and at least one occupied tile is powered.
pub fn is_submodule_powered_and_intact(grid: &ShipInteriorGrid, sub: &Submodule) -> bool {
    if !sub.active || !sub.health.is_finite() || sub.health <= 0.0 {
        return false;
    }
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
    for ty in sub.grid_pos.y()..end_y {
        for tx in sub.grid_pos.x()..end_x {
            if grid.get(tx, ty).is_some_and(|t| t.power_connected) {
                return true;
            }
        }
    }
    false
}

/// Computes maneuver responsiveness multiplier from `SkillType::Piloting` skill level.
#[inline]
pub fn piloting_skill_multiplier(skill_level: f32) -> f32 {
    let clamped = if skill_level.is_finite() {
        skill_level.clamp(0.0, 10.0)
    } else {
        0.0
    };
    0.75 + 0.10 * clamped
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
                let synergy_mult = def
                    .brand_synergy
                    .as_ref()
                    .filter(|syn| {
                        syn.efficiency_multiplier.is_finite()
                            && syn.efficiency_multiplier > 0.0
                            && (hull.manufacturer_id == syn.matching_manufacturer
                                || submodules.iter().any(|other| {
                                    other.ship_id == sub.ship_id
                                        && other.category == SubmoduleCategory::Reactor
                                        && other.active
                                        && other.health.is_finite()
                                        && other.health > 0.0
                                        && other.manufacturer_id == syn.matching_manufacturer
                                }))
                    })
                    .map_or(1.0, |syn| syn.efficiency_multiplier);
                (spec, synergy_mult)
            }
            None => (FALLBACK_THRUSTER_SPEC, 1.0),
        };

        total_thrust_kn += sanitize_nonneg(spec.thrust_kn) * synergy_mult;
        total_torque_knm += sanitize_nonneg(spec.angular_torque_knm) * synergy_mult;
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
fn wrap_angle_pi(mut angle: f32) -> f32 {
    if !angle.is_finite() {
        return 0.0;
    }
    while angle > PI {
        angle -= 2.0 * PI;
    }
    while angle < -PI {
        angle += 2.0 * PI;
    }
    angle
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
        let out_vec = [joint[0] - out[i].c2[0], joint[1] - out[i].c2[1]];
        if vec_len(out_vec) > 1e-4 {
            out[i + 1].c1 = [joint[0] + out_vec[0], joint[1] + out_vec[1]];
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

fn find_nearest_segment_t(seg: &BezierSegment, pos: [f32; 2], start_t: f32) -> f32 {
    let t0 = if start_t.is_finite() {
        start_t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let t1 = (t0 + 0.25).min(1.0);
    const SAMPLES: u16 = 16;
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

fn advance_flight_plan_cursor(plan: &mut BezierFlightPlan, pos: [f32; 2], arrival_radius: f32) {
    loop {
        let idx = usize::from(plan.active_segment);
        let Some(seg) = plan.segments.get(idx) else {
            plan.clear();
            break;
        };
        plan.segment_t = find_nearest_segment_t(seg, pos, plan.segment_t);
        let dist_to_p1 = vec_len([seg.p1[0] - pos[0], seg.p1[1] - pos[1]]);
        if (dist_to_p1 <= arrival_radius && plan.segment_t >= 0.7) || plan.segment_t >= 0.995 {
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
    advance_flight_plan_cursor(plan, pos, arrival_radius);

    if !plan.is_active() {
        integrate_pose(transform, velocity, dt_secs);
        return;
    }

    let idx = usize::from(plan.active_segment);
    let seg = plan.segments[idx];
    let seg_len = seg.approx_arc_length(12).max(1.0);
    let cur_speed = vec_len([velocity.vx, velocity.vy]);
    let look_dist = (cur_speed * 0.4 + 28.0).clamp(24.0, 120.0);
    let t_look = (plan.segment_t + (look_dist / seg_len).clamp(0.06, 0.40)).min(1.0);
    let target_pos = seg.evaluate(t_look);
    let to_target = [target_pos[0] - pos[0], target_pos[1] - pos[1]];
    let tangent_dir = normalize_or(
        seg.derivative(t_look),
        [transform.rotation.cos(), transform.rotation.sin()],
    );
    let move_dir = normalize_or(to_target, tangent_dir);

    let dist_to_p1 = vec_len([seg.p1[0] - pos[0], seg.p1[1] - pos[1]]);
    let seg_target_speed = sanitize_nonneg(seg.target_speed);
    let desired_speed = if seg_target_speed > 0.0 {
        let start_speed = if idx > 0 {
            let prev_spd = sanitize_nonneg(plan.segments[idx - 1].target_speed);
            if prev_spd > 0.0 {
                prev_spd
            } else {
                seg_target_speed
            }
        } else {
            seg_target_speed
        };
        let t = plan.segment_t.clamp(0.0, 1.0);
        (start_speed + (seg_target_speed - start_speed) * t).min(max_speed)
    } else {
        let cruise = sanitize_nonneg(config.default_cruise_speed).max(20.0);
        let brake_speed = (2.0 * eff_linear_accel * dist_to_p1).sqrt() * 0.85;
        brake_speed.min(cruise).min(max_speed)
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

    let desired_rot =
        resolve_desired_heading(plan.facing_mode, transform, tangent_dir, target_positions);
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

/// `FixedUpdate` system simulating Semi-Newtonian 2D flight and Bezier autopilot scaled by `SimClock`.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn space_flight_system(
    time: Res<Time<Fixed>>,
    clock: Res<SimClock>,
    config: Res<SpaceFlightConfig>,
    registry: Option<Res<DataRegistry>>,
    mut ships: Query<(
        &PersistentId,
        &ShipHull,
        &ShipInteriorGrid,
        &mut SpaceTransform,
        &mut SpaceVelocity,
        &mut BezierFlightPlan,
    )>,
    targets: Query<(&PersistentId, &SpaceTransform), Without<ShipHull>>,
    submodules: Query<(&PersistentId, &Submodule)>,
    crew: Query<(&CrewMember, &CrewLocation)>,
) {
    let Some((total_steps, step_dt)) =
        compute_substeps(time.delta_secs_f64(), &clock, config.max_substep_secs)
    else {
        return;
    };

    let mut target_positions: HashMap<PersistentId, [f64; 2]> = HashMap::new();
    for (pid, tf) in &targets {
        target_positions.insert(*pid, [tf.x, tf.y]);
    }
    for (pid, _, _, tf, _, _) in &ships {
        target_positions.insert(*pid, [tf.x, tf.y]);
    }

    let mut subs_by_ship: HashMap<PersistentId, Vec<(&PersistentId, &Submodule)>> = HashMap::new();
    for (pid, sub) in &submodules {
        subs_by_ship
            .entry(sub.ship_id)
            .or_default()
            .push((pid, sub));
    }

    let mut crew_by_ship: HashMap<PersistentId, Vec<(&CrewMember, &CrewLocation)>> = HashMap::new();
    for (member, loc) in &crew {
        crew_by_ship
            .entry(loc.ship_id)
            .or_default()
            .push((member, loc));
    }

    let mut ship_items: Vec<_> = ships.iter_mut().collect();
    ship_items.sort_by_key(|(pid, _, _, _, _, _)| pid.0);

    for (ship_pid, hull, grid, mut tf, mut vel, mut plan) in ship_items {
        let ship_station_subs: &[(&PersistentId, &Submodule)] =
            subs_by_ship.get(ship_pid).map(Vec::as_slice).unwrap_or(&[]);
        let ship_subs_only: Vec<&Submodule> = ship_station_subs.iter().map(|&(_, s)| s).collect();
        let ship_crew: &[(&CrewMember, &CrewLocation)] =
            crew_by_ship.get(ship_pid).map(Vec::as_slice).unwrap_or(&[]);

        let manning = resolve_station_manning(*ship_pid, grid, ship_station_subs, ship_crew);
        let authority = compute_ship_thrust_authority(
            hull,
            grid,
            &ship_subs_only,
            registry.as_deref(),
            &config,
        );

        for _ in 0..total_steps {
            step_ship_space_flight(
                &mut tf,
                &mut vel,
                &mut plan,
                authority,
                &manning,
                &target_positions,
                step_dt,
                &config,
            );
            target_positions.insert(*ship_pid, [tf.x, tf.y]);
        }
    }
}
