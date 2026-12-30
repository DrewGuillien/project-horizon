//! Interactive Bezier Flight Planner UI, world-space spline/handle/facing/speed-pip
//! renderer, semi-transparent actual-velocity ghost vector, and tactical flight HUD.
//!
//! Strictly decoupled from simulation mutation: reads `SpaceTransform`, `SpaceVelocity`,
//! `BezierFlightPlan`, `CombatTargetState`, `ShipInteriorGrid`, `Submodule`, and `CrewMember`
//! immutably and emits `SetBezierFlightPlan` / `ClearBezierFlightPlan` command messages.

use crate::components::{
    BezierFlightPlan, BezierSegment, CombatTargetState, CrewLocation, CrewMember, FacingMode,
    PersistentId, ShipHull, ShipInteriorGrid, SpaceTransform, SpaceVelocity, Submodule,
    SubmoduleCategory,
};
use crate::resources::DataRegistry;
use crate::systems::{
    BezierWaypoint, ClearBezierFlightPlan, SetBezierFlightPlan, SpaceFlightConfig,
    compute_ship_thrust_authority, resolve_station_manning,
};
use crate::ui::camera::{CameraRig, CameraZoomMode, MainCamera};
use crate::ui::flight_pen_tool::{
    PenDragState, build_pen_waypoint_command_with_accel, clamp_control_speed,
    clamp_speed_and_handle_for_agility, compute_pen_preview_spec_with_accel,
    incoming_handle_ratio_for_accel, is_incoming_c2_locked, resolve_flight_controls,
    smooth_incoming_handle_len, spawn_pen_preview_visuals,
};
use crate::ui::hud::hud_palette;
use crate::ui::ship_view::{
    ShipRenderAssets, StationAlertKind, StationBadgeSpec, TILE_SIZE, classify_station_alert,
    resolve_ship_world_transform,
};
use crate::ui::tile_picker::{
    HudInputBlocker, HudPointerBlockers, primary_cursor_world_2d, world_to_ship_grid_pos,
};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Pressed};
use bevy::ui_widgets::{Activate, Button, observe};
use bevy::window::PrimaryWindow;

const Z_BEZIER_SPLINE: f32 = 11.0;
const Z_BEZIER_HANDLE: f32 = 11.3;
const Z_BEZIER_GLYPH: f32 = 11.5;
const Z_VELOCITY_GHOST: f32 = 11.2;

const SPLINE_SAMPLES_PER_SEG: usize = 16;
const MIN_WAYPOINT_SPEED: f32 = 0.0;
const MAX_WAYPOINT_SPEED: f32 = 850.0;
const WAYPOINT_SPEED_STEP: f32 = 25.0;
const DEFAULT_WAYPOINT_SPEED: f32 = 160.0;

/// Okabe-Ito colorblind-safe colors for the Bezier Flight Planner and velocity ghost.
pub mod flight_palette {
    use bevy::prelude::Color;

    pub const SPLINE_ACTIVE: Color = Color::srgb(0.34, 0.71, 0.91); // Sky blue #56B4E9
    pub const SPLINE_NEXT: Color = Color::srgb(0.00, 0.62, 0.45); // Teal #009E73
    pub const HANDLE_ARM: Color = Color::srgba(0.65, 0.75, 0.88, 0.55);
    pub const CONTROL_HANDLE: Color = Color::srgb(0.90, 0.62, 0.00); // Orange #E69F00
    pub const HANDLE_HIGHLIGHT: Color = Color::srgb(0.94, 0.89, 0.26); // Yellow #F0E442
    pub const WAYPOINT_NODE: Color = Color::srgb(0.00, 0.62, 0.45);
    pub const FACING_TANGENT: Color = Color::srgb(0.34, 0.71, 0.91);
    pub const FACING_LOCK: Color = Color::srgb(0.80, 0.47, 0.65); // Reddish purple #CC79A7
    pub const VELOCITY_GHOST: Color = Color::srgba(0.34, 0.71, 0.91, 0.46);
    pub const VELOCITY_GHOST_DRIFT: Color = Color::srgba(0.94, 0.89, 0.26, 0.52);
    pub const SPEED_PIP_TRACK: Color = Color::srgba(0.05, 0.07, 0.11, 0.90);
}

/// Identifies a draggable node on an active `BezierFlightPlan`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BezierDragTarget {
    /// Segment `usize` endpoint `p1` (waypoint anchor).
    Endpoint(usize),
    /// Segment `usize` outgoing tangent handle `c1` (forward handle of previous waypoint).
    Control1(usize),
    /// Segment `usize` incoming tangent handle `c2` (hidden/managed automatically in UI).
    Control2(usize),
    /// Virtual forward handle on the final fly-through waypoint `usize`.
    TailForward(usize),
}

impl BezierDragTarget {
    /// Returns the segment index associated with this node.
    pub const fn segment_index(self) -> usize {
        match self {
            Self::Endpoint(i) | Self::Control1(i) | Self::Control2(i) | Self::TailForward(i) => i,
        }
    }

    /// Rebases a `plan.segments` index into `0..remaining` relative to `start_idx`.
    pub const fn rebase(self, start_idx: usize) -> Self {
        match self {
            Self::Endpoint(i) => Self::Endpoint(i.saturating_sub(start_idx)),
            Self::Control1(i) => Self::Control1(i.saturating_sub(start_idx)),
            Self::Control2(i) => Self::Control2(i.saturating_sub(start_idx)),
            Self::TailForward(i) => Self::TailForward(i.saturating_sub(start_idx)),
        }
    }

    /// Offsets a rebased index back into `plan.segments` by `start_idx`.
    pub const fn offset(self, start_idx: usize) -> Self {
        match self {
            Self::Endpoint(i) => Self::Endpoint(i.saturating_add(start_idx)),
            Self::Control1(i) => Self::Control1(i.saturating_add(start_idx)),
            Self::Control2(i) => Self::Control2(i.saturating_add(start_idx)),
            Self::TailForward(i) => Self::TailForward(i.saturating_add(start_idx)),
        }
    }
}

/// Presentation-only state for the interactive Bezier Flight Planner.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct FlightPlannerState {
    pub default_target_speed: f32,
    /// Selected waypoint index rebased to `0..remaining_segments` (relative to `plan.active_segment`).
    pub selected_waypoint: Option<usize>,
    /// Hovered handle rebased to `0..remaining_segments` (relative to `plan.active_segment`).
    pub hovered_handle: Option<BezierDragTarget>,
    /// Active drag handle rebased to `0..remaining_segments` (relative to `plan.active_segment`).
    pub active_drag: Option<BezierDragTarget>,
    pub desired_facing_mode: FacingMode,
    pub tracked_ship: Option<Entity>,
    /// Set for one frame when a Bezier handle/waypoint drag consumes a Left-click outside ship bounds.
    pub consumed_left_click: bool,
    /// Active Right-click/drag Pen-tool steering gesture (presentation-only).
    pub pen_drag: Option<PenDragState>,
    /// Latched waypoint `p1` position for which `segs[0].c2` is locked against `segs[1].c1` mirroring (#69).
    pub locked_c2_waypoint: Option<[f32; 2]>,
    /// Last committed Pen-tool waypoint `(p1, forward_handle_vec)` so `Shift+Right-drag` chains
    /// with the full expected exit-speed handle even when `c2` is shorter due to ship acceleration.
    pub last_pen_forward_handle: Option<([f32; 2], Vec2)>,
    /// Last observed `(segments.len(), active_segment)` to keep `active_drag` pinned when
    /// `space_flight_system` advances `active_segment` mid-drag.
    pub last_plan_cursor: Option<(usize, u16)>,
}

impl Default for FlightPlannerState {
    fn default() -> Self {
        Self {
            default_target_speed: DEFAULT_WAYPOINT_SPEED,
            selected_waypoint: None,
            hovered_handle: None,
            active_drag: None,
            desired_facing_mode: FacingMode::FollowTangent,
            tracked_ship: None,
            consumed_left_click: false,
            pen_drag: None,
            locked_c2_waypoint: None,
            last_pen_forward_handle: None,
            last_plan_cursor: None,
        }
    }
}

impl FlightPlannerState {
    /// Updates `tracked_ship` and resets stale waypoint/handle references when the active ship changes.
    pub fn sync_tracked_ship(&mut self, ship: Option<Entity>) {
        if self.tracked_ship != ship {
            self.tracked_ship = ship;
            self.active_drag = None;
            self.hovered_handle = None;
            self.selected_waypoint = None;
            self.pen_drag = None;
            self.locked_c2_waypoint = None;
            self.last_pen_forward_handle = None;
            self.last_plan_cursor = None;
        }
    }

    /// Returns the stored forward handle vector for the tail waypoint of `plan` if it matches.
    pub fn matching_prev_forward_handle(&self, plan: &BezierFlightPlan) -> Option<Vec2> {
        let (stored_p1, fwd) = self.last_pen_forward_handle?;
        let last_p1 = plan.segments.last()?.p1;
        (Vec2::from_array(last_p1).distance(Vec2::from_array(stored_p1)) <= 1.0).then_some(fwd)
    }

    /// Refreshes the `locked_c2_waypoint` latch from the active plan and ship pose (#69).
    pub fn sync_incoming_c2_lock(
        &mut self,
        plan: &BezierFlightPlan,
        ship_tf: &SpaceTransform,
    ) -> bool {
        let start_idx = usize::from(plan.active_segment);
        let Some(active_seg) = plan.segments.get(start_idx) else {
            self.locked_c2_waypoint = None;
            return false;
        };
        if let Some(locked_pos) = self.locked_c2_waypoint
            && Vec2::from_array(active_seg.p1).distance(Vec2::from_array(locked_pos)) > 1.0
        {
            self.locked_c2_waypoint = None;
        }
        if is_incoming_c2_locked(plan, ship_tf) {
            self.locked_c2_waypoint = Some(active_seg.p1);
        }
        self.locked_c2_waypoint.is_some()
    }
}

/// Pure, testable visual specification for the semi-transparent actual-velocity ghost vector.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VelocityGhostSpec {
    pub origin: Vec2,
    pub tip: Vec2,
    pub speed: f32,
    pub angle_rad: f32,
    pub length: f32,
    pub drifting: bool,
}

/// Computes the actual-velocity ghost vector specification from ship pose and velocity,
/// returning `None` when stationary (`speed <= 2.0`) or non-finite.
pub fn velocity_ghost_spec(
    transform: &SpaceTransform,
    velocity: &SpaceVelocity,
) -> Option<VelocityGhostSpec> {
    if !transform.x.is_finite()
        || !transform.y.is_finite()
        || !velocity.vx.is_finite()
        || !velocity.vy.is_finite()
    {
        return None;
    }
    let speed = (velocity.vx * velocity.vx + velocity.vy * velocity.vy).sqrt();
    if !speed.is_finite() || speed <= 2.0 {
        return None;
    }
    let origin = Vec2::new(transform.x as f32, transform.y as f32);
    let dir = Vec2::new(velocity.vx / speed, velocity.vy / speed);
    let length = (speed * 0.55).clamp(28.0, 480.0);
    let tip = origin + dir * length;
    let angle_rad = velocity.vy.atan2(velocity.vx);

    let rot = if transform.rotation.is_finite() {
        transform.rotation
    } else {
        0.0
    };
    let heading = Vec2::new(rot.cos(), rot.sin());
    let drifting = dir.dot(heading) < 0.96;

    Some(VelocityGhostSpec {
        origin,
        tip,
        speed,
        angle_rad,
        length,
        drifting,
    })
}

/// Returns the number of discrete waypoint speed pips (`0..=4`) for colorblind-safe legibility.
pub fn speed_pip_count(target_speed: f32) -> usize {
    if !target_speed.is_finite() || target_speed <= 0.0 {
        0
    } else if target_speed <= 80.0 {
        1
    } else if target_speed <= 160.0 {
        2
    } else if target_speed <= 260.0 {
        3
    } else {
        4
    }
}

