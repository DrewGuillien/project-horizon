use bevy::ecs::message::MessageCursor;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use project_horizon::components::{GridPos, ShipInteriorGrid, ShipTile, TileKind};
use project_horizon::resources::SimClock;
#[cfg(feature = "dev-tools")]
use project_horizon::systems::{DevHazardAction, DevHazardCommand};
use project_horizon::systems::{SetSimClock, SimPlugin, ToggleDoor};
use project_horizon::ui::{
    ClockButtonKind, CrewStatusHudRoot, HudInputBlocker, MainCamera, SelectedTileState,
    SimClockButton, SimClockElapsedText, SimClockHudRoot, SimClockStatusText, TILE_SIZE,
    TileSelectionReticle, TileTarget, UiPlugin, format_sim_elapsed, grid_to_local_center,
    logical_cursor_to_world_2d, pick_tile_at_world_pos, sim_clock_badge_spec,
    world_to_ship_grid_pos,
};
#[cfg(feature = "dev-tools")]
use project_horizon::ui::{
    DevActionButton, DevPaletteAction, DevToolsDrawerBody, DevToolsState, DevToolsToggleButton,
    format_tile_telemetry,
};

fn read_all_messages<M: Message + Clone>(world: &World) -> Vec<M> {
    let messages = world.resource::<Messages<M>>();
    let mut cursor = MessageCursor::<M>::default();
    cursor.read(messages).cloned().collect()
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

fn left_click_frame(app: &mut App) {
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    app.update();
    let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    mouse.release(MouseButton::Left);
    mouse.clear();
}

fn make_sample_tile(kind: TileKind, door_open: bool) -> ShipTile {
    ShipTile {
        kind,
        door_open,
        gases: std::collections::HashMap::from([("oxygen".to_string(), 100.0)]),
        fire_intensity: 0.0,
        power_connected: true,
        conduit_intact: !matches!(kind, TileKind::HullWall | TileKind::Airlock),
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: None,
    }
}

#[test]
fn sim_clock_badge_and_elapsed_formatting_pair_color_with_glyphs_and_text() {
    let paused = SimClock {
        paused: true,
        speed_multiplier: 16,
        total_elapsed_seconds: 65.4,
    };
    let s1 = SimClock {
        paused: false,
        speed_multiplier: 1,
        total_elapsed_seconds: 0.0,
    };
    let s4 = SimClock {
        paused: false,
        speed_multiplier: 4,
        total_elapsed_seconds: 59.9,
    };
    let s16 = SimClock {
        paused: false,
        speed_multiplier: 16,
        total_elapsed_seconds: 3661.2,
    };

    let b_pause = sim_clock_badge_spec(&paused);
    let b_1x = sim_clock_badge_spec(&s1);
    let b_4x = sim_clock_badge_spec(&s4);
    let b_16x = sim_clock_badge_spec(&s16);

    assert_eq!(b_pause.glyph, "[||]");
    assert_eq!(b_pause.state_label, "PAUSED");
    assert_eq!(b_1x.glyph, "[>]");
    assert_eq!(b_1x.state_label, "1x NORMAL");
    assert_eq!(b_4x.glyph, "[>>]");
    assert_eq!(b_4x.state_label, "4x FAST");
    assert_eq!(b_16x.glyph, "[>>>]");
    assert_eq!(b_16x.state_label, "16x HYPER");

    // Every state uses distinct glyph, text label, and background color (never color alone).
    let specs = [&b_pause, &b_1x, &b_4x, &b_16x];
    for i in 0..specs.len() {
        for j in (i + 1)..specs.len() {
            assert_ne!(specs[i].glyph, specs[j].glyph);
            assert_ne!(specs[i].state_label, specs[j].state_label);
            assert_ne!(specs[i].bg_color, specs[j].bg_color);
        }
    }

    assert_eq!(format_sim_elapsed(0.0), "T+ 00:00.0");
    assert_eq!(format_sim_elapsed(65.4), "T+ 01:05.4");
    assert_eq!(format_sim_elapsed(3661.2), "T+ 01:01:01");
    assert_eq!(format_sim_elapsed(-5.0), "T+ 00:00.0");
    assert_eq!(format_sim_elapsed(f64::NAN), "T+ 00:00.0");
}

#[test]
fn ui_emits_sim_clock_commands_from_hotkeys_and_buttons_without_direct_mutation() {
    // Run UiPlugin WITHOUT SimPlugin first to prove UI emits messages and never mutates SimClock directly.
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, UiPlugin));
    app.init_resource::<SimClock>();
    app.update();

    // 1. Hotkeys emit SetSimClock messages while SimClock stays untouched without SimPlugin.
    tap_key(&mut app, KeyCode::Space);
    assert!(!app.world().resource::<SimClock>().paused);
    assert_eq!(
        read_all_messages::<SetSimClock>(app.world()),
        vec![SetSimClock::TogglePause]
    );

    for (key, expected_mult) in [
        (KeyCode::Digit1, 1),
        (KeyCode::Digit2, 4),
        (KeyCode::Digit3, 16),
    ] {
        tap_key(&mut app, key);
        let msgs = read_all_messages::<SetSimClock>(app.world());
        assert!(msgs.contains(&SetSimClock::SetSpeed {
            multiplier: expected_mult,
            unpause: true,
        }));
    }

    // 2. Clicking HUD buttons via Activate emits SetSimClock messages.
    let buttons: Vec<(Entity, ClockButtonKind)> = {
        let mut q = app.world_mut().query::<(Entity, &SimClockButton)>();
        q.iter(app.world()).map(|(e, b)| (e, b.kind)).collect()
    };
    assert_eq!(buttons.len(), 4);

    for (btn_entity, kind) in buttons {
        app.world_mut().trigger(Activate { entity: btn_entity });
        let msgs = read_all_messages::<SetSimClock>(app.world());
        assert!(msgs.contains(&kind.to_command()));
    }
}

