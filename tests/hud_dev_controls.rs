use bevy::ecs::message::MessageCursor;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::ui_widgets::Activate;
use project_horizon::components::{GridPos, ShipInteriorGrid, ShipTile, TileKind};
#[cfg(feature = "dev-tools")]
use project_horizon::components::{
    PersistentId, ShipHull, Submodule, SubmoduleCategory, ThermalState,
};
use project_horizon::resources::{DataRegistry, SimClock};
#[cfg(feature = "dev-tools")]
use project_horizon::systems::{
    DEV_BUS_ADAPTER_SUBMODULE_ID, DEV_MISMATCH_SUBMODULE_ID, DevHazardAction, DevHazardCommand,
    DevSwitchShipHullCommand, DevTestBusAdapterSubmodule, DevTestMismatchSubmodule,
    DevToggleBusAdapterCommand, DevToggleCrossBrandMismatchCommand, apply_dev_hazard_action,
    dev_mismatch_submodule_def, find_free_pressurized_floor_tile, submodule_thermal_multipliers,
};
use project_horizon::systems::{SetSimClock, SimPlugin, ToggleDoor};
use project_horizon::ui::{
    CameraRig, ClockButtonKind, CrewStatusHudRoot, HudInputBlocker, MainCamera, SelectedTileState,
    SimClockButton, SimClockElapsedText, SimClockHudRoot, SimClockStatusText, TILE_SIZE,
    TileInspectorHeaderText, TileInspectorHudRoot, TileInspectorTelemetryText,
    TileSelectionReticle, TileTarget, UiPlugin, format_sim_elapsed, format_tile_telemetry,
    format_tile_telemetry_with_gases, gas_abbreviation, grid_to_local_center,
    logical_cursor_to_world_2d, pick_tile_at_world_pos, sim_clock_badge_spec,
    world_to_ship_grid_pos,
};
#[cfg(feature = "dev-tools")]
use project_horizon::ui::{
    DevActionButton, DevActionButtonText, DevGasAdjustButton, DevPaletteAction,
    DevToggleBusAdapterButton, DevToggleBusAdapterButtonText, DevToggleMismatchButton,
    DevToggleMismatchButtonText, DevToolsDrawerBody, DevToolsState, DevToolsTelemetryText,
    DevToolsToggleButton,
};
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