/// Toggles between `FollowTangent` and `LockTargetBearing(selected_target)`.
pub fn next_facing_mode(current: FacingMode, selected_target: Option<PersistentId>) -> FacingMode {
    match current {
        FacingMode::FollowTangent => FacingMode::LockTargetBearing(selected_target),
        FacingMode::LockTargetBearing(_) => FacingMode::FollowTangent,
    }
}

/// Computes the world-space forward handle position for the final fly-through waypoint
/// of an active plan (allowing speed/direction editing while incoming `c2` stays hidden).
pub fn tail_forward_handle_pos(
    plan: &BezierFlightPlan,
    last_pen_forward_handle: Option<([f32; 2], Vec2)>,
    incoming_ratio: f32,
) -> Option<(usize, Vec2)> {
    let last_idx = plan.segments.len().checked_sub(1)?;
    if last_idx < usize::from(plan.active_segment) {
        return None;
    }
    let last = &plan.segments[last_idx];
    if !last.target_speed.is_finite() || last.target_speed <= 0.0 {
        return None;
    }
    let p1 = Vec2::from_array(last.p1);
    if !p1.is_finite() {
        return None;
    }
    let fwd = if let Some((stored_p1, stored_fwd)) = last_pen_forward_handle
        && Vec2::from_array(stored_p1).distance(p1) <= 1.0
        && stored_fwd.is_finite()
        && stored_fwd.length_squared() > 1e-4
    {
        stored_fwd
    } else {
        let ratio = if incoming_ratio.is_finite() && incoming_ratio > 1e-3 {
            incoming_ratio
        } else {
            1.0
        };
        let raw_back = p1 - Vec2::from_array(last.c2);
        if raw_back.is_finite() && raw_back.length_squared() > 1e-4 {
            raw_back / ratio
        } else {
            let chord = p1 - Vec2::from_array(last.p0);
            if chord.length_squared() > 1e-4 {
                chord.normalize() * last.target_speed.max(24.0)
            } else {
                return None;
            }
        }
    };
    Some((last_idx, p1 + fwd))
}

/// Picks the closest Bezier waypoint endpoint or forward handle within `pick_radius` of `world_pos`.
/// Backward handles (`c2`) stay active internally and are intentionally hidden/non-pickable.
pub fn pick_bezier_handle(
    world_pos: Vec2,
    plan: &BezierFlightPlan,
    pick_radius: f32,
) -> Option<BezierDragTarget> {
    pick_bezier_handle_with_lifecycle(world_pos, plan, pick_radius, false, None, 1.0)
}

/// Picks the closest pickable Bezier waypoint endpoint or forward handle within `pick_radius`
/// of `world_pos`, honoring active-flight departing-handle hiding (#68), hidden incoming `c2`,
/// and the final waypoint's forward handle.
pub fn pick_bezier_handle_with_lifecycle(
    world_pos: Vec2,
    plan: &BezierFlightPlan,
    pick_radius: f32,
    _lock_incoming_c2: bool,
    last_pen_forward_handle: Option<([f32; 2], Vec2)>,
    incoming_ratio: f32,
) -> Option<BezierDragTarget> {
    if !world_pos.is_finite() || !pick_radius.is_finite() || pick_radius <= 0.0 || !plan.is_active()
    {
        return None;
    }

    let r_sq = pick_radius * pick_radius;
    let start_idx = usize::from(plan.active_segment);
    let hide_departing_c1 = plan.segment_t.is_finite() && plan.segment_t > 0.0;
    let tail_fwd = tail_forward_handle_pos(plan, last_pen_forward_handle, incoming_ratio);
    let mut best: Option<(f32, u8, BezierDragTarget)> = None;

    for (idx, seg) in plan.segments.iter().enumerate().skip(start_idx) {
        let is_current = idx == start_idx;
        let candidates = [
            (
                true,
                0_u8,
                Vec2::from_array(seg.p1),
                BezierDragTarget::Endpoint(idx),
            ),
            (
                !(is_current && hide_departing_c1),
                2_u8,
                Vec2::from_array(seg.c1),
                BezierDragTarget::Control1(idx),
            ),
        ];
        for (pickable, priority, pt, target) in candidates {
            if !pickable {
                continue;
            }
            let d2 = pt.distance_squared(world_pos);
            if d2 <= r_sq {
                let replace = best.is_none_or(|(best_d2, best_prio, _)| {
                    d2 < best_d2 - 1e-2 || ((d2 - best_d2).abs() <= 1e-2 && priority < best_prio)
                });
                if replace {
                    best = Some((d2, priority, target));
                }
            }
        }
    }

    if let Some((tail_idx, tail_pos)) = tail_fwd {
        let d2 = tail_pos.distance_squared(world_pos);
        if d2 <= r_sq {
            let priority = 1_u8;
            let replace = best.is_none_or(|(best_d2, best_prio, _)| {
                d2 < best_d2 - 1e-2 || ((d2 - best_d2).abs() <= 1e-2 && priority < best_prio)
            });
            if replace {
                best = Some((d2, priority, BezierDragTarget::TailForward(tail_idx)));
            }
        }
    }

    best.map(|(_, _, target)| target)
}

fn sanitize_speed(speed: f32) -> f32 {
    if speed.is_finite() {
        speed.clamp(MIN_WAYPOINT_SPEED, MAX_WAYPOINT_SPEED)
    } else {
        DEFAULT_WAYPOINT_SPEED
    }
}

