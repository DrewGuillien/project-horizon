use bevy::asset::AssetPlugin;
use bevy::ecs::message::MessageCursor;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::ui_widgets::Activate;
#[cfg(feature = "dev-tools")]
use project_horizon::components::ShipHull;
use project_horizon::components::{
    BezierFlightPlan, CrewLocation, CrewMember, CrewOrder, FacingMode, GridPos, PersistentId,
    ShipInteriorGrid, ShipTile, SpaceTransform, SpaceVelocity, Submodule, SubmoduleCategory,
    TileKind,
};
#[cfg(feature = "dev-tools")]
use project_horizon::systems::DevSwitchShipHullCommand;
use project_horizon::systems::{
    ClearBezierFlightPlan, SetBezierFlightPlan, SetSimClock, SimPlugin, resolve_station_manning,
};
use project_horizon::ui::{
    BACKDROP_GRID_SPACING, BACKDROP_STAR_COUNT, BACKDROP_STAR_SPAN, BackdropGridLine, BackdropRoot,
    BackdropStar, BezierDragTarget, CameraConfig, CameraFollowToggleButton, CameraFollowToggleText,
    CameraRig, ClearFlightPlanButton, CrewHudOrderText, CrewOrderPathSegment, CrewOrderTargetGlyph,
    FacingModeToggleButton, FacingModeToggleText, FlightPlannerModeButton, FlightPlannerState,
    FlightSplineContainer, HelmStationStatusText, HullExteriorSprite, MainCamera,
    RenderedShipRegistry, SelectedCrewState, SelectedTileState, StationAlertKind,
    SubmoduleVisualRoot, TILE_SIZE, UiPlugin, VelocityGhostRoot, WaypointSpeedButton,
    active_trimmed_segments, adjust_waypoint_speed_command, append_waypoint_command,
    bevy_asset_path, classify_station_alert, crew_world_position, deterministic_star_spec,
    drag_bezier_handle_command, grid_to_local_center, hull_sprite_size, next_facing_mode,
    order_for_tile_with_stations, order_visual_spec_with_target, pick_bezier_handle,
    remove_waypoint_command, snap_grid_origin, speed_pip_count, velocity_ghost_spec,
    world_to_ship_grid_pos, wrap_backdrop_coord,
};
#[cfg(feature = "dev-tools")]
use project_horizon::ui::{DevHullSwitchButton, DevHullSwitchButtonText, TileTarget};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

fn read_all_messages<M: Message + Clone>(world: &World) -> Vec<M> {
    let messages = world.resource::<Messages<M>>();
    let mut cursor = MessageCursor::<M>::default();
    cursor.read(messages).cloned().collect()
}

fn spawn_primary_window(app: &mut App) {
    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    app.world_mut().spawn((window, bevy::window::PrimaryWindow));
}

fn move_camera_and_cursor_to_world(app: &mut App, world_target: Vec2) {
    {
        let mut cam_q = app
            .world_mut()
            .query_filtered::<&mut Transform, With<MainCamera>>();
        let mut cam_t = cam_q.single_mut(app.world_mut()).expect("MainCamera");
        cam_t.translation.x = world_target.x;
        cam_t.translation.y = world_target.y;
    }
    let mut rig = app.world_mut().resource_mut::<CameraRig>();
    rig.target_position = world_target;
    rig.initialized = false;

    let mut win_q = app
        .world_mut()
        .query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>();
    if let Ok(mut win) = win_q.single_mut(app.world_mut()) {
        let center = Vec2::new(win.width() * 0.5, win.height() * 0.5);
        win.set_cursor_position(Some(center));
    }
}

fn tap_key(app: &mut App, key: KeyCode) {
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(key);
    app.update();
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    input.release(key);
    input.clear();
}

fn click_mouse_button(app: &mut App, button: MouseButton) {
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(button);
    app.update();
    {
        let mut input = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        input.clear_just_pressed(button);
        input.release(button);
    }
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
}

fn setup_paused_sim_ui_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 60.0,
    )));
    spawn_primary_window(&mut app);
    app.update();
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();
    app
}

fn ship_local_to_world(space_tf: &SpaceTransform, local: Vec2) -> Vec2 {
    let tf = Transform::from_xyz(space_tf.x as f32, space_tf.y as f32, 0.0)
        .with_rotation(Quat::from_rotation_z(space_tf.rotation));
    tf.to_matrix()
        .transform_point3(local.extend(0.0))
        .truncate()
}

