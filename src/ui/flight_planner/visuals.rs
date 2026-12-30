//! World-space Bezier spline, control handle, facing glyph, speed pip, and velocity ghost rendering.

use super::input::resolve_ship_linear_accel;
use super::math::{
    BezierDragTarget, FlightPlannerState, MAX_WAYPOINT_SPEED, flight_palette, speed_pip_count,
    tail_forward_handle_pos, velocity_ghost_spec,
};
use crate::components::{
    BezierFlightPlan, BezierSegment, CombatTargetState, FacingMode, PersistentId, ShipHull,
    ShipInteriorGrid, SpaceTransform, SpaceVelocity, Submodule,
};
use crate::resources::DataRegistry;
use crate::systems::SpaceFlightConfig;
use crate::ui::camera::CameraRig;
use crate::ui::flight_pen_tool::{
    compute_pen_preview_spec_with_accel, incoming_handle_ratio_for_accel, resolve_flight_controls,
    spawn_pen_preview_visuals, spawn_world_bar,
};
use crate::ui::hud::hud_palette;
use crate::ui::ship_view::ShipRenderAssets;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};

const Z_BEZIER_SPLINE: f32 = 11.0;
const Z_BEZIER_HANDLE: f32 = 11.3;
const Z_BEZIER_GLYPH: f32 = 11.5;
const Z_VELOCITY_GHOST: f32 = 11.2;

const SPLINE_SAMPLES_PER_SEG: usize = 16;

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
        fc_cfg.max_speed,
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
    max_speed: f32,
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
            let speed_denom = if max_speed.is_finite() && max_speed > 1e-3 {
                max_speed
            } else {
                MAX_WAYPOINT_SPEED
            };
            let seg_speed_frac = (seg.target_speed / speed_denom).clamp(0.0, 1.0);
            let seg_line_w = line_w * (0.85 + 0.55 * seg_speed_frac);
            let mut prev = Vec2::from_array(seg.evaluate(t_start));
            for step in 1..=SPLINE_SAMPLES_PER_SEG {
                let frac = step as f32 / SPLINE_SAMPLES_PER_SEG as f32;
                let t = t_start + (1.0 - t_start) * frac;
                let cur = Vec2::from_array(seg.evaluate(t));
                spawn_world_bar(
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
                if let Some(arm_ent) = spawn_world_bar(
                    parent,
                    assets,
                    arm_mat.clone(),
                    p0,
                    c1,
                    handle_arm_w,
                    Z_BEZIER_SPLINE,
                ) {
                    parent
                        .commands()
                        .entity(arm_ent)
                        .insert(BezierHandleVisual::ArmC1(rel_idx));
                }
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
                if let Some(arm_ent) = spawn_world_bar(
                    parent,
                    assets,
                    arm_mat.clone(),
                    wp,
                    tail_pos,
                    handle_arm_w,
                    Z_BEZIER_SPLINE,
                ) {
                    parent
                        .commands()
                        .entity(arm_ent)
                        .insert(BezierHandleVisual::ArmC1(rel_idx + 1));
                }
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
