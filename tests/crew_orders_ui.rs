use bevy::ecs::message::MessageCursor;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::ui_widgets::Activate;
use project_horizon::components::{
    CrewExertion, CrewLocation, CrewMember, CrewOrder, CrewRank, Department, GridPos, HullClass,
    PersistentId, ShipHull, ShipInteriorGrid, ShipTile, TileKind,
};
use project_horizon::resources::{DataRegistry, SimClock, SpeciesDef};
use project_horizon::systems::{AssignCrewOrder, SetSimClock, SimPlugin};
use project_horizon::ui::{
    CREW_PICK_RADIUS, CameraRig, CrewCancelOrderButton, CrewDeselectButton, CrewHoverNameplate,
    CrewHoverNameplateText, CrewHoverRing, CrewHudConditionSlot, CrewHudDeptBadge,
    CrewHudHeaderText, CrewHudOrderText, CrewHudPortraitBox, CrewHudRankBadge, CrewHudSpeciesBadge,
    CrewHudStatsText, CrewHudTenureSlot, CrewManStationButton, CrewOrderModeButton,
    CrewOrderModeText, CrewOrderPathSegment, CrewOrderTargetGlyph, CrewSelectionBracket,
    CrewSelectionRing, CrewSelectionUnderglow, CrewStatusHudRoot, DOSSIER_BOTTOM_PX,
    DOSSIER_LEFT_PX, DOSSIER_MAX_HEIGHT_BUDGET_PX, DOSSIER_WIDTH_PX, DepartmentBadgeShape,
    HudInputBlocker, MAX_NAMEPLATE_CHARS, MainCamera, OrderGlyphKind, SelectedCrewState,
    SpeciesSilhouette, TILE_SIZE, UiPlugin, Z_CREW_BADGE, Z_CREW_NAMEPLATE, Z_CREW_SELECTION,
    Z_CREW_TOKEN, Z_ORDER_PATH, Z_ORDER_TARGET, compute_nameplate_width, crew_palette,
    crew_selection_visual_spec, crew_visual_spec, crew_visual_spec_for_species,
    crew_world_position, format_crew_hover_nameplate, format_crew_status_summary,
    format_crew_status_summary_for_species, grid_to_local_center, order_for_tile,
    order_visual_spec, rank_badge_label, species_silhouette_for_id,
};
use std::collections::HashMap;
use std::time::Duration;

fn setup_sim_ui_app(paused: bool) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 60.0,
    )));
    app.update();
    if paused {
        app.world_mut().write_message(SetSimClock::SetPaused(true));
        app.update();
    }
    app
}

fn read_all_messages<M: Message + Clone>(world: &World) -> Vec<M> {
    let messages = world.resource::<Messages<M>>();
    let mut cursor = MessageCursor::<M>::default();
    cursor.read(messages).cloned().collect()
}

fn make_tile(kind: TileKind, door_open: bool) -> ShipTile {
    let mut gases = std::collections::HashMap::new();
    if !matches!(kind, TileKind::HullWall | TileKind::Hardpoint) {
        gases.insert("oxygen".to_string(), 100.0);
    }
    ShipTile {
        kind,
        door_open,
        gases,
        fire_intensity: 0.0,
        power_connected: true,
        conduit_intact: !matches!(kind, TileKind::HullWall | TileKind::Airlock),
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: None,
        integrity: kind.default_max_integrity(),
        max_integrity: kind.default_max_integrity(),
        armor: kind.default_armor(),
        scar_stress: 0.0,
    }
}