fn spawn_primary_window(app: &mut App) -> Entity {
    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    app.world_mut()
        .spawn((window, bevy::window::PrimaryWindow))
        .id()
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

fn tap_shift_key(app: &mut App, shift_key: KeyCode, key: KeyCode) {
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    input.press(shift_key);
    input.press(key);
    app.update();
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    input.release(key);
    input.release(shift_key);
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
        integrity: kind.default_max_integrity(),
        max_integrity: kind.default_max_integrity(),
        armor: kind.default_armor(),
        scar_stress: 0.0,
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
    let mut app = setup_sim_ui_app(false);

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
    let mut app = setup_sim_ui_app(true);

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

    // Position camera + CameraRig directly over the door tile and place cursor at window center.
    let door_world = grid_to_local_center(door_pos.x(), door_pos.y(), grid_w, grid_h, TILE_SIZE);
    spawn_primary_window(&mut app);
    move_camera_and_cursor_to_world(&mut app, door_world);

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

    // Bare hazard keys must NOT emit any dev-tools tile commands.
    for key in [
        KeyCode::KeyO,
        KeyCode::KeyB,
        KeyCode::KeyF,
        KeyCode::KeyP,
        KeyCode::KeyG,
        KeyCode::KeyV,
        KeyCode::KeyX,
    ] {
        tap_key(&mut ui_only, key);
    }
    assert!(read_all_messages::<ToggleDoor>(ui_only.world()).is_empty());
    assert!(read_all_messages::<DevHazardCommand>(ui_only.world()).is_empty());

    // Shift+<key> (both ShiftLeft and ShiftRight) emits the expected dev-tools commands.
    for (shift, key, expected) in [
        (
            KeyCode::ShiftLeft,
            KeyCode::KeyB,
            DevHazardAction::ToggleBreach,
        ),
        (
            KeyCode::ShiftRight,
            KeyCode::KeyF,
            DevHazardAction::ToggleFire,
        ),
        (
            KeyCode::ShiftLeft,
            KeyCode::KeyP,
            DevHazardAction::ToggleConduit,
        ),
        (
            KeyCode::ShiftRight,
            KeyCode::KeyX,
            DevHazardAction::ClearTileHazards,
        ),
    ] {
        tap_shift_key(&mut ui_only, shift, key);
        let cmds = read_all_messages::<DevHazardCommand>(ui_only.world());
        assert!(cmds.contains(&DevHazardCommand {
            ship_entity: dummy_ship,
            tile: GridPos(1, 1),
            action: expected,
        }));
    }

    // Palette labels advertise Shift+<key> hotkeys.
    let expected_prefixes = [
        (DevPaletteAction::ToggleDoor, "[Shift+O]"),
        (DevPaletteAction::ToggleBreach, "[Shift+B]"),
        (DevPaletteAction::ToggleFire, "[Shift+F]"),
        (DevPaletteAction::ToggleConduit, "[Shift+P]"),
        (DevPaletteAction::VentGases, "[Shift+V]"),
        (DevPaletteAction::ClearHazards, "[Shift+X]"),
    ];
    {
        let mut label_q = ui_only.world_mut().query::<(&DevActionButtonText, &Text)>();
        let labels: Vec<(DevPaletteAction, String)> = label_q
            .iter(ui_only.world())
            .map(|(marker, txt)| (marker.action, txt.0.clone()))
            .collect();
        for (action, prefix) in expected_prefixes {
            let txt = labels
                .iter()
                .find_map(|(a, t)| (*a == action).then_some(t.as_str()))
                .expect("dev action button text present");
            assert!(
                txt.starts_with(prefix),
                "expected label for {action:?} to start with `{prefix}`, got `{txt}`"
            );
        }
    }
    {
        let mut text_q = ui_only.world_mut().query::<&Text>();
        assert!(
            text_q
                .iter(ui_only.world())
                .any(|t| t.0.contains("[Shift+G]")),
            "expected multi-gas help text to advertise `[Shift+G]`"
        );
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
    let mut app = setup_sim_ui_app(true);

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

    // Select door tile and toggle via Shift+O hotkey (bare KeyO must NOT toggle it).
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
        initial_door_open
    );
    tap_shift_key(&mut app, KeyCode::ShiftLeft, KeyCode::KeyO);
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

#[test]
fn tile_inspector_hud_displays_hovered_and_selected_nonzero_gas_breakdown() {
    let mut tile = make_sample_tile(TileKind::Floor, false);
    tile.set_gas_pct("oxygen", 62.5);
    tile.set_gas_pct("nitrogen", 25.0);
    tile.set_gas_pct("carbon_dioxide", 12.5);
    tile.gases.insert("argon".to_string(), 0.0);
    tile.gases.insert("corrupt_nan".to_string(), f32::NAN);

    let registry = DataRegistry::load_default().expect("starter catalog loads");
    assert_eq!(gas_abbreviation("oxygen", registry.gas("oxygen")), "O2");
    assert_eq!(gas_abbreviation("nitrogen", registry.gas("nitrogen")), "N2");
    assert_eq!(
        gas_abbreviation("carbon_dioxide", registry.gas("carbon_dioxide")),
        "CO2"
    );

    let fallback_txt = format_tile_telemetry(GridPos(2, 1), &tile);
    assert!(fallback_txt.contains("O2 62.5%"));
    assert!(fallback_txt.contains("N2 25.0%"));
    assert!(fallback_txt.contains("CO2 12.5%"));
    assert!(fallback_txt.contains("[!] TOXIC CO2"));
    assert!(!fallback_txt.contains("ARGON"));
    assert!(!fallback_txt.contains("CORRUP"));

    let with_defs = format_tile_telemetry_with_gases(GridPos(2, 1), &tile, Some(&registry.gases));
    assert!(with_defs.contains("O2 62.5%"));
    assert!(with_defs.contains("N2 25.0%"));
    assert!(with_defs.contains("CO2 12.5%"));

    // End-to-end non-dev-tools TileInspectorHudRoot reacts to hovered and selected tiles.
    let mut app = setup_sim_ui_app(true);

    let (ship_entity, floor_pos, grid_w, grid_h) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("starter ship");
        let idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::Floor)
            .expect("floor tile");
        (
            e,
            GridPos(
                (idx % usize::from(g.width)) as u16,
                (idx / usize::from(g.width)) as u16,
            ),
            g.width,
            g.height,
        )
    };

    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        let t = grid.get_mut(floor_pos.x(), floor_pos.y()).unwrap();
        t.set_gas_pct("oxygen", 55.0);
        t.set_gas_pct("nitrogen", 30.0);
        t.set_gas_pct("carbon_dioxide", 15.0);
    }

    // Hidden before hover/selection.
    {
        let mut root_q = app
            .world_mut()
            .query_filtered::<&Node, With<TileInspectorHudRoot>>();
        assert_eq!(root_q.single(app.world()).unwrap().display, Display::None);
    }

    // Position camera + CameraRig over `floor_pos` and spawn PrimaryWindow with cursor at center.
    let floor_world = grid_to_local_center(floor_pos.x(), floor_pos.y(), grid_w, grid_h, TILE_SIZE);
    let window_entity = spawn_primary_window(&mut app);
    move_camera_and_cursor_to_world(&mut app, floor_world);
    app.update();

    {
        let mut root_q = app
            .world_mut()
            .query_filtered::<&Node, With<TileInspectorHudRoot>>();
        assert_eq!(root_q.single(app.world()).unwrap().display, Display::Flex);
        let mut hdr_q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorHeaderText>>();
        assert!(hdr_q.single(app.world()).unwrap().0.contains("[HOVER]"));
        let mut tel_q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorTelemetryText>>();
        let txt = &tel_q.single(app.world()).unwrap().0;
        assert!(txt.contains("O2 55.0%"));
        assert!(txt.contains("N2 30.0%"));
        assert!(txt.contains("CO2 15.0%"));
        assert!(txt.contains("[!] TOXIC CO2"));
    }

    // Click to select, then move cursor off-ship so inspector falls back to [SELECTED].
    left_click_frame(&mut app);
    app.world_mut()
        .get_mut::<Window>(window_entity)
        .unwrap()
        .set_cursor_position(Some(Vec2::new(10.0, 10.0)));
    app.update();
    {
        let mut hdr_q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorHeaderText>>();
        assert!(hdr_q.single(app.world()).unwrap().0.contains("[SELECTED]"));
    }
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_tools_multi_gas_controls_inject_and_vent_registered_gases_from_catalog() {
    let mut app = setup_sim_ui_app(true);

    let (ship_entity, floor_pos, wall_pos) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("starter ship");
        let f_idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::Floor)
            .expect("floor tile");
        let w_idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::HullWall)
            .expect("wall tile");
        (
            e,
            GridPos(
                (f_idx % usize::from(g.width)) as u16,
                (f_idx / usize::from(g.width)) as u16,
            ),
            GridPos(
                (w_idx % usize::from(g.width)) as u16,
                (w_idx / usize::from(g.width)) as u16,
            ),
        )
    };

    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: floor_pos,
    });
    app.update();

    let gas_btns: Vec<(Entity, String, i16)> = {
        let mut q = app.world_mut().query::<(Entity, &DevGasAdjustButton)>();
        q.iter(app.world())
            .map(|(e, b)| (e, b.gas_id.clone(), b.delta_pct))
            .collect()
    };
    let registry = app.world().resource::<DataRegistry>().clone();
    for gas_id in registry.gases.keys() {
        assert!(
            gas_btns.iter().any(|(_, id, d)| id == gas_id && *d > 0),
            "missing +gas dev button for registered gas `{gas_id}`"
        );
        assert!(
            gas_btns.iter().any(|(_, id, d)| id == gas_id && *d < 0),
            "missing -gas dev button for registered gas `{gas_id}`"
        );
    }

    let find_gas_btn = |gas_id: &str, positive: bool| {
        gas_btns
            .iter()
            .find_map(|(e, id, d)| (id == gas_id && ((*d > 0) == positive)).then_some(*e))
            .expect("gas adjust button")
    };

    // Inject +25% carbon_dioxide and +25% nitrogen via dev buttons.
    app.world_mut().trigger(Activate {
        entity: find_gas_btn("carbon_dioxide", true),
    });
    app.update();
    app.world_mut().trigger(Activate {
        entity: find_gas_btn("nitrogen", true),
    });
    app.update();

    {
        let grid = app.world().get::<ShipInteriorGrid>(ship_entity).unwrap();
        let tile = grid.get(floor_pos.x(), floor_pos.y()).unwrap();
        assert!((tile.gas_pct("carbon_dioxide") - 25.0).abs() < 1e-4);
        assert!((tile.gas_pct("nitrogen") - 25.0).abs() < 1e-4);
    }

    // Vent -25% carbon_dioxide via dev button.
    app.world_mut().trigger(Activate {
        entity: find_gas_btn("carbon_dioxide", false),
    });
    app.update();
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(floor_pos.x(), floor_pos.y())
            .unwrap()
            .gas_pct("carbon_dioxide"),
        0.0
    );

    // Bare KeyG and KeyV must NOT mutate gases; Shift+G injects +25% CO2 and Shift+V vents all.
    tap_key(&mut app, KeyCode::KeyG);
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(floor_pos.x(), floor_pos.y())
            .unwrap()
            .gas_pct("carbon_dioxide"),
        0.0
    );

    tap_shift_key(&mut app, KeyCode::ShiftLeft, KeyCode::KeyG);
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(floor_pos.x(), floor_pos.y())
            .unwrap()
            .gas_pct("carbon_dioxide")
            > 0.0
    );

    tap_key(&mut app, KeyCode::KeyV);
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(floor_pos.x(), floor_pos.y())
            .unwrap()
            .gas_pct("carbon_dioxide")
            > 0.0
    );

    tap_shift_key(&mut app, KeyCode::ShiftRight, KeyCode::KeyV);
    {
        let grid = app.world().get::<ShipInteriorGrid>(ship_entity).unwrap();
        let tile = grid.get(floor_pos.x(), floor_pos.y()).unwrap();
        assert!(tile.gases.is_empty());
    }

    // Sealed HullWall refuses gas injection/venting safely.
    let mut wall_grid = app
        .world()
        .get::<ShipInteriorGrid>(ship_entity)
        .unwrap()
        .clone();
    assert!(!apply_dev_hazard_action(
        &mut wall_grid,
        wall_pos,
        &DevHazardAction::AdjustGas {
            gas_id: "carbon_dioxide".to_string(),
            delta_pct: 25,
        },
    ));
    assert!(!apply_dev_hazard_action(
        &mut wall_grid,
        wall_pos,
        &DevHazardAction::VentTileGases,
    ));
}