#[inline]
fn lerp_pt(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Subdivides a cubic `BezierSegment` at `t` via de Casteljau's algorithm, returning the
/// exact forward tail `[t..1]` so mid-segment edits never snap the route start behind the ship.
pub fn trim_bezier_segment_from_t(seg: &BezierSegment, t: f32) -> BezierSegment {
    let t = if t.is_finite() {
        t.clamp(0.0, 0.95)
    } else {
        0.0
    };
    if t <= 0.01 {
        return *seg;
    }
    let q0 = lerp_pt(seg.p0, seg.c1, t);
    let q1 = lerp_pt(seg.c1, seg.c2, t);
    let q2 = lerp_pt(seg.c2, seg.p1, t);
    let r0 = lerp_pt(q0, q1, t);
    let r1 = lerp_pt(q1, q2, t);
    let s0 = lerp_pt(r0, r1, t);
    BezierSegment {
        p0: s0,
        c1: r1,
        c2: q2,
        p1: seg.p1,
        target_speed: seg.target_speed,
    }
}

/// Extracts `plan.segments[active_segment..]` and trims `segs[0]` at `plan.segment_t`
/// so editing during `1x`–`16x` flight preserves forward progress along the active segment.
pub fn active_trimmed_segments(plan: &BezierFlightPlan) -> Vec<BezierSegment> {
    let start_idx = usize::from(plan.active_segment);
    if start_idx >= plan.segments.len() {
        return Vec::new();
    }
    let mut segs = plan.segments[start_idx..].to_vec();
    if plan.segment_t.is_finite() && plan.segment_t > 0.01 {
        segs[0] = trim_bezier_segment_from_t(&segs[0], plan.segment_t);
    }
    segs
}

/// Builds a `SetBezierFlightPlan` command appending `waypoint_pos` while preserving existing
/// dragged control handles and mid-segment forward progress on active segments.
pub fn append_waypoint_command(
    ship_entity: Entity,
    ship_tf: &SpaceTransform,
    _ship_vel: &SpaceVelocity,
    plan: &BezierFlightPlan,
    waypoint_pos: Vec2,
    target_speed: f32,
    facing_mode: FacingMode,
) -> SetBezierFlightPlan {
    let clamped_speed = sanitize_speed(target_speed);
    let wp = [waypoint_pos.x, waypoint_pos.y];

    let mut segs = active_trimmed_segments(plan);
    if segs.is_empty() {
        return SetBezierFlightPlan::from_waypoints(
            ship_entity,
            vec![BezierWaypoint {
                pos: wp,
                target_speed: clamped_speed,
            }],
            facing_mode,
        );
    }

    if let Some(last) = segs.last() {
        let p0 = last.p1;
        let chord = Vec2::new(wp[0] - p0[0], wp[1] - p0[1]);
        let chord_len = chord.length();
        let chord_dir = if chord_len > 1e-3 {
            chord / chord_len
        } else {
            Vec2::from_angle(ship_tf.rotation)
        };
        let prev_out = Vec2::new(last.p1[0] - last.c2[0], last.p1[1] - last.c2[1]);
        let out_dir = if prev_out.length_squared() > 1e-4 {
            prev_out.normalize()
        } else {
            chord_dir
        };
        let handle = (chord_len * 0.35).max(16.0);
        segs.push(BezierSegment {
            p0,
            c1: [p0[0] + out_dir.x * handle, p0[1] + out_dir.y * handle],
            c2: [wp[0] - chord_dir.x * handle, wp[1] - chord_dir.y * handle],
            p1: wp,
            target_speed: clamped_speed,
        });
    }

    SetBezierFlightPlan::from_segments(ship_entity, segs, facing_mode)
}

/// Builds a `SetBezierFlightPlan` command reflecting a dragged Bezier endpoint or control handle,
/// preserving `C1` velocity-tangent entry, joint continuity, and mid-segment forward progress.
pub fn drag_bezier_handle_command(
    ship_entity: Entity,
    ship_tf: &SpaceTransform,
    ship_vel: &SpaceVelocity,
    plan: &BezierFlightPlan,
    target: BezierDragTarget,
    new_world_pos: Vec2,
    facing_mode: FacingMode,
) -> Option<SetBezierFlightPlan> {
    let lock_c2 = is_incoming_c2_locked(plan, ship_tf);
    drag_bezier_handle_command_with_lock(
        ship_entity,
        ship_tf,
        ship_vel,
        plan,
        target,
        new_world_pos,
        facing_mode,
        lock_c2,
    )
}

/// Builds a `SetBezierFlightPlan` command reflecting a dragged Bezier endpoint or control handle,
/// honoring departing-handle hiding (#68), `segs[0].c2` lock decoupling (#69), hidden incoming
/// `c2` updates from ship acceleration, and agility clamping on forward handles.
#[allow(clippy::too_many_arguments)]
pub fn drag_bezier_handle_command_with_lock(
    ship_entity: Entity,
    ship_tf: &SpaceTransform,
    ship_vel: &SpaceVelocity,
    plan: &BezierFlightPlan,
    target: BezierDragTarget,
    new_world_pos: Vec2,
    facing_mode: FacingMode,
    lock_incoming_c2: bool,
) -> Option<SetBezierFlightPlan> {
    let default_fc = crate::resources::FlightControlConfig::default();
    drag_bezier_handle_command_with_agility(
        ship_entity,
        ship_tf,
        ship_vel,
        plan,
        target,
        new_world_pos,
        facing_mode,
        lock_incoming_c2,
        None,
        &default_fc,
    )
    .map(|(cmd, _)| cmd)
}

/// Stored `(waypoint_p1, forward_handle_vec)` for the final fly-through waypoint.
pub type TailForwardHandle = ([f32; 2], Vec2);

/// Builds a `SetBezierFlightPlan` command reflecting a dragged Bezier anchor or forward handle,
/// returning an optional updated `TailForwardHandle` when editing the final waypoint's forward handle.
#[allow(clippy::too_many_arguments)]
pub fn drag_bezier_handle_command_with_agility(
    ship_entity: Entity,
    ship_tf: &SpaceTransform,
    ship_vel: &SpaceVelocity,
    plan: &BezierFlightPlan,
    target: BezierDragTarget,
    new_world_pos: Vec2,
    facing_mode: FacingMode,
    lock_incoming_c2: bool,
    ship_linear_accel: Option<f32>,
    fc_cfg: &crate::resources::FlightControlConfig,
) -> Option<(SetBezierFlightPlan, Option<TailForwardHandle>)> {
    if !plan.is_active() || !new_world_pos.is_finite() {
        return None;
    }

    let start_idx = usize::from(plan.active_segment);
    let target_idx = target.segment_index();
    if target_idx < start_idx || target_idx >= plan.segments.len() {
        return None;
    }

    let rel = target_idx - start_idx;
    if rel == 0
        && matches!(target, BezierDragTarget::Control1(_))
        && plan.segment_t.is_finite()
        && plan.segment_t > 0.0
    {
        return None;
    }
    if rel == 0 && matches!(target, BezierDragTarget::Control2(_)) && lock_incoming_c2 {
        return None;
    }

    let mut segs = active_trimmed_segments(plan);
    let new_pt = [new_world_pos.x, new_world_pos.y];
    let incoming_ratio = incoming_handle_ratio_for_accel(ship_linear_accel, fc_cfg);
    let speed_scale = if fc_cfg.drag_distance_to_speed_scale.is_finite() {
        fc_cfg.drag_distance_to_speed_scale.max(0.0)
    } else {
        1.0
    };
    let handle_scale = if fc_cfg.handle_length_scale.is_finite() && fc_cfg.handle_length_scale > 0.0
    {
        fc_cfg.handle_length_scale
    } else {
        1.0
    };
    let mut updated_tail_fwd: Option<([f32; 2], Vec2)> = None;

    match target {
        BezierDragTarget::Endpoint(_) => {
            let old_p1 = segs[rel].p1;
            let dx = new_pt[0] - old_p1[0];
            let dy = new_pt[1] - old_p1[1];
            segs[rel].p1 = new_pt;
            segs[rel].c2 = [segs[rel].c2[0] + dx, segs[rel].c2[1] + dy];
            if rel + 1 < segs.len() {
                segs[rel + 1].p0 = new_pt;
                segs[rel + 1].c1 = [segs[rel + 1].c1[0] + dx, segs[rel + 1].c1[1] + dy];
            }
        }
        BezierDragTarget::Control2(_) => {
            segs[rel].c2 = new_pt;
        }
        BezierDragTarget::Control1(_) => {
            if rel == 0 {
                // Keep C1 velocity-tangent entry direction locked from trimmed p0; adjust handle length.
                let vel = Vec2::new(ship_vel.vx, ship_vel.vy);
                let dir = if vel.length_squared() > 1e-4 {
                    vel.normalize()
                } else {
                    let rot = if ship_tf.rotation.is_finite() {
                        ship_tf.rotation
                    } else {
                        0.0
                    };
                    Vec2::from_angle(rot)
                };
                let offset = new_world_pos - Vec2::from_array(segs[0].p0);
                let proj = offset.dot(dir).max(12.0);
                segs[0].c1 = [segs[0].p0[0] + dir.x * proj, segs[0].p0[1] + dir.y * proj];
            } else {
                let p0 = Vec2::from_array(segs[rel].p0);
                let out_vec = new_world_pos - p0;
                let out_len = out_vec.length();
                if out_len > 1e-4 {
                    let dir = out_vec / out_len;
                    if rel == 1 && lock_incoming_c2 {
                        // #69: Leave locked segs[0].c2 untouched while adjusting outgoing segs[1].c1.
                        segs[rel].c1 = new_pt;
                    } else {
                        let prev_chord = (p0 - Vec2::from_array(segs[rel - 1].p0)).length();
                        let raw_speed =
                            clamp_control_speed((out_len / handle_scale) * speed_scale, fc_cfg);
                        let raw_in_len =
                            smooth_incoming_handle_len(prev_chord, out_len, incoming_ratio);
                        let candidate_c2 = p0 - dir * raw_in_len;
                        let mut cand_seg = segs[rel - 1];
                        cand_seg.c2 = [candidate_c2.x, candidate_c2.y];
                        let (clamped_speed, clamped_fwd, _, _) = clamp_speed_and_handle_for_agility(
                            &cand_seg,
                            dir,
                            raw_speed,
                            out_vec,
                            ship_linear_accel,
                            fc_cfg,
                        );
                        let final_in_len = smooth_incoming_handle_len(
                            prev_chord,
                            clamped_fwd.length(),
                            incoming_ratio,
                        );
                        let new_c1 = p0 + clamped_fwd;
                        let new_c2 = p0 - dir * final_in_len;
                        segs[rel].c1 = [new_c1.x, new_c1.y];
                        segs[rel - 1].c2 = [new_c2.x, new_c2.y];
                        segs[rel - 1].target_speed = clamped_speed;
                    }
                }
            }
        }
        BezierDragTarget::TailForward(_) => {
            let p1 = Vec2::from_array(segs[rel].p1);
            let out_vec = new_world_pos - p1;
            let out_len = out_vec.length();
            if out_len > 1e-4 {
                let dir = out_vec / out_len;
                let raw_speed = clamp_control_speed((out_len / handle_scale) * speed_scale, fc_cfg);
                if rel == 0 && lock_incoming_c2 {
                    updated_tail_fwd = Some((segs[rel].p1, out_vec));
                } else {
                    let chord = (p1 - Vec2::from_array(segs[rel].p0)).length();
                    let raw_in_len = smooth_incoming_handle_len(chord, out_len, incoming_ratio);
                    let candidate_c2 = p1 - dir * raw_in_len;
                    let mut cand_seg = segs[rel];
                    cand_seg.c2 = [candidate_c2.x, candidate_c2.y];
                    let (clamped_speed, clamped_fwd, _, _) = clamp_speed_and_handle_for_agility(
                        &cand_seg,
                        dir,
                        raw_speed,
                        out_vec,
                        ship_linear_accel,
                        fc_cfg,
                    );
                    let final_in_len =
                        smooth_incoming_handle_len(chord, clamped_fwd.length(), incoming_ratio);
                    let new_c2 = p1 - dir * final_in_len;
                    segs[rel].c2 = [new_c2.x, new_c2.y];
                    segs[rel].target_speed = clamped_speed;
                    updated_tail_fwd = Some((segs[rel].p1, clamped_fwd));
                }
            }
        }
    }

    let decouple = lock_incoming_c2 && segs.len() >= 2;
    Some((
        SetBezierFlightPlan::from_segments_g1(ship_entity, segs, facing_mode, decouple),
        updated_tail_fwd,
    ))
}

/// Removes the waypoint at `seg_idx`, returning either an updated `SetBezierFlightPlan`
/// (preserving forward progress) or `ClearBezierFlightPlan` if no segments remain.
pub fn remove_waypoint_command(
    ship_entity: Entity,
    plan: &BezierFlightPlan,
    seg_idx: usize,
    facing_mode: FacingMode,
) -> Option<Result<SetBezierFlightPlan, ClearBezierFlightPlan>> {
    if !plan.is_active() {
        return None;
    }
    let start_idx = usize::from(plan.active_segment);
    if seg_idx < start_idx || seg_idx >= plan.segments.len() {
        return None;
    }
    let rel = seg_idx - start_idx;
    let mut segs = active_trimmed_segments(plan);
    if segs.len() <= 1 {
        return Some(Err(ClearBezierFlightPlan { ship_entity }));
    }
    let removed = segs.remove(rel);
    if rel < segs.len() {
        segs[rel].p0 = removed.p0;
    }
    Some(Ok(SetBezierFlightPlan::from_segments(
        ship_entity,
        segs,
        facing_mode,
    )))
}

/// Adjusts the target speed of `seg_idx` and emits `SetBezierFlightPlan` preserving forward progress.
pub fn adjust_waypoint_speed_command(
    ship_entity: Entity,
    plan: &BezierFlightPlan,
    seg_idx: usize,
    delta_speed: f32,
    facing_mode: FacingMode,
) -> Option<SetBezierFlightPlan> {
    if !plan.is_active() || !delta_speed.is_finite() {
        return None;
    }
    let start_idx = usize::from(plan.active_segment);
    if seg_idx < start_idx || seg_idx >= plan.segments.len() {
        return None;
    }
    let rel = seg_idx - start_idx;
    let mut segs = active_trimmed_segments(plan);
    segs[rel].target_speed = sanitize_speed(segs[rel].target_speed + delta_speed);
    Some(SetBezierFlightPlan::from_segments(
        ship_entity,
        segs,
        facing_mode,
    ))
}

/// Shared procedural `ColorMaterial` cache for Bezier splines, handles, glyphs, and velocity ghost.
#[derive(Resource, Clone)]
pub struct FlightRenderAssets {
    pub spline_active_mat: Handle<ColorMaterial>,
    pub spline_next_mat: Handle<ColorMaterial>,
    pub handle_arm_mat: Handle<ColorMaterial>,
    pub control_handle_mat: Handle<ColorMaterial>,
    pub handle_highlight_mat: Handle<ColorMaterial>,
    pub waypoint_node_mat: Handle<ColorMaterial>,
    pub facing_tangent_mat: Handle<ColorMaterial>,
    pub facing_lock_mat: Handle<ColorMaterial>,
    pub speed_pip_track_mat: Handle<ColorMaterial>,
    pub velocity_ghost_normal_mat: Handle<ColorMaterial>,
    pub velocity_ghost_drift_mat: Handle<ColorMaterial>,
}

impl FromWorld for FlightRenderAssets {
    fn from_world(world: &mut World) -> Self {
        let mut materials = world.resource_mut::<Assets<ColorMaterial>>();
        Self {
            spline_active_mat: materials
                .add(ColorMaterial::from_color(flight_palette::SPLINE_ACTIVE)),
            spline_next_mat: materials.add(ColorMaterial::from_color(flight_palette::SPLINE_NEXT)),
            handle_arm_mat: materials.add(ColorMaterial::from_color(flight_palette::HANDLE_ARM)),
            control_handle_mat: materials
                .add(ColorMaterial::from_color(flight_palette::CONTROL_HANDLE)),
            handle_highlight_mat: materials
                .add(ColorMaterial::from_color(flight_palette::HANDLE_HIGHLIGHT)),
            waypoint_node_mat: materials
                .add(ColorMaterial::from_color(flight_palette::WAYPOINT_NODE)),
            facing_tangent_mat: materials
                .add(ColorMaterial::from_color(flight_palette::FACING_TANGENT)),
            facing_lock_mat: materials.add(ColorMaterial::from_color(flight_palette::FACING_LOCK)),
            speed_pip_track_mat: materials
                .add(ColorMaterial::from_color(flight_palette::SPEED_PIP_TRACK)),
            velocity_ghost_normal_mat: materials
                .add(ColorMaterial::from_color(flight_palette::VELOCITY_GHOST)),
            velocity_ghost_drift_mat: materials.add(ColorMaterial::from_color(
                flight_palette::VELOCITY_GHOST_DRIFT,
            )),
        }
    }
}

#[derive(Component, Debug, Clone, Copy)]
pub struct FlightVisualsRoot;

#[derive(Component, Debug, Clone, Copy)]
pub struct FlightSplineContainer;

#[derive(Component, Debug, Clone, Copy)]
pub struct PenPreviewContainer;

/// Identifies a rendered Bezier handle or arm entity for lifecycle verification (#68, #69).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub enum BezierHandleVisual {
    ArmC1(usize),
    HandleC1(usize),
    ArmC2(usize),
    HandleC2(usize),
    Endpoint(usize),
}

#[derive(Component, Debug, Clone)]
pub struct VelocityGhostRoot {
    pub shaft: Entity,
    pub arrowhead: Entity,
    pub drift_marker: Entity,
    pub normal_mat: Handle<ColorMaterial>,
    pub drift_mat: Handle<ColorMaterial>,
    pub is_drifting: bool,
}

#[derive(Resource, Default, Debug)]
pub struct FlightSplineCache {
    signature: Option<SplineRenderSignature>,
    pen_signature: Option<PenPreviewSignature>,
}