fn make_crew_member(name: &str, department: Department, rank: CrewRank, health: f32) -> CrewMember {
    CrewMember {
        name: name.to_string(),
        species_id: "human".to_string(),
        department,
        rank,
        mentor_id: None,
        skills: HashMap::new(),
        traits: Vec::new(),
        health,
        max_health: 100.0,
        morale: 90.0,
        fatigue: 0.0,
        current_order: CrewOrder::FollowDepartmentStance,
    }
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

fn click_mouse_button(app: &mut App, button: MouseButton) {
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(button);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(button);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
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

#[test]
fn order_for_tile_maps_hazards_with_deterministic_precedence() {
    let pos = GridPos(3, 2);

    // Clean walkable & door tiles -> MoveToTile.
    for kind in [
        TileKind::Floor,
        TileKind::Corridor,
        TileKind::BulkheadDoor,
        TileKind::Airlock,
    ] {
        let tile = make_tile(kind, false);
        assert_eq!(
            order_for_tile(pos, &tile),
            Some(CrewOrder::MoveToTile { x: 3, y: 2 })
        );
    }

    // Intact HullWall and Hardpoint with no damage -> None.
    assert_eq!(
        order_for_tile(pos, &make_tile(TileKind::HullWall, false)),
        None
    );
    assert_eq!(
        order_for_tile(pos, &make_tile(TileKind::Hardpoint, false)),
        None
    );

    // Burning tile -> FightFire.
    let mut burning = make_tile(TileKind::Floor, false);
    burning.fire_intensity = 40.0;
    assert_eq!(
        order_for_tile(pos, &burning),
        Some(CrewOrder::FightFire { x: 3, y: 2 })
    );

    // Breached Floor or breached HullWall -> RepairTile.
    let mut breached_floor = make_tile(TileKind::Floor, false);
    breached_floor.breach_severity = 0.75;
    assert_eq!(
        order_for_tile(pos, &breached_floor),
        Some(CrewOrder::RepairTile { x: 3, y: 2 })
    );

    let mut breached_wall = make_tile(TileKind::HullWall, false);
    breached_wall.breach_severity = 1.0;
    assert_eq!(
        order_for_tile(pos, &breached_wall),
        Some(CrewOrder::RepairTile { x: 3, y: 2 })
    );

    // Severed conduit on Corridor or Hardpoint -> RepairTile.
    let mut severed_corridor = make_tile(TileKind::Corridor, false);
    severed_corridor.conduit_intact = false;
    assert_eq!(
        order_for_tile(pos, &severed_corridor),
        Some(CrewOrder::RepairTile { x: 3, y: 2 })
    );

    let mut severed_hp = make_tile(TileKind::Hardpoint, false);
    severed_hp.conduit_intact = false;
    assert_eq!(
        order_for_tile(pos, &severed_hp),
        Some(CrewOrder::RepairTile { x: 3, y: 2 })
    );

    // Multi-hazard deterministic precedence: FightFire > RepairTile (breach/conduit) > MoveToTile.
    let mut multi = make_tile(TileKind::Floor, false);
    multi.fire_intensity = 25.0;
    multi.breach_severity = 1.0;
    multi.conduit_intact = false;
    assert_eq!(
        order_for_tile(pos, &multi),
        Some(CrewOrder::FightFire { x: 3, y: 2 })
    );

    // Non-burnable HullWall with stray fire value + breach resolves to RepairTile.
    let mut wall_stray = make_tile(TileKind::HullWall, false);
    wall_stray.fire_intensity = 10.0;
    wall_stray.breach_severity = 0.5;
    assert_eq!(
        order_for_tile(pos, &wall_stray),
        Some(CrewOrder::RepairTile { x: 3, y: 2 })
    );
}

#[test]
fn crew_visual_spec_and_status_summary_pair_color_with_shape_and_text_cues() {
    let departments = [
        Department::Helm,
        Department::Engineering,
        Department::Gunnery,
        Department::Medbay,
        Department::Logistics,
    ];
    let mut seen_colors = Vec::new();
    let mut seen_shapes: Vec<DepartmentBadgeShape> = Vec::new();

    for dept in departments {
        let member = make_crew_member("Officer Test", dept, CrewRank::SeniorOfficer, 100.0);
        let spec = crew_visual_spec(&member);
        assert!(!seen_colors.contains(&spec.department_color));
        assert!(!seen_shapes.contains(&spec.badge_shape));
        seen_colors.push(spec.department_color);
        seen_shapes.push(spec.badge_shape);
    }

    let mut engineer = make_crew_member(
        "Chief Marcus Cole",
        Department::Engineering,
        CrewRank::SeniorOfficer,
        72.0,
    );
    engineer.current_order = CrewOrder::RepairTile { x: 4, y: 2 };
    let summary = format_crew_status_summary(&engineer, Some(CrewExertion::Working));
    assert!(summary.contains("Chief Marcus Cole"));
    assert!(summary.contains("Engineering"));
    assert!(summary.contains("[+]"));
    assert!(summary.contains("72%"));
    assert!(summary.contains("[W] Repair (4, 2)"));

    let move_spec = order_visual_spec(&CrewOrder::MoveToTile { x: 1, y: 2 }).unwrap();
    let repair_spec = order_visual_spec(&CrewOrder::RepairTile { x: 1, y: 2 }).unwrap();
    let fire_spec = order_visual_spec(&CrewOrder::FightFire { x: 1, y: 2 }).unwrap();
    assert_eq!(move_spec.kind, OrderGlyphKind::Move);
    assert_eq!(repair_spec.kind, OrderGlyphKind::Repair);
    assert_eq!(fire_spec.kind, OrderGlyphKind::FightFire);
    assert_ne!(move_spec.color, repair_spec.color);
    assert_ne!(repair_spec.color, fire_spec.color);
    assert_ne!(move_spec.color, fire_spec.color);
    assert_eq!(order_visual_spec(&CrewOrder::FollowDepartmentStance), None);

    // All crew & order Z-layers stay strictly beneath Z_HULL_ROOF (10.0).
    for z in [
        Z_ORDER_PATH,
        Z_ORDER_TARGET,
        Z_CREW_SELECTION,
        Z_CREW_TOKEN,
        Z_CREW_BADGE,
    ] {
        assert!(z < 10.0);
    }
}

#[test]
fn ui_plugin_selects_crew_and_emits_orders_without_direct_sim_mutation() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, UiPlugin));
    app.insert_resource(SimClock {
        paused: true,
        speed_multiplier: 1,
        total_elapsed_seconds: 10.0,
    });

    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    app.world_mut().spawn((window, bevy::window::PrimaryWindow));

    let ship_pid = PersistentId(1);
    let mut grid = ShipInteriorGrid {
        width: 5,
        height: 3,
        tiles: vec![make_tile(TileKind::Floor, false); 15],
    };
    // Tile (2, 1): burning, Tile (3, 1): breached, Tile (4, 1): severed conduit.
    grid.get_mut(2, 1).unwrap().fire_intensity = 55.0;
    grid.get_mut(3, 1).unwrap().breach_severity = 1.0;
    grid.get_mut(4, 1).unwrap().conduit_intact = false;

    app.world_mut().spawn((
        ship_pid,
        ShipHull {
            hull_id: "test_hull".into(),
            display_name: "Test Hull".into(),
            manufacturer_id: "aegis_vanguard".into(),
            hull_class: HullClass::LightCourier,
            base_hull_hp: 400.0,
            current_hull_hp: 400.0,
            mass_tons: 150.0,
            hardpoints: Vec::new(),
        },
        grid.clone(),
        Transform::default(),
    ));

    let crew_1 = app
        .world_mut()
        .spawn((
            PersistentId(10),
            make_crew_member(
                "Cmdr. Elena Vance",
                Department::Helm,
                CrewRank::SeniorOfficer,
                95.0,
            ),
            CrewLocation {
                ship_id: ship_pid,
                tile: GridPos(0, 1),
                move_progress: 0.0,
                path: Vec::new(),
                work_progress: 0.0,
            },
            CrewExertion::Idle,
        ))
        .id();

    let crew_2 = app
        .world_mut()
        .spawn((
            PersistentId(11),
            make_crew_member(
                "Chief Marcus Cole",
                Department::Engineering,
                CrewRank::Specialist,
                80.0,
            ),
            CrewLocation {
                ship_id: ship_pid,
                tile: GridPos(1, 1),
                move_progress: 0.0,
                path: Vec::new(),
                work_progress: 0.0,
            },
            CrewExertion::Idle,
        ))
        .id();

    app.update();

    // 1. Left-click crew_1 while paused -> selects crew_1, shows selection ring & HUD card.
    let crew_1_world = grid_to_local_center(0, 1, 5, 3, TILE_SIZE);
    move_camera_and_cursor_to_world(&mut app, crew_1_world);
    click_mouse_button(&mut app, MouseButton::Left);

    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(crew_1)
    );

    {
        let mut ring_q = app.world_mut().query::<(&CrewSelectionRing, &Visibility)>();
        let mut found_1 = false;
        let mut found_2 = false;
        for (ring, vis) in ring_q.iter(app.world()) {
            if ring.crew_entity == crew_1 {
                assert_ne!(*vis, Visibility::Hidden);
                found_1 = true;
            } else if ring.crew_entity == crew_2 {
                assert_eq!(*vis, Visibility::Hidden);
                found_2 = true;
            }
        }
        assert!(found_1 && found_2);
    }

    {
        let mut hud_q = app
            .world_mut()
            .query_filtered::<&Node, With<CrewStatusHudRoot>>();
        assert_eq!(hud_q.single(app.world()).unwrap().display, Display::Flex);
        let mut header_q = app
            .world_mut()
            .query_filtered::<&Text, With<CrewHudHeaderText>>();
        assert!(
            header_q
                .single(app.world())
                .unwrap()
                .0
                .contains("Elena Vance")
        );
        let mut stats_q = app
            .world_mut()
            .query_filtered::<&Text, With<CrewHudStatsText>>();
        let stats_txt = &stats_q.single(app.world()).unwrap().0;
        assert!(stats_txt.contains("Helm"));
        assert!(stats_txt.contains("95%"));
    }

    // 2. Right-click clean tile (1, 0), burning tile (2, 1), breached tile (3, 1).
    for (tx, ty, expected_order) in [
        (1_u16, 0_u16, CrewOrder::MoveToTile { x: 1, y: 0 }),
        (2, 1, CrewOrder::FightFire { x: 2, y: 1 }),
        (3, 1, CrewOrder::RepairTile { x: 3, y: 1 }),
    ] {
        let tile_world = grid_to_local_center(tx, ty, 5, 3, TILE_SIZE);
        move_camera_and_cursor_to_world(&mut app, tile_world);
        click_mouse_button(&mut app, MouseButton::Right);

        let msgs = read_all_messages::<AssignCrewOrder>(app.world());
        assert!(
            msgs.contains(&AssignCrewOrder {
                crew_entity: crew_1,
                order: expected_order,
            }),
            "expected AssignCrewOrder for tile ({tx}, {ty})"
        );
    }

    // 3. Explicit Order Mode [M] + Left-Click severed conduit tile (4, 1).
    tap_key(&mut app, KeyCode::KeyM);
    assert!(app.world().resource::<SelectedCrewState>().order_mode);
    let severed_world = grid_to_local_center(4, 1, 5, 3, TILE_SIZE);
    move_camera_and_cursor_to_world(&mut app, severed_world);
    click_mouse_button(&mut app, MouseButton::Left);

    assert!(!app.world().resource::<SelectedCrewState>().order_mode);
    let msgs = read_all_messages::<AssignCrewOrder>(app.world());
    assert!(msgs.contains(&AssignCrewOrder {
        crew_entity: crew_1,
        order: CrewOrder::RepairTile { x: 4, y: 1 },
    }));

    // 4. Verify UiPlugin NEVER mutated CrewMember or CrewLocation directly!
    let member_1 = app.world().get::<CrewMember>(crew_1).unwrap();
    let loc_1 = app.world().get::<CrewLocation>(crew_1).unwrap();
    assert_eq!(member_1.current_order, CrewOrder::FollowDepartmentStance);
    assert!(loc_1.path.is_empty());
    assert_eq!(loc_1.tile, GridPos(0, 1));
}

