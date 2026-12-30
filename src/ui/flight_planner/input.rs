//! Always-on Pen-tool Right-drag steering, Left-drag handle editing, and bounds arbitration.

use super::math::{
    BezierDragTarget, FlightPlannerState, active_trimmed_segments,
    drag_bezier_handle_command_with_agility, pick_bezier_handle_with_lifecycle,
    remove_waypoint_command,
};
use crate::components::{
    BezierFlightPlan, CombatTargetState, FacingMode, PersistentId, ShipHull, ShipInteriorGrid,
    SpaceTransform, SpaceVelocity, Submodule,
};
use crate::resources::DataRegistry;
use crate::systems::{
    ClearBezierFlightPlan, SetBezierFlightPlan, SpaceFlightConfig, compute_ship_thrust_authority,
};
use crate::ui::camera::{CameraRig, MainCamera};
use crate::ui::flight_pen_tool::{
    PenDragState, build_pen_waypoint_command_with_accel, incoming_handle_ratio_for_accel,
    resolve_flight_controls,
};
use crate::ui::ship_view::{TILE_SIZE, resolve_ship_world_transform};
use crate::ui::tile_picker::{HudPointerBlockers, primary_cursor_world_2d, world_to_ship_grid_pos};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

pub(super) fn resolve_ship_linear_accel(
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