#[derive(Debug, Clone, PartialEq)]
struct PenPreviewSignature {
    ship_entity: Entity,
    pivot_bits: [u32; 2],
    current_bits: [u32; 2],
    chain: bool,
    plan_active: bool,
    plan_len: usize,
    active_segment: u16,
    segment_t_q: i32,
    ship_pos_bits: [u32; 2],
    ship_accel_q: i32,
    scale_q: i32,
}

#[derive(Debug, Clone, PartialEq)]
struct SplineRenderSignature {
    ship_entity: Entity,
    active_segment: u16,
    segment_t_q: i32,
    hide_departing_c1: bool,
    lock_incoming_c2: bool,
    segments_bits: Vec<[u32; 9]>,
    facing_mode: FacingMode,
    target_pos_bits: Option<[u32; 2]>,
    selected_waypoint: Option<usize>,
    hovered_handle: Option<BezierDragTarget>,
    active_drag: Option<BezierDragTarget>,
    scale_q: i32,
}

/// Marker component for the top-left second-row tactical flight & camera HUD bar.
#[derive(Component, Debug, Clone, Copy)]
pub struct FlightPlannerHudRoot;

#[derive(Component, Debug, Clone, Copy)]
pub struct CameraFollowToggleButton;

#[derive(Component, Debug, Clone, Copy)]
pub struct CameraFollowToggleText;

#[derive(Component, Debug, Clone, Copy)]
pub struct CameraZoomBadgeText;

#[derive(Component, Debug, Clone, Copy)]
pub struct FacingModeToggleButton;

#[derive(Component, Debug, Clone, Copy)]
pub struct FacingModeToggleText;

#[derive(Component, Debug, Clone, Copy)]
pub struct WaypointSpeedText;

#[derive(Component, Debug, Clone, Copy)]
pub struct WaypointSpeedButton {
    pub delta: f32,
}

#[derive(Component, Debug, Clone, Copy)]
pub struct ClearFlightPlanButton;

#[derive(Component, Debug, Clone, Copy)]
pub struct HelmStationStatusPill;

#[derive(Component, Debug, Clone, Copy)]
pub struct HelmStationStatusText;

#[derive(Component, Debug, Clone, Copy)]
pub struct FireControlStatusPill;

#[derive(Component, Debug, Clone, Copy)]
pub struct FireControlStatusText;

#[derive(Component, Debug, Clone, Copy)]
pub struct FlightTelemetryText;

type ActiveFlightShip<'a> = (
    Entity,
    &'a PersistentId,
    &'a ShipHull,
    &'a ShipInteriorGrid,
    Option<&'a SpaceTransform>,
    Option<&'a SpaceVelocity>,
    Option<&'a BezierFlightPlan>,
    Option<&'a CombatTargetState>,
);

fn resolve_ship_linear_accel(
    ship_pid: Option<&PersistentId>,
    hull: Option<&ShipHull>,
    grid: Option<&ShipInteriorGrid>,
    submodules: &Query<&Submodule>,
    catalog: Option<&DataRegistry>,
    flight_cfg: Option<&SpaceFlightConfig>,
) -> Option<f32> {
    let (Some(pid), Some(hull), Some(grid)) = (ship_pid, hull, grid) else {
        return None;
    };
    let subs: Vec<&Submodule> = submodules.iter().filter(|s| s.ship_id == *pid).collect();
    let default_cfg = SpaceFlightConfig::default();
    let cfg = flight_cfg.unwrap_or(&default_cfg);
    let auth = compute_ship_thrust_authority(hull, grid, &subs, catalog, cfg);
    (auth.max_linear_accel.is_finite() && auth.max_linear_accel > 1e-3)
        .then_some(auth.max_linear_accel)
}