#[test]
fn middle_drag_pans_camera_without_emitting_orders_and_hud_blocks_orders() {
    let mut app = setup_sim_ui_app(true);

    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    app.world_mut().spawn((window, bevy::window::PrimaryWindow));

    let (crew_entity, grid, ship_tf) = {
        let (ship_pid, grid, ship_tf) = {
            let mut ship_q = app
                .world_mut()
                .query::<(&PersistentId, &ShipInteriorGrid, Option<&Transform>)>();
            let (ship_pid, grid, tf) = ship_q.single(app.world()).expect("starter ship");
            (*ship_pid, grid.clone(), tf.copied().unwrap_or_default())
        };

        let mut crew_q = app.world_mut().query::<(Entity, &CrewLocation)>();
        let (ce, _) = crew_q
            .iter(app.world())
            .find(|(_, loc)| loc.ship_id == ship_pid)
            .expect("starter crew");
        (ce, grid, ship_tf)
    };

    // Select the crew member by clicking their world position.
    let crew_world = {
        let loc = app.world().get::<CrewLocation>(crew_entity).unwrap();
        crew_world_position(loc, &grid, &ship_tf)
    };
    move_camera_and_cursor_to_world(&mut app, crew_world);
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(crew_entity)
    );

    // Simulate a right-mouse drag exceeding deadzone (30px > 6px): must NOT pan camera or emit crew order.
    let pre_right_drag_pos = app.world().resource::<CameraRig>().target_position;
    {
        let mut win_q = app
            .world_mut()
            .query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>();
        win_q
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    }
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Right);
    app.update();
    {
        let mut win_q = app
            .world_mut()
            .query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>();
        win_q
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(Vec2::new(670.0, 360.0)));
    }
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Right);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
    assert_eq!(
        app.world().resource::<CameraRig>().target_position,
        pre_right_drag_pos
    );
    assert!(read_all_messages::<AssignCrewOrder>(app.world()).is_empty());

    // Simulate a middle-mouse drag exceeding deadzone (30px): MUST pan camera without emitting orders.
    let initial_target_pos = app.world().resource::<CameraRig>().target_position;
    {
        let mut win_q = app
            .world_mut()
            .query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>();
        win_q
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    }
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Middle);
    app.update();

    {
        let mut win_q = app
            .world_mut()
            .query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>();
        win_q
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(Vec2::new(670.0, 360.0)));
    }
    app.update();

    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Middle);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();

    // Camera panned and NO AssignCrewOrder was emitted.
    let final_target_pos = app.world().resource::<CameraRig>().target_position;
    assert_ne!(final_target_pos, initial_target_pos);
    assert!(read_all_messages::<AssignCrewOrder>(app.world()).is_empty());
    assert_eq!(
        app.world()
            .get::<CrewMember>(crew_entity)
            .unwrap()
            .current_order,
        CrewOrder::FollowDepartmentStance
    );

    // Recenter camera via C / Home.
    tap_key(&mut app, KeyCode::KeyC);
    assert_eq!(
        app.world().resource::<CameraRig>().target_position,
        Vec2::ZERO
    );

    // Right-clicking while a visible HudInputBlocker is hovered does NOT emit AssignCrewOrder.
    let blocker = {
        let mut q = app
            .world_mut()
            .query_filtered::<(Entity, &Node), With<HudInputBlocker>>();
        q.iter(app.world())
            .find_map(|(e, node)| (node.display != Display::None).then_some(e))
            .expect("visible HudInputBlocker")
    };
    app.world_mut().entity_mut(blocker).insert(Hovered(true));
    click_mouse_button(&mut app, MouseButton::Right);
    assert!(read_all_messages::<AssignCrewOrder>(app.world()).is_empty());
}