#[test]
fn sim_plugin_and_hud_update_sim_clock_and_display_badges_end_to_end() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.update();

    // Initial state: 1x running.
    {
        let clock = app.world().resource::<SimClock>();
        assert!(!clock.paused);
        assert_eq!(clock.speed_multiplier, 1);
    }

    // Press Space -> SimPlugin applies TogglePause and HUD status text updates to "[||] PAUSED".
    tap_key(&mut app, KeyCode::Space);

    assert!(app.world().resource::<SimClock>().paused);
    {
        let mut q = app
            .world_mut()
            .query_filtered::<&Text, With<SimClockStatusText>>();
        let status = q.single(app.world()).expect("status text exists");
        assert!(status.0.contains("[||]"));
        assert!(status.0.contains("PAUSED"));
    }

    // Press Digit3 -> unpauses and switches to 16x; HUD status text updates to "[>>>] 16x HYPER".
    tap_key(&mut app, KeyCode::Digit3);

    {
        let clock = app.world().resource::<SimClock>();
        assert!(!clock.paused);
        assert_eq!(clock.speed_multiplier, 16);
    }
    {
        let mut q = app
            .world_mut()
            .query_filtered::<&Text, With<SimClockStatusText>>();
        let status = q.single(app.world()).expect("status text exists");
        assert!(status.0.contains("[>>>]"));
        assert!(status.0.contains("16x HYPER"));
    }

    // Clicking Pause button via Activate pauses again.
    let pause_btn = {
        let mut q = app.world_mut().query::<(Entity, &SimClockButton)>();
        q.iter(app.world())
            .find_map(|(e, b)| (b.kind == ClockButtonKind::Pause).then_some(e))
            .expect("pause button exists")
    };
    app.world_mut().trigger(Activate { entity: pause_btn });
    app.update();
    assert!(app.world().resource::<SimClock>().paused);

    // Elapsed time readout mirrors SimClock.total_elapsed_seconds.
    app.world_mut()
        .resource_mut::<SimClock>()
        .total_elapsed_seconds = 125.7;
    app.update();
    let mut elapsed_q = app
        .world_mut()
        .query_filtered::<&Text, With<SimClockElapsedText>>();
    let elapsed_txt = elapsed_q.single(app.world()).expect("elapsed text exists");
    assert_eq!(elapsed_txt.0, "T+ 02:05.7");
}

