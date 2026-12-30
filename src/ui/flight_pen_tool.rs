//! Pure Pen-tool Bezier steering geometry, `FlightControlConfig` mapping, agility curvature
//! clamping, active-flight incoming-handle (`c2`) lock predicates, and colorblind-safe preview
//! rendering helpers (`docs/ARCHITECTURE.md` ADR-010, `docs/ART_BIBLE.md` §6,
//! `docs/UX_ACCESSIBILITY.md` §3).
//!
//! Incoming (`c2`) handles remain active under the hood scaled by ship acceleration and agility
//! while hidden from the player so routes are steered cleanly via anchor points + forward handles.

use crate::components::{
    BezierFlightPlan, BezierSegment, FacingMode, SpaceTransform, SpaceVelocity,
};
use crate::resources::{DataRegistry, FlightControlConfig};
use crate::systems::{
    SetBezierFlightPlan, bezier_max_curvature_in_range, max_turn_speed_for_curvature,
};
use crate::ui::flight_planner::{active_trimmed_segments, flight_palette, speed_pip_count};
use crate::ui::hud::hud_palette;
use crate::ui::ship_view::ShipRenderAssets;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};

const Z_PREVIEW_SPLINE: f32 = 11.15;
const Z_PREVIEW_HANDLE: f32 = 11.4;
const Z_PREVIEW_GLYPH: f32 = 11.6;
const PREVIEW_SPLINE_SAMPLES: usize = 16;

/// Minimum fly-through speed floor (u/s) when agility clamps a tight curve drag, ensuring
/// valid drags stay fly-through waypoints rather than collapsing to stops.
pub const MIN_AGILITY_SPEED_FLOOR: f32 = 20.0;

/// Normalized `plan.segment_t` threshold past which `segs[0].c2` locks against `segs[1].c1`
/// mirroring so editing the outgoing segment never whips the active curve behind the ship (#69).
pub const INCOMING_HANDLE_LOCK_T: f32 = 0.70;

/// World-unit distance to `segs[0].p1` inside which `segs[0].c2` locks against `segs[1].c1`
/// mirroring during active flight (#69).
pub const INCOMING_HANDLE_LOCK_RADIUS: f32 = 120.0;

/// Active Right-click/drag Pen-tool gesture state (presentation-only).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PenDragState {
    /// World-space waypoint anchor (`p3`) captured on Right-press.
    pub pivot: Vec2,
    /// Current world-space cursor position (`D`).
    pub current: Vec2,
    /// `true` when `Shift` is held to chain onto the active plan instead of replacing.
    pub chain: bool,
    /// `true` once `|D - P|` meets or exceeds `FlightControlConfig::drag_deadzone`.
    pub exceeded_deadzone: bool,
    /// Existing waypoint segment index under the press origin (removed on quick Right-click).
    pub clicked_waypoint: Option<usize>,
}

/// Pure, testable geometry and telemetry specification for a Pen-tool preview or committed segment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PenPreviewSpec {
    /// Resulting cubic Bezier segment terminating at `pivot` (`p1 = p3 = P`).
    pub segment: BezierSegment,
    /// Pressed waypoint anchor (`p3 = P`).
    pub pivot: Vec2,
    /// Hidden incoming buildup handle (`c2 = P - forward_handle_vec * incoming_ratio`).
    pub incoming_handle: Vec2,
    /// Forward exit-speed handle (`pivot + forward_handle_vec`).
    pub outgoing_handle: Vec2,
    /// Effective forward handle vector (clamped to ship agility when applicable).
    pub forward_handle_vec: Vec2,
    /// Incoming buildup handle length as a fraction of the forward handle length (`min..=max`).
    pub incoming_ratio: f32,
    /// Normalized drag direction (`None` for arrival/stop waypoints within deadzone).
    pub drag_dir: Option<Vec2>,
    /// Effective handle ring radius (`|forward_handle_vec|`) in world units.
    pub drag_len: f32,
    /// Clamped waypoint target speed derived from `FlightControlConfig` and ship agility.
    pub target_speed: f32,
    /// `true` when ship agility clamped the requested drag speed down for curve sharpness.
    pub agility_clamped: bool,
    /// Maximum flyable speed allowed for this curve's peak curvature when `ship_linear_accel` is known.
    pub agility_max_speed: Option<f32>,
    /// `true` when `|D - P| < config.drag_deadzone` (arrival/stop waypoint, `target_speed == 0`).
    pub is_stop: bool,
    /// `true` when chaining onto the existing active route (`Shift + Right-click/drag`).
    pub chain: bool,
}