/// Handles always-on Pen-tool Right-drag Bezier steering, Left-drag control handle editing,
/// Right-click waypoint removal, and `Del` / `Backspace` route clearing, arbitrating pointer
/// input by `ShipInteriorGrid` bounds so interior clicks route cleanly to crew/tile systems.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn flight_planner_input_system(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &Transform, &GlobalTransform), With<MainCamera>>,
    rig: Res<CameraRig>,
    hud_blockers: HudPointerBlockers,
    catalog: Option<Res<DataRegistry>>,
    flight_cfg: Option<Res<SpaceFlightConfig>>,
    submodules: Query<&Submodule>,
    ships: Query<(
        Entity,
        &SpaceTransform,
        &SpaceVelocity,
        &BezierFlightPlan,
        Option<&CombatTargetState>,
        Option<&ShipInteriorGrid>,
        Option<&Transform>,
        Option<&PersistentId>,
        Option<&ShipHull>,
    )>,
    mut planner_state: ResMut<FlightPlannerState>,
    mut set_writer: MessageWriter<SetBezierFlightPlan>,
    mut clear_writer: MessageWriter<ClearBezierFlightPlan>,
) {
    planner_state.consumed_left_click = false;

    let active_ship = ships.iter().next();
    let Some((ship_entity, ship_tf, ship_vel, plan, target_state, ship_grid, _, ship_pid, hull)) =
        active_ship
    else {
        planner_state.sync_tracked_ship(None);
        return;
    };

    planner_state.sync_tracked_ship(Some(ship_entity));

    let cur_cursor = (plan.segments.len(), plan.active_segment);
    if let Some((prev_len, prev_active)) = planner_state.last_plan_cursor
        && prev_len == cur_cursor.0
        && cur_cursor.1 > prev_active
    {
        let adv = usize::from(cur_cursor.1 - prev_active);
        planner_state.active_drag = planner_state
            .active_drag
            .and_then(|d| (d.segment_index() >= adv).then(|| d.rebase(adv)));
        planner_state.selected_waypoint = planner_state
            .selected_waypoint
            .and_then(|s| s.checked_sub(adv));
    }
    planner_state.last_plan_cursor = plan.is_active().then_some(cur_cursor);

    let fc_cfg = resolve_flight_controls(catalog.as_deref());
    let ship_accel = resolve_ship_linear_accel(
        ship_pid,
        hull,
        ship_grid,
        &submodules,
        catalog.as_deref(),
        flight_cfg.as_deref(),
    );
    let shift_held = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let start_idx = usize::from(plan.active_segment);
    let remaining_len = plan.segments.len().saturating_sub(start_idx);
    let c2_locked = planner_state.sync_incoming_c2_lock(plan, ship_tf);

    if plan.is_active() {
        planner_state.desired_facing_mode = plan.facing_mode;
        if let Some(sel) = planner_state.selected_waypoint
            && sel >= remaining_len
        {
            planner_state.selected_waypoint = Some(remaining_len.saturating_sub(1));
        }
    } else {
        planner_state.selected_waypoint = None;
        planner_state.active_drag = None;
    }

    // Provisional route-clear hotkey: Del / Backspace (C / Home stays camera recenter).
    if keys.just_pressed(KeyCode::Delete) || keys.just_pressed(KeyCode::Backspace) {
        if plan.is_active() {
            clear_writer.write(ClearBezierFlightPlan { ship_entity });
        }
        planner_state.selected_waypoint = None;
        planner_state.active_drag = None;
        planner_state.pen_drag = None;
        planner_state.locked_c2_waypoint = None;
        planner_state.last_pen_forward_handle = None;
        planner_state.last_plan_cursor = None;
    }

    if !mouse_buttons.pressed(MouseButton::Left) && !mouse_buttons.just_pressed(MouseButton::Left) {
        planner_state.active_drag = None;
    }

    let selected_target = target_state.and_then(|t| t.selected_target);
    let effective_facing = match planner_state.desired_facing_mode {
        FacingMode::FollowTangent => FacingMode::FollowTangent,
        FacingMode::LockTargetBearing(_) => FacingMode::LockTargetBearing(selected_target),
    };

    let world_pos_opt = primary_cursor_world_2d(&windows, &cameras, &rig);

    // Continue an already-started Left-drag handle edit even if the cursor passes over the ship.
    if mouse_buttons.pressed(MouseButton::Left)
        && let Some(drag_target) = planner_state.active_drag
        && let Some(world_pos) = world_pos_opt
        && let Some((cmd, updated_tail)) = drag_bezier_handle_command_with_agility(
            ship_entity,
            ship_tf,
            ship_vel,
            plan,
            drag_target.offset(start_idx),
            world_pos,
            effective_facing,
            c2_locked,
            ship_accel,
            &fc_cfg,
        )
    {
        if let Some(tail) = updated_tail {
            planner_state.last_pen_forward_handle = Some(tail);
        }
        planner_state.consumed_left_click = true;
        set_writer.write(cmd);
        return;
    }

    // Check HUD / ship-bounds arbitration before initiating new gestures outside the ship.
    let hud_blocked = hud_blockers.is_blocked();
    let inside_ship_bounds = world_pos_opt.is_some_and(|world_pos| {
        ships
            .iter()
            .any(|(_, st, _, _, _, maybe_grid, maybe_bt, _, _)| {
                let Some(grid) = maybe_grid else {
                    return false;
                };
                let tf = resolve_ship_world_transform(Some(st), maybe_bt);
                world_to_ship_grid_pos(world_pos, &tf, grid.width, grid.height, TILE_SIZE).is_some()
            })
    });

    let pick_radius = 18.0 * rig.current_scale.clamp(0.65, 3.5);
    let incoming_ratio = incoming_handle_ratio_for_accel(ship_accel, &fc_cfg);
    let raw_hovered = if !hud_blocked && !inside_ship_bounds {
        world_pos_opt.and_then(|world_pos| {
            pick_bezier_handle_with_lifecycle(
                world_pos,
                plan,
                pick_radius,
                c2_locked,
                planner_state.last_pen_forward_handle,
                incoming_ratio,
            )
        })
    } else {
        None
    };
    planner_state.hovered_handle = raw_hovered.map(|h| h.rebase(start_idx));

    // Start a Right-click/drag Pen-tool gesture when pressing outside ShipInteriorGrid & HUD.
    if mouse_buttons.just_pressed(MouseButton::Right)
        && !hud_blocked
        && !inside_ship_bounds
        && let Some(world_pos) = world_pos_opt
    {
        let clicked_waypoint = match raw_hovered {
            Some(BezierDragTarget::Endpoint(seg_idx)) => Some(seg_idx),
            _ => None,
        };
        planner_state.pen_drag = Some(PenDragState {
            pivot: world_pos,
            current: world_pos,
            chain: shift_held,
            exceeded_deadzone: false,
            clicked_waypoint,
        });
    }

    // Update active Pen-tool gesture even if cursor temporarily crosses ship bounds or HUD.
    if mouse_buttons.pressed(MouseButton::Right)
        && let Some(pen) = planner_state.pen_drag.as_mut()
    {
        if let Some(world_pos) = world_pos_opt {
            pen.current = world_pos;
        }
        pen.chain = shift_held;
        pen.exceeded_deadzone = pen.pivot.distance(pen.current) >= fc_cfg.drag_deadzone;
    }

    // Commit active Pen-tool gesture on Right-button release (supports single-frame click too).
    if mouse_buttons.just_released(MouseButton::Right)
        && let Some(mut pen) = planner_state.pen_drag.take()
    {
        if let Some(world_pos) = world_pos_opt {
            pen.current = world_pos;
        }
        pen.chain = shift_held;
        let drag_len = pen.pivot.distance(pen.current);
        let within_deadzone = !drag_len.is_finite() || drag_len < fc_cfg.drag_deadzone;

        if within_deadzone
            && let Some(seg_idx) = pen.clicked_waypoint
            && let Some(outcome) =
                remove_waypoint_command(ship_entity, plan, seg_idx, effective_facing)
        {
            match outcome {
                Ok(mut cmd) => {
                    cmd.preserve_handle_lengths = true;
                    if c2_locked && seg_idx > start_idx {
                        cmd.decouple_first_joint = true;
                    }
                    set_writer.write(cmd);
                }
                Err(cmd) => {
                    clear_writer.write(cmd);
                    planner_state.selected_waypoint = None;
                    planner_state.locked_c2_waypoint = None;
                    planner_state.last_pen_forward_handle = None;
                    planner_state.last_plan_cursor = None;
                }
            }
        } else {
            let prev_fwd = planner_state.matching_prev_forward_handle(plan);
            if let Some((cmd, spec)) = build_pen_waypoint_command_with_accel(
                ship_entity,
                ship_tf,
                ship_vel,
                plan,
                pen.pivot,
                pen.current,
                pen.chain,
                ship_accel,
                prev_fwd,
                &fc_cfg,
                effective_facing,
                c2_locked,
            ) {
                if pen.chain && plan.is_active() {
                    planner_state.selected_waypoint = Some(remaining_len);
                } else {
                    planner_state.selected_waypoint = Some(0);
                    planner_state.locked_c2_waypoint = None;
                }
                planner_state.last_pen_forward_handle = if spec.is_stop {
                    None
                } else {
                    Some((spec.segment.p1, spec.forward_handle_vec))
                };
                set_writer.write(cmd);
            }
        }
        return;
    }

    // Clear stale pen_drag if button is no longer held.
    if !mouse_buttons.pressed(MouseButton::Right) && !mouse_buttons.just_pressed(MouseButton::Right)
    {
        planner_state.pen_drag = None;
    }

    if hud_blocked || inside_ship_bounds || world_pos_opt.is_none() {
        return;
    }

    // Outside ShipInteriorGrid bounds, Left-click prioritizes Bezier handle/waypoint drag.
    if mouse_buttons.just_pressed(MouseButton::Left)
        && let Some(raw_handle) = raw_hovered
    {
        let rebased = raw_handle.rebase(start_idx);
        planner_state.active_drag = Some(rebased);
        planner_state.selected_waypoint = Some(rebased.segment_index());
        planner_state.consumed_left_click = true;
        if start_idx > 0 || (plan.segment_t.is_finite() && plan.segment_t > 0.01) {
            let trimmed = active_trimmed_segments(plan);
            if !trimmed.is_empty() {
                let cmd = SetBezierFlightPlan::from_segments_g1(
                    ship_entity,
                    trimmed,
                    effective_facing,
                    c2_locked && plan.segments.len() >= 2,
                );
                set_writer.write(cmd);
            }
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct FlightPartRenderQueries<'w, 's> {
    transforms: Query<'w, 's, &'static mut Transform>,
    visibilities: Query<'w, 's, &'static mut Visibility>,
    materials: Query<'w, 's, &'static mut MeshMaterial2d<ColorMaterial>>,
}

/// Renders the plotted Bezier spline, control handles, waypoint speed pips, facing-mode glyphs,
/// and the semi-transparent actual-velocity ghost vector in 2D world space.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_flight_planner_visuals_system(
    mut commands: Commands,
    assets: Res<ShipRenderAssets>,
    flight_assets: Res<FlightRenderAssets>,
    rig: Res<CameraRig>,
    catalog: Option<Res<DataRegistry>>,
    flight_cfg: Option<Res<SpaceFlightConfig>>,
    submodules: Query<&Submodule>,
    mut planner_state: ResMut<FlightPlannerState>,
    mut cache: Local<FlightSplineCache>,
    ships: Query<(
        Entity,
        &SpaceTransform,
        &SpaceVelocity,
        &BezierFlightPlan,
        Option<&CombatTargetState>,
        Option<&PersistentId>,
        Option<&ShipHull>,
        Option<&ShipInteriorGrid>,
    )>,
    targets: Query<(&PersistentId, &SpaceTransform)>,
    mut vis_roots: Query<&mut VelocityGhostRoot, With<FlightVisualsRoot>>,
    spline_containers: Query<Entity, With<FlightSplineContainer>>,
    preview_containers: Query<Entity, With<PenPreviewContainer>>,
    mut parts: FlightPartRenderQueries,
) {
    if vis_roots.is_empty() {
        spawn_flight_visuals_root(&mut commands, &assets, &flight_assets);
        return;
    }

    let Some((ship_entity, ship_tf, ship_vel, plan, combat_target, ship_pid, hull, ship_grid)) =
        ships.iter().next()
    else {
        planner_state.sync_tracked_ship(None);
        for ghost in &vis_roots {
            set_ghost_visibility(ghost, &mut parts.visibilities, false);
        }
        if cache.signature.is_some() {
            for container in &spline_containers {
                commands.entity(container).despawn_children();
            }
            cache.signature = None;
        }
        if cache.pen_signature.is_some() {
            for container in &preview_containers {
                commands.entity(container).despawn_children();
            }
            cache.pen_signature = None;
        }
        return;
    };
    planner_state.sync_tracked_ship(Some(ship_entity));
    let c2_locked = planner_state.sync_incoming_c2_lock(plan, ship_tf);

    // 1. Sync semi-transparent actual-velocity ghost vector in-place (zero material allocation).
    if let Some(mut ghost_root) = vis_roots.iter_mut().next() {
        sync_velocity_ghost(
            &mut ghost_root,
            ship_tf,
            ship_vel,
            rig.current_scale,
            &mut parts.transforms,
            &mut parts.visibilities,
            &mut parts.materials,
        );
    }

    let ship_accel = resolve_ship_linear_accel(
        ship_pid,
        hull,
        ship_grid,
        &submodules,
        catalog.as_deref(),
        flight_cfg.as_deref(),
    );

    // 2. Sync live Pen-tool preview container only when gesture or pose changes.
    let pen_sig = planner_state.pen_drag.map(|pen| PenPreviewSignature {
        ship_entity,
        pivot_bits: [pen.pivot.x.to_bits(), pen.pivot.y.to_bits()],
        current_bits: [pen.current.x.to_bits(), pen.current.y.to_bits()],
        chain: pen.chain,
        plan_active: plan.is_active(),
        plan_len: plan.segments.len(),
        active_segment: plan.active_segment,
        segment_t_q: (plan.segment_t * 25.0).round() as i32,
        ship_pos_bits: [(ship_tf.x as f32).to_bits(), (ship_tf.y as f32).to_bits()],
        ship_accel_q: (ship_accel.unwrap_or(-1.0) * 10.0).round() as i32,
        scale_q: (rig.current_scale * 10.0).round() as i32,
    });
    if cache.pen_signature != pen_sig {
        cache.pen_signature = pen_sig;
        if let Some(preview_container) = preview_containers.iter().next() {
            commands.entity(preview_container).despawn_children();
            if let Some(pen) = planner_state.pen_drag {
                let fc_cfg = resolve_flight_controls(catalog.as_deref());
                let prev_fwd = planner_state.matching_prev_forward_handle(plan);
                if let Some(spec) = compute_pen_preview_spec_with_accel(
                    ship_tf,
                    ship_vel,
                    plan,
                    pen.pivot,
                    pen.current,
                    pen.chain,
                    ship_accel,
                    prev_fwd,
                    &fc_cfg,
                ) {
                    let spline_mat = if spec.chain {
                        flight_assets.spline_next_mat.clone()
                    } else {
                        flight_assets.spline_active_mat.clone()
                    };
                    commands.entity(preview_container).with_children(|parent| {
                        spawn_pen_preview_visuals(
                            parent,
                            &assets,
                            spline_mat,
                            flight_assets.handle_arm_mat.clone(),
                            flight_assets.control_handle_mat.clone(),
                            flight_assets.handle_highlight_mat.clone(),
                            flight_assets.speed_pip_track_mat.clone(),
                            &spec,
                            rig.current_scale,
                        );
                    });
                }
            }
        }
    }

    // 3. Rebuild Bezier spline, tangent handles, speed pips, and facing glyphs only when changed.
    let target_world = combat_target
        .and_then(|c| c.selected_target)
        .and_then(|pid| targets.iter().find(|(p, _)| **p == pid))
        .map(|(_, tf)| Vec2::new(tf.x as f32, tf.y as f32));

    let sig = build_spline_signature(
        ship_entity,
        plan,
        target_world,
        &planner_state,
        c2_locked,
        rig.current_scale,
    );
    if cache.signature.as_ref() == Some(&sig) {
        return;
    }
    cache.signature = Some(sig);

    let Some(container) = spline_containers.iter().next() else {
        return;
    };
    commands.entity(container).despawn_children();
    if !plan.is_active() {
        return;
    }

    let fc_cfg = resolve_flight_controls(catalog.as_deref());
    let incoming_ratio = incoming_handle_ratio_for_accel(ship_accel, &fc_cfg);
    rebuild_spline_visuals(
        &mut commands,
        container,
        &assets,
        &flight_assets,
        plan,
        target_world,
        &planner_state,
        incoming_ratio,
        c2_locked,
        rig.current_scale,
    );
}

fn spawn_flight_visuals_root(
    commands: &mut Commands,
    assets: &ShipRenderAssets,
    flight_assets: &FlightRenderAssets,
) {
    let normal_mat = flight_assets.velocity_ghost_normal_mat.clone();
    let drift_mat = flight_assets.velocity_ghost_drift_mat.clone();
    let mut shaft = Entity::PLACEHOLDER;
    let mut arrowhead = Entity::PLACEHOLDER;
    let mut drift_marker = Entity::PLACEHOLDER;

    let root = commands
        .spawn((
            FlightVisualsRoot,
            Transform::default(),
            Visibility::default(),
        ))
        .with_children(|parent| {
            parent.spawn((
                FlightSplineContainer,
                Transform::default(),
                Visibility::default(),
            ));
            parent.spawn((
                PenPreviewContainer,
                Transform::default(),
                Visibility::default(),
            ));

            shaft = parent
                .spawn((
                    Mesh2d(assets.unit_square.clone()),
                    MeshMaterial2d(normal_mat.clone()),
                    Transform::from_xyz(0.0, 0.0, Z_VELOCITY_GHOST),
                    Visibility::Hidden,
                ))
                .id();
            arrowhead = parent
                .spawn((
                    Mesh2d(assets.triangle_right.clone()),
                    MeshMaterial2d(normal_mat.clone()),
                    Transform::from_xyz(0.0, 0.0, Z_VELOCITY_GHOST + 0.05),
                    Visibility::Hidden,
                ))
                .id();
            drift_marker = parent
                .spawn((
                    Mesh2d(assets.rhombus.clone()),
                    MeshMaterial2d(normal_mat.clone()),
                    Transform::from_xyz(0.0, 0.0, Z_VELOCITY_GHOST + 0.04),
                    Visibility::Hidden,
                ))
                .id();
        })
        .id();

    commands.entity(root).insert(VelocityGhostRoot {
        shaft,
        arrowhead,
        drift_marker,
        normal_mat,
        drift_mat,
        is_drifting: false,
    });
}

fn set_ghost_visibility(
    ghost: &VelocityGhostRoot,
    vis_q: &mut Query<&mut Visibility>,
    visible: bool,
) {
    let v = if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for e in [ghost.shaft, ghost.arrowhead, ghost.drift_marker] {
        if let Ok(mut vis) = vis_q.get_mut(e) {
            *vis = v;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_velocity_ghost(
    ghost: &mut VelocityGhostRoot,
    ship_tf: &SpaceTransform,
    ship_vel: &SpaceVelocity,
    camera_scale: f32,
    tf_q: &mut Query<&mut Transform>,
    vis_q: &mut Query<&mut Visibility>,
    mat_q: &mut Query<&mut MeshMaterial2d<ColorMaterial>>,
) {
    let Some(spec) = velocity_ghost_spec(ship_tf, ship_vel) else {
        set_ghost_visibility(ghost, vis_q, false);
        return;
    };

    set_ghost_visibility(ghost, vis_q, true);
    let thickness = (4.5 * camera_scale.clamp(0.65, 3.0)).clamp(3.0, 14.0);
    let head_size = thickness * 3.4;
    let mid = (spec.origin + spec.tip) * 0.5;
    let rot = Quat::from_rotation_z(spec.angle_rad);

    if let Ok(mut tf) = tf_q.get_mut(ghost.shaft) {
        tf.translation = Vec3::new(mid.x, mid.y, Z_VELOCITY_GHOST);
        tf.rotation = rot;
        tf.scale = Vec3::new(spec.length, thickness, 1.0);
    }
    if let Ok(mut tf) = tf_q.get_mut(ghost.arrowhead) {
        tf.translation = Vec3::new(spec.tip.x, spec.tip.y, Z_VELOCITY_GHOST + 0.05);
        tf.rotation = rot;
        tf.scale = Vec3::new(head_size, head_size * 0.9, 1.0);
    }
    if let Ok(mut tf) = tf_q.get_mut(ghost.drift_marker) {
        let pred = spec.origin + Vec2::new(ship_vel.vx, ship_vel.vy);
        let marker_s = head_size * 0.85;
        tf.translation = Vec3::new(pred.x, pred.y, Z_VELOCITY_GHOST + 0.04);
        tf.rotation = rot;
        tf.scale = Vec3::new(marker_s, marker_s, 1.0);
    }

    if spec.drifting != ghost.is_drifting {
        ghost.is_drifting = spec.drifting;
        let mat = if spec.drifting {
            ghost.drift_mat.clone()
        } else {
            ghost.normal_mat.clone()
        };
        for e in [ghost.shaft, ghost.arrowhead, ghost.drift_marker] {
            if let Ok(mut m) = mat_q.get_mut(e) {
                m.0 = mat.clone();
            }
        }
    }
}

fn build_spline_signature(
    ship_entity: Entity,
    plan: &BezierFlightPlan,
    target_world: Option<Vec2>,
    planner_state: &FlightPlannerState,
    lock_incoming_c2: bool,
    camera_scale: f32,
) -> SplineRenderSignature {
    let segments_bits = plan
        .segments
        .iter()
        .map(|s| {
            [
                s.p0[0].to_bits(),
                s.p0[1].to_bits(),
                s.c1[0].to_bits(),
                s.c1[1].to_bits(),
                s.c2[0].to_bits(),
                s.c2[1].to_bits(),
                s.p1[0].to_bits(),
                s.p1[1].to_bits(),
                s.target_speed.to_bits(),
            ]
        })
        .collect();
    let hide_departing_c1 = plan.segment_t.is_finite() && plan.segment_t > 0.0;
    SplineRenderSignature {
        ship_entity,
        active_segment: plan.active_segment,
        segment_t_q: (plan.segment_t * 25.0).round() as i32,
        hide_departing_c1,
        lock_incoming_c2,
        segments_bits,
        facing_mode: plan.facing_mode,
        target_pos_bits: target_world.map(|v| [v.x.to_bits(), v.y.to_bits()]),
        selected_waypoint: planner_state.selected_waypoint,
        hovered_handle: planner_state.hovered_handle,
        active_drag: planner_state.active_drag,
        scale_q: (camera_scale * 10.0).round() as i32,
    }
}

#[allow(clippy::too_many_arguments)]
fn rebuild_spline_visuals(
    commands: &mut Commands,
    container: Entity,
    assets: &ShipRenderAssets,
    flight_assets: &FlightRenderAssets,
    plan: &BezierFlightPlan,
    target_world: Option<Vec2>,
    planner_state: &FlightPlannerState,
    incoming_ratio: f32,
    _lock_incoming_c2: bool,
    camera_scale: f32,
) {
    let scale = camera_scale.clamp(0.65, 3.5);
    let line_w = (3.5 * scale).clamp(2.5, 11.0);
    let handle_arm_w = (1.8 * scale).clamp(1.5, 6.0);
    let node_sz = (14.0 * scale).clamp(10.0, 38.0);
    let handle_sz = (10.0 * scale).clamp(8.0, 28.0);

    let active_mat = &flight_assets.spline_active_mat;
    let next_mat = &flight_assets.spline_next_mat;
    let arm_mat = &flight_assets.handle_arm_mat;
    let handle_mat = &flight_assets.control_handle_mat;
    let hi_mat = &flight_assets.handle_highlight_mat;
    let wp_mat = &flight_assets.waypoint_node_mat;
    let facing_mat = match plan.facing_mode {
        FacingMode::FollowTangent => &flight_assets.facing_tangent_mat,
        FacingMode::LockTargetBearing(_) => &flight_assets.facing_lock_mat,
    };
    let pip_track_mat = &flight_assets.speed_pip_track_mat;

    let start_idx = usize::from(plan.active_segment);
    commands.entity(container).with_children(|parent| {
        for (idx, seg) in plan.segments.iter().enumerate().skip(start_idx) {
            let rel_idx = idx - start_idx;
            let is_current = idx == start_idx;
            let seg_mat = if is_current { active_mat } else { next_mat };
            let t_start = if is_current {
                plan.segment_t.clamp(0.0, 0.95)
            } else {
                0.0
            };

            // Subtle thickness scaling communicates fast vs. slow segments without color alone.
            let seg_speed_frac = (seg.target_speed / MAX_WAYPOINT_SPEED).clamp(0.0, 1.0);
            let seg_line_w = line_w * (0.85 + 0.55 * seg_speed_frac);
            let mut prev = Vec2::from_array(seg.evaluate(t_start));
            for step in 1..=SPLINE_SAMPLES_PER_SEG {
                let frac = step as f32 / SPLINE_SAMPLES_PER_SEG as f32;
                let t = t_start + (1.0 - t_start) * frac;
                let cur = Vec2::from_array(seg.evaluate(t));
                spawn_segment_bar(
                    parent,
                    assets,
                    seg_mat.clone(),
                    prev,
                    cur,
                    seg_line_w,
                    Z_BEZIER_SPLINE,
                );
                prev = cur;
            }

            // Facing-mode glyph at segment midpoint.
            let t_mid = (t_start + 1.0) * 0.5;
            let mid_pos = Vec2::from_array(seg.evaluate(t_mid));
            let facing_angle =
                resolve_glyph_facing_angle(seg, t_mid, mid_pos, plan.facing_mode, target_world);
            spawn_facing_glyph(
                parent,
                assets,
                facing_mat.clone(),
                mid_pos,
                facing_angle,
                plan.facing_mode,
                node_sz * 0.95,
            );

            // Simplified anchor + forward-handle interface:
            // - Backward (`c2`) handles stay active under the hood (scaled by ship acceleration/agility)
            //   and are hidden from the player.
            // - #68: hide departing p0 -> c1 arm and Control1(0) handle while segment_t > 0.0.
            let p0 = Vec2::from_array(seg.p0);
            let c1 = Vec2::from_array(seg.c1);
            let show_c1 = !(is_current && plan.segment_t.is_finite() && plan.segment_t > 0.0);

            if show_c1 {
                spawn_handle_bar(
                    parent,
                    assets,
                    arm_mat.clone(),
                    p0,
                    c1,
                    handle_arm_w,
                    Z_BEZIER_SPLINE,
                    BezierHandleVisual::ArmC1(rel_idx),
                );
                let target = BezierDragTarget::Control1(rel_idx);
                let highlighted = planner_state.active_drag == Some(target)
                    || planner_state.hovered_handle == Some(target);
                parent.spawn((
                    BezierHandleVisual::HandleC1(rel_idx),
                    Mesh2d(assets.rhombus.clone()),
                    MeshMaterial2d(if highlighted {
                        hi_mat.clone()
                    } else {
                        handle_mat.clone()
                    }),
                    Transform::from_xyz(c1.x, c1.y, Z_BEZIER_HANDLE)
                        .with_scale(Vec3::new(handle_sz, handle_sz, 1.0)),
                ));
            }

            // Final fly-through waypoint exposes its virtual forward handle for speed & exit angle edits.
            if idx + 1 == plan.segments.len()
                && let Some((_, tail_pos)) = tail_forward_handle_pos(
                    plan,
                    planner_state.last_pen_forward_handle,
                    incoming_ratio,
                )
            {
                let wp = Vec2::from_array(seg.p1);
                spawn_handle_bar(
                    parent,
                    assets,
                    arm_mat.clone(),
                    wp,
                    tail_pos,
                    handle_arm_w,
                    Z_BEZIER_SPLINE,
                    BezierHandleVisual::ArmC1(rel_idx + 1),
                );
                let target = BezierDragTarget::TailForward(rel_idx);
                let highlighted = planner_state.active_drag == Some(target)
                    || planner_state.hovered_handle == Some(target);
                parent.spawn((
                    BezierHandleVisual::HandleC1(rel_idx + 1),
                    Mesh2d(assets.rhombus.clone()),
                    MeshMaterial2d(if highlighted {
                        hi_mat.clone()
                    } else {
                        handle_mat.clone()
                    }),
                    Transform::from_xyz(tail_pos.x, tail_pos.y, Z_BEZIER_HANDLE)
                        .with_scale(Vec3::new(handle_sz, handle_sz, 1.0)),
                ));
            }

            // Waypoint endpoint node (distinct square for stop vs octagon for fly-through), speed pips, and label.
            let wp_pos = Vec2::from_array(seg.p1);
            let wp_target = BezierDragTarget::Endpoint(rel_idx);
            let wp_selected = planner_state.selected_waypoint == Some(rel_idx)
                || planner_state.active_drag == Some(wp_target)
                || planner_state.hovered_handle == Some(wp_target);
            let wp_mesh = if seg.target_speed <= 0.0 {
                assets.unit_square.clone()
            } else {
                assets.octagon.clone()
            };
            parent.spawn((
                BezierHandleVisual::Endpoint(rel_idx),
                Mesh2d(wp_mesh),
                MeshMaterial2d(if wp_selected {
                    hi_mat.clone()
                } else {
                    wp_mat.clone()
                }),
                Transform::from_xyz(wp_pos.x, wp_pos.y, Z_BEZIER_HANDLE + 0.05)
                    .with_scale(Vec3::new(node_sz, node_sz, 1.0)),
            ));

            spawn_waypoint_speed_pips(
                parent,
                assets,
                pip_track_mat.clone(),
                if wp_selected {
                    hi_mat.clone()
                } else {
                    active_mat.clone()
                },
                wp_pos,
                seg.target_speed,
                scale,
            );
        }
    });
}

fn spawn_segment_bar(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    mat: Handle<ColorMaterial>,
    a: Vec2,
    b: Vec2,
    thickness: f32,
    z: f32,
) {
    let delta = b - a;
    let len = delta.length();
    if !len.is_finite() || len <= 0.5 {
        return;
    }
    let mid = (a + b) * 0.5;
    let angle = delta.y.atan2(delta.x);
    parent.spawn((
        Mesh2d(assets.unit_square.clone()),
        MeshMaterial2d(mat),
        Transform::from_xyz(mid.x, mid.y, z)
            .with_rotation(Quat::from_rotation_z(angle))
            .with_scale(Vec3::new(len, thickness, 1.0)),
    ));
}

#[allow(clippy::too_many_arguments)]
fn spawn_handle_bar(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    mat: Handle<ColorMaterial>,
    a: Vec2,
    b: Vec2,
    thickness: f32,
    z: f32,
    marker: BezierHandleVisual,
) {
    let delta = b - a;
    let len = delta.length();
    if !len.is_finite() || len <= 0.5 {
        return;
    }
    let mid = (a + b) * 0.5;
    let angle = delta.y.atan2(delta.x);
    parent.spawn((
        marker,
        Mesh2d(assets.unit_square.clone()),
        MeshMaterial2d(mat),
        Transform::from_xyz(mid.x, mid.y, z)
            .with_rotation(Quat::from_rotation_z(angle))
            .with_scale(Vec3::new(len, thickness, 1.0)),
    ));
}

fn resolve_glyph_facing_angle(
    seg: &BezierSegment,
    t: f32,
    pos: Vec2,
    facing_mode: FacingMode,
    target_world: Option<Vec2>,
) -> f32 {
    let deriv = Vec2::from_array(seg.derivative(t));
    let tangent_angle = if deriv.length_squared() > 1e-4 {
        deriv.y.atan2(deriv.x)
    } else {
        0.0
    };
    match facing_mode {
        FacingMode::FollowTangent | FacingMode::LockTargetBearing(None) => tangent_angle,
        FacingMode::LockTargetBearing(Some(_)) => {
            if let Some(tgt) = target_world {
                let d = tgt - pos;
                if d.length_squared() > 1e-4 {
                    d.y.atan2(d.x)
                } else {
                    tangent_angle
                }
            } else {
                tangent_angle
            }
        }
    }
}

fn spawn_facing_glyph(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    mat: Handle<ColorMaterial>,
    pos: Vec2,
    angle_rad: f32,
    facing_mode: FacingMode,
    size: f32,
) {
    match facing_mode {
        FacingMode::FollowTangent => {
            parent.spawn((
                Mesh2d(assets.triangle_right.clone()),
                MeshMaterial2d(mat),
                Transform::from_xyz(pos.x, pos.y, Z_BEZIER_GLYPH)
                    .with_rotation(Quat::from_rotation_z(angle_rad))
                    .with_scale(Vec3::new(size, size * 0.9, 1.0)),
            ));
        }
        FacingMode::LockTargetBearing(_) => {
            parent.spawn((
                Mesh2d(assets.rhombus.clone()),
                MeshMaterial2d(mat.clone()),
                Transform::from_xyz(pos.x, pos.y, Z_BEZIER_GLYPH).with_scale(Vec3::new(
                    size * 0.65,
                    size * 0.65,
                    1.0,
                )),
            ));
            let tick_center = pos + Vec2::from_angle(angle_rad) * (size * 0.55);
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(mat),
                Transform::from_xyz(tick_center.x, tick_center.y, Z_BEZIER_GLYPH + 0.02)
                    .with_rotation(Quat::from_rotation_z(angle_rad))
                    .with_scale(Vec3::new(size * 0.75, (size * 0.22).max(2.5), 1.0)),
            ));
        }
    }
}

fn spawn_waypoint_speed_pips(
    parent: &mut ChildSpawnerCommands<'_>,
    assets: &ShipRenderAssets,
    track_mat: Handle<ColorMaterial>,
    fill_mat: Handle<ColorMaterial>,
    wp_pos: Vec2,
    target_speed: f32,
    scale: f32,
) {
    let pip_count = speed_pip_count(target_speed);
    let pip_w = (10.0 * scale).clamp(8.0, 26.0);
    let pip_h = (3.0 * scale).clamp(2.5, 8.0);
    let base_x = wp_pos.x + (14.0 * scale).clamp(11.0, 34.0);
    let base_y = wp_pos.y - (6.0 * scale).clamp(5.0, 16.0);

    if pip_count == 0 {
        parent.spawn((
            Mesh2d(assets.unit_square.clone()),
            MeshMaterial2d(fill_mat),
            Transform::from_xyz(base_x, wp_pos.y, Z_BEZIER_GLYPH).with_scale(Vec3::new(
                pip_w * 0.75,
                pip_w * 0.75,
                1.0,
            )),
        ));
    } else {
        for i in 0..4 {
            let y = base_y + (i as f32) * (pip_h * 1.45);
            let mat = if i < pip_count {
                fill_mat.clone()
            } else {
                track_mat.clone()
            };
            parent.spawn((
                Mesh2d(assets.unit_square.clone()),
                MeshMaterial2d(mat),
                Transform::from_xyz(base_x, y, Z_BEZIER_GLYPH)
                    .with_scale(Vec3::new(pip_w, pip_h, 1.0)),
            ));
        }
    }

    let label = if target_speed <= 0.0 {
        "STOP".to_string()
    } else {
        format!("{:.0}", target_speed)
    };
    parent.spawn((
        Text2d::new(label),
        TextFont {
            font_size: FontSize::Px((10.0 * scale.clamp(0.85, 1.8)).clamp(9.0, 18.0)),
            weight: FontWeight::BOLD,
            ..default()
        },
        TextColor(hud_palette::TEXT_PRIMARY),
        Transform::from_xyz(
            base_x + (18.0 * scale).clamp(14.0, 40.0),
            wp_pos.y,
            Z_BEZIER_GLYPH + 0.05,
        ),
    ));
}

/// Spawns the top-left tactical Flight & Camera HUD strip on `Startup`.
pub fn spawn_flight_planner_hud_system(
    mut commands: Commands,
    existing: Query<(), With<FlightPlannerHudRoot>>,
) {
    if !existing.is_empty() {
        return;
    }

    commands
        .spawn((
            FlightPlannerHudRoot,
            HudInputBlocker,
            Hovered::default(),
            FocusPolicy::Block,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(62.0),
                left: Val::Px(12.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(5.0),
                padding: UiRect::axes(Val::Px(10.0), Val::Px(7.0)),
                border: UiRect::all(Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(hud_palette::PANEL_BG),
            BorderColor::all(hud_palette::PANEL_BORDER),
        ))
        .with_children(|panel| {
            // Row 1: Camera follow, zoom badge, route edit toggle, facing mode, speed, clear.
            panel
                .spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|row| {
                    spawn_follow_button(row);
                    row.spawn((
                        CameraZoomBadgeText,
                        Text::new("[INT]"),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            weight: FontWeight::BOLD,
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_MUTED),
                    ));
                    spawn_facing_button(row);
                    spawn_speed_controls(row);
                    spawn_clear_route_button(row);
                });

            // Row 2: Station manning alerts + live velocity/waypoint telemetry.
            panel
                .spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(8.0),
                    ..default()
                })
                .with_children(|row| {
                    spawn_station_pill(row, true);
                    spawn_station_pill(row, false);
                    row.spawn((
                        FlightTelemetryText,
                        Text::new("|V|=0 u/s | WPs: 0"),
                        TextFont {
                            font_size: FontSize::Px(12.0),
                            ..default()
                        },
                        TextColor(hud_palette::TEXT_PRIMARY),
                    ));
                });
        });
}

fn spawn_follow_button(row: &mut ChildSpawnerCommands<'_>) {
    row.spawn((
        Button,
        Hovered::default(),
        CameraFollowToggleButton,
        Node {
            padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(4.0)),
            ..default()
        },
        BackgroundColor(hud_palette::BTN_IDLE_BG),
        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
        observe(
            |_activate: On<Activate>,
             mut rig: ResMut<CameraRig>,
             ships: Query<
                (Option<&SpaceTransform>, Option<&Transform>),
                With<ShipInteriorGrid>,
            >| {
                let ship_pos = ships
                    .iter()
                    .next()
                    .map(|(st, bt)| resolve_ship_world_transform(st, bt).translation.truncate());
                rig.toggle_follow_ship(ship_pos);
            },
        ),
    ))
    .with_children(|btn| {
        btn.spawn((
            CameraFollowToggleText,
            Text::new("[F] Follow: ON"),
            TextFont {
                font_size: FontSize::Px(12.0),
                weight: FontWeight::BOLD,
                ..default()
            },
            TextColor(hud_palette::TEXT_PRIMARY),
        ));
    });
}