#[test]
fn sim_and_ui_end_to_end_crew_selection_paused_orders_paths_and_execution() {
    let mut app = setup_sim_ui_app(false);

    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    app.world_mut().spawn((window, bevy::window::PrimaryWindow));

    // Pause simulation via Spacebar.
    tap_key(&mut app, KeyCode::Space);
    assert!(app.world().resource::<SimClock>().paused);

    let (ship_entity, grid, ship_tf, crew_entity, start_tile) = {
        let (se, spid, grid, stf) = {
            let mut ship_q =
                app.world_mut()
                    .query::<(Entity, &PersistentId, &ShipInteriorGrid, Option<&Transform>)>();
            let (se, spid, g, tf) = ship_q.single(app.world()).expect("starter ship");
            (se, *spid, g.clone(), tf.copied().unwrap_or_default())
        };

        let mut crew_q = app
            .world_mut()
            .query::<(Entity, &CrewMember, &CrewLocation)>();
        let (ce, _, loc) = crew_q
            .iter(app.world())
            .find(|(_, m, l)| l.ship_id == spid && m.department == Department::Engineering)
            .expect("starter engineer");
        (se, grid, stf, ce, loc.tile)
    };

    // Click crew member while paused -> selection ring + status summary appear.
    let crew_world = {
        let loc = app.world().get::<CrewLocation>(crew_entity).unwrap();
        crew_world_position(loc, &grid, &ship_tf)
    };
    assert!(crew_world.distance(crew_world) < CREW_PICK_RADIUS);
    move_camera_and_cursor_to_world(&mut app, crew_world);
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(crew_entity)
    );

    // Find a distant walkable Floor/Corridor tile to move to.
    let dest_tile = {
        let mut best = None;
        for y in 0..grid.height {
            for x in 0..grid.width {
                let tile = grid.get(x, y).unwrap();
                if matches!(tile.kind, TileKind::Floor | TileKind::Corridor)
                    && GridPos(x, y) != start_tile
                    && x.abs_diff(start_tile.x()) + y.abs_diff(start_tile.y()) >= 3
                {
                    best = Some(GridPos(x, y));
                    break;
                }
            }
            if best.is_some() {
                break;
            }
        }
        best.expect("distant floor tile exists")
    };

    // Right-click destination tile while paused -> SimPlugin applies MoveToTile & populates path,
    // and UiPlugin immediately renders world-space path segments & target tile glyph.
    let dest_world = grid_to_local_center(
        dest_tile.x(),
        dest_tile.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    move_camera_and_cursor_to_world(&mut app, dest_world);
    click_mouse_button(&mut app, MouseButton::Right);

    assert_eq!(
        app.world()
            .get::<CrewMember>(crew_entity)
            .unwrap()
            .current_order,
        CrewOrder::MoveToTile {
            x: dest_tile.x(),
            y: dest_tile.y(),
        }
    );
    assert!(
        !app.world()
            .get::<CrewLocation>(crew_entity)
            .unwrap()
            .path
            .is_empty(),
        "path must be precomputed immediately even while paused"
    );

    {
        let mut glyph_q = app
            .world_mut()
            .query::<(&CrewOrderTargetGlyph, &Visibility, &Transform)>();
        let (_, vis, tf) = glyph_q
            .iter(app.world())
            .find(|(g, _, _)| g.crew_entity == crew_entity)
            .expect("target glyph exists");
        assert_ne!(*vis, Visibility::Hidden);
        assert!((tf.translation.truncate() - dest_world).length() < 1e-3);
        assert!(tf.translation.z < 10.0);

        let mut seg_q = app.world_mut().query::<&CrewOrderPathSegment>();
        let seg_count = seg_q
            .iter(app.world())
            .filter(|s| s.crew_entity == crew_entity)
            .count();
        assert!(
            seg_count > 0,
            "order path segments must render in world space"
        );
    }

    {
        let mut order_txt_q = app
            .world_mut()
            .query_filtered::<&Text, With<CrewHudOrderText>>();
        let order_txt = &order_txt_q.single(app.world()).unwrap().0;
        assert!(order_txt.contains(&format!("Move to ({}, {})", dest_tile.x(), dest_tile.y())));
    }

    // Ignite fire on dest_tile and right-click it -> FightFire order & glyph update.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship_entity)
        .unwrap()
        .get_mut(dest_tile.x(), dest_tile.y())
        .unwrap()
        .fire_intensity = 60.0;
    move_camera_and_cursor_to_world(&mut app, dest_world);
    click_mouse_button(&mut app, MouseButton::Right);
    assert_eq!(
        app.world()
            .get::<CrewMember>(crew_entity)
            .unwrap()
            .current_order,
        CrewOrder::FightFire {
            x: dest_tile.x(),
            y: dest_tile.y(),
        }
    );

    // Click Cancel Order HUD button -> resets to FollowDepartmentStance and hides path/target.
    let cancel_btn = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<CrewCancelOrderButton>>();
        q.single(app.world()).expect("cancel button")
    };
    app.world_mut().trigger(Activate { entity: cancel_btn });
    app.update();
    assert_eq!(
        app.world()
            .get::<CrewMember>(crew_entity)
            .unwrap()
            .current_order,
        CrewOrder::FollowDepartmentStance
    );
    {
        let mut glyph_q = app
            .world_mut()
            .query::<(&CrewOrderTargetGlyph, &Visibility)>();
        let (_, vis) = glyph_q
            .iter(app.world())
            .find(|(g, _)| g.crew_entity == crew_entity)
            .expect("target glyph exists");
        assert_eq!(*vis, Visibility::Hidden);

        let mut seg_q = app.world_mut().query::<&CrewOrderPathSegment>();
        assert_eq!(
            seg_q
                .iter(app.world())
                .filter(|s| s.crew_entity == crew_entity)
                .count(),
            0
        );
    }

    // Clear fire, re-issue MoveToTile, unpause at 16x, and verify crew completes order & clears glyph.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship_entity)
        .unwrap()
        .get_mut(dest_tile.x(), dest_tile.y())
        .unwrap()
        .fire_intensity = 0.0;
    move_camera_and_cursor_to_world(&mut app, dest_world);
    click_mouse_button(&mut app, MouseButton::Right);
    tap_key(&mut app, KeyCode::Digit3); // Unpause at 16x

    for _ in 0..120 {
        app.update();
        if app.world().get::<CrewLocation>(crew_entity).unwrap().tile == dest_tile {
            break;
        }
    }
    app.update();

    assert_eq!(
        app.world().get::<CrewLocation>(crew_entity).unwrap().tile,
        dest_tile
    );
    assert_eq!(
        app.world()
            .get::<CrewMember>(crew_entity)
            .unwrap()
            .current_order,
        CrewOrder::FollowDepartmentStance
    );
    {
        let mut glyph_q = app
            .world_mut()
            .query::<(&CrewOrderTargetGlyph, &Visibility)>();
        let (_, vis) = glyph_q
            .iter(app.world())
            .find(|(g, _)| g.crew_entity == crew_entity)
            .expect("target glyph exists");
        assert_eq!(*vis, Visibility::Hidden);
    }
}

#[test]
fn order_mode_and_right_click_enforce_living_crew_and_same_ship_guards() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, UiPlugin));

    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    app.world_mut().spawn((window, bevy::window::PrimaryWindow));

    let ship_a_pid = PersistentId(1);
    let ship_b_pid = PersistentId(2);
    let grid = ShipInteriorGrid {
        width: 3,
        height: 3,
        tiles: vec![make_tile(TileKind::Floor, false); 9],
    };

    let spawn_test_hull = |app: &mut App, pid: PersistentId, pos: Vec3| {
        app.world_mut().spawn((
            pid,
            ShipHull {
                hull_id: format!("hull_{}", pid.0),
                display_name: format!("Ship {}", pid.0),
                manufacturer_id: "aegis_vanguard".into(),
                hull_class: HullClass::LightCourier,
                base_hull_hp: 400.0,
                current_hull_hp: 400.0,
                mass_tons: 150.0,
                hardpoints: Vec::new(),
            },
            grid.clone(),
            Transform::from_translation(pos),
        ));
    };

    spawn_test_hull(&mut app, ship_a_pid, Vec3::ZERO);
    let ship_b_offset = Vec2::new(600.0, 0.0);
    spawn_test_hull(&mut app, ship_b_pid, ship_b_offset.extend(0.0));

    let living_crew_a = app
        .world_mut()
        .spawn((
            PersistentId(10),
            make_crew_member(
                "Living Crew",
                Department::Helm,
                CrewRank::SeniorOfficer,
                90.0,
            ),
            CrewLocation {
                ship_id: ship_a_pid,
                tile: GridPos(0, 1),
                move_progress: 0.0,
                path: Vec::new(),
                work_progress: 0.0,
            },
            CrewExertion::Idle,
        ))
        .id();

    let downed_crew_a = app
        .world_mut()
        .spawn((
            PersistentId(11),
            make_crew_member(
                "Downed Crew",
                Department::Engineering,
                CrewRank::Junior,
                0.0,
            ),
            CrewLocation {
                ship_id: ship_a_pid,
                tile: GridPos(1, 1),
                move_progress: 0.0,
                path: Vec::new(),
                work_progress: 0.0,
            },
            CrewExertion::Idle,
        ))
        .id();

    let nan_health_crew_a = app
        .world_mut()
        .spawn((
            PersistentId(12),
            make_crew_member(
                "Corrupt HP Crew",
                Department::Medbay,
                CrewRank::Junior,
                f32::NAN,
            ),
            CrewLocation {
                ship_id: ship_a_pid,
                tile: GridPos(2, 1),
                move_progress: 0.0,
                path: Vec::new(),
                work_progress: 0.0,
            },
            CrewExertion::Idle,
        ))
        .id();

    app.update();

    let ship_a_dest = grid_to_local_center(0, 0, 3, 3, TILE_SIZE);
    let ship_b_dest = ship_b_offset + grid_to_local_center(1, 1, 3, 3, TILE_SIZE);

    // 1. Downed crew (0.0 HP and NaN HP): neither [M] Order Mode left-click nor right-click emits orders.
    for (crew_entity, tile_x) in [(downed_crew_a, 1_u16), (nan_health_crew_a, 2_u16)] {
        let crew_world = grid_to_local_center(tile_x, 1, 3, 3, TILE_SIZE);
        move_camera_and_cursor_to_world(&mut app, crew_world);
        click_mouse_button(&mut app, MouseButton::Left);
        assert_eq!(
            app.world().resource::<SelectedCrewState>().selected,
            Some(crew_entity)
        );

        tap_key(&mut app, KeyCode::KeyM);
        assert!(app.world().resource::<SelectedCrewState>().order_mode);
        move_camera_and_cursor_to_world(&mut app, ship_a_dest);
        click_mouse_button(&mut app, MouseButton::Left);
        assert!(!app.world().resource::<SelectedCrewState>().order_mode);
        assert!(read_all_messages::<AssignCrewOrder>(app.world()).is_empty());

        click_mouse_button(&mut app, MouseButton::Right);
        assert!(read_all_messages::<AssignCrewOrder>(app.world()).is_empty());
    }

    // 2. Living crew aboard Ship A cannot be ordered onto Ship B via [M] Order Mode or right-click.
    let living_world = grid_to_local_center(0, 1, 3, 3, TILE_SIZE);
    move_camera_and_cursor_to_world(&mut app, living_world);
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(living_crew_a)
    );

    tap_key(&mut app, KeyCode::KeyM);
    assert!(app.world().resource::<SelectedCrewState>().order_mode);
    move_camera_and_cursor_to_world(&mut app, ship_b_dest);
    click_mouse_button(&mut app, MouseButton::Left);
    assert!(!app.world().resource::<SelectedCrewState>().order_mode);
    assert!(read_all_messages::<AssignCrewOrder>(app.world()).is_empty());

    click_mouse_button(&mut app, MouseButton::Right);
    assert!(read_all_messages::<AssignCrewOrder>(app.world()).is_empty());

    // 3. Living crew aboard Ship A CAN be ordered onto Ship A via [M] Order Mode.
    tap_key(&mut app, KeyCode::KeyM);
    move_camera_and_cursor_to_world(&mut app, ship_a_dest);
    click_mouse_button(&mut app, MouseButton::Left);
    let msgs = read_all_messages::<AssignCrewOrder>(app.world());
    assert_eq!(
        msgs,
        vec![AssignCrewOrder {
            crew_entity: living_crew_a,
            order: CrewOrder::MoveToTile { x: 0, y: 0 },
        }]
    );
}