/// Returns the loaded `FlightControlConfig` from `DataRegistry`, falling back to defaults.
#[inline]
pub fn resolve_flight_controls(catalog: Option<&DataRegistry>) -> FlightControlConfig {
    catalog.map(|r| *r.flight_controls()).unwrap_or_default()
}

/// Clamps `raw_speed` into `[config.min_speed, config.max_speed]` safely without panicking on NaN.
pub fn clamp_control_speed(raw_speed: f32, config: &FlightControlConfig) -> f32 {
    let min_s = if config.min_speed.is_finite() {
        config.min_speed.max(0.0)
    } else {
        0.0
    };
    let max_s = if config.max_speed.is_finite() {
        config.max_speed.max(min_s)
    } else {
        min_s.max(850.0)
    };
    if raw_speed.is_finite() {
        raw_speed.clamp(min_s, max_s)
    } else {
        min_s
    }
}

/// Computes the hidden incoming (backward) buildup handle length ratio relative to the forward
/// handle from the ship's linear acceleration authority (`u/s^2`).
/// Higher acceleration -> shorter buildup `%`; lower acceleration -> longer buildup `%`.
pub fn incoming_handle_ratio_for_accel(
    ship_linear_accel: Option<f32>,
    config: &FlightControlConfig,
) -> f32 {
    let min_r =
        if config.min_incoming_handle_ratio.is_finite() && config.min_incoming_handle_ratio > 0.0 {
            config.min_incoming_handle_ratio
        } else {
            0.25
        };
    let max_r = if config.max_incoming_handle_ratio.is_finite()
        && config.max_incoming_handle_ratio >= min_r
    {
        config.max_incoming_handle_ratio
    } else {
        min_r.max(1.0)
    };
    let ref_accel =
        if config.incoming_accel_reference.is_finite() && config.incoming_accel_reference > 0.0 {
            config.incoming_accel_reference
        } else {
            170.0
        };
    match ship_linear_accel {
        Some(a) if a.is_finite() && a > 1e-3 => (ref_accel / a).clamp(min_r, max_r),
        _ => max_r,
    }
}

/// Computes a smooth, pinch-free incoming (`c2`) handle length for a segment of length
/// `chord_len`, blending the acceleration-scaled forward handle with a chord-proportional
/// floor (`0.38..=0.58 * chord_len`) so shorter exit speeds never collapse the approach arc
/// into a sharp hairpin or diagonal shortcut, and long handles on short chords never loop backward.
pub fn smooth_incoming_handle_len(chord_len: f32, forward_len: f32, incoming_ratio: f32) -> f32 {
    let chord = if chord_len.is_finite() {
        chord_len.max(0.0)
    } else {
        0.0
    };
    let fwd = if forward_len.is_finite() {
        forward_len.max(0.0)
    } else {
        0.0
    };
    let ratio = if incoming_ratio.is_finite() && incoming_ratio > 0.0 {
        incoming_ratio
    } else {
        1.0
    };
    let min_len = chord * 0.38;
    let max_len = (chord * 0.58).max(min_len);
    (fwd * ratio).clamp(min_len, max_len)
}

/// Returns the effective lateral acceleration budgeted to curve planning (`u/s^2`).
pub fn effective_agility_accel(
    ship_linear_accel: Option<f32>,
    config: &FlightControlConfig,
) -> Option<f32> {
    let factor = if config.agility_limit_factor.is_finite() && config.agility_limit_factor > 0.0 {
        config.agility_limit_factor
    } else {
        1.15
    };
    ship_linear_accel
        .filter(|a| a.is_finite() && *a > 1e-3)
        .map(|a| a * factor)
}