fn spawn_facing_button(row: &mut ChildSpawnerCommands<'_>) {
    row.spawn((
        Button,
        Hovered::default(),
        FacingModeToggleButton,
        Node {
            padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(4.0)),
            ..default()
        },
        BackgroundColor(hud_palette::BTN_IDLE_BG),
        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
        observe(
            |_activate: On<Activate>,
             mut state: ResMut<FlightPlannerState>,
             ships: Query<(Entity, &BezierFlightPlan, Option<&CombatTargetState>)>,
             mut writer: MessageWriter<SetBezierFlightPlan>| {
                let Some((ship_entity, plan, combat_target)) = ships.iter().next() else {
                    state.desired_facing_mode = next_facing_mode(state.desired_facing_mode, None);
                    return;
                };
                let selected_target = combat_target.and_then(|c| c.selected_target);
                let current = if plan.is_active() {
                    plan.facing_mode
                } else {
                    state.desired_facing_mode
                };
                let next = next_facing_mode(current, selected_target);
                state.desired_facing_mode = next;
                if plan.is_active() {
                    let trimmed = active_trimmed_segments(plan);
                    if !trimmed.is_empty() {
                        let cmd = SetBezierFlightPlan::from_segments_g1(
                            ship_entity,
                            trimmed,
                            next,
                            state.locked_c2_waypoint.is_some() && plan.segments.len() >= 2,
                        );
                        writer.write(cmd);
                    }
                }
            },
        ),
    ))
    .with_children(|btn| {
        btn.spawn((
            FacingModeToggleText,
            Text::new("Facing: [>] Tangent"),
            TextFont {
                font_size: FontSize::Px(12.0),
                weight: FontWeight::MEDIUM,
                ..default()
            },
            TextColor(hud_palette::TEXT_PRIMARY),
        ));
    });
}