#[test]
fn bare_f_toggles_camera_follow_with_tile_hovered_or_selected_and_shift_f_does_not() {
    let mut app = setup_sim_ui_app(true);

    let (ship_entity, floor_pos) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("starter ship");
        let idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::Floor)
            .expect("floor tile");
        (
            e,
            GridPos(
                (idx % usize::from(g.width)) as u16,
                (idx / usize::from(g.width)) as u16,
            ),
        )
    };
    let target = TileTarget {
        ship_entity,
        pos: floor_pos,
    };

    // With tile only hovered: bare F toggles Camera Follow.
    let initial_follow = app.world().resource::<CameraRig>().follow_ship;
    {
        let mut sel = app.world_mut().resource_mut::<SelectedTileState>();
        sel.hovered = Some(target);
        sel.selected = None;
    }
    tap_key(&mut app, KeyCode::KeyF);
    assert_eq!(
        app.world().resource::<CameraRig>().follow_ship,
        !initial_follow
    );

    // With tile selected: bare F toggles Camera Follow back.
    {
        let mut sel = app.world_mut().resource_mut::<SelectedTileState>();
        sel.hovered = None;
        sel.selected = Some(target);
    }
    tap_key(&mut app, KeyCode::KeyF);
    assert_eq!(
        app.world().resource::<CameraRig>().follow_ship,
        initial_follow
    );

    // Shift+F must NOT toggle Camera Follow (left or right Shift).
    tap_shift_key(&mut app, KeyCode::ShiftLeft, KeyCode::KeyF);
    assert_eq!(
        app.world().resource::<CameraRig>().follow_ship,
        initial_follow
    );
    tap_shift_key(&mut app, KeyCode::ShiftRight, KeyCode::KeyF);
    assert_eq!(
        app.world().resource::<CameraRig>().follow_ship,
        initial_follow
    );
}

