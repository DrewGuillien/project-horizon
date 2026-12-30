//! Pure Bezier handle geometry, palette, planner state, trimming, and command builders.

use crate::components::{
    BezierFlightPlan, BezierSegment, FacingMode, PersistentId, SpaceTransform, SpaceVelocity,
};
use crate::systems::{BezierWaypoint, ClearBezierFlightPlan, SetBezierFlightPlan};
use crate::ui::flight_pen_tool::{
    PenDragState, clamp_control_speed, incoming_handle_ratio_for_accel, is_incoming_c2_locked,
    resolve_agility_clamped_handles,
};
use bevy::prelude::*;

const MIN_WAYPOINT_SPEED: f32 = 0.0;
pub(super) const MAX_WAYPOINT_SPEED: f32 = 850.0;
pub(super) const WAYPOINT_SPEED_STEP: f32 = 25.0;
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
    pick_bezier_handle_with_lifecycle(world_pos, plan, pick_radius, None, 1.0)
}

/// Picks the closest pickable Bezier waypoint endpoint or forward handle within `pick_radius`
/// of `world_pos`, honoring active-flight departing-handle hiding (#68), hidden incoming `c2`,
/// and the final waypoint's forward handle.
pub fn pick_bezier_handle_with_lifecycle(
    world_pos: Vec2,
    plan: &BezierFlightPlan,
    pick_radius: f32,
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

pub(super) fn sanitize_speed(speed: f32) -> f32 {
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
                        let clamped = resolve_agility_clamped_handles(
                            &segs[rel - 1],
                            p0,
                            dir,
                            raw_speed,
                            out_vec,
                            prev_chord,
                            incoming_ratio,
                            ship_linear_accel,
                            fc_cfg,
                        );
                        let new_c1 = p0 + clamped.forward_vec;
                        segs[rel].c1 = [new_c1.x, new_c1.y];
                        segs[rel - 1].c2 = [clamped.incoming_handle.x, clamped.incoming_handle.y];
                        segs[rel - 1].target_speed = clamped.target_speed;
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
                    let clamped = resolve_agility_clamped_handles(
                        &segs[rel],
                        p1,
                        dir,
                        raw_speed,
                        out_vec,
                        chord,
                        incoming_ratio,
                        ship_linear_accel,
                        fc_cfg,
                    );
                    segs[rel].c2 = [clamped.incoming_handle.x, clamped.incoming_handle.y];
                    segs[rel].target_speed = clamped.target_speed;
                    updated_tail_fwd = Some((segs[rel].p1, clamped.forward_vec));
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