#[test]
fn pure_bezier_editing_speed_pips_facing_and_velocity_ghost_helpers() {
    let tf = SpaceTransform {
        x: 100.0,
        y: -50.0,
        rotation: 0.0,
    };
    let vel = SpaceVelocity {
        vx: 0.0,
        vy: 120.0,
        angular_vel: 0.0,
    };
    let empty_plan = BezierFlightPlan::default();

    // 1. Append first waypoint from ship pose.
    let cmd1 = append_waypoint_command(
        Entity::PLACEHOLDER,
        &tf,
        &vel,
        &empty_plan,
        Vec2::new(340.0, 120.0),
        140.0,
        FacingMode::FollowTangent,
    );
    let mut plan = BezierFlightPlan::default();
    project_horizon::systems::apply_set_bezier_flight_plan(&tf, &vel, &mut plan, &cmd1);
    assert_eq!(plan.segments.len(), 1);

    // 2. Append second waypoint preserving C1 joint continuity.
    let cmd2 = append_waypoint_command(
        Entity::PLACEHOLDER,
        &tf,
        &vel,
        &plan,
        Vec2::new(620.0, -40.0),
        220.0,
        FacingMode::FollowTangent,
    );
    project_horizon::systems::apply_set_bezier_flight_plan(&tf, &vel, &mut plan, &cmd2);
    assert_eq!(plan.segments.len(), 2);

    // 3. Pick endpoint and control handles deterministically.
    let wp1 = Vec2::from_array(plan.segments[0].p1);
    assert_eq!(
        pick_bezier_handle(wp1, &plan, 20.0),
        Some(BezierDragTarget::Endpoint(0))
    );
    let c2_1 = Vec2::from_array(plan.segments[1].c2);
    assert_eq!(
        pick_bezier_handle(c2_1, &plan, 20.0),
        Some(BezierDragTarget::Control2(1))
    );

    // 4. Drag Control1(0) keeps velocity-tangent C1 entry direction (+Y) while adjusting handle length.
    let drag_cmd = drag_bezier_handle_command(
        Entity::PLACEHOLDER,
        &tf,
        &vel,
        &plan,
        BezierDragTarget::Control1(0),
        Vec2::new(220.0, 180.0),
        FacingMode::FollowTangent,
    )
    .expect("drag command");
    project_horizon::systems::apply_set_bezier_flight_plan(&tf, &vel, &mut plan, &drag_cmd);
    let entry_deriv = plan.segments[0].derivative(0.0);
    assert!(entry_deriv[1] > 50.0);
    assert!(entry_deriv[0].abs() < 1e-2);

    // 5. Adjust waypoint speed and verify discrete pip counts.
    let spd_cmd = adjust_waypoint_speed_command(
        Entity::PLACEHOLDER,
        &plan,
        1,
        80.0,
        FacingMode::FollowTangent,
    )
    .expect("speed command");
    project_horizon::systems::apply_set_bezier_flight_plan(&tf, &vel, &mut plan, &spd_cmd);
    assert!((plan.segments[1].target_speed - 300.0).abs() < 1e-3);
    assert_eq!(speed_pip_count(0.0), 0);
    assert_eq!(speed_pip_count(60.0), 1);
    assert_eq!(speed_pip_count(140.0), 2);
    assert_eq!(speed_pip_count(220.0), 3);
    assert_eq!(speed_pip_count(300.0), 4);

    // 6. Remove waypoint -> 1 segment left; removing last -> ClearBezierFlightPlan.
    let rm_ok = remove_waypoint_command(Entity::PLACEHOLDER, &plan, 1, FacingMode::FollowTangent)
        .expect("remove waypoint 1")
        .expect("still 1 segment left");
    project_horizon::systems::apply_set_bezier_flight_plan(&tf, &vel, &mut plan, &rm_ok);
    assert_eq!(plan.segments.len(), 1);
    let rm_clear =
        remove_waypoint_command(Entity::PLACEHOLDER, &plan, 0, FacingMode::FollowTangent)
            .expect("remove final waypoint");
    assert!(rm_clear.is_err());

    // 7. FacingMode toggle & velocity ghost vector drift detection.
    let tgt = Some(PersistentId(77));
    assert_eq!(
        next_facing_mode(FacingMode::FollowTangent, tgt),
        FacingMode::LockTargetBearing(tgt)
    );
    assert_eq!(
        next_facing_mode(FacingMode::LockTargetBearing(tgt), tgt),
        FacingMode::FollowTangent
    );

    assert!(velocity_ghost_spec(&tf, &SpaceVelocity::default()).is_none());
    let ghost_drift = velocity_ghost_spec(&tf, &vel).expect("moving ghost");
    assert!(ghost_drift.drifting);
    assert!((ghost_drift.speed - 120.0).abs() < 1e-3);

    let ghost_aligned = velocity_ghost_spec(
        &tf,
        &SpaceVelocity {
            vx: 120.0,
            vy: 0.0,
            angular_vel: 0.0,
        },
    )
    .expect("aligned ghost");
    assert!(!ghost_aligned.drifting);
}

#[test]
fn backdrop_math_wraps_deterministically_and_hull_sprite_paths_resolve_cleanly() {
    assert_eq!(
        snap_grid_origin(Vec2::new(250.0, -370.0), BACKDROP_GRID_SPACING),
        Vec2::new(240.0, -480.0)
    );
    let w = wrap_backdrop_coord(-5000.0, 2000.0, BACKDROP_STAR_SPAN);
    assert!((2000.0 - BACKDROP_STAR_SPAN * 0.5..2000.0 + BACKDROP_STAR_SPAN * 0.5).contains(&w));
    assert_ne!(
        deterministic_star_spec(0, BACKDROP_STAR_SPAN).base_pos,
        deterministic_star_spec(1, BACKDROP_STAR_SPAN).base_pos
    );

    for rel in [
        "assets/sprites/ships/aegis_mule_mk1.png",
        "assets/sprites/ships/helios_gladius_mk1.png",
    ] {
        assert!(Path::new(rel).exists(), "missing ship sprite `{rel}`");
        let asset_rel = bevy_asset_path(rel);
        assert!(asset_rel.starts_with("sprites/ships/"));
        assert!(Path::new(&format!("assets/{asset_rel}")).exists());
    }

    let mule_sz = hull_sprite_size("aegis_mule_mk1", 480.0, 288.0);
    let gladius_sz = hull_sprite_size("helios_gladius_mk1", 576.0, 336.0);
    assert!(mule_sz.x > 480.0 && mule_sz.y > 288.0);
    assert!(gladius_sz.x > mule_sz.x && gladius_sz.y > mule_sz.y);
}