/// Clamps a candidate speed/forward-handle pair against the ship's turning agility along `seg`.
/// Sharper turns cap at slower speeds, while slow turns and straightaways pass unclamped.
pub fn clamp_speed_and_handle_for_agility(
    seg: &BezierSegment,
    drag_dir: Vec2,
    requested_speed: f32,
    requested_forward_vec: Vec2,
    ship_linear_accel: Option<f32>,
    config: &FlightControlConfig,
) -> (f32, Vec2, bool, Option<f32>) {
    let Some(a_eff) = effective_agility_accel(ship_linear_accel, config) else {
        return (requested_speed, requested_forward_vec, false, None);
    };
    let max_speed = if config.max_speed.is_finite() {
        config.max_speed.max(0.0)
    } else {
        850.0
    };
    let min_speed = if config.min_speed.is_finite() {
        config.min_speed.max(0.0)
    } else {
        0.0
    };
    // Sample curvature on the approach into this anchor (`t in [0.65, 1.0]`) so a sharp exit
    // bend back at the previous anchor (`t near 0.0`) never caps a straightaway arrival speed;
    // the autopilot still throttles smoothly through mid-segment bends via live `v_curve`.
    let peak_k = bezier_max_curvature_in_range(seg, 0.65, 1.0, 8);
    let raw_v_max = max_turn_speed_for_curvature(peak_k, a_eff, max_speed);
    let v_limit = raw_v_max
        .max(MIN_AGILITY_SPEED_FLOOR.min(max_speed))
        .max(min_speed);
    if requested_speed <= v_limit + 0.5 {
        return (requested_speed, requested_forward_vec, false, Some(v_limit));
    }

    let speed_scale = if config.drag_distance_to_speed_scale.is_finite()
        && config.drag_distance_to_speed_scale > 1e-4
    {
        config.drag_distance_to_speed_scale
    } else {
        1.0
    };
    let handle_scale = if config.handle_length_scale.is_finite() && config.handle_length_scale > 0.0
    {
        config.handle_length_scale
    } else {
        1.0
    };
    let clamped_handle_len = (v_limit / speed_scale) * handle_scale;
    (v_limit, drag_dir * clamped_handle_len, true, Some(v_limit))
}

/// Result of clamping a waypoint's speed and forward/incoming handles against ship agility
/// and chord-proportional smoothing bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClampedWaypointHandles {
    pub target_speed: f32,
    pub forward_vec: Vec2,
    pub incoming_handle: Vec2,
    pub agility_clamped: bool,
    pub agility_max_speed: Option<f32>,
}

/// Shared pipeline computing a smooth incoming (`c2`) handle, clamping the requested speed
/// and forward handle against the ship's turning agility along the approach range, and
/// recomputing the final smoothed incoming handle without pinch collapse.
#[allow(clippy::too_many_arguments)]
pub fn resolve_agility_clamped_handles(
    base_seg: &BezierSegment,
    waypoint_pos: Vec2,
    drag_dir: Vec2,
    raw_speed: f32,
    raw_forward_vec: Vec2,
    chord_len: f32,
    incoming_ratio: f32,
    ship_linear_accel: Option<f32>,
    config: &FlightControlConfig,
) -> ClampedWaypointHandles {
    let raw_in_len =
        smooth_incoming_handle_len(chord_len, raw_forward_vec.length(), incoming_ratio);
    let candidate_c2 = waypoint_pos - drag_dir * raw_in_len;
    let mut candidate_seg = *base_seg;
    candidate_seg.c2 = [candidate_c2.x, candidate_c2.y];
    candidate_seg.target_speed = raw_speed;

    let (target_speed, forward_vec, agility_clamped, agility_max_speed) =
        clamp_speed_and_handle_for_agility(
            &candidate_seg,
            drag_dir,
            raw_speed,
            raw_forward_vec,
            ship_linear_accel,
            config,
        );

    let final_in_len = smooth_incoming_handle_len(chord_len, forward_vec.length(), incoming_ratio);
    let incoming_handle = waypoint_pos - drag_dir * final_in_len;
    ClampedWaypointHandles {
        target_speed,
        forward_vec,
        incoming_handle,
        agility_clamped,
        agility_max_speed,
    }
}

/// Returns `true` when the ship is approaching the upcoming waypoint (`segs[0].p1`) closely
/// enough that `segs[0].c2` must lock and decouple from `segs[1].c1` mirroring (#69).
pub fn is_incoming_c2_locked(plan: &BezierFlightPlan, ship_tf: &SpaceTransform) -> bool {
    let start_idx = usize::from(plan.active_segment);
    let Some(active_seg) = plan.segments.get(start_idx) else {
        return false;
    };
    if !plan.segment_t.is_finite() {
        return false;
    }
    if plan.segment_t >= INCOMING_HANDLE_LOCK_T {
        return true;
    }
    if plan.segment_t > 0.0 && ship_tf.x.is_finite() && ship_tf.y.is_finite() {
        let ship_pos = Vec2::new(ship_tf.x as f32, ship_tf.y as f32);
        let p1 = Vec2::from_array(active_seg.p1);
        if p1.is_finite() && ship_pos.distance(p1) <= INCOMING_HANDLE_LOCK_RADIUS {
            return true;
        }
    }
    false
}