#[cfg(feature = "dev-tools")]
#[test]
fn shift_f_toggles_fire_without_toggling_camera_follow() {
    let mut app = setup_sim_ui_app(true);

    let (ship_entity, corridor_pos) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("starter ship");
        let idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::Corridor)
            .expect("corridor tile");
        (
            e,
            GridPos(
                (idx % usize::from(g.width)) as u16,
                (idx / usize::from(g.width)) as u16,
            ),
        )
    };
    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: corridor_pos,
    });
    let initial_follow = app.world().resource::<CameraRig>().follow_ship;

    // ShiftLeft+F ignites fire without toggling Camera Follow.
    tap_shift_key(&mut app, KeyCode::ShiftLeft, KeyCode::KeyF);
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(corridor_pos.x(), corridor_pos.y())
            .unwrap()
            .fire_intensity
            > 0.0
    );
    assert_eq!(
        app.world().resource::<CameraRig>().follow_ship,
        initial_follow
    );

    // Bare F toggles Camera Follow without extinguishing fire.
    tap_key(&mut app, KeyCode::KeyF);
    assert_eq!(
        app.world().resource::<CameraRig>().follow_ship,
        !initial_follow
    );
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(corridor_pos.x(), corridor_pos.y())
            .unwrap()
            .fire_intensity
            > 0.0
    );

    // ShiftRight+F extinguishes fire without toggling Camera Follow.
    tap_shift_key(&mut app, KeyCode::ShiftRight, KeyCode::KeyF);
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(corridor_pos.x(), corridor_pos.y())
            .unwrap()
            .fire_intensity,
        0.0
    );
    assert_eq!(
        app.world().resource::<CameraRig>().follow_ship,
        !initial_follow
    );
}