#[test]
fn ship_visual_root_tile_picking_and_crew_picking_follow_rotated_translated_space_transform() {
    let mut app = setup_paused_sim_ui_app();

    let (ship_entity, ship_pid, grid) = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PersistentId, &ShipInteriorGrid)>();
        let (e, p, g) = q.single(app.world()).expect("starter ship");
        (e, *p, g.clone())
    };

    let pose = SpaceTransform {
        x: 360.0,
        y: -210.0,
        rotation: 0.72,
    };
    *app.world_mut()
        .get_mut::<SpaceTransform>(ship_entity)
        .unwrap() = pose;
    app.update();

    // 1. ShipVisualRoot matches SpaceTransform translation & rotation without mutating SpaceTransform.
    let root_ent = *app
        .world()
        .resource::<RenderedShipRegistry>()
        .ships
        .get(&ship_entity)
        .expect("ShipVisualRoot");
    let root_tf = *app.world().get::<Transform>(root_ent).unwrap();
    assert!((root_tf.translation.x - 360.0).abs() < 1e-3);
    assert!((root_tf.translation.y + 210.0).abs() < 1e-3);
    let (_, _, root_z_rot) = root_tf.rotation.to_euler(EulerRot::XYZ);
    assert!((root_z_rot - 0.72).abs() < 1e-3);
    assert_eq!(
        *app.world().get::<SpaceTransform>(ship_entity).unwrap(),
        pose
    );

    // 2. Tile picking accounts for SpaceTransform translation & rotation (use unoccupied Floor tile).
    let target_tile = GridPos(4, 3);
    let local_tile = grid_to_local_center(
        target_tile.x(),
        target_tile.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    let world_tile = ship_local_to_world(&pose, local_tile);
    let picked = world_to_ship_grid_pos(world_tile, &root_tf, grid.width, grid.height, TILE_SIZE);
    assert_eq!(picked, Some(target_tile));

    move_camera_and_cursor_to_world(&mut app, world_tile);
    click_mouse_button(&mut app, MouseButton::Left);
    let sel_tile = app.world().resource::<SelectedTileState>().selected;
    assert_eq!(
        sel_tile.map(|t| (t.ship_entity, t.pos)),
        Some((ship_entity, target_tile))
    );

    // 3. Crew world position and pointer picking work accurately under rotated/translated ship.
    let (crew_ent, crew_loc) = {
        let mut q = app.world_mut().query::<(Entity, &CrewLocation)>();
        let (e, loc) = q
            .iter(app.world())
            .find(|(_, l)| l.ship_id == ship_pid)
            .expect("starter crew");
        (e, loc.clone())
    };
    let crew_world = crew_world_position(&crew_loc, &grid, &root_tf);
    move_camera_and_cursor_to_world(&mut app, crew_world);
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(crew_ent)
    );
}

#[test]
fn hull_sprite_loads_with_asset_server_and_fades_cleanly_across_cutaway_zoom() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), SimPlugin, UiPlugin));
    app.init_resource::<Assets<Image>>();
    app.update();

    let sprite_meta = {
        let mut q = app
            .world_mut()
            .query::<(&HullExteriorSprite, &Visibility)>();
        q.single(app.world())
            .map(|(h, v)| (h.clone(), *v))
            .expect("HullExteriorSprite spawned")
    };
    assert_eq!(
        sprite_meta.0.sprite_path.as_deref(),
        Some("assets/sprites/ships/aegis_mule_mk1.png")
    );
    assert!(sprite_meta.0.loaded_via_asset_server);
    // Default zoom is interior cutaway -> hidden.
    assert_eq!(sprite_meta.1, Visibility::Hidden);

    // Switch to tactical preset zoom -> exterior hull sprite becomes visible.
    let tac_scale = app.world().resource::<CameraConfig>().tactical_preset_scale;
    {
        let mut rig = app.world_mut().resource_mut::<CameraRig>();
        rig.target_scale = tac_scale;
        rig.initialized = false;
    }
    app.update();

    let vis_after = {
        let mut q = app.world_mut().query::<&Visibility>();
        let sprite_ent = app
            .world_mut()
            .query_filtered::<Entity, With<HullExteriorSprite>>()
            .single(app.world())
            .unwrap();
        *q.get(app.world(), sprite_ent).unwrap()
    };
    assert_eq!(vis_after, Visibility::Inherited);
}

#[test]
fn starfield_backdrop_spawns_and_camera_follow_tracks_ship_without_locking_manual_pan() {
    let mut app = setup_paused_sim_ui_app();

    // 1. Backdrop root, grid lines, and stars exist.
    assert_eq!(
        app.world_mut()
            .query::<&BackdropRoot>()
            .iter(app.world())
            .count(),
        1
    );
    assert!(
        app.world_mut()
            .query::<&BackdropGridLine>()
            .iter(app.world())
            .count()
            >= 40
    );
    assert_eq!(
        app.world_mut()
            .query::<&BackdropStar>()
            .iter(app.world())
            .count(),
        BACKDROP_STAR_COUNT
    );

    let ship_entity = app
        .world_mut()
        .query_filtered::<Entity, With<ShipInteriorGrid>>()
        .single(app.world())
        .unwrap();

    // 2. Camera follow starts ON and tracks SpaceTransform translation.
    assert!(app.world().resource::<CameraRig>().follow_ship);
    {
        let mut st = app
            .world_mut()
            .get_mut::<SpaceTransform>(ship_entity)
            .unwrap();
        st.x = 500.0;
        st.y = -250.0;
    }
    app.update();
    let target_after_move = app.world().resource::<CameraRig>().target_position;
    assert!((target_after_move - Vec2::new(500.0, -250.0)).length() < 1e-2);

    // 3. Manual pan (WASD) adjusts target_position freely while follow_ship stays ON (never locked!).
    tap_key(&mut app, KeyCode::KeyD);
    let target_after_pan = app.world().resource::<CameraRig>().target_position;
    assert!(target_after_pan.x > 500.5);
    let pan_offset = target_after_pan - Vec2::new(500.0, -250.0);

    // Further ship motion preserves the manual pan offset.
    {
        let mut st = app
            .world_mut()
            .get_mut::<SpaceTransform>(ship_entity)
            .unwrap();
        st.x = 700.0;
        st.y = -150.0;
    }
    app.update();
    let target_after_ship_move2 = app.world().resource::<CameraRig>().target_position;
    assert!((target_after_ship_move2 - (Vec2::new(700.0, -150.0) + pan_offset)).length() < 1.0);

    // 4. Toggle Camera Follow OFF via [F] key (when no tile is targeted) -> ship moves without moving camera.
    tap_key(&mut app, KeyCode::KeyF);
    assert!(!app.world().resource::<CameraRig>().follow_ship);
    let frozen_target = app.world().resource::<CameraRig>().target_position;
    {
        let mut st = app
            .world_mut()
            .get_mut::<SpaceTransform>(ship_entity)
            .unwrap();
        st.x = 1200.0;
        st.y = 400.0;
    }
    app.update();
    assert_eq!(
        app.world().resource::<CameraRig>().target_position,
        frozen_target
    );

    // 5. Toggle Camera Follow back ON via HUD button -> recenters onto ship and updates HUD text.
    let follow_btn = app
        .world_mut()
        .query_filtered::<Entity, With<CameraFollowToggleButton>>()
        .single(app.world())
        .unwrap();
    app.world_mut().trigger(Activate { entity: follow_btn });
    app.update();
    assert!(app.world().resource::<CameraRig>().follow_ship);
    assert!(
        (app.world().resource::<CameraRig>().target_position - Vec2::new(1200.0, 400.0)).length()
            < 1e-2
    );
    let follow_txt = app
        .world_mut()
        .query_filtered::<&Text, With<CameraFollowToggleText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert!(follow_txt.contains("ON"));
}