/// Computes the pure Pen-tool preview/commit specification from a press pivot (`P`),
/// drag position (`D`), modifier (`chain`), ship linear acceleration (`u/s^2`), optional
/// previous waypoint forward handle vector, and `FlightControlConfig`.
#[allow(clippy::too_many_arguments)]
pub fn compute_pen_preview_spec_with_accel(
    ship_tf: &SpaceTransform,
    ship_vel: &SpaceVelocity,
    plan: &BezierFlightPlan,
    pivot: Vec2,
    drag_pos: Vec2,
    chain: bool,
    ship_linear_accel: Option<f32>,
    prev_forward_handle: Option<Vec2>,
    config: &FlightControlConfig,
) -> Option<PenPreviewSpec> {
    if !pivot.is_finite()
        || !drag_pos.is_finite()
        || !ship_tf.x.is_finite()
        || !ship_tf.y.is_finite()
    {
        return None;
    }

    let deadzone = if config.drag_deadzone.is_finite() {
        config.drag_deadzone.max(0.0)
    } else {
        0.0
    };
    let speed_scale = if config.drag_distance_to_speed_scale.is_finite() {
        config.drag_distance_to_speed_scale.max(0.0)
    } else {
        1.0
    };
    let handle_scale = if config.handle_length_scale.is_finite() && config.handle_length_scale > 0.0
    {
        config.handle_length_scale
    } else {
        1.0
    };

    let incoming_ratio = incoming_handle_ratio_for_accel(ship_linear_accel, config);
    let drag_vec = drag_pos - pivot;
    let drag_len = drag_vec.length();
    let is_stop = !drag_len.is_finite() || drag_len < deadzone;

    let existing_segs = if chain {
        active_trimmed_segments(plan)
    } else {
        Vec::new()
    };
    let actually_chained = chain && !existing_segs.is_empty();

    let (p0, c1) = if let Some(prev) = existing_segs.last() {
        let start = Vec2::from_array(prev.p1);
        let chord = pivot - start;
        let chord_len = chord.length();
        let chord_dir = if chord_len > 1e-3 {
            chord / chord_len
        } else {
            let rot = if ship_tf.rotation.is_finite() {
                ship_tf.rotation
            } else {
                0.0
            };
            Vec2::from_angle(rot)
        };
        let out_handle = if let Some(fwd) = prev_forward_handle
            && fwd.is_finite()
            && fwd.length_squared() > 1e-4
        {
            start + fwd
        } else {
            let prev_out = start - Vec2::from_array(prev.c2);
            if prev_out.length_squared() > 1e-4 {
                start + prev_out
            } else {
                start + chord_dir * (chord_len * 0.35).max(16.0)
            }
        };
        (start, out_handle)
    } else {
        let start = Vec2::new(ship_tf.x as f32, ship_tf.y as f32);
        let vel = if ship_vel.vx.is_finite() && ship_vel.vy.is_finite() {
            Vec2::new(ship_vel.vx, ship_vel.vy)
        } else {
            Vec2::ZERO
        };
        let chord = pivot - start;
        let chord_len = chord.length();
        let entry_dir = if vel.length_squared() > 1e-4 {
            vel.normalize()
        } else if chord_len > 1e-3 {
            chord / chord_len
        } else {
            let rot = if ship_tf.rotation.is_finite() {
                ship_tf.rotation
            } else {
                0.0
            };
            Vec2::from_angle(rot)
        };
        let h0 = (chord_len * 0.35).max(16.0);
        (start, start + entry_dir * h0)
    };

    if is_stop {
        let target_speed = clamp_control_speed(0.0, config);
        return Some(PenPreviewSpec {
            segment: BezierSegment {
                p0: [p0.x, p0.y],
                c1: [c1.x, c1.y],
                c2: [pivot.x, pivot.y],
                p1: [pivot.x, pivot.y],
                target_speed,
            },
            pivot,
            incoming_handle: pivot,
            outgoing_handle: pivot,
            forward_handle_vec: Vec2::ZERO,
            incoming_ratio,
            drag_dir: None,
            drag_len: 0.0,
            target_speed,
            agility_clamped: false,
            agility_max_speed: None,
            is_stop: true,
            chain: actually_chained,
        });
    }

    let drag_dir = drag_vec / drag_len;
    let chord_len = (pivot - p0).length();
    let raw_forward_vec = drag_vec * handle_scale;
    let raw_speed = clamp_control_speed(drag_len * speed_scale, config);
    let base_seg = BezierSegment {
        p0: [p0.x, p0.y],
        c1: [c1.x, c1.y],
        c2: [pivot.x, pivot.y],
        p1: [pivot.x, pivot.y],
        target_speed: raw_speed,
    };
    let clamped = resolve_agility_clamped_handles(
        &base_seg,
        pivot,
        drag_dir,
        raw_speed,
        raw_forward_vec,
        chord_len,
        incoming_ratio,
        ship_linear_accel,
        config,
    );
    let target_speed = clamped.target_speed;
    let forward_handle_vec = clamped.forward_vec;
    let agility_clamped = clamped.agility_clamped;
    let agility_max_speed = clamped.agility_max_speed;
    let incoming_handle = clamped.incoming_handle;
    let outgoing_handle = pivot + forward_handle_vec;
    let effective_len = forward_handle_vec.length();

    Some(PenPreviewSpec {
        segment: BezierSegment {
            p0: [p0.x, p0.y],
            c1: [c1.x, c1.y],
            c2: [incoming_handle.x, incoming_handle.y],
            p1: [pivot.x, pivot.y],
            target_speed,
        },
        pivot,
        incoming_handle,
        outgoing_handle,
        forward_handle_vec,
        incoming_ratio,
        drag_dir: Some(drag_dir),
        drag_len: effective_len,
        target_speed,
        agility_clamped,
        agility_max_speed,
        is_stop: false,
        chain: actually_chained,
    })
}