fn spawn_speed_controls(row: &mut ChildSpawnerCommands<'_>) {
    for (delta, label) in [
        (-WAYPOINT_SPEED_STEP, "Spd -"),
        (WAYPOINT_SPEED_STEP, "Spd +"),
    ] {
        row.spawn((
            Button,
            Hovered::default(),
            WaypointSpeedButton { delta },
            Node {
                padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(4.0)),
                ..default()
            },
            BackgroundColor(hud_palette::BTN_IDLE_BG),
            BorderColor::all(hud_palette::BTN_IDLE_BORDER),
            observe(
                move |_activate: On<Activate>,
                      mut state: ResMut<FlightPlannerState>,
                      ships: Query<(Entity, &BezierFlightPlan)>,
                      mut writer: MessageWriter<SetBezierFlightPlan>| {
                    state.default_target_speed = sanitize_speed(state.default_target_speed + delta);
                    if let Some((ship_entity, plan)) = ships.iter().next()
                        && plan.is_active()
                    {
                        let start = usize::from(plan.active_segment);
                        let idx = state
                            .selected_waypoint
                            .map(|rel| (start + rel).min(plan.segments.len().saturating_sub(1)))
                            .unwrap_or_else(|| plan.segments.len().saturating_sub(1));
                        if let Some(mut cmd) = adjust_waypoint_speed_command(
                            ship_entity,
                            plan,
                            idx,
                            delta,
                            plan.facing_mode,
                        ) {
                            cmd.preserve_handle_lengths = true;
                            if state.locked_c2_waypoint.is_some() {
                                cmd.decouple_first_joint = true;
                            }
                            writer.write(cmd);
                        }
                    }
                },
            ),
        ))
        .with_children(|btn| {
            btn.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(11.0),
                    weight: FontWeight::BOLD,
                    ..default()
                },
                TextColor(hud_palette::TEXT_PRIMARY),
            ));
        });
    }

    row.spawn((
        WaypointSpeedText,
        Text::new("140 u/s"),
        TextFont {
            font_size: FontSize::Px(12.0),
            weight: FontWeight::BOLD,
            ..default()
        },
        TextColor(hud_palette::TEXT_PRIMARY),
    ));
}