#[test]
fn crew_man_station_ui_orders_and_unmanned_no_power_badges_update_cleanly() {
    let mut app = setup_paused_sim_ui_app();

    let (ship_entity, ship_pid, grid) = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PersistentId, &ShipInteriorGrid)>();
        let (e, p, g) = q.single(app.world()).expect("starter ship");
        (e, *p, g.clone())
    };

    // Find Helm, FireControl, and Dorsal Turret Weapon stations.
    let mut find_sub = |cat: SubmoduleCategory| -> (PersistentId, Submodule) {
        let mut q = app.world_mut().query::<(&PersistentId, &Submodule)>();
        q.iter(app.world())
            .find(|(_, s)| s.ship_id == ship_pid && s.category == cat)
            .map(|(p, s)| (*p, s.clone()))
            .expect("station submodule")
    };
    let (helm_pid, helm_sub) = find_sub(SubmoduleCategory::Helm);
    let (fc_pid, fc_sub) = find_sub(SubmoduleCategory::FireControl);
    let (wpn_pid, wpn_sub) = {
        let mut q = app.world_mut().query::<(&PersistentId, &Submodule)>();
        q.iter(app.world())
            .find(|(_, s)| {
                s.ship_id == ship_pid
                    && s.category == SubmoduleCategory::Weapon
                    && s.hardpoint_id.as_deref() == Some("hp_dorsal_turret")
            })
            .map(|(p, s)| (*p, s.clone()))
            .expect("dorsal turret")
    };

    // Verify order_for_tile_with_stations resolves station tiles to CrewOrder::ManStation.
    let subs_vec = vec![
        (&helm_pid, &helm_sub),
        (&fc_pid, &fc_sub),
        (&wpn_pid, &wpn_sub),
    ];
    for (pid, sub) in [
        (&helm_pid, &helm_sub),
        (&fc_pid, &fc_sub),
        (&wpn_pid, &wpn_sub),
    ] {
        let tile = grid.get(sub.grid_pos.x(), sub.grid_pos.y()).unwrap();
        assert_eq!(
            order_for_tile_with_stations(sub.grid_pos, tile, &subs_vec, ship_pid),
            Some(CrewOrder::ManStation(*pid))
        );
    }

    // Dorsal turret starts UNMANNED; verify world-space SubmoduleVisualRoot badge says "UNMANNED".
    {
        let mut sub_root_q = app.world_mut().query::<&SubmoduleVisualRoot>();
        let turret_badge_text_ent = sub_root_q
            .iter(app.world())
            .find_map(|r| {
                let sub = app.world().get::<Submodule>(r.submodule_entity)?;
                (sub.hardpoint_id.as_deref() == Some("hp_dorsal_turret"))
                    .then_some(r.station_badge_text)
            })
            .flatten()
            .expect("Dorsal turret badge text");
        assert_eq!(
            app.world().get::<Text2d>(turret_badge_text_ent).unwrap().0,
            "UNMANNED"
        );
    }

    // Move the starter Helm officer off Helm so Helm becomes UNMANNED.
    let (crew_ent, _) = {
        let mut q = app.world_mut().query::<(Entity, &CrewLocation)>();
        let (e, loc) = q
            .iter(app.world())
            .find(|(_, l)| l.ship_id == ship_pid && l.tile == helm_sub.grid_pos)
            .expect("pilot on Helm");
        (e, loc.clone())
    };
    let crew_world = grid_to_local_center(
        helm_sub.grid_pos.x(),
        helm_sub.grid_pos.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    move_camera_and_cursor_to_world(&mut app, crew_world);
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(crew_ent)
    );

    // Move pilot to adjacent floor tile (7, 1) and run a few ticks so Helm is UNMANNED.
    let off_helm_world = grid_to_local_center(7, 1, grid.width, grid.height, TILE_SIZE);
    move_camera_and_cursor_to_world(&mut app, off_helm_world);
    click_mouse_button(&mut app, MouseButton::Right);
    app.world_mut().write_message(SetSimClock::SetSpeed {
        multiplier: 16,
        unpause: true,
    });
    for _ in 0..30 {
        app.update();
        if app.world().get::<CrewLocation>(crew_ent).unwrap().tile == GridPos(7, 1) {
            break;
        }
    }
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();

    let helm_hud_txt = app
        .world_mut()
        .query_filtered::<&Text, With<HelmStationStatusText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert!(helm_hud_txt.contains("UNMANNED"));

    // Right-click Helm tile while paused -> issues CrewOrder::ManStation(helm_pid) + [H] HUD + path.
    let helm_world = grid_to_local_center(
        helm_sub.grid_pos.x(),
        helm_sub.grid_pos.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    move_camera_and_cursor_to_world(&mut app, helm_world);
    click_mouse_button(&mut app, MouseButton::Right);

    let member = app.world().get::<CrewMember>(crew_ent).unwrap().clone();
    assert_eq!(member.current_order, CrewOrder::ManStation(helm_pid));
    assert!(
        order_visual_spec_with_target(&member.current_order, Some(helm_sub.grid_pos)).is_some()
    );

    let hud_order_txt = app
        .world_mut()
        .query_filtered::<&Text, With<CrewHudOrderText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert!(hud_order_txt.contains("[H] Man Station"));

    let path_count = app
        .world_mut()
        .query::<&CrewOrderPathSegment>()
        .iter(app.world())
        .count();
    assert!(path_count > 0);
    let glyph_vis = app
        .world_mut()
        .query_filtered::<&Visibility, With<CrewOrderTargetGlyph>>()
        .iter(app.world())
        .any(|v| *v == Visibility::Inherited);
    assert!(glyph_vis);

    // Unpause briefly so crew reaches Helm -> Helm HUD pill flips to [OK] MANNED.
    app.world_mut().write_message(SetSimClock::SetSpeed {
        multiplier: 16,
        unpause: true,
    });
    for _ in 0..90 {
        app.update();
        let loc = app.world().get::<CrewLocation>(crew_ent).unwrap();
        if loc.tile == helm_sub.grid_pos && loc.path.is_empty() {
            break;
        }
    }
    let helm_hud_manned = app
        .world_mut()
        .query_filtered::<&Text, With<HelmStationStatusText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert!(helm_hud_manned.contains("MANNED"));
    assert!(!helm_hud_manned.contains("UNMANNED"));

    // Sever power conduit on Helm tile -> badge switches to NO POWER.
    {
        let mut g = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        let t = g
            .get_mut(helm_sub.grid_pos.x(), helm_sub.grid_pos.y())
            .unwrap();
        t.conduit_intact = false;
        t.power_connected = false;
    }
    app.update();
    let helm_hud_nopower = app
        .world_mut()
        .query_filtered::<&Text, With<HelmStationStatusText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert!(helm_hud_nopower.contains("NO POWER"));

    // Verify classify_station_alert & SubmoduleVisualRoot world-space badge text match NO POWER / UNMANNED.
    let mut sub_root_q = app.world_mut().query::<&SubmoduleVisualRoot>();
    let helm_badge_text_ent = sub_root_q
        .iter(app.world())
        .find_map(|r| {
            let sub = app.world().get::<Submodule>(r.submodule_entity)?;
            (sub.category == SubmoduleCategory::Helm).then_some(r.station_badge_text)
        })
        .flatten()
        .expect("Helm station badge text");
    assert_eq!(
        app.world().get::<Text2d>(helm_badge_text_ent).unwrap().0,
        "NO POWER"
    );

    let manning = resolve_station_manning(
        ship_pid,
        app.world().get::<ShipInteriorGrid>(ship_entity).unwrap(),
        &subs_vec,
        &[(
            app.world().get::<CrewMember>(crew_ent).unwrap(),
            app.world().get::<CrewLocation>(crew_ent).unwrap(),
        )],
    );
    assert_eq!(
        classify_station_alert(
            helm_pid,
            &helm_sub,
            app.world().get::<ShipInteriorGrid>(ship_entity).unwrap(),
            &manning,
            None,
        )
        .unwrap()
        .alert,
        StationAlertKind::NoPower
    );

    // Also check FireControl & Weapon tiles issue ManStation via [M] Order Mode and [H] hotkey.
    let fc_world = grid_to_local_center(
        fc_sub.grid_pos.x(),
        fc_sub.grid_pos.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    tap_key(&mut app, KeyCode::KeyM);
    move_camera_and_cursor_to_world(&mut app, fc_world);
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world()
            .get::<CrewMember>(crew_ent)
            .unwrap()
            .current_order,
        CrewOrder::ManStation(fc_pid)
    );

    let wpn_world = grid_to_local_center(
        wpn_sub.grid_pos.x(),
        wpn_sub.grid_pos.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    move_camera_and_cursor_to_world(&mut app, wpn_world);
    app.update();
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(crew_ent),
        "crew must remain selected before KeyH"
    );
    assert_eq!(
        app.world()
            .resource::<SelectedTileState>()
            .hovered
            .map(|t| t.pos),
        Some(wpn_sub.grid_pos),
        "wpn_sub must be hovered before KeyH"
    );
    tap_key(&mut app, KeyCode::KeyH);
    assert_eq!(
        app.world()
            .get::<CrewMember>(crew_ent)
            .unwrap()
            .current_order,
        CrewOrder::ManStation(wpn_pid)
    );
}