#[test]
fn crew_health_ui_normalizes_against_non_100_max_health_and_falls_back_safely() {
    let mut member = make_crew_member(
        "Dr. Lira Sato",
        Department::Medbay,
        CrewRank::Specialist,
        75.0,
    );
    member.max_health = 150.0;

    let spec = crew_visual_spec(&member);
    assert!((spec.health_norm - 0.5).abs() < 1e-6);
    assert_eq!(spec.health_color, crew_palette::HEALTH_WARN);
    assert!(!spec.downed);
    let summary = format_crew_status_summary(&member, None);
    assert!(
        summary.contains("50% [!] INJURED"),
        "expected 50% [!] INJURED in summary, got:\n{summary}"
    );

    // Above 100 HP on a high-health species still computes <100% normalized against max_health.
    member.health = 120.0;
    let spec_ok = crew_visual_spec(&member);
    assert!((spec_ok.health_norm - 0.8).abs() < 1e-6);
    assert_eq!(spec_ok.health_color, crew_palette::HEALTH_OK);
    let summary_ok = format_crew_status_summary(&member, None);
    assert!(
        summary_ok.contains("80% [OK]"),
        "expected 80% [OK] in summary, got:\n{summary_ok}"
    );

    // Non-positive max_health falls back safely to BASE_CREW_MAX_HEALTH (100.0).
    member.max_health = 0.0;
    member.health = 50.0;
    let spec_zero_max = crew_visual_spec(&member);
    assert!((spec_zero_max.health_norm - 0.5).abs() < 1e-6);
    assert_eq!(spec_zero_max.health_color, crew_palette::HEALTH_WARN);
    assert!(!spec_zero_max.downed);
    assert!(format_crew_status_summary(&member, None).contains("50% [!] INJURED"));

    // Negative / NaN max_health falls back safely to 100.0 without NaN propagation.
    member.max_health = -10.0;
    member.health = 20.0;
    let spec_neg_max = crew_visual_spec(&member);
    assert!((spec_neg_max.health_norm - 0.2).abs() < 1e-6);
    assert_eq!(spec_neg_max.health_color, crew_palette::HEALTH_CRIT);
    assert!(format_crew_status_summary(&member, None).contains("20% [!] CRIT"));

    member.max_health = f32::NAN;
    member.health = 20.0;
    let spec_nan_max = crew_visual_spec(&member);
    assert!((spec_nan_max.health_norm - 0.2).abs() < 1e-6);
    assert_eq!(spec_nan_max.health_color, crew_palette::HEALTH_CRIT);
    assert!(format_crew_status_summary(&member, None).contains("20% [!] CRIT"));

    // NaN health clamps safely to 0% DOWN.
    member.max_health = 150.0;
    member.health = f32::NAN;
    let spec_nan_hp = crew_visual_spec(&member);
    assert_eq!(spec_nan_hp.health_norm, 0.0);
    assert!(spec_nan_hp.downed);
    assert_eq!(spec_nan_hp.health_color, crew_palette::HEALTH_CRIT);
    assert!(format_crew_status_summary(&member, None).contains("0% [X] DOWN"));
}

#[test]
fn three_channel_crew_legibility_and_hud_species_and_health_display() {
    assert_eq!(
        species_silhouette_for_id("humanoid_standard"),
        SpeciesSilhouette::HumanoidStandard
    );
    assert_eq!(
        species_silhouette_for_id("unknown_future_species"),
        SpeciesSilhouette::HumanoidStandard
    );

    let registry = DataRegistry::load_default().expect("starter catalog loads");
    let human_def = registry.species("human").expect("human species in catalog");
    let mut member = make_crew_member(
        "Spec. Kira Sato",
        Department::Gunnery,
        CrewRank::Specialist,
        75.0,
    );
    member.max_health = 150.0;

    // Three-channel separation across all ranks and departments.
    let jr = crew_visual_spec_for_species(
        &make_crew_member("Jr", Department::Helm, CrewRank::Junior, 100.0),
        Some(human_def),
    );
    let sp = crew_visual_spec_for_species(&member, Some(human_def));
    let sr = crew_visual_spec_for_species(
        &make_crew_member(
            "Sr",
            Department::Engineering,
            CrewRank::SeniorOfficer,
            100.0,
        ),
        Some(human_def),
    );
    assert_eq!(jr.species_silhouette, SpeciesSilhouette::HumanoidStandard);
    assert_eq!(sp.species_silhouette, SpeciesSilhouette::HumanoidStandard);
    assert_eq!(sr.species_silhouette, SpeciesSilhouette::HumanoidStandard);
    assert!(jr.rank_border_weight < sp.rank_border_weight);
    assert!(sp.rank_border_weight < sr.rank_border_weight);
    assert_eq!(jr.rank_badge_count, 1);
    assert_eq!(sp.rank_badge_count, 2);
    assert_eq!(sr.rank_badge_count, 3);
    assert_ne!(jr.rank_color, sp.rank_color);
    assert_ne!(sp.rank_color, sr.rank_color);
    assert_ne!(jr.department_color, sp.department_color);
    assert_ne!(sp.department_color, sr.department_color);
    assert_ne!(jr.badge_shape, sp.badge_shape);
    assert_ne!(sp.badge_shape, sr.badge_shape);

    // Custom SpeciesDef fallback when silhouette_id is unfamiliar.
    let custom_species = SpeciesDef {
        id: "synthetics".to_string(),
        display_name: "Synthetic Frame".to_string(),
        silhouette_id: "unregistered_custom".to_string(),
        breathable_gas: None,
        toxic_gases: Vec::new(),
        respiratory_byproduct: None,
        modifiers: Default::default(),
        default_traits: Vec::new(),
        sprite_path: None,
        portrait_path: None,
    };
    let custom_spec = crew_visual_spec_for_species(&member, Some(&custom_species));
    assert_eq!(
        custom_spec.species_silhouette,
        SpeciesSilhouette::HumanoidStandard
    );
    let custom_summary = format_crew_status_summary_for_species(
        &member,
        Some(CrewExertion::Working),
        Some(&custom_species),
    );
    assert!(custom_summary.contains("Synthetic Frame"));
    assert!(custom_summary.contains("75 / 150"));
    assert!(custom_summary.contains("50% [!] INJURED"));

    // End-to-end CrewStatusHudRoot displays Species display name and health / max_health.
    let mut app = setup_sim_ui_app(true);

    let crew_entity = {
        let mut q = app.world_mut().query::<(Entity, &mut CrewMember)>();
        let (e, mut cm) = q.iter_mut(app.world_mut()).next().expect("starter crew");
        cm.max_health = 120.0;
        cm.health = 90.0;
        e
    };
    app.world_mut().resource_mut::<SelectedCrewState>().selected = Some(crew_entity);
    app.update();

    let mut hud_q = app
        .world_mut()
        .query_filtered::<&Node, With<CrewStatusHudRoot>>();
    assert_eq!(hud_q.single(app.world()).unwrap().display, Display::Flex);

    let mut stats_q = app
        .world_mut()
        .query_filtered::<&Text, With<CrewHudStatsText>>();
    let stats_txt = &stats_q.single(app.world()).unwrap().0;
    assert!(
        stats_txt.contains("Human"),
        "expected Species display name 'Human' in CrewStatusHudRoot stats, got:\n{stats_txt}"
    );
    assert!(
        stats_txt.contains("90 / 120"),
        "expected '90 / 120' health/max_health in CrewStatusHudRoot stats, got:\n{stats_txt}"
    );
}