#[test]
fn tile_inspector_hud_displays_deep_scar_telemetry_tags() {
    let mut app = setup_sim_ui_app(true);

    let (ship_entity, floor_pos, wall_pos) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("starter ship");
        let f_idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::Floor)
            .expect("floor tile");
        let w_idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::HullWall)
            .expect("wall tile");
        (
            e,
            GridPos(
                (f_idx % usize::from(g.width)) as u16,
                (f_idx / usize::from(g.width)) as u16,
            ),
            GridPos(
                (w_idx % usize::from(g.width)) as u16,
                (w_idx / usize::from(g.width)) as u16,
            ),
        )
    };

    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.get_mut(floor_pos.x(), floor_pos.y())
            .unwrap()
            .apply_deep_scar_increment(2);
        grid.get_mut(wall_pos.x(), wall_pos.y())
            .unwrap()
            .apply_deep_scar_increment(1);
    }

    // Select scarred Floor tile -> shows SCAR Lv.2 and all three penalty tags.
    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: floor_pos,
    });
    app.update();
    {
        let mut tel_q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorTelemetryText>>();
        let txt = &tel_q.single(app.world()).unwrap().0;
        assert!(txt.contains("SCAR Lv.2"));
        assert!(txt.contains("Integrity Cap"));
        assert!(txt.contains("Atmo Leak"));
        assert!(txt.contains("Conduit Unstable"));
    }

    // Select scarred HullWall tile -> shows SCAR Lv.1 and Integrity Cap only.
    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: wall_pos,
    });
    app.update();
    {
        let mut tel_q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorTelemetryText>>();
        let txt = &tel_q.single(app.world()).unwrap().0;
        assert!(txt.contains("SCAR Lv.1"));
        assert!(txt.contains("Integrity Cap"));
        assert!(!txt.contains("Atmo Leak"));
        assert!(!txt.contains("Conduit Unstable"));
    }
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_tools_deep_scar_buttons_increment_clear_and_clear_hazards_preserves_scars() {
    let mut app = setup_sim_ui_app(true);

    let (ship_entity, floor_pos) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("starter ship");
        let idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::Floor && t.conduit_intact)
            .expect("floor tile");
        (
            e,
            GridPos(
                (idx % usize::from(g.width)) as u16,
                (idx / usize::from(g.width)) as u16,
            ),
        )
    };

    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: floor_pos,
    });
    app.update();

    let btn_for = |app: &mut App, action: DevPaletteAction| {
        let mut q = app.world_mut().query::<(Entity, &DevActionButton)>();
        q.iter(app.world())
            .find_map(|(e, b)| (b.action == action).then_some(e))
            .expect("dev scar button present")
    };
    let label_for = |app: &mut App, action: DevPaletteAction| {
        let mut q = app.world_mut().query::<(&DevActionButtonText, &Text)>();
        q.iter(app.world())
            .find_map(|(m, t)| (m.action == action).then(|| t.0.clone()))
            .expect("dev button text present")
    };

    let inc_btn = btn_for(&mut app, DevPaletteAction::IncrementDeepScar);
    let clear_scar_btn = btn_for(&mut app, DevPaletteAction::ClearDeepScar);
    let clear_hazards_btn = btn_for(&mut app, DevPaletteAction::ClearHazards);

    // Clean initial state.
    assert!(label_for(&mut app, DevPaletteAction::IncrementDeepScar).contains("Lv.0 -> Lv.1"));
    assert!(label_for(&mut app, DevPaletteAction::ClearDeepScar).contains("[CLEAN]"));

    // Increment 0 -> 1 -> 2 -> 3 -> 3 (clamped) and verify integrity clamps to effective_max_integrity().
    for expected_lv in [1_u8, 2, 3, 3] {
        app.world_mut().trigger(Activate { entity: inc_btn });
        app.update();

        let grid = app.world().get::<ShipInteriorGrid>(ship_entity).unwrap();
        let tile = grid.get(floor_pos.x(), floor_pos.y()).unwrap();
        assert_eq!(tile.deep_scar_level, expected_lv);
        assert!(
            tile.integrity <= tile.effective_max_integrity() + 1e-4,
            "expected integrity {} <= effective_max_integrity {}",
            tile.integrity,
            tile.effective_max_integrity()
        );
    }
    assert!(label_for(&mut app, DevPaletteAction::IncrementDeepScar).contains("[MAX Lv.3]"));
    assert!(label_for(&mut app, DevPaletteAction::ClearDeepScar).contains("Lv.3 -> 0"));

    // Inject transient hazards + scar_stress and verify ClearTileHazards preserves deep_scar_level & stress.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        let tile = grid.get_mut(floor_pos.x(), floor_pos.y()).unwrap();
        tile.breach_severity = 1.0;
        tile.fire_intensity = 65.0;
        tile.conduit_intact = false;
        tile.scar_stress = 0.4;
    }
    app.world_mut().trigger(Activate {
        entity: clear_hazards_btn,
    });
    app.update();
    {
        let grid = app.world().get::<ShipInteriorGrid>(ship_entity).unwrap();
        let tile = grid.get(floor_pos.x(), floor_pos.y()).unwrap();
        assert_eq!(tile.breach_severity, 0.0);
        assert_eq!(tile.fire_intensity, 0.0);
        assert!(tile.conduit_intact);
        assert_eq!(tile.deep_scar_level, 3);
        assert!((tile.scar_stress - 0.4).abs() < 1e-6);
    }

    // Dedicated ClearDeepScar resets deep_scar_level = 0 and scar_stress = 0.0.
    app.world_mut().trigger(Activate {
        entity: clear_scar_btn,
    });
    app.update();
    {
        let grid = app.world().get::<ShipInteriorGrid>(ship_entity).unwrap();
        let tile = grid.get(floor_pos.x(), floor_pos.y()).unwrap();
        assert_eq!(tile.deep_scar_level, 0);
        assert_eq!(tile.scar_stress, 0.0);
    }
    assert!(label_for(&mut app, DevPaletteAction::ClearDeepScar).contains("[CLEAN]"));
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_tools_brand_mismatch_and_bus_adapter_ui_only_emits_commands_without_mutating() {
    let mut ui_only = App::new();
    ui_only.add_plugins((MinimalPlugins, UiPlugin));
    let dummy_ship = ui_only
        .world_mut()
        .spawn(ShipInteriorGrid {
            width: 3,
            height: 3,
            tiles: vec![make_sample_tile(TileKind::Floor, false); 9],
        })
        .id();
    ui_only.update();

    ui_only
        .world_mut()
        .resource_mut::<SelectedTileState>()
        .selected = Some(TileTarget {
        ship_entity: dummy_ship,
        pos: GridPos(1, 2),
    });

    let mismatch_btn = {
        let mut q = ui_only
            .world_mut()
            .query_filtered::<Entity, With<DevToggleMismatchButton>>();
        q.single(ui_only.world()).expect("mismatch button")
    };
    let adapter_btn = {
        let mut q = ui_only
            .world_mut()
            .query_filtered::<Entity, With<DevToggleBusAdapterButton>>();
        q.single(ui_only.world()).expect("bus adapter button")
    };

    ui_only.world_mut().trigger(Activate {
        entity: mismatch_btn,
    });
    ui_only.world_mut().trigger(Activate {
        entity: adapter_btn,
    });

    assert_eq!(
        read_all_messages::<DevToggleCrossBrandMismatchCommand>(ui_only.world()),
        vec![DevToggleCrossBrandMismatchCommand {
            ship_entity: Some(dummy_ship),
            preferred_tile: Some(GridPos(1, 2)),
        }]
    );
    assert_eq!(
        read_all_messages::<DevToggleBusAdapterCommand>(ui_only.world()),
        vec![DevToggleBusAdapterCommand {
            ship_entity: Some(dummy_ship),
            preferred_tile: Some(GridPos(1, 2)),
        }]
    );

    // No Submodule entities spawned in UiPlugin-only app.
    let mut sub_q = ui_only.world_mut().query::<&Submodule>();
    assert_eq!(sub_q.iter(ui_only.world()).count(), 0);
}