/// Computes the pure Pen-tool preview/commit specification using default `100%` incoming ratio
/// and no agility clamp.
pub fn compute_pen_preview_spec(
    ship_tf: &SpaceTransform,
    ship_vel: &SpaceVelocity,
    plan: &BezierFlightPlan,
    pivot: Vec2,
    drag_pos: Vec2,
    chain: bool,
    config: &FlightControlConfig,
) -> Option<PenPreviewSpec> {
    compute_pen_preview_spec_with_accel(
        ship_tf, ship_vel, plan, pivot, drag_pos, chain, None, None, config,
    )
}

/// Builds the `SetBezierFlightPlan` command for a completed Pen-tool Right-click/drag gesture,
/// preserving collinear `G1` tangent direction and independent accel-scaled handle lengths.
#[allow(clippy::too_many_arguments)]
pub fn build_pen_waypoint_command_with_accel(
    ship_entity: Entity,
    ship_tf: &SpaceTransform,
    ship_vel: &SpaceVelocity,
    plan: &BezierFlightPlan,
    pivot: Vec2,
    drag_pos: Vec2,
    chain: bool,
    ship_linear_accel: Option<f32>,
    prev_forward_handle: Option<Vec2>,
    config: &FlightControlConfig,
    facing_mode: FacingMode,
    decouple_first_joint: bool,
) -> Option<(SetBezierFlightPlan, PenPreviewSpec)> {
    let spec = compute_pen_preview_spec_with_accel(
        ship_tf,
        ship_vel,
        plan,
        pivot,
        drag_pos,
        chain,
        ship_linear_accel,
        prev_forward_handle,
        config,
    )?;
    let mut segs = if spec.chain {
        active_trimmed_segments(plan)
    } else {
        Vec::new()
    };
    segs.push(spec.segment);

    let cmd = SetBezierFlightPlan::from_segments_g1(
        ship_entity,
        segs,
        facing_mode,
        spec.chain && decouple_first_joint,
    );
    Some((cmd, spec))
}

