//! Top-left tactical Flight & Camera HUD bar builders and state synchronization.

use super::math::{
    FlightPlannerState, WAYPOINT_SPEED_STEP, active_trimmed_segments,
    adjust_waypoint_speed_command, flight_palette, next_facing_mode, sanitize_speed,
    velocity_ghost_spec,
};
use crate::components::{
    BezierFlightPlan, CombatTargetState, CrewLocation, CrewMember, FacingMode, PersistentId,
    ShipHull, ShipInteriorGrid, SpaceTransform, SpaceVelocity, Submodule, SubmoduleCategory,
};
use crate::resources::DataRegistry;
use crate::systems::{ClearBezierFlightPlan, SetBezierFlightPlan, resolve_station_manning};
use crate::ui::camera::{CameraRig, CameraZoomMode};
use crate::ui::hud::hud_palette;
use crate::ui::ship_view::{
    StationAlertKind, StationBadgeSpec, classify_station_alert, resolve_ship_world_transform,
};
use crate::ui::tile_picker::HudInputBlocker;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontWeight};
use bevy::ui::{FocusPolicy, Pressed};
use bevy::ui_widgets::{Activate, Button, observe};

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