fn spawn_clear_route_button(row: &mut ChildSpawnerCommands<'_>) {
    row.spawn((
        Button,
        Hovered::default(),
        ClearFlightPlanButton,
        Node {
            padding: UiRect::axes(Val::Px(7.0), Val::Px(4.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(4.0)),
            ..default()
        },
        BackgroundColor(hud_palette::BTN_IDLE_BG),
        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
        observe(
            |_activate: On<Activate>,
             mut state: ResMut<FlightPlannerState>,
             ships: Query<Entity, With<BezierFlightPlan>>,
             mut writer: MessageWriter<ClearBezierFlightPlan>| {
                if let Some(ship_entity) = ships.iter().next() {
                    writer.write(ClearBezierFlightPlan { ship_entity });
                    state.selected_waypoint = None;
                    state.active_drag = None;
                    state.pen_drag = None;
                    state.locked_c2_waypoint = None;
                    state.last_pen_forward_handle = None;
                    state.last_plan_cursor = None;
                }
            },
        ),
    ))
    .with_children(|btn| {
        btn.spawn((
            Text::new("Clear Route"),
            TextFont {
                font_size: FontSize::Px(11.0),
                weight: FontWeight::MEDIUM,
                ..default()
            },
            TextColor(hud_palette::TEXT_PRIMARY),
        ));
    });
}

fn spawn_station_pill(row: &mut ChildSpawnerCommands<'_>, is_helm: bool) {
    let pill = row.spawn((
        Node {
            padding: UiRect::axes(Val::Px(6.0), Val::Px(2.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(4.0)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.06, 0.08, 0.12, 0.95)),
        BorderColor::all(hud_palette::BTN_IDLE_BORDER),
    ));
    let mut pill_cmd = pill;
    if is_helm {
        pill_cmd.insert(HelmStationStatusPill);
    } else {
        pill_cmd.insert(FireControlStatusPill);
    }
    pill_cmd.with_children(|p| {
        let label = if is_helm {
            "HELM: [!] UNMANNED"
        } else {
            "FIRE CTRL: [!] UNMANNED"
        };
        let mut txt = p.spawn((
            Text::new(label),
            TextFont {
                font_size: FontSize::Px(11.0),
                weight: FontWeight::BOLD,
                ..default()
            },
            TextColor(hud_palette::TEXT_PRIMARY),
        ));
        if is_helm {
            txt.insert(HelmStationStatusText);
        } else {
            txt.insert(FireControlStatusText);
        }
    });
}

fn style_toggle_button(
    active: bool,
    active_bg: Color,
    active_border: Color,
    hovered: bool,
    pressed: bool,
) -> (Color, Color) {
    if active {
        (active_bg, active_border)
    } else if pressed {
        (hud_palette::BTN_PRESSED_BG, hud_palette::BTN_HOVER_BORDER)
    } else if hovered {
        (hud_palette::BTN_HOVER_BG, hud_palette::BTN_HOVER_BORDER)
    } else {
        (hud_palette::BTN_IDLE_BG, hud_palette::BTN_IDLE_BORDER)
    }
}

fn station_hud_pill_style(spec: Option<&StationBadgeSpec>) -> (String, Color, Color) {
    match spec {
        Some(s) if s.alert == StationAlertKind::Operational => (
            format!("{} {}", s.icon_label, s.tag),
            Color::srgba(0.00, 0.30, 0.22, 0.92),
            s.border_color,
        ),
        Some(s) if s.alert == StationAlertKind::NoPower => (
            format!("{} {}", s.icon_label, s.tag),
            Color::srgba(0.45, 0.14, 0.02, 0.95),
            s.border_color,
        ),
        Some(s) => (
            format!("{} {}", s.icon_label, s.tag),
            Color::srgba(0.38, 0.32, 0.04, 0.95),
            s.border_color,
        ),
        None => (
            "[--] NONE".to_string(),
            hud_palette::BTN_IDLE_BG,
            hud_palette::BTN_IDLE_BORDER,
        ),
    }
}

/// Synchronizes the top-left tactical Flight & Camera HUD strip with live ship flight,
/// station manning (`UNMANNED` / `NO POWER`), and `FlightPlannerState` (read-only on sim).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_flight_planner_hud_system(
    rig: Res<CameraRig>,
    planner_state: Res<FlightPlannerState>,
    catalog: Option<Res<DataRegistry>>,
    ships: Query<ActiveFlightShip<'_>>,
    submodules: Query<(&PersistentId, &Submodule)>,
    crew: Query<(&CrewMember, &CrewLocation)>,
    mut follow_btn_q: Query<
        (
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            With<CameraFollowToggleButton>,
            Without<FacingModeToggleButton>,
            Without<ClearFlightPlanButton>,
            Without<HelmStationStatusPill>,
            Without<FireControlStatusPill>,
        ),
    >,
    mut facing_btn_q: Query<
        (
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            With<FacingModeToggleButton>,
            Without<CameraFollowToggleButton>,
            Without<ClearFlightPlanButton>,
            Without<HelmStationStatusPill>,
            Without<FireControlStatusPill>,
        ),
    >,
    mut clear_btn_q: Query<
        (
            &Hovered,
            Has<Pressed>,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (
            With<ClearFlightPlanButton>,
            Without<CameraFollowToggleButton>,
            Without<FacingModeToggleButton>,
            Without<HelmStationStatusPill>,
            Without<FireControlStatusPill>,
        ),
    >,
    mut helm_pill_q: Query<
        (&mut BackgroundColor, &mut BorderColor),
        (
            With<HelmStationStatusPill>,
            Without<FireControlStatusPill>,
            Without<CameraFollowToggleButton>,
            Without<FacingModeToggleButton>,
            Without<ClearFlightPlanButton>,
        ),
    >,
    mut fc_pill_q: Query<
        (&mut BackgroundColor, &mut BorderColor),
        (
            With<FireControlStatusPill>,
            Without<HelmStationStatusPill>,
            Without<CameraFollowToggleButton>,
            Without<FacingModeToggleButton>,
            Without<ClearFlightPlanButton>,
        ),
    >,
    mut text_sets: ParamSet<(
        Query<&mut Text, With<CameraFollowToggleText>>,
        Query<&mut Text, With<CameraZoomBadgeText>>,
        Query<&mut Text, With<FacingModeToggleText>>,
        Query<&mut Text, With<WaypointSpeedText>>,
        Query<&mut Text, With<HelmStationStatusText>>,
        Query<&mut Text, With<FireControlStatusText>>,
        Query<&mut Text, With<FlightTelemetryText>>,
    )>,
) {
    for (hovered, pressed, mut bg, mut border) in &mut follow_btn_q {
        let (b, br) = style_toggle_button(
            rig.follow_ship,
            hud_palette::SPEED_1X_BG,
            hud_palette::SPEED_1X_BORDER,
            hovered.get(),
            pressed,
        );
        bg.0 = b;
        *border = BorderColor::all(br);
    }
    for mut t in &mut text_sets.p0() {
        t.0 = if rig.follow_ship {
            "[F] Follow: ON".to_string()
        } else {
            "[F] Follow: OFF".to_string()
        };
    }

    let zoom_label = match rig.zoom_mode() {
        CameraZoomMode::InteriorCutaway => "[INTERIOR]",
        CameraZoomMode::Transitioning => "[CUTAWAY]",
        CameraZoomMode::TacticalExterior => "[TACTICAL]",
    };
    for mut t in &mut text_sets.p1() {
        t.0 = zoom_label.to_string();
    }

    let active_ship = ships.iter().next();
    let active_plan = active_ship.and_then(|s| s.6);
    let active_facing = active_plan
        .filter(|p| p.is_active())
        .map(|p| p.facing_mode)
        .unwrap_or(planner_state.desired_facing_mode);

    for (hovered, pressed, mut bg, mut border) in &mut facing_btn_q {
        let lock_mode = matches!(active_facing, FacingMode::LockTargetBearing(_));
        let (b, br) = style_toggle_button(
            lock_mode,
            Color::srgb(0.45, 0.24, 0.40),
            flight_palette::FACING_LOCK,
            hovered.get(),
            pressed,
        );
        bg.0 = b;
        *border = BorderColor::all(br);
    }
    for mut t in &mut text_sets.p2() {
        t.0 = match active_facing {
            FacingMode::FollowTangent => "Facing: [>] Tangent".to_string(),
            FacingMode::LockTargetBearing(Some(_)) => "Facing: [+] Lock Target".to_string(),
            FacingMode::LockTargetBearing(None) => "Facing: [+] Lock (No Tgt)".to_string(),
        };
    }

    let has_active_plan = active_plan.is_some_and(BezierFlightPlan::is_active);
    for (hovered, pressed, mut bg, mut border) in &mut clear_btn_q {
        let (b, br) =
            style_toggle_button(false, Color::BLACK, Color::BLACK, hovered.get(), pressed);
        bg.0 = if has_active_plan {
            b
        } else {
            Color::srgb(0.08, 0.10, 0.14)
        };
        *border = BorderColor::all(if has_active_plan {
            br
        } else {
            Color::srgb(0.18, 0.22, 0.28)
        });
    }

    let display_speed = active_plan
        .filter(|p| p.is_active())
        .and_then(|p| {
            let start = usize::from(p.active_segment);
            let idx = planner_state
                .selected_waypoint
                .map(|rel| (start + rel).min(p.segments.len().saturating_sub(1)))
                .unwrap_or_else(|| p.segments.len().saturating_sub(1));
            p.segments.get(idx).map(|s| s.target_speed)
        })
        .unwrap_or(planner_state.default_target_speed);
    for mut t in &mut text_sets.p3() {
        t.0 = if display_speed <= 0.0 {
            "STOP (0)".to_string()
        } else {
            format!("{display_speed:.0} u/s")
        };
    }

    // Station manning alerts & flight telemetry.
    let mut helm_spec: Option<StationBadgeSpec> = None;
    let mut fc_spec: Option<StationBadgeSpec> = None;
    let mut telemetry_str = "No active vessel".to_string();

    if let Some((_, ship_pid, hull, grid, st_opt, vel_opt, plan_opt, _)) = active_ship {
        let ship_subs: Vec<(&PersistentId, &Submodule)> = submodules
            .iter()
            .filter(|(_, s)| s.ship_id == *ship_pid)
            .collect();
        let ship_crew: Vec<(&CrewMember, &CrewLocation)> = crew
            .iter()
            .filter(|(_, loc)| loc.ship_id == *ship_pid)
            .collect();
        let manning = resolve_station_manning(*ship_pid, grid, &ship_subs, &ship_crew);

        helm_spec = ship_subs
            .iter()
            .find(|(_, s)| s.category == SubmoduleCategory::Helm)
            .and_then(|(pid, s)| {
                classify_station_alert(**pid, s, grid, &manning, catalog.as_deref())
            });
        fc_spec = ship_subs
            .iter()
            .find(|(_, s)| s.category == SubmoduleCategory::FireControl)
            .and_then(|(pid, s)| {
                classify_station_alert(**pid, s, grid, &manning, catalog.as_deref())
            });

        let speed = vel_opt
            .map(|v| (v.vx * v.vx + v.vy * v.vy).sqrt())
            .unwrap_or(0.0);
        let wp_count = plan_opt
            .filter(|p| p.is_active())
            .map(|p| {
                p.segments
                    .len()
                    .saturating_sub(usize::from(p.active_segment))
            })
            .unwrap_or(0);
        let drifting = st_opt
            .zip(vel_opt)
            .and_then(|(st, v)| velocity_ghost_spec(st, v))
            .is_some_and(|g| g.drifting);
        let drift_tag = if drifting { " [DRIFT]" } else { "" };
        telemetry_str = format!(
            "{} | |V|={speed:.0} u/s{drift_tag} | WPs: {wp_count}",
            hull.display_name
        );
    }

    let (helm_txt, helm_bg, helm_border) = station_hud_pill_style(helm_spec.as_ref());
    for (mut bg, mut border) in &mut helm_pill_q {
        bg.0 = helm_bg;
        *border = BorderColor::all(helm_border);
    }
    for mut t in &mut text_sets.p4() {
        t.0 = format!("HELM: {helm_txt}");
    }

    let (fc_txt, fc_bg, fc_border) = station_hud_pill_style(fc_spec.as_ref());
    for (mut bg, mut border) in &mut fc_pill_q {
        bg.0 = fc_bg;
        *border = BorderColor::all(fc_border);
    }
    for mut t in &mut text_sets.p5() {
        t.0 = format!("FIRE CTRL: {fc_txt}");
    }

    for mut t in &mut text_sets.p6() {
        t.0 = telemetry_str.clone();
    }
}