#[test]
fn tile_coordinate_picking_handles_ship_transforms_and_bounds() {
    let mut grid = ShipInteriorGrid {
        width: 4,
        height: 3,
        tiles: vec![make_sample_tile(TileKind::Floor, false); 12],
    };
    grid.tiles[0] = make_sample_tile(TileKind::HullWall, false);

    let ship_transform = Transform::from_xyz(120.0, -40.0, 0.0);
    let local_center = grid_to_local_center(2, 1, 4, 3, TILE_SIZE);
    let world_point = ship_transform.translation.truncate() + local_center;

    assert_eq!(
        world_to_ship_grid_pos(world_point, &ship_transform, 4, 3, TILE_SIZE),
        Some(GridPos(2, 1))
    );
    assert_eq!(
        world_to_ship_grid_pos(Vec2::new(-1000.0, 1000.0), &ship_transform, 4, 3, TILE_SIZE),
        None
    );

    let viewport = Vec2::new(1280.0, 720.0);
    let cursor = Vec2::new(640.0 + 100.0, 360.0 - 50.0);
    let world_from_cursor =
        logical_cursor_to_world_2d(cursor, viewport, Vec2::new(20.0, 10.0), 2.0)
            .expect("valid world coordinate");
    assert_eq!(world_from_cursor, Vec2::new(220.0, 110.0));

    let fake_entity = Entity::from_bits(77);
    let picked = pick_tile_at_world_pos(
        world_point,
        std::iter::once((fake_entity, &grid, Some(&ship_transform))),
    );
    assert_eq!(
        picked,
        Some(TileTarget {
            ship_entity: fake_entity,
            pos: GridPos(2, 1),
        })
    );
}