/// Builds the `SetBezierFlightPlan` command for a completed Pen-tool Right-click/drag gesture.
/// Replaces the active plan by default; chains an additional waypoint when `chain` is `true`.
#[allow(clippy::too_many_arguments)]
pub fn build_pen_waypoint_command(
    ship_entity: Entity,
    ship_tf: &SpaceTransform,
    ship_vel: &SpaceVelocity,
    plan: &BezierFlightPlan,
    pivot: Vec2,
    drag_pos: Vec2,
    chain: bool,
    config: &FlightControlConfig,
    facing_mode: FacingMode,
    decouple_first_joint: bool,
) -> Option<SetBezierFlightPlan> {
    build_pen_waypoint_command_with_accel(
        ship_entity,
        ship_tf,
        ship_vel,
        plan,
        pivot,
        drag_pos,
        chain,
        None,
        None,
        config,
        facing_mode,
        decouple_first_joint,
    )
    .map(|(cmd, _)| cmd)
}

/// Spawns live Pen-tool preview spline (dashed for colorblind-safe preview distinction),
/// anchor point, forward-only handle vector (backward `c2` remains active under the hood),
/// agility-limited speed ring, numeric speed readout, and distinct stop vs. fly-through glyphs.
#[allow(clippy::too_many_arguments)]
pub fn spawn_pen_preview_visuals(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    spline_mat: Handle<ColorMaterial>,
    arm_mat: Handle<ColorMaterial>,
    highlight_mat: Handle<ColorMaterial>,
    pip_track_mat: Handle<ColorMaterial>,
    spec: &PenPreviewSpec,
    camera_scale: f32,
) {
    let scale = camera_scale.clamp(0.65, 3.5);
    let line_w = (3.0 * scale).clamp(2.2, 9.5);
    let arm_w = (2.0 * scale).clamp(1.5, 6.0);
    let node_sz = (15.0 * scale).clamp(11.0, 40.0);
    let handle_sz = (10.5 * scale).clamp(8.0, 28.0);

    // 1. Dashed preview spline so previews remain unmistakably distinct from committed paths.
    let mut prev = Vec2::from_array(spec.segment.evaluate(0.0));
    for step in 1..=PREVIEW_SPLINE_SAMPLES {
        let t = step as f32 / PREVIEW_SPLINE_SAMPLES as f32;
        let cur = Vec2::from_array(spec.segment.evaluate(t));
        if step % 2 == 1 {
            spawn_world_bar(
                parent,
                assets,
                spline_mat.clone(),
                prev,
                cur,
                line_w,
                Z_PREVIEW_SPLINE,
            );
        }
        prev = cur;
    }

    // 2. Waypoint anchor glyph: square = arrival/stop, octagon + forward handle = fly-through.
    //    The backward handle (`c2`) stays active internally from ship acceleration/agility
    //    but is intentionally hidden for a cleaner anchor + forward-handle interface.
    if spec.is_stop {
        parent.spawn((
            Mesh2d(assets.unit_square.clone()),
            MeshMaterial2d(highlight_mat.clone()),
            Transform::from_xyz(spec.pivot.x, spec.pivot.y, Z_PREVIEW_HANDLE + 0.05)
                .with_scale(Vec3::new(node_sz, node_sz, 1.0)),
        ));
    } else {
        parent.spawn((
            Mesh2d(assets.octagon.clone()),
            MeshMaterial2d(highlight_mat.clone()),
            Transform::from_xyz(spec.pivot.x, spec.pivot.y, Z_PREVIEW_HANDLE + 0.05)
                .with_scale(Vec3::new(node_sz, node_sz, 1.0)),
        ));

        // Forward handle arm & diamond only.
        spawn_world_bar(
            parent,
            assets,
            arm_mat,
            spec.pivot,
            spec.outgoing_handle,
            arm_w,
            Z_PREVIEW_SPLINE,
        );
        parent.spawn((
            Mesh2d(assets.rhombus.clone()),
            MeshMaterial2d(highlight_mat.clone()),
            Transform::from_xyz(
                spec.outgoing_handle.x,
                spec.outgoing_handle.y,
                Z_PREVIEW_HANDLE,
            )
            .with_scale(Vec3::new(handle_sz, handle_sz, 1.0)),
        ));

        if let Some(dir) = spec.drag_dir {
            let angle = dir.y.atan2(dir.x);
            let chev_pos = spec.pivot + dir * (node_sz * 0.85);
            parent.spawn((
                Mesh2d(assets.triangle_right.clone()),
                MeshMaterial2d(highlight_mat.clone()),
                Transform::from_xyz(chev_pos.x, chev_pos.y, Z_PREVIEW_GLYPH)
                    .with_rotation(Quat::from_rotation_z(angle))
                    .with_scale(Vec3::new(node_sz * 0.72, node_sz * 0.65, 1.0)),
            ));
        }

        // Speed-coupled ring (8 octagon bars) proportional to effective (agility-clamped) drag radius.
        let ring_r = spec.drag_len.max(12.0);
        let ring_w = (1.5 * scale).clamp(1.2, 4.5);
        for i in 0..8 {
            let a0 = (i as f32 / 8.0) * std::f32::consts::TAU;
            let a1 = ((i + 1) as f32 / 8.0) * std::f32::consts::TAU;
            let p_a = spec.pivot + Vec2::from_angle(a0) * ring_r;
            let p_b = spec.pivot + Vec2::from_angle(a1) * ring_r;
            spawn_world_bar(
                parent,
                assets,
                spline_mat.clone(),
                p_a,
                p_b,
                ring_w,
                Z_PREVIEW_SPLINE - 0.05,
            );
        }
    }

    // 3. Discrete speed pips & non-color-only text readout.
    let pip_count = speed_pip_count(spec.target_speed);
    let pip_w = (10.0 * scale).clamp(8.0, 26.0);
    let pip_h = (3.0 * scale).clamp(2.5, 8.0);
    let base_x = spec.pivot.x + (16.0 * scale).clamp(12.0, 38.0);
    let base_y = spec.pivot.y - (6.0 * scale).clamp(5.0, 16.0);
    let mode_tag = if spec.chain { "CHAIN" } else { "NEW" };

    if spec.is_stop {
        parent.spawn((
            Mesh2d(assets.unit_square.clone()),
            MeshMaterial2d(highlight_mat),
            Transform::from_xyz(base_x, spec.pivot.y, Z_PREVIEW_GLYPH).with_scale(Vec3::new(
                pip_w * 0.75,
                pip_w * 0.75,
                1.0,
            )),
        ));
    } else {
        for i in 0..4 {
            let y = base_y + (i as f32) * (pip_h * 1.45);
            let mat = if i < pip_count {
                highlight_mat.clone()
            } else {
                pip_track_mat.clone()
            };
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(mat),
                Transform::from_xyz(base_x, y, Z_PREVIEW_GLYPH)
                    .with_scale(Vec3::new(pip_w, pip_h, 1.0)),
            ));
        }
    }

    let label = if spec.is_stop {
        format!("[{mode_tag} | STOP] 0 u/s")
    } else if spec.agility_clamped {
        format!("[{mode_tag} | >>] {:.0} u/s [AGILITY]", spec.target_speed)
    } else {
        format!("[{mode_tag} | >>] {:.0} u/s", spec.target_speed)
    };
    parent.spawn((
        Text2d::new(label),
        TextFont {
            font_size: FontSize::Px((11.0 * scale.clamp(0.85, 1.8)).clamp(9.0, 19.0)),
            weight: FontWeight::BOLD,
            ..default()
        },
        TextColor(if spec.is_stop || spec.agility_clamped {
            flight_palette::HANDLE_HIGHLIGHT
        } else {
            hud_palette::TEXT_PRIMARY
        }),
        Transform::from_xyz(
            base_x + (54.0 * scale).clamp(40.0, 120.0),
            spec.pivot.y,
            Z_PREVIEW_GLYPH + 0.05,
        ),
    ));
}

/// Shared helper spawning an oriented 2D world-space bar mesh between `a` and `b`,
/// returning the spawned `Entity` so callers can attach optional marker components.
pub(crate) fn spawn_world_bar(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    mat: Handle<ColorMaterial>,
    a: Vec2,
    b: Vec2,
    thickness: f32,
    z: f32,
) -> Option<Entity> {
    let delta = b - a;
    let len = delta.length();
    if !len.is_finite() || len <= 0.5 {
        return None;
    }
    let mid = (a + b) * 0.5;
    let angle = delta.y.atan2(delta.x);
    Some(
        parent
            .spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(mat),
                Transform::from_xyz(mid.x, mid.y, z)
                    .with_rotation(Quat::from_rotation_z(angle))
                    .with_scale(Vec3::new(len, thickness, 1.0)),
            ))
            .id(),
    )
}