#[cfg(feature = "dev-tools")]
fn assert_all_submodule_ids_unique_and_linked(app: &mut App, ship_entity: Entity) {
    let (ship_pid, grid) = {
        let mut q = app
            .world_mut()
            .query::<(&PersistentId, &ShipInteriorGrid)>();
        let (pid, g) = q.get(app.world(), ship_entity).expect("active ship");
        (*pid, g.clone())
    };
    let mut seen_pids = std::collections::HashSet::new();
    let mut sub_q = app.world_mut().query::<(&PersistentId, &Submodule)>();
    for (pid, sub) in sub_q.iter(app.world()) {
        assert!(seen_pids.insert(*pid), "duplicate PersistentId {pid:?}");
        if sub.ship_id == ship_pid {
            let tile = grid
                .get(sub.grid_pos.x(), sub.grid_pos.y())
                .expect("submodule tile in bounds");
            assert_eq!(tile.submodule_id, Some(*pid));
        }
    }
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_tools_cross_brand_mismatch_and_bus_adapter_toggle_live_on_aegis_mule() {
    let mut app = setup_sim_ui_app(true);

    let (ship_entity, ship_pid, hull_id) = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PersistentId, &ShipHull)>();
        let (e, pid, hull) = q.single(app.world()).expect("starter ship");
        (e, *pid, hull.hull_id.clone())
    };
    assert_eq!(hull_id, "aegis_mule_mk1");

    let initial_sub_count = {
        let mut q = app.world_mut().query::<&Submodule>();
        q.iter(app.world()).count()
    };

    let mismatch_btn = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<DevToggleMismatchButton>>();
        q.single(app.world()).expect("mismatch button")
    };
    let adapter_btn = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<DevToggleBusAdapterButton>>();
        q.single(app.world()).expect("bus adapter button")
    };

    // 1. Toggle Cross-Brand Mismatch ON.
    app.world_mut().trigger(Activate {
        entity: mismatch_btn,
    });
    app.update();

    assert_all_submodule_ids_unique_and_linked(&mut app, ship_entity);

    let (mismatch_ent, mismatch_pid, mismatch_pos) = {
        let mut q = app
            .world_mut()
            .query_filtered::<(Entity, &PersistentId, &Submodule), With<DevTestMismatchSubmodule>>(
            );
        let (ent, pid, sub) = q.single(app.world()).expect("dev mismatch spawned");
        assert_eq!(sub.def_id, DEV_MISMATCH_SUBMODULE_ID);
        assert_eq!(sub.manufacturer_id, "helios_dynamics");
        assert_eq!(sub.ship_id, ship_pid);
        (ent, *pid, sub.grid_pos)
    };
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(mismatch_pos.x(), mismatch_pos.y())
            .unwrap()
            .power_connected
    );

    // Thermal multiplier is strictly 1.20x before BusAdapter mitigation.
    let mult_mismatch = {
        let mut q = app.world_mut().query::<&Submodule>();
        let world = app.world();
        let registry = world.resource::<DataRegistry>();
        let hull = world.get::<ShipHull>(ship_entity).unwrap();
        let grid = world.get::<ShipInteriorGrid>(ship_entity).unwrap();
        let all_subs: Vec<&Submodule> = q.iter(world).collect();
        let target = world.get::<Submodule>(mismatch_ent).unwrap();
        let def = registry.submodule(&target.def_id);
        submodule_thermal_multipliers(Some(hull), target, def, grid, &all_subs, Some(registry))
    };
    assert!((mult_mismatch.0 - 1.20).abs() < 1e-4);

    // Select mismatch tile and verify both inspector and dev-tools telemetry show "Mismatch 1.20x".
    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: mismatch_pos,
    });
    app.update();
    {
        let mut insp_q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorTelemetryText>>();
        assert!(
            insp_q
                .single(app.world())
                .unwrap()
                .0
                .contains("Mismatch 1.20x")
        );
        let mut dev_q = app
            .world_mut()
            .query_filtered::<&Text, With<DevToolsTelemetryText>>();
        assert!(
            dev_q
                .single(app.world())
                .unwrap()
                .0
                .contains("Mismatch 1.20x")
        );
        let mut btn_txt_q = app
            .world_mut()
            .query_filtered::<&Text, With<DevToggleMismatchButtonText>>();
        assert!(btn_txt_q.single(app.world()).unwrap().0.contains("Remove"));
    }

    // Measure live heat rise under 1.20x mismatch.
    app.world_mut().write_message(SetSimClock::SetPaused(false));
    for _ in 0..30 {
        app.update();
    }
    let heat_after_mismatch = app
        .world()
        .get::<Submodule>(mismatch_ent)
        .unwrap()
        .thermal
        .heat;
    assert!(heat_after_mismatch > 0.0);

    // 2. Toggle BusAdapter ON -> drops thermal multiplier from 1.20x to 1.00x and mitigates telemetry.
    app.world_mut()
        .get_mut::<Submodule>(mismatch_ent)
        .unwrap()
        .thermal = ThermalState::default();
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();
    app.world_mut().trigger(Activate {
        entity: adapter_btn,
    });
    app.update();

    assert_all_submodule_ids_unique_and_linked(&mut app, ship_entity);

    let (adapter_pid, adapter_pos) = {
        let mut q = app
            .world_mut()
            .query_filtered::<(&PersistentId, &Submodule), With<DevTestBusAdapterSubmodule>>();
        let (pid, sub) = q.single(app.world()).expect("dev bus adapter spawned");
        assert_eq!(sub.def_id, DEV_BUS_ADAPTER_SUBMODULE_ID);
        assert_eq!(sub.category, SubmoduleCategory::BusAdapter);
        assert_eq!(sub.ship_id, ship_pid);
        assert_ne!(sub.grid_pos, mismatch_pos);
        assert_ne!(*pid, mismatch_pid);
        (*pid, sub.grid_pos)
    };
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(adapter_pos.x(), adapter_pos.y())
            .unwrap()
            .power_connected
    );

    let mult_adapted = {
        let mut q = app.world_mut().query::<&Submodule>();
        let world = app.world();
        let registry = world.resource::<DataRegistry>();
        let hull = world.get::<ShipHull>(ship_entity).unwrap();
        let grid = world.get::<ShipInteriorGrid>(ship_entity).unwrap();
        let all_subs: Vec<&Submodule> = q.iter(world).collect();
        let target = world.get::<Submodule>(mismatch_ent).unwrap();
        let def = registry.submodule(&target.def_id);
        submodule_thermal_multipliers(Some(hull), target, def, grid, &all_subs, Some(registry))
    };
    assert!((mult_adapted.0 - 1.00).abs() < 1e-4);

    {
        let mut insp_q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorTelemetryText>>();
        assert!(
            insp_q
                .single(app.world())
                .unwrap()
                .0
                .contains("BusAdapter (Mitigated)")
        );
        let mut dev_q = app
            .world_mut()
            .query_filtered::<&Text, With<DevToolsTelemetryText>>();
        assert!(
            dev_q
                .single(app.world())
                .unwrap()
                .0
                .contains("BusAdapter (Mitigated)")
        );
        let mut btn_txt_q = app
            .world_mut()
            .query_filtered::<&Text, With<DevToggleBusAdapterButtonText>>();
        assert!(btn_txt_q.single(app.world()).unwrap().0.contains("Remove"));
    }

    // Measure live heat rise under BusAdapter mitigation (strictly lower than 1.20x!).
    app.world_mut().write_message(SetSimClock::SetPaused(false));
    for _ in 0..30 {
        app.update();
    }
    let heat_after_adapted = app
        .world()
        .get::<Submodule>(mismatch_ent)
        .unwrap()
        .thermal
        .heat;
    assert!(
        heat_after_adapted < heat_after_mismatch,
        "expected adapted heat {heat_after_adapted} < mismatch heat {heat_after_mismatch}"
    );
    app.world_mut().write_message(SetSimClock::SetPaused(true));

    // Selecting the BusAdapter tile shows "BusAdapter (Active)".
    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: adapter_pos,
    });
    app.update();
    {
        let mut insp_q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorTelemetryText>>();
        assert!(
            insp_q
                .single(app.world())
                .unwrap()
                .0
                .contains("BusAdapter (Active)")
        );
    }

    // 3. Toggle BusAdapter OFF -> despawned, tile link cleared, mismatch returns to 1.20x.
    app.world_mut().resource_mut::<SelectedTileState>().selected = Some(TileTarget {
        ship_entity,
        pos: mismatch_pos,
    });
    app.world_mut().trigger(Activate {
        entity: adapter_btn,
    });
    app.update();
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(adapter_pos.x(), adapter_pos.y())
            .unwrap()
            .submodule_id
            .is_none()
    );
    {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<DevTestBusAdapterSubmodule>>();
        assert_eq!(q.iter(app.world()).count(), 0);
        let mut insp_q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorTelemetryText>>();
        assert!(
            insp_q
                .single(app.world())
                .unwrap()
                .0
                .contains("Mismatch 1.20x")
        );
        let tile_refs = app
            .world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .tiles
            .iter()
            .filter(|t| t.submodule_id == Some(adapter_pid))
            .count();
        assert_eq!(tile_refs, 0);
    }

    // 4. Toggle Mismatch OFF -> despawned, tile link cleared, factory submodule count restored.
    app.world_mut().trigger(Activate {
        entity: mismatch_btn,
    });
    app.update();
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_entity)
            .unwrap()
            .get(mismatch_pos.x(), mismatch_pos.y())
            .unwrap()
            .submodule_id
            .is_none()
    );
    {
        let mut q = app.world_mut().query::<&Submodule>();
        assert_eq!(q.iter(app.world()).count(), initial_sub_count);
    }
    assert_all_submodule_ids_unique_and_linked(&mut app, ship_entity);
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_tools_bus_adapter_reuses_existing_adapter_and_mismatch_refuses_helios_hull() {
    let mut app = setup_sim_ui_app(true);

    // Switch to helios_gladius_mk1.
    app.world_mut().write_message(DevSwitchShipHullCommand {
        hull_id: "helios_gladius_mk1".to_string(),
    });
    app.update();
    app.update();

    let (ship_entity, ship_pid, free_pos) = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PersistentId, &ShipHull, &ShipInteriorGrid)>();
        let (e, pid, hull, grid) = q.single(app.world()).expect("gladius ship");
        assert_eq!(hull.hull_id, "helios_gladius_mk1");
        let pos = find_free_pressurized_floor_tile(grid, None).expect("free floor tile");
        (e, *pid, pos)
    };

    // Mismatch button clearly indicates non-Helios hull only and refuses spawning a non-mismatched module.
    let mismatch_btn = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<DevToggleMismatchButton>>();
        q.single(app.world()).expect("mismatch button")
    };
    {
        let mut txt_q = app
            .world_mut()
            .query_filtered::<&Text, With<DevToggleMismatchButtonText>>();
        assert!(
            txt_q
                .single(app.world())
                .unwrap()
                .0
                .contains("Non-Helios hull")
        );
    }
    app.world_mut().trigger(Activate {
        entity: mismatch_btn,
    });
    app.update();
    {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<DevTestMismatchSubmodule>>();
        assert_eq!(q.iter(app.world()).count(), 0);
    }

    // Install a pre-existing non-dev BusAdapter and verify the toggle flips `active` instead of duplicating.
    let adapter_pid = PersistentId(999_001);
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship_entity)
        .unwrap()
        .get_mut(free_pos.x(), free_pos.y())
        .unwrap()
        .submodule_id = Some(adapter_pid);
    let adapter_ent = app
        .world_mut()
        .spawn((
            adapter_pid,
            Submodule {
                def_id: DEV_BUS_ADAPTER_SUBMODULE_ID.to_string(),
                display_name: "Universal Conduit Bus Adapter".to_string(),
                manufacturer_id: "civilian_contractors".to_string(),
                category: SubmoduleCategory::BusAdapter,
                ship_id: ship_pid,
                grid_pos: free_pos,
                footprint: project_horizon::components::GridSize {
                    width: 1,
                    height: 1,
                },
                power_output_mw: 0.0,
                power_draw_mw: 1.0,
                gas_generation: std::collections::HashMap::new(),
                gas_scrubbing: std::collections::HashMap::new(),
                supports_automation: false,
                hardpoint_id: None,
                active: true,
                power_shed: false,
                health: 100.0,
                thermal: ThermalState::default(),
            },
        ))
        .id();
    app.update();

    let adapter_btn = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<DevToggleBusAdapterButton>>();
        q.single(app.world()).expect("bus adapter button")
    };
    {
        let mut txt_q = app
            .world_mut()
            .query_filtered::<&Text, With<DevToggleBusAdapterButtonText>>();
        assert!(
            txt_q
                .single(app.world())
                .unwrap()
                .0
                .contains("Deactivate [ACTIVE]")
        );
    }

    app.world_mut().trigger(Activate {
        entity: adapter_btn,
    });
    app.update();
    assert!(!app.world().get::<Submodule>(adapter_ent).unwrap().active);
    {
        let mut txt_q = app
            .world_mut()
            .query_filtered::<&Text, With<DevToggleBusAdapterButtonText>>();
        assert!(
            txt_q
                .single(app.world())
                .unwrap()
                .0
                .contains("Activate [OFF]")
        );
        let mut dev_q = app
            .world_mut()
            .query_filtered::<Entity, With<DevTestBusAdapterSubmodule>>();
        assert_eq!(dev_q.iter(app.world()).count(), 0);
    }

    app.world_mut().trigger(Activate {
        entity: adapter_btn,
    });
    app.update();
    assert!(app.world().get::<Submodule>(adapter_ent).unwrap().active);
}