#[test]
fn clicking_selected_door_emits_toggle_door_and_hud_hover_blocks_picking() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.update();

    let (ship_entity, door_pos, door_initial_open, grid_w, grid_h) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("starter ship spawned");
        let idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::BulkheadDoor)
            .expect("starter ship has BulkheadDoor");
        let x = (idx % usize::from(g.width)) as u16;
        let y = (idx / usize::from(g.width)) as u16;
        (e, GridPos(x, y), g.tiles[idx].door_open, g.width, g.height)
    };

    // Position camera directly over the door tile and place cursor at window center.
    let door_world = grid_to_local_center(door_pos.x(), door_pos.y(), grid_w, grid_h, TILE_SIZE);
    {
        let mut cam_q = app
            .world_mut()
            .query_filtered::<&mut Transform, With<MainCamera>>();
        let mut cam_t = cam_q.single_mut(app.world_mut()).expect("MainCamera");
        cam_t.translation.x = door_world.x;
        cam_t.translation.y = door_world.y;
    }

    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    app.world_mut().spawn((window, bevy::window::PrimaryWindow));

    // First left click selects the door tile without toggling it yet.
    left_click_frame(&mut app);

    assert_eq!(
        app.world().resource::<SelectedTileState>().selected,
        Some(TileTarget {
            ship_entity,
            pos: door_pos,
        })
    );
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(door_pos.x(), door_pos.y())
            .unwrap()
            .door_open,
        door_initial_open
    );

    // Selection reticle becomes Visible.
    {
        let mut ret_q = app
            .world_mut()
            .query_filtered::<&Visibility, With<TileSelectionReticle>>();
        assert_eq!(
            *ret_q.single(app.world()).expect("selection reticle"),
            Visibility::Visible
        );
    }

    // Second left click on the already-selected door emits ToggleDoor and flips door_open.
    left_click_frame(&mut app);

    let door_msgs = read_all_messages::<ToggleDoor>(app.world());
    assert!(door_msgs.contains(&ToggleDoor {
        ship_entity,
        tile: door_pos,
    }));
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(door_pos.x(), door_pos.y())
            .unwrap()
            .door_open,
        !door_initial_open
    );

    // Hovering a hidden HudInputBlocker (CrewStatusHudRoot with Display::None) must NOT block
    // picking, so clicking the selected door toggles it back to its initial state.
    let hidden_blocker_entity = {
        let mut q = app
            .world_mut()
            .query_filtered::<(Entity, &Node), (With<HudInputBlocker>, With<CrewStatusHudRoot>)>();
        let (entity, node) = q
            .single(app.world())
            .expect("CrewStatusHudRoot HudInputBlocker exists");
        assert_eq!(node.display, Display::None);
        entity
    };
    app.world_mut()
        .entity_mut(hidden_blocker_entity)
        .insert(Hovered(true));
    left_click_frame(&mut app);
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(door_pos.x(), door_pos.y())
            .unwrap()
            .door_open,
        door_initial_open
    );
    app.world_mut()
        .entity_mut(hidden_blocker_entity)
        .insert(Hovered(false));

    // When a visible HudInputBlocker (SimClockHudRoot) is hovered, clicking MUST block picking
    // and leave SelectedTileState and door state unchanged.
    let visible_blocker_entity = {
        let mut q = app
            .world_mut()
            .query_filtered::<(Entity, &Node), (With<HudInputBlocker>, With<SimClockHudRoot>)>();
        let (entity, node) = q
            .single(app.world())
            .expect("SimClockHudRoot HudInputBlocker exists");
        assert_ne!(node.display, Display::None);
        entity
    };
    app.world_mut()
        .entity_mut(visible_blocker_entity)
        .insert(Hovered(true));
    left_click_frame(&mut app);

    assert_eq!(
        app.world().resource::<SelectedTileState>().selected,
        Some(TileTarget {
            ship_entity,
            pos: door_pos,
        })
    );
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(door_pos.x(), door_pos.y())
            .unwrap()
            .door_open,
        door_initial_open
    );
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_tools_palette_buttons_and_hotkeys_emit_commands_and_apply_tile_hazards() {
    // 1. Verify UI-only emission without mutating ShipInteriorGrid directly.
    let mut ui_only = App::new();
    ui_only.add_plugins((MinimalPlugins, UiPlugin));
    let dummy_ship = ui_only
        .world_mut()
        .spawn(ShipInteriorGrid {
            width: 3,
            height: 3,
            tiles: vec![make_sample_tile(TileKind::Corridor, false); 9],
        })
        .id();
    ui_only.update();

    let target = TileTarget {
        ship_entity: dummy_ship,
        pos: GridPos(1, 1),
    };
    ui_only
        .world_mut()
        .resource_mut::<SelectedTileState>()
        .selected = Some(target);

    for (key, expected) in [
        (KeyCode::KeyB, DevHazardAction::ToggleBreach),
        (KeyCode::KeyF, DevHazardAction::ToggleFire),
        (KeyCode::KeyP, DevHazardAction::ToggleConduit),
        (KeyCode::KeyX, DevHazardAction::ClearTileHazards),
    ] {
        tap_key(&mut ui_only, key);
        let cmds = read_all_messages::<DevHazardCommand>(ui_only.world());
        assert!(cmds.contains(&DevHazardCommand {
            ship_entity: dummy_ship,
            tile: GridPos(1, 1),
            action: expected,
        }));
    }

    // ShipInteriorGrid remains completely unmutated in UiPlugin-only app.
    let untouched = ui_only
        .world()
        .get::<ShipInteriorGrid>(dummy_ship)
        .unwrap()
        .get(1, 1)
        .unwrap();
    assert_eq!(untouched.breach_severity, 0.0);
    assert_eq!(untouched.fire_intensity, 0.0);
    assert!(untouched.conduit_intact);

    // 2. End-to-end with SimPlugin + UiPlugin: buttons & hotkeys mutate tiles via SimPlugin.
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.update();

    let (ship_entity, corridor_pos, door_pos) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("starter ship");
        let c_idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::Corridor && t.conduit_intact)
            .expect("corridor tile");
        let d_idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::BulkheadDoor)
            .expect("door tile");
        (
            e,
            GridPos(
                (c_idx % usize::from(g.width)) as u16,
                (c_idx / usize::from(g.width)) as u16,
            ),
            GridPos(
                (d_idx % usize::from(g.width)) as u16,
                (d_idx / usize::from(g.width)) as u16,
            ),
        )
    };

    // Select corridor tile and activate every hazard button via Activate.
    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: corridor_pos,
    });
    app.update();

    let action_btns: Vec<(Entity, DevPaletteAction)> = {
        let mut q = app.world_mut().query::<(Entity, &DevActionButton)>();
        q.iter(app.world()).map(|(e, b)| (e, b.action)).collect()
    };
    let btn_for = |action: DevPaletteAction| {
        action_btns
            .iter()
            .find_map(|&(e, a)| (a == action).then_some(e))
            .expect("dev button present")
    };

    // Inject breach
    app.world_mut().trigger(Activate {
        entity: btn_for(DevPaletteAction::ToggleBreach),
    });
    app.update();
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(corridor_pos.x(), corridor_pos.y())
            .unwrap()
            .breach_severity
            > 0.0
    );

    // Ignite fire
    app.world_mut().trigger(Activate {
        entity: btn_for(DevPaletteAction::ToggleFire),
    });
    app.update();
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(corridor_pos.x(), corridor_pos.y())
            .unwrap()
            .fire_intensity
            > 0.0
    );

    // Sever conduit
    app.world_mut().trigger(Activate {
        entity: btn_for(DevPaletteAction::ToggleConduit),
    });
    app.update();
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(corridor_pos.x(), corridor_pos.y())
            .unwrap()
            .conduit_intact
    );

    // Telemetry text reflects active hazards with explicit non-color cues.
    let telemetry = format_tile_telemetry(
        corridor_pos,
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(corridor_pos.x(), corridor_pos.y())
            .unwrap(),
    );
    assert!(telemetry.contains("[^] BURNING"));
    assert!(telemetry.contains("[O] VENTING"));
    assert!(telemetry.contains("[X] SEVERED"));

    // Clear all hazards on tile
    app.world_mut().trigger(Activate {
        entity: btn_for(DevPaletteAction::ClearHazards),
    });
    app.update();
    {
        let cleared = app
            .world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(corridor_pos.x(), corridor_pos.y())
            .unwrap();
        assert_eq!(cleared.breach_severity, 0.0);
        assert_eq!(cleared.fire_intensity, 0.0);
        assert!(cleared.conduit_intact);
    }

    // Select door tile and toggle via KeyO hotkey & ToggleDoor button.
    let initial_door_open = app
        .world()
        .get::<ShipInteriorGrid>(ship_entity)
        .unwrap()
        .get(door_pos.x(), door_pos.y())
        .unwrap()
        .door_open;
    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: door_pos,
    });
    tap_key(&mut app, KeyCode::KeyO);
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(door_pos.x(), door_pos.y())
            .unwrap()
            .door_open,
        !initial_door_open
    );

    // F9 and Toggle button collapse/expand the dev palette drawer.
    assert!(app.world().resource::<DevToolsState>().palette_open);
    let toggle_btn = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<DevToolsToggleButton>>();
        q.single(app.world()).expect("dev toggle button")
    };
    app.world_mut().trigger(Activate { entity: toggle_btn });
    app.update();
    assert!(!app.world().resource::<DevToolsState>().palette_open);
    {
        let mut drawer_q = app
            .world_mut()
            .query_filtered::<&Node, With<DevToolsDrawerBody>>();
        assert_eq!(
            drawer_q.single(app.world()).expect("drawer").display,
            Display::None
        );
    }
}