#[test]
fn inside_tile_selection_brackets_hover_nameplate_and_order_mode_shift() {
    let half_tile = TILE_SIZE * 0.5;
    let normal_spec = crew_selection_visual_spec(false);
    let order_spec = crew_selection_visual_spec(true);

    // Both normal and order-mode brackets stay strictly inside TILE_SIZE bounds.
    assert!(normal_spec.half_extent + normal_spec.thickness * 0.5 < half_tile);
    assert!(order_spec.half_extent + order_spec.thickness * 0.5 < half_tile);
    // Cool translucent cyan-white in normal selection (~60–75% opacity).
    let normal_alpha = normal_spec.bracket_color.alpha();
    assert!(
        (0.60..=0.75).contains(&normal_alpha),
        "expected normal selection bracket alpha in [0.60, 0.75], got {normal_alpha}"
    );
    // Order Mode shifts both geometry and color (never color alone).
    assert_ne!(normal_spec.half_extent, order_spec.half_extent);
    assert_ne!(normal_spec.thickness, order_spec.thickness);
    assert_ne!(normal_spec.bracket_color, order_spec.bracket_color);
    assert_ne!(normal_spec.underglow_color, order_spec.underglow_color);

    // All crew Z layers including hover nameplate sit strictly beneath Z_HULL_ROOF (10.0).
    const {
        assert!(Z_CREW_NAMEPLATE > Z_CREW_BADGE);
        assert!(Z_CREW_NAMEPLATE < 10.0);
    }

    // Nameplate formatting, ellipsizing, and width clamping.
    let member = make_crew_member("Lt. Maya Reyes", Department::Helm, CrewRank::Junior, 100.0);
    assert_eq!(format_crew_hover_nameplate(&member), "Lt. Maya Reyes");
    let long_member = make_crew_member(
        "Commander Alexandrina Bartholomew",
        Department::Helm,
        CrewRank::SeniorOfficer,
        100.0,
    );
    let truncated = format_crew_hover_nameplate(&long_member);
    assert_eq!(truncated.chars().count(), MAX_NAMEPLATE_CHARS);
    assert!(truncated.ends_with("..."));
    assert!(compute_nameplate_width("Lt. Maya Reyes") > 44.0);
    assert!(compute_nameplate_width(&"X".repeat(80)) <= 152.0);
    assert_eq!(rank_badge_label(CrewRank::SeniorOfficer), "[***] SR");
    assert_eq!(rank_badge_label(CrewRank::Specialist), "[**] SPEC");
    assert_eq!(rank_badge_label(CrewRank::Junior), "[*] JR");

    // Headless sim + UI check for hover ring, hover nameplate, bracket geometry, and no bulky rank ring.
    let mut app = setup_sim_ui_app(true);
    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    app.world_mut().spawn((window, bevy::window::PrimaryWindow));

    let (grid, ship_tf, crew_entity, crew_name) = {
        let mut ship_q = app
            .world_mut()
            .query::<(&PersistentId, &ShipInteriorGrid, Option<&Transform>)>();
        let (ship_pid, grid, tf) = ship_q.single(app.world()).expect("starter ship");
        let ship_pid = *ship_pid;
        let grid = grid.clone();
        let ship_tf = tf.copied().unwrap_or_default();

        let mut crew_q = app
            .world_mut()
            .query::<(Entity, &CrewMember, &CrewLocation)>();
        let (ce, member, _) = crew_q
            .iter(app.world())
            .find(|(_, _, loc)| loc.ship_id == ship_pid)
            .expect("starter crew");
        (grid, ship_tf, ce, member.name.clone())
    };

    app.update();

    // Verify 8 thin corner brackets + 1 soft under-glow disc + 1 hover ring, all inside tile bounds.
    let bracket_count = app
        .world_mut()
        .query::<&CrewSelectionBracket>()
        .iter(app.world())
        .filter(|b| b.crew_entity == crew_entity)
        .count();
    assert_eq!(bracket_count, 8, "expected 4 L-brackets (8 quads)");

    let mut bracket_tf_q = app
        .world_mut()
        .query::<(&CrewSelectionBracket, &Transform)>();
    for (b, tf) in bracket_tf_q.iter(app.world()) {
        if b.crew_entity == crew_entity {
            let max_x = tf.translation.x.abs() + tf.scale.x * 0.5;
            let max_y = tf.translation.y.abs() + tf.scale.y * 0.5;
            assert!(
                max_x < half_tile && max_y < half_tile,
                "selection bracket escaped tile bounds: max=({max_x}, {max_y}) vs {half_tile}"
            );
        }
    }

    let underglow_count = app
        .world_mut()
        .query::<&CrewSelectionUnderglow>()
        .iter(app.world())
        .filter(|u| u.crew_entity == crew_entity)
        .count();
    assert_eq!(underglow_count, 1);

    // Confirm no bulky outer Rank ring: only CrewHoverRing should be a thin ring child on the token.
    let crew_root = app
        .world()
        .resource::<project_horizon::ui::RenderedCrewRegistry>()
        .crew_roots[&crew_entity];
    let ring_children = app
        .world()
        .get::<Children>(crew_root)
        .expect("crew root children")
        .iter()
        .filter(|child| app.world().get::<CrewHoverRing>(*child).is_some())
        .count();
    assert_eq!(ring_children, 1);
    let hover_ring_mesh_entity = app
        .world()
        .get::<Children>(crew_root)
        .unwrap()
        .iter()
        .find(|child| app.world().get::<CrewHoverRing>(*child).is_some())
        .unwrap();
    let other_direct_mesh_children = app
        .world()
        .get::<Children>(crew_root)
        .unwrap()
        .iter()
        .filter(|child| {
            *child != hover_ring_mesh_entity
                && app.world().get::<Mesh2d>(*child).is_some()
                && app
                    .world()
                    .get::<Transform>(*child)
                    .is_some_and(|tf| tf.scale.x >= 28.0 && tf.scale.y >= 28.0)
        })
        .count();
    assert_eq!(
        other_direct_mesh_children, 0,
        "crew token should not render a bulky outer Rank ring/frame"
    );

    // Hover crew token -> hover ring + hover nameplate appear above their head.
    let crew_world = {
        let loc = app.world().get::<CrewLocation>(crew_entity).unwrap();
        crew_world_position(loc, &grid, &ship_tf)
    };
    move_camera_and_cursor_to_world(&mut app, crew_world);
    app.update();

    assert_eq!(
        app.world().resource::<SelectedCrewState>().hovered,
        Some(crew_entity)
    );
    {
        let mut hr_q = app.world_mut().query::<(&CrewHoverRing, &Visibility)>();
        let (_, vis) = hr_q
            .iter(app.world())
            .find(|(h, _)| h.crew_entity == crew_entity)
            .expect("hover ring");
        assert_ne!(*vis, Visibility::Hidden);

        let mut np_q = app
            .world_mut()
            .query::<(&CrewHoverNameplate, &Visibility, &Transform)>();
        let (_, np_vis, np_tf) = np_q
            .iter(app.world())
            .find(|(n, _, _)| n.crew_entity == crew_entity)
            .expect("hover nameplate");
        assert_ne!(*np_vis, Visibility::Hidden);
        assert!(np_tf.translation.y > 0.0, "nameplate must sit above head");

        let mut np_txt_q = app
            .world_mut()
            .query::<(&CrewHoverNameplateText, &Text2d)>();
        let (_, np_txt) = np_txt_q
            .iter(app.world())
            .find(|(n, _)| n.crew_entity == crew_entity)
            .expect("hover nameplate text");
        assert_eq!(np_txt.0, crew_name);
    }

    // Select crew -> hover ring/nameplate hide cleanly, selection brackets appear.
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(crew_entity)
    );
    {
        let mut hr_q = app.world_mut().query::<(&CrewHoverRing, &Visibility)>();
        let (_, vis) = hr_q
            .iter(app.world())
            .find(|(h, _)| h.crew_entity == crew_entity)
            .unwrap();
        assert_eq!(*vis, Visibility::Hidden);

        let mut np_q = app
            .world_mut()
            .query::<(&CrewHoverNameplate, &Visibility)>();
        let (_, np_vis) = np_q
            .iter(app.world())
            .find(|(n, _)| n.crew_entity == crew_entity)
            .unwrap();
        assert_eq!(*np_vis, Visibility::Hidden);
    }

    // Enter Order Mode with [M] -> selection brackets expand & button text flips ON.
    tap_key(&mut app, KeyCode::KeyM);
    assert!(app.world().resource::<SelectedCrewState>().order_mode);
    {
        let mut bracket_tf_q = app
            .world_mut()
            .query::<(&CrewSelectionBracket, &Transform)>();
        let expanded = bracket_tf_q
            .iter(app.world())
            .filter(|(b, _)| b.crew_entity == crew_entity)
            .any(|(_, tf)| {
                tf.translation.x.abs() + tf.scale.x * 0.5 > normal_spec.half_extent + 1.0
            });
        assert!(expanded, "Order Mode must expand selection brackets");

        let mut mode_txt_q = app
            .world_mut()
            .query_filtered::<&Text, With<CrewOrderModeText>>();
        assert!(
            mode_txt_q
                .single(app.world())
                .unwrap()
                .0
                .contains("ORDER MODE: ON")
        );
    }

    // Escape exits Order Mode cleanly without deselecting crew.
    tap_key(&mut app, KeyCode::Escape);
    assert!(!app.world().resource::<SelectedCrewState>().order_mode);
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(crew_entity)
    );

    // Hover transitions: hover A -> hover B -> unhover -> deselect-while-hovering.
    let other_crew = {
        let mut q = app.world_mut().query::<(Entity, &CrewLocation)>();
        q.iter(app.world())
            .find_map(|(e, _)| (e != crew_entity).then_some(e))
            .expect("second starter crew")
    };
    let other_world = {
        let loc = app.world().get::<CrewLocation>(other_crew).unwrap();
        crew_world_position(loc, &grid, &ship_tf)
    };
    // Hover B while A is selected -> B's nameplate visible, A's hidden.
    move_camera_and_cursor_to_world(&mut app, other_world);
    app.update();
    assert_eq!(
        app.world().resource::<SelectedCrewState>().hovered,
        Some(other_crew)
    );
    {
        let mut np_q = app
            .world_mut()
            .query::<(&CrewHoverNameplate, &Visibility)>();
        let mut saw_a_hidden = false;
        let mut saw_b_visible = false;
        for (n, v) in np_q.iter(app.world()) {
            if n.crew_entity == crew_entity {
                assert_eq!(*v, Visibility::Hidden);
                saw_a_hidden = true;
            } else if n.crew_entity == other_crew {
                assert_ne!(*v, Visibility::Hidden);
                saw_b_visible = true;
            }
        }
        assert!(saw_a_hidden && saw_b_visible);
    }

    // Move cursor off all crew -> unhovered, B's nameplate hides.
    move_camera_and_cursor_to_world(&mut app, Vec2::new(1000.0, 1000.0));
    app.update();
    assert_eq!(app.world().resource::<SelectedCrewState>().hovered, None);
    {
        let mut np_q = app
            .world_mut()
            .query::<(&CrewHoverNameplate, &Visibility)>();
        for (_, v) in np_q.iter(app.world()) {
            assert_eq!(*v, Visibility::Hidden);
        }
    }

    // Deselect A while hovering A -> A's hover nameplate immediately reappears.
    move_camera_and_cursor_to_world(&mut app, crew_world);
    app.update();
    let deselect_btn = app
        .world_mut()
        .query_filtered::<Entity, With<CrewDeselectButton>>()
        .single(app.world())
        .expect("deselect button");
    app.world_mut().trigger(Activate {
        entity: deselect_btn,
    });
    app.update();
    assert_eq!(app.world().resource::<SelectedCrewState>().selected, None);
    assert_eq!(
        app.world().resource::<SelectedCrewState>().hovered,
        Some(crew_entity)
    );
    {
        let mut np_q = app
            .world_mut()
            .query::<(&CrewHoverNameplate, &Visibility)>();
        let (_, v) = np_q
            .iter(app.world())
            .find(|(n, _)| n.crew_entity == crew_entity)
            .unwrap();
        assert_ne!(*v, Visibility::Hidden);
    }
}