#[cfg(feature = "dev-tools")]
#[test]
fn factory_hulls_remain_free_of_dev_mismatch_and_bus_adapter_loadouts() {
    let registry = DataRegistry::load_default().expect("starter catalog loads");
    let mule = registry.hull("aegis_mule_mk1").expect("aegis_mule_mk1");
    assert!(
        !mule
            .factory_loadout
            .iter()
            .any(|e| e.submodule_id == DEV_MISMATCH_SUBMODULE_ID
                || e.submodule_id == DEV_BUS_ADAPTER_SUBMODULE_ID)
    );
    let gladius = registry
        .hull("helios_gladius_mk1")
        .expect("helios_gladius_mk1");
    assert!(
        !gladius
            .factory_loadout
            .iter()
            .any(|e| e.submodule_id == DEV_BUS_ADAPTER_SUBMODULE_ID)
    );
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_mismatch_helpers_guard_malformed_grids_and_missing_registry() {
    let malformed = ShipInteriorGrid {
        width: u16::MAX,
        height: u16::MAX,
        tiles: vec![make_sample_tile(TileKind::Floor, false)],
    };
    assert_eq!(find_free_pressurized_floor_tile(&malformed, None), None);
    assert_eq!(
        find_free_pressurized_floor_tile(&malformed, Some(GridPos(0, 0))),
        None
    );

    let registry = DataRegistry::load_default().expect("starter catalog loads");
    let aegis_hull = ShipHull {
        hull_id: "aegis_mule_mk1".to_string(),
        display_name: "Mule".to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        hull_class: project_horizon::components::HullClass::LightCourier,
        base_hull_hp: 450.0,
        current_hull_hp: 450.0,
        mass_tons: 180.0,
        hardpoints: Vec::new(),
    };
    let helios_hull = ShipHull {
        hull_id: "helios_gladius_mk1".to_string(),
        display_name: "Gladius".to_string(),
        manufacturer_id: "helios_dynamics".to_string(),
        hull_class: project_horizon::components::HullClass::Gunship,
        base_hull_hp: 720.0,
        current_hull_hp: 720.0,
        mass_tons: 340.0,
        hardpoints: Vec::new(),
    };

    assert!(dev_mismatch_submodule_def(None, &aegis_hull).is_none());
    assert!(dev_mismatch_submodule_def(Some(&registry), &aegis_hull).is_some());
    assert!(dev_mismatch_submodule_def(Some(&registry), &helios_hull).is_none());
}