#[test]
fn bezier_planner_ui_edits_while_paused_guards_tile_picking_and_renders_velocity_ghost() {
    // 1. UiPlugin-only check: planner mode guards tile picking and emits commands without mutating sim.
    let mut ui_only = App::new();
    ui_only.add_plugins((MinimalPlugins, UiPlugin));
    spawn_primary_window(&mut ui_only);
    let dummy_ship = ui_only
        .world_mut()
        .spawn((
            PersistentId(1),
            ShipInteriorGrid {
                width: 4,
                height: 4,
                tiles: vec![
                    ShipTile {
                        kind: TileKind::Floor,
                        door_open: false,
                        gases: HashMap::from([("oxygen".to_string(), 100.0)]),
                        fire_intensity: 0.0,
                        power_connected: true,
                        conduit_intact: true,
                        breach_severity: 0.0,
                        deep_scar_level: 0,
                        submodule_id: None,
                    };
                    16
                ],
            },
            SpaceTransform::default(),
            SpaceVelocity::default(),
            BezierFlightPlan::default(),
        ))
        .id();
    ui_only.update();

    // Turn Route Edit ON via [N] -> clicking over ship tile plots Bezier waypoint instead of picking tile.
    tap_key(&mut ui_only, KeyCode::KeyN);
    assert!(
        ui_only
            .world()
            .resource::<FlightPlannerState>()
            .planner_mode
    );
    move_camera_and_cursor_to_world(&mut ui_only, Vec2::new(10.0, 10.0));
    click_mouse_button(&mut ui_only, MouseButton::Left);
    assert_eq!(
        ui_only.world().resource::<SelectedTileState>().selected,
        None
    );
    assert!(!read_all_messages::<SetBezierFlightPlan>(ui_only.world()).is_empty());
    assert!(
        !ui_only
            .world()
            .get::<BezierFlightPlan>(dummy_ship)
            .unwrap()
            .is_active()
    );

    // 2. Full SimPlugin + UiPlugin paused & unpaused Bezier route flow + velocity ghost.
    let mut app = setup_paused_sim_ui_app();
    let (ship_entity, ship_pid, grid) = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PersistentId, &ShipInteriorGrid)>();
        let (e, p, g) = q.single(app.world()).unwrap();
        (e, *p, g.clone())
    };
    let helm_sub = {
        let mut q = app.world_mut().query::<&Submodule>();
        q.iter(app.world())
            .find(|s| s.ship_id == ship_pid && s.category == SubmoduleCategory::Helm)
            .unwrap()
            .clone()
    };
    let helm_crew = app
        .world_mut()
        .query::<(Entity, &CrewLocation)>()
        .iter(app.world())
        .find(|(_, l)| l.ship_id == ship_pid)
        .map(|(e, _)| e)
        .unwrap();
    // Place crew at Helm so thrusters fire immediately when unpaused.
    app.world_mut()
        .get_mut::<CrewLocation>(helm_crew)
        .unwrap()
        .tile = helm_sub.grid_pos;

    // Toggle Route Edit ON via HUD button while PAUSED.
    let mode_btn = app
        .world_mut()
        .query_filtered::<Entity, With<FlightPlannerModeButton>>()
        .single(app.world())
        .unwrap();
    app.world_mut().trigger(Activate { entity: mode_btn });
    app.update();
    assert!(app.world().resource::<FlightPlannerState>().planner_mode);

    // Plot two waypoints while PAUSED.
    move_camera_and_cursor_to_world(&mut app, Vec2::new(320.0, 120.0));
    click_mouse_button(&mut app, MouseButton::Left);
    move_camera_and_cursor_to_world(&mut app, Vec2::new(640.0, -80.0));
    click_mouse_button(&mut app, MouseButton::Left);

    let plan = app
        .world()
        .get::<BezierFlightPlan>(ship_entity)
        .unwrap()
        .clone();
    assert_eq!(plan.segments.len(), 2);
    assert!(plan.is_active());

    // Drag control handle c2 of segment 0 while PAUSED and verify live handle update.
    let orig_c2 = Vec2::from_array(plan.segments[0].c2);
    let dragged_c2 = orig_c2 + Vec2::new(0.0, 90.0);
    move_camera_and_cursor_to_world(&mut app, orig_c2);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear_just_pressed(MouseButton::Left);
    move_camera_and_cursor_to_world(&mut app, dragged_c2);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
    let updated_c2 = Vec2::from_array(
        app.world()
            .get::<BezierFlightPlan>(ship_entity)
            .unwrap()
            .segments[0]
            .c2,
    );
    assert!((updated_c2 - dragged_c2).length() < 1e-2);

    // Spline container has child meshes for spline, control handles, speed pips, and facing glyph.
    let spline_container = app
        .world_mut()
        .query_filtered::<Entity, With<FlightSplineContainer>>()
        .single(app.world())
        .unwrap();
    let child_count = app
        .world()
        .get::<Children>(spline_container)
        .map_or(0, |c| c.len());
    assert!(child_count > 10);

    // Adjust speed via WaypointSpeedButton and toggle Facing Mode via HUD button while PAUSED.
    let spd_plus = app
        .world_mut()
        .query::<(Entity, &WaypointSpeedButton)>()
        .iter(app.world())
        .find_map(|(e, b)| (b.delta > 0.0).then_some(e))
        .unwrap();
    app.world_mut().trigger(Activate { entity: spd_plus });
    app.update();
    assert_eq!(
        app.world()
            .resource::<FlightPlannerState>()
            .selected_waypoint,
        Some(0)
    );
    assert!(
        (app.world()
            .get::<BezierFlightPlan>(ship_entity)
            .unwrap()
            .segments[0]
            .target_speed
            - 160.0)
            .abs()
            < 1e-3
    );

    let facing_btn = app
        .world_mut()
        .query_filtered::<Entity, With<FacingModeToggleButton>>()
        .single(app.world())
        .unwrap();
    app.world_mut().trigger(Activate { entity: facing_btn });
    app.update();
    assert!(matches!(
        app.world()
            .get::<BezierFlightPlan>(ship_entity)
            .unwrap()
            .facing_mode,
        FacingMode::LockTargetBearing(_)
    ));
    let facing_txt = app
        .world_mut()
        .query_filtered::<&Text, With<FacingModeToggleText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert!(facing_txt.contains("Lock"));

    // Unpause -> ship accelerates along Bezier route and VelocityGhostRoot becomes visible!
    app.world_mut().write_message(SetSimClock::SetSpeed {
        multiplier: 4,
        unpause: true,
    });
    for _ in 0..25 {
        app.update();
    }
    let vel = *app.world().get::<SpaceVelocity>(ship_entity).unwrap();
    assert!((vel.vx * vel.vx + vel.vy * vel.vy).sqrt() > 10.0);

    let ghost_root = app
        .world_mut()
        .query::<&VelocityGhostRoot>()
        .single(app.world())
        .unwrap()
        .clone();
    assert_eq!(
        *app.world().get::<Visibility>(ghost_root.shaft).unwrap(),
        Visibility::Inherited
    );
    assert_eq!(
        *app.world().get::<Visibility>(ghost_root.arrowhead).unwrap(),
        Visibility::Inherited
    );

    // Escape while planner_mode == true closes planner mode without deselecting active crew.
    app.world_mut().resource_mut::<SelectedCrewState>().selected = Some(helm_crew);
    assert!(app.world().resource::<FlightPlannerState>().planner_mode);
    tap_key(&mut app, KeyCode::Escape);
    assert!(!app.world().resource::<FlightPlannerState>().planner_mode);
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(helm_crew)
    );

    // Clear route via ClearFlightPlanButton -> emits ClearBezierFlightPlan and clears plan cleanly.
    let clear_btn = app
        .world_mut()
        .query_filtered::<Entity, With<ClearFlightPlanButton>>()
        .single(app.world())
        .unwrap();
    app.world_mut().trigger(Activate { entity: clear_btn });
    app.update();
    assert!(!read_all_messages::<ClearBezierFlightPlan>(app.world()).is_empty());
    assert!(
        !app.world()
            .get::<BezierFlightPlan>(ship_entity)
            .unwrap()
            .is_active()
    );

    // 3. Multi-segment editing during active 16x flight when active_segment > 0 && segment_t > 0.4:
    //    multi-frame drag stays locked, append rebases selection, speed adjustment & trim preserve
    //    forward curve progress without snapping the ship backward.
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();
    tap_key(&mut app, KeyCode::KeyN);
    assert!(app.world().resource::<FlightPlannerState>().planner_mode);

    let tf_now = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    let base = Vec2::new(tf_now.x as f32, tf_now.y as f32);
    for offset in [
        Vec2::new(220.0, 0.0),
        Vec2::new(520.0, 0.0),
        Vec2::new(840.0, 0.0),
        Vec2::new(1180.0, 40.0),
    ] {
        move_camera_and_cursor_to_world(&mut app, base + offset);
        click_mouse_button(&mut app, MouseButton::Left);
    }
    assert_eq!(
        app.world()
            .get::<BezierFlightPlan>(ship_entity)
            .unwrap()
            .segments
            .len(),
        4
    );

    app.world_mut().write_message(SetSimClock::SetSpeed {
        multiplier: 16,
        unpause: true,
    });
    let advance_until_mid_next_seg = |app: &mut App| {
        for _ in 0..240 {
            app.update();
            let p = app.world().get::<BezierFlightPlan>(ship_entity).unwrap();
            if p.active_segment >= 1 && p.segment_t > 0.4 {
                return true;
            }
        }
        false
    };
    // Unfollow camera so cursor-pinned world edits stay steady while the ship keeps moving at 16x.
    app.world_mut().resource_mut::<CameraRig>().follow_ship = false;
    assert!(
        advance_until_mid_next_seg(&mut app),
        "ship should advance into active_segment >= 1 && segment_t > 0.4"
    );

    // 3a. Multi-frame drag while active_segment > 0 && segment_t > 0.4.
    let plan_before_drag = app
        .world()
        .get::<BezierFlightPlan>(ship_entity)
        .unwrap()
        .clone();
    let start_pos = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    let trimmed_before_drag = active_trimmed_segments(&plan_before_drag);
    let active_seg_idx = usize::from(plan_before_drag.active_segment);
    let orig_c2 = Vec2::from_array(plan_before_drag.segments[active_seg_idx].c2);
    let drag_mid = orig_c2 + Vec2::new(0.0, 40.0);
    let drag_end = orig_c2 + Vec2::new(0.0, 80.0);

    move_camera_and_cursor_to_world(&mut app, orig_c2);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    app.update();
    assert_eq!(
        app.world().resource::<FlightPlannerState>().active_drag,
        Some(BezierDragTarget::Control2(0))
    );
    assert_eq!(
        app.world()
            .resource::<FlightPlannerState>()
            .selected_waypoint,
        Some(0)
    );
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear_just_pressed(MouseButton::Left);

    // Frame 2 & 3 of active drag while simulation continues advancing.
    move_camera_and_cursor_to_world(&mut app, drag_mid);
    app.update();
    assert_eq!(
        app.world().resource::<FlightPlannerState>().active_drag,
        Some(BezierDragTarget::Control2(0)),
        "drag must stay locked on frame 2 after active_segment resets to 0"
    );
    move_camera_and_cursor_to_world(&mut app, drag_end);
    app.update();
    assert_eq!(
        app.world().resource::<FlightPlannerState>().active_drag,
        Some(BezierDragTarget::Control2(0))
    );
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
    assert!(
        app.world()
            .resource::<FlightPlannerState>()
            .active_drag
            .is_none()
    );

    let plan_after_drag = app
        .world()
        .get::<BezierFlightPlan>(ship_entity)
        .unwrap()
        .clone();
    let pos_after_drag = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    assert!(pos_after_drag.x > start_pos.x);
    assert!(
        plan_after_drag.segments[0].p0[0] >= trimmed_before_drag[0].p0[0] - 1.0,
        "trimmed p0 should preserve forward curve progress instead of snapping back"
    );
    assert!((Vec2::from_array(plan_after_drag.segments[0].c2) - drag_end).length() < 1e-2);

    // 3b. Append a waypoint while active_segment >= 1 && segment_t > 0.4.
    assert!(advance_until_mid_next_seg(&mut app));
    let plan_before_append = app
        .world()
        .get::<BezierFlightPlan>(ship_entity)
        .unwrap()
        .clone();
    let trimmed_before_append = active_trimmed_segments(&plan_before_append);
    let pos_before_append = *app.world().get::<SpaceTransform>(ship_entity).unwrap();

    move_camera_and_cursor_to_world(&mut app, base + Vec2::new(1520.0, 90.0));
    click_mouse_button(&mut app, MouseButton::Left);

    let plan_after_append = app
        .world()
        .get::<BezierFlightPlan>(ship_entity)
        .unwrap()
        .clone();
    let pos_after_append = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    assert_eq!(
        plan_after_append.segments.len(),
        trimmed_before_append.len() + 1
    );
    assert_eq!(
        app.world()
            .resource::<FlightPlannerState>()
            .selected_waypoint,
        Some(plan_after_append.segments.len() - 1)
    );
    assert!(pos_after_append.x > pos_before_append.x);
    assert!(plan_after_append.segments[0].p0[0] >= trimmed_before_append[0].p0[0] - 1.0);

    // 3c. Adjust waypoint speed while active_segment >= 1 && segment_t > 0.4.
    assert!(advance_until_mid_next_seg(&mut app));
    let plan_before_speed = app
        .world()
        .get::<BezierFlightPlan>(ship_entity)
        .unwrap()
        .clone();
    let trimmed_before_speed = active_trimmed_segments(&plan_before_speed);
    let pos_before_speed = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    let expected_speed = trimmed_before_speed.last().unwrap().target_speed + 20.0;
    app.world_mut()
        .resource_mut::<FlightPlannerState>()
        .selected_waypoint = Some(trimmed_before_speed.len() - 1);

    let spd_plus = app
        .world_mut()
        .query::<(Entity, &WaypointSpeedButton)>()
        .iter(app.world())
        .find_map(|(e, b)| (b.delta > 0.0).then_some(e))
        .unwrap();
    app.world_mut().trigger(Activate { entity: spd_plus });
    app.update();

    let plan_after_speed = app
        .world()
        .get::<BezierFlightPlan>(ship_entity)
        .unwrap()
        .clone();
    let pos_after_speed = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    assert!(pos_after_speed.x > pos_before_speed.x);
    assert!(plan_after_speed.segments[0].p0[0] >= trimmed_before_speed[0].p0[0] - 1.0);
    assert!((plan_after_speed.segments.last().unwrap().target_speed - expected_speed).abs() < 1e-3);
    let _ = grid;
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_tools_hull_switcher_swaps_between_mule_and_gladius_cleanly() {
    let mut app = setup_paused_sim_ui_app();

    let (initial_ship, initial_hull) = {
        let mut q = app.world_mut().query::<(Entity, &ShipHull)>();
        let (e, h) = q.single(app.world()).unwrap();
        (e, h.hull_id.clone())
    };
    assert_eq!(initial_hull, "aegis_mule_mk1");

    // Seed stale tile selection and flight planner state before switching hulls.
    let valid_tile = TileTarget {
        ship_entity: initial_ship,
        pos: GridPos(2, 2),
    };
    {
        let mut tile_state = app.world_mut().resource_mut::<SelectedTileState>();
        tile_state.selected = Some(valid_tile);
        tile_state.hovered = Some(valid_tile);
    }
    {
        let mut planner = app.world_mut().resource_mut::<FlightPlannerState>();
        planner.planner_mode = true;
        planner.tracked_ship = Some(initial_ship);
        planner.selected_waypoint = Some(0);
        planner.hovered_handle = Some(BezierDragTarget::Endpoint(0));
        planner.active_drag = Some(BezierDragTarget::Control2(0));
    }

    let gladius_btn = app
        .world_mut()
        .query::<(Entity, &DevHullSwitchButton)>()
        .iter(app.world())
        .find_map(|(e, b)| (b.hull_id == "helios_gladius_mk1").then_some(e))
        .expect("Gladius switcher button");
    app.world_mut().trigger(Activate {
        entity: gladius_btn,
    });
    app.update();
    assert!(
        read_all_messages::<DevSwitchShipHullCommand>(app.world()).contains(
            &DevSwitchShipHullCommand {
                hull_id: "helios_gladius_mk1".to_string(),
            }
        )
    );

    // Ship and visuals updated to Helios Gladius Mk.I (12x7).
    let (new_ship, new_hull, new_grid) = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &ShipHull, &ShipInteriorGrid)>();
        let (e, h, g) = q.single(app.world()).unwrap();
        (e, h.hull_id.clone(), (g.width, g.height))
    };
    assert_ne!(new_ship, initial_ship);
    assert_eq!(new_hull, "helios_gladius_mk1");
    assert_eq!(new_grid, (12, 7));

    // Stale tile selection and flight planner handles/waypoints cleaned up cleanly on hull swap.
    let tile_state = app.world().resource::<SelectedTileState>();
    assert!(tile_state.selected.is_none());
    assert!(tile_state.hovered.is_none());
    let planner = app.world().resource::<FlightPlannerState>();
    assert_eq!(planner.tracked_ship, Some(new_ship));
    assert!(planner.selected_waypoint.is_none());
    assert!(planner.hovered_handle.is_none());
    assert!(planner.active_drag.is_none());

    let sprite_path = app
        .world_mut()
        .query::<&HullExteriorSprite>()
        .single(app.world())
        .unwrap()
        .sprite_path
        .clone();
    assert_eq!(
        sprite_path.as_deref(),
        Some("assets/sprites/ships/helios_gladius_mk1.png")
    );

    let active_btn_label = app
        .world_mut()
        .query::<(&DevHullSwitchButtonText, &Text)>()
        .iter(app.world())
        .find_map(|(meta, txt)| (meta.hull_id == "helios_gladius_mk1").then(|| txt.0.clone()))
        .unwrap();
    assert!(active_btn_label.starts_with("* "));

    // Switch back to Aegis Mule Mk.I cleanly.
    let mule_btn = app
        .world_mut()
        .query::<(Entity, &DevHullSwitchButton)>()
        .iter(app.world())
        .find_map(|(e, b)| (b.hull_id == "aegis_mule_mk1").then_some(e))
        .expect("Mule switcher button");
    app.world_mut().trigger(Activate { entity: mule_btn });
    app.update();
    let switched_back = app
        .world_mut()
        .query::<&ShipHull>()
        .single(app.world())
        .unwrap()
        .hull_id
        .clone();
    assert_eq!(switched_back, "aegis_mule_mk1");
}