#[test]
fn crew_dossier_fits_1280x720_hud_budget_without_overlapping_combat_or_power_panel() {
    let mut app = setup_sim_ui_app(true);
    app.update();

    let (root_node, portrait_node) = {
        let mut root_q = app
            .world_mut()
            .query_filtered::<&Node, With<CrewStatusHudRoot>>();
        let root_node = root_q.single(app.world()).unwrap().clone();
        let mut portrait_q = app
            .world_mut()
            .query_filtered::<&Node, With<CrewHudPortraitBox>>();
        let portrait_node = portrait_q.single(app.world()).unwrap().clone();
        (root_node, portrait_node)
    };

    // 1. Horizontal clearance against TacticalCombatHudRoot wrapper (left: 376.0).
    let left = match root_node.left {
        Val::Px(v) => v,
        other => panic!("expected Px left on CrewStatusHudRoot, got {other:?}"),
    };
    let width = match root_node.width {
        Val::Px(v) => v,
        other => panic!("expected Px width on CrewStatusHudRoot, got {other:?}"),
    };
    let bottom = match root_node.bottom {
        Val::Px(v) => v,
        other => panic!("expected Px bottom on CrewStatusHudRoot, got {other:?}"),
    };
    assert_eq!(left, DOSSIER_LEFT_PX);
    assert_eq!(bottom, DOSSIER_BOTTOM_PX);
    assert!(
        width <= DOSSIER_WIDTH_PX,
        "CrewStatusHudRoot width ({width}) must stay <= {DOSSIER_WIDTH_PX}"
    );
    assert!(
        left + width <= 368.0,
        "CrewStatusHudRoot right edge ({}) must leave >= 8px gap before TacticalCombatHudRoot wrapper (376px)",
        left + width
    );

    // 2. Vertical clearance against expanded PowerPanelRoot (top: 142, ~48px chrome + 310px drawer = ~500px).
    let portrait_h = match portrait_node.height {
        Val::Px(v) => v,
        other => panic!("expected Px height on CrewHudPortraitBox, got {other:?}"),
    };
    let border_y = match (root_node.border.top, root_node.border.bottom) {
        (Val::Px(t), Val::Px(b)) => t + b,
        _ => panic!("expected Px border on CrewStatusHudRoot"),
    };
    let pad_y = match (root_node.padding.top, root_node.padding.bottom) {
        (Val::Px(t), Val::Px(b)) => t + b,
        _ => panic!("expected Px padding on CrewStatusHudRoot"),
    };
    let row_gap = match root_node.row_gap {
        Val::Px(g) => g,
        _ => panic!("expected Px row_gap on CrewStatusHudRoot"),
    };
    // Direct children: Header (18) + Portrait row (portrait_h) + Health bar (6)
    // + 1-line Slots row (19) + Order 1-line (15) + Action row (22) = 6 rows, 5 gaps.
    let child_count = {
        let root_entity = app
            .world_mut()
            .query_filtered::<Entity, With<CrewStatusHudRoot>>()
            .single(app.world())
            .unwrap();
        app.world().get::<Children>(root_entity).unwrap().len()
    };
    assert_eq!(
        child_count, 6,
        "Dossier must stay at 6 compact vertical rows"
    );
    let estimated_height =
        border_y + pad_y + row_gap * 5.0 + 18.0 + portrait_h + 6.0 + 19.0 + 15.0 + 22.0;
    assert!(
        estimated_height <= DOSSIER_MAX_HEIGHT_BUDGET_PX,
        "CrewStatusHudRoot estimated height ({estimated_height}px) must stay <= {DOSSIER_MAX_HEIGHT_BUDGET_PX}px"
    );
    let dossier_top_at_720 = 720.0 - bottom - estimated_height;
    assert!(
        dossier_top_at_720 >= 508.0,
        "CrewStatusHudRoot top ({dossier_top_at_720}px) must leave >= 8px clearance below expanded PowerPanelRoot (~500px)"
    );
}

#[test]
fn selected_crew_dossier_displays_slots_controls_and_stays_clean_on_steady_frames() {
    let mut app = setup_sim_ui_app(true);

    let crew_entity = {
        let mut q = app.world_mut().query::<(Entity, &mut CrewMember)>();
        let (e, mut cm) = q.iter_mut(app.world_mut()).next().expect("starter crew");
        cm.name = "Ens. Nora Vance".to_string();
        cm.department = Department::Helm;
        cm.rank = CrewRank::SeniorOfficer;
        cm.max_health = 120.0;
        cm.health = 90.0;
        e
    };
    app.world_mut().resource_mut::<SelectedCrewState>().selected = Some(crew_entity);
    app.update();

    // Verify HudInputBlocker + FocusPolicy::Block remain on CrewStatusHudRoot.
    {
        let mut q = app.world_mut().query_filtered::<(
            &Node,
            &bevy::ui::FocusPolicy,
        ), (With<CrewStatusHudRoot>, With<HudInputBlocker>)>();
        let (node, focus) = q.single(app.world()).expect("CrewStatusHudRoot blocker");
        assert_eq!(node.display, Display::Flex);
        assert_eq!(*focus, bevy::ui::FocusPolicy::Block);
    }

    // Verify all Dossier sections & controls exist.
    assert!(
        !app.world_mut()
            .query_filtered::<Entity, With<CrewHudPortraitBox>>()
            .iter(app.world())
            .collect::<Vec<_>>()
            .is_empty()
    );
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<CrewHudSpeciesBadge>>()
            .iter(app.world())
            .count(),
        1
    );
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<CrewHudRankBadge>>()
            .iter(app.world())
            .count(),
        1
    );
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<CrewHudDeptBadge>>()
            .iter(app.world())
            .count(),
        1
    );
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<CrewHudTenureSlot>>()
            .iter(app.world())
            .count(),
        1
    );
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<CrewHudConditionSlot>>()
            .iter(app.world())
            .count(),
        1
    );
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<CrewOrderModeButton>>()
            .iter(app.world())
            .count(),
        1
    );
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<CrewCancelOrderButton>>()
            .iter(app.world())
            .count(),
        1
    );
    assert_eq!(
        app.world_mut()
            .query_filtered::<Entity, With<CrewDeselectButton>>()
            .iter(app.world())
            .count(),
        1
    );

    // Clicking [H] Man Helm emits CrewOrder::ManStation.
    let man_btn = app
        .world_mut()
        .query_filtered::<Entity, With<CrewManStationButton>>()
        .single(app.world())
        .expect("Man Station button");
    app.world_mut().trigger(Activate { entity: man_btn });
    app.update();
    assert!(
        matches!(
            app.world()
                .get::<CrewMember>(crew_entity)
                .unwrap()
                .current_order,
            CrewOrder::ManStation(_)
        ),
        "Man Station button must assign CrewOrder::ManStation"
    );

    // Run two warm-up frames so the order visual & HUD settle, then clear trackers and run
    // one steady frame to verify zero redundant Changed<T> writes.
    app.update();
    app.update();
    app.world_mut().clear_trackers();
    app.update();

    let changed_root_border = app
        .world_mut()
        .query_filtered::<Entity, (With<CrewStatusHudRoot>, Changed<BorderColor>)>()
        .iter(app.world())
        .count();
    assert_eq!(
        changed_root_border, 0,
        "steady frame must not dirty root BorderColor"
    );

    let changed_root_bg = app
        .world_mut()
        .query_filtered::<Entity, (With<CrewStatusHudRoot>, Changed<BackgroundColor>)>()
        .iter(app.world())
        .count();
    assert_eq!(
        changed_root_bg, 0,
        "steady frame must not dirty root BackgroundColor"
    );

    let changed_stats_text = app
        .world_mut()
        .query_filtered::<Entity, (With<CrewHudStatsText>, Changed<Text>)>()
        .iter(app.world())
        .count();
    assert_eq!(
        changed_stats_text, 0,
        "steady frame must not dirty stats Text"
    );

    let changed_order_text = app
        .world_mut()
        .query_filtered::<Entity, (With<CrewHudOrderText>, Changed<Text>)>()
        .iter(app.world())
        .count();
    assert_eq!(
        changed_order_text, 0,
        "steady frame must not dirty order Text"
    );

    let changed_nameplate_vis = app
        .world_mut()
        .query_filtered::<Entity, (With<CrewHoverNameplate>, Changed<Visibility>)>()
        .iter(app.world())
        .count();
    assert_eq!(
        changed_nameplate_vis, 0,
        "steady frame must not dirty hover nameplate Visibility"
    );
}
