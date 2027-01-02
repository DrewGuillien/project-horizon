use bevy::ecs::message::MessageCursor;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::input::touch::TouchPhase;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::ui::{FocusPolicy, ScrollPosition};
use bevy::ui_widgets::Activate;
use project_horizon::components::{
    DEFAULT_POWER_CATEGORY_ORDER, GridPos, GridSize, PersistentId, PowerPolicyPreset,
    PowerPriorityOverride, ShipInteriorGrid, ShipPowerPolicy, ShipTile, Submodule,
    SubmoduleCategory, TileKind,
};
use project_horizon::systems::{
    PowerBudgetSummary, SetPowerPolicy, SetSimClock, SimPlugin, SubmodulePowerState,
    ToggleSubmodulePower,
};
use project_horizon::ui::{
    CameraRig, ClearPowerOverridesButton, ClearPowerOverridesText, HudInputBlocker,
    PauseMenuScreen, PauseMenuState, PowerCategoriesContainer, PowerCategoryMoveButton,
    PowerPanelDrawer, PowerPanelRoot, PowerPanelState, PowerPanelToggleButton,
    PowerPresetBadgeText, PowerPresetButton, PowerSubmoduleBadge, PowerSubmoduleBadgeText,
    PowerSubmoduleBreakerButton, PowerSubmoduleBreakerText, PowerSubmoduleOverrideButton,
    PowerSubmoduleOverrideText, PowerSubmodulesContainer, PowerSubmodulesScrollBody,
    PowerTelemetryBadge, PowerTelemetryText, UiPlugin, compute_power_telemetry,
    format_submodule_mw, format_submodule_row_label, next_power_priority_override,
    power_preset_short_tag, power_priority_override_label, power_telemetry_header_spec,
    reorder_category, should_toggle_power_panel, submodule_power_badge_spec,
};
use std::collections::{HashMap, HashSet};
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

fn tap_key(app: &mut App, key: KeyCode) {
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(key);
    app.update();
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    input.release(key);
    input.clear();
}

fn build_grid(width: u16, height: u16, rows: &[&str]) -> ShipInteriorGrid {
    let mut tiles = Vec::with_capacity(usize::from(width) * usize::from(height));
    for row in rows {
        for ch in row.chars() {
            tiles.push(ShipTile::new(TileKind::from_layout_char(ch).unwrap()));
        }
    }
    ShipInteriorGrid {
        width,
        height,
        tiles,
    }
}

fn make_sub(
    ship_id: PersistentId,
    name: &str,
    category: SubmoduleCategory,
    x: u16,
    y: u16,
    output_mw: f32,
    draw_mw: f32,
) -> Submodule {
    Submodule {
        def_id: name.to_lowercase().replace(' ', "_"),
        display_name: name.to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        category,
        ship_id,
        grid_pos: GridPos(x, y),
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: output_mw,
        power_draw_mw: draw_mw,
        gas_generation: HashMap::new(),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: None,
        active: true,
        power_shed: false,
        health: 100.0,
        thermal: Default::default(),
    }
}

#[test]
fn pure_power_panel_badges_telemetry_and_helpers_are_colorblind_safe() {
    let all_states = [
        SubmodulePowerState::Powered,
        SubmodulePowerState::ManualOff,
        SubmodulePowerState::LoadShed,
        SubmodulePowerState::Disconnected,
        SubmodulePowerState::Destroyed,
    ];
    let expected_tags = ["ON", "OFF", "SHED", "NO CONDUIT", "DMG"];

    let mut icons = HashSet::new();
    let mut tags = HashSet::new();
    for (state, expected_tag) in all_states.into_iter().zip(expected_tags) {
        let spec = submodule_power_badge_spec(state);
        assert_eq!(spec.tag, expected_tag);
        assert!(icons.insert(spec.icon), "duplicate icon for {state:?}");
        assert!(tags.insert(spec.tag), "duplicate tag for {state:?}");
    }

    let surplus = power_telemetry_header_spec(&PowerBudgetSummary {
        total_supply_mw: 12.0,
        total_demand_mw: 6.0,
        total_allocated_mw: 6.0,
        island_count: 1,
        shed_submodules: vec![],
    });
    assert_eq!(surplus.state_label, "SURPLUS");
    assert!(surplus.summary_text.contains("SUP 12.0 / DEM 6.0 MW"));
    assert!(!surplus.summary_text.contains("SHED:"));

    let high_load = power_telemetry_header_spec(&PowerBudgetSummary {
        total_supply_mw: 10.0,
        total_demand_mw: 9.0,
        total_allocated_mw: 9.0,
        island_count: 1,
        shed_submodules: vec![],
    });
    assert_eq!(high_load.state_label, "HIGH LOAD");

    let deficit = power_telemetry_header_spec(&PowerBudgetSummary {
        total_supply_mw: 8.0,
        total_demand_mw: 11.0,
        total_allocated_mw: 8.0,
        island_count: 2,
        shed_submodules: vec![PersistentId(1), PersistentId(2)],
    });
    assert_eq!(deficit.state_label, "DEFICIT");
    assert!(deficit.summary_text.contains("SHED:2"));
    assert!(deficit.summary_text.contains("ISL:2"));

    let blackout = power_telemetry_header_spec(&PowerBudgetSummary {
        total_supply_mw: 0.0,
        total_demand_mw: 4.0,
        total_allocated_mw: 0.0,
        island_count: 0,
        shed_submodules: vec![],
    });
    assert_eq!(blackout.state_label, "BLACKOUT");

    let offline = power_telemetry_header_spec(&PowerBudgetSummary::default());
    assert_eq!(offline.state_label, "OFFLINE");

    // Override cycle: Auto -> Critical -> High -> Normal -> Low -> Auto.
    assert_eq!(
        next_power_priority_override(None),
        Some(PowerPriorityOverride::Critical)
    );
    assert_eq!(
        next_power_priority_override(Some(PowerPriorityOverride::Critical)),
        Some(PowerPriorityOverride::High)
    );
    assert_eq!(
        next_power_priority_override(Some(PowerPriorityOverride::High)),
        Some(PowerPriorityOverride::Normal)
    );
    assert_eq!(
        next_power_priority_override(Some(PowerPriorityOverride::Normal)),
        Some(PowerPriorityOverride::Low)
    );
    assert_eq!(
        next_power_priority_override(Some(PowerPriorityOverride::Low)),
        None
    );
    assert_eq!(power_priority_override_label(None), "AUTO");
    assert_eq!(
        power_priority_override_label(Some(PowerPriorityOverride::Critical)),
        "CRIT"
    );

    // Category reorder moves up/down, rejects boundaries and Reactor, keeps Reactor last.
    assert!(
        reorder_category(
            &DEFAULT_POWER_CATEGORY_ORDER,
            SubmoduleCategory::LifeSupport,
            -1
        )
        .is_none()
    );
    assert!(
        reorder_category(
            &DEFAULT_POWER_CATEGORY_ORDER,
            SubmoduleCategory::Reactor,
            -1
        )
        .is_none()
    );
    let moved = reorder_category(&DEFAULT_POWER_CATEGORY_ORDER, SubmoduleCategory::Shield, -1)
        .expect("shield moves up");
    assert_eq!(moved[2], SubmoduleCategory::Shield);
    assert_eq!(moved[3], SubmoduleCategory::Thruster);
    assert_eq!(moved.last(), Some(&SubmoduleCategory::Reactor));

    let ship_pid = PersistentId(1);
    let reactor = make_sub(
        ship_pid,
        "Reactor",
        SubmoduleCategory::Reactor,
        1,
        1,
        14.5,
        0.0,
    );
    let shield = make_sub(
        ship_pid,
        "Shield",
        SubmoduleCategory::Shield,
        2,
        1,
        0.0,
        3.2,
    );
    let cargo = make_sub(
        ship_pid,
        "Cargo",
        SubmoduleCategory::CargoBay,
        3,
        1,
        0.0,
        0.0,
    );
    assert_eq!(format_submodule_mw(&reactor), "+14.5 MW");
    assert_eq!(format_submodule_mw(&shield), "-3.2 MW");
    assert_eq!(format_submodule_mw(&cargo), "0.0 MW");
    assert_eq!(format_submodule_row_label(&reactor), "Reactor +14.5 MW");
    assert_eq!(
        power_preset_short_tag(PowerPolicyPreset::Custom),
        "[CUSTOM]"
    );

    // Hotkey guard: bare P toggles; Shift+P, Ctrl+P, and pause-menu open are ignored.
    let mut keys = ButtonInput::<KeyCode>::default();
    keys.press(KeyCode::KeyP);
    assert!(should_toggle_power_panel(&keys, false));
    assert!(!should_toggle_power_panel(&keys, true));

    keys.press(KeyCode::ShiftLeft);
    assert!(!should_toggle_power_panel(&keys, false));
    keys.release(KeyCode::ShiftLeft);

    keys.press(KeyCode::ControlLeft);
    assert!(!should_toggle_power_panel(&keys, false));
}

#[test]
fn power_panel_spawns_collapsed_blocks_input_and_respects_pause_menu() {
    let mut app = setup_paused_sim_ui_app();

    let (root_ent, focus, display) = {
        let world = app.world_mut();
        let mut q = world.query_filtered::<(Entity, &FocusPolicy), (With<PowerPanelRoot>, With<HudInputBlocker>)>();
        let (ent, focus) = {
            let (e, f) = q
                .single(world)
                .expect("PowerPanelRoot with HudInputBlocker");
            (e, *f)
        };
        let mut dq = world.query_filtered::<&Node, With<PowerPanelDrawer>>();
        let node = dq.single(world).expect("PowerPanelDrawer");
        (ent, focus, node.display)
    };
    assert_eq!(focus, FocusPolicy::Block);
    assert_eq!(
        display,
        Display::None,
        "panel must start collapsed at launch"
    );
    assert!(!app.world().resource::<PowerPanelState>().expanded);

    // Shift+P must NOT toggle the Power panel (reserved for dev-tools ToggleConduit).
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::ShiftLeft);
    tap_key(&mut app, KeyCode::KeyP);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .release(KeyCode::ShiftLeft);
    assert!(!app.world().resource::<PowerPanelState>().expanded);

    // Bare P opens the drawer.
    tap_key(&mut app, KeyCode::KeyP);
    assert!(app.world().resource::<PowerPanelState>().expanded);
    let drawer_display = app
        .world_mut()
        .query_filtered::<&Node, With<PowerPanelDrawer>>()
        .single(app.world())
        .unwrap()
        .display;
    assert_eq!(drawer_display, Display::Flex);

    // While ESC pause menu is open, bare P must be ignored.
    app.world_mut().resource_mut::<PauseMenuState>().screen = PauseMenuScreen::Main;
    tap_key(&mut app, KeyCode::KeyP);
    assert!(
        app.world().resource::<PowerPanelState>().expanded,
        "P must be ignored while pause menu is open"
    );

    // Closing pause menu restores toggle button responsiveness.
    app.world_mut().resource_mut::<PauseMenuState>().screen = PauseMenuScreen::Closed;
    let toggle_btn = app
        .world_mut()
        .query_filtered::<Entity, With<PowerPanelToggleButton>>()
        .single(app.world())
        .expect("toggle button");
    app.world_mut().trigger(Activate { entity: toggle_btn });
    app.update();
    assert!(!app.world().resource::<PowerPanelState>().expanded);

    // MouseWheel while hovering PowerPanelRoot must NOT zoom MainCamera.
    let initial_scale = app.world().resource::<CameraRig>().target_scale;
    app.world_mut().entity_mut(root_ent).insert(Hovered(true));
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Line,
        x: 0.0,
        y: 2.0,
        window: Entity::PLACEHOLDER,
        phase: TouchPhase::Moved,
    });
    app.update();
    let after_scale = app.world().resource::<CameraRig>().target_scale;
    assert_eq!(
        after_scale, initial_scale,
        "scroll wheel over PowerPanelRoot must not leak to camera zoom"
    );

    // Clearing Hovered restores normal camera wheel zoom.
    app.world_mut().entity_mut(root_ent).insert(Hovered(false));
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Line,
        x: 0.0,
        y: 2.0,
        window: Entity::PLACEHOLDER,
        phase: TouchPhase::Moved,
    });
    app.update();
    let restored_scale = app.world().resource::<CameraRig>().target_scale;
    assert_ne!(
        restored_scale, initial_scale,
        "camera wheel zoom must resume once pointer leaves PowerPanelRoot"
    );
}

#[test]
fn power_panel_displays_all_five_submodule_states_and_live_mw_telemetry() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 60.0,
    )));
    spawn_primary_window(&mut app);

    let ship_pid = PersistentId(77001);
    let mut grid = build_grid(8, 3, &["########", "#......#", "########"]);
    // Sever conduit at x=5 so tile (6,1) is disconnected from reactor at (1,1).
    grid.get_mut(5, 1).unwrap().conduit_intact = false;

    let ship_ent = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();

    // 5.0 MW reactor: feeds Shield (4.0 MW -> ON), Weapon (4.0 MW -> SHED),
    // Medbay (active=false -> OFF), CargoBay (at x=6 -> NO CONDUIT), LifeSupport (health=0 -> DMG).
    let pid_reactor = PersistentId(77010);
    let pid_on = PersistentId(77020);
    let pid_shed = PersistentId(77030);
    let pid_off = PersistentId(77040);
    let pid_disc = PersistentId(77050);
    let pid_dmg = PersistentId(77060);

    let mut sub_off = make_sub(
        ship_pid,
        "Medbay",
        SubmoduleCategory::Medbay,
        3,
        1,
        0.0,
        2.0,
    );
    sub_off.active = false;
    let mut sub_dmg = make_sub(
        ship_pid,
        "LifeSup",
        SubmoduleCategory::LifeSupport,
        4,
        1,
        0.0,
        2.0,
    );
    sub_dmg.health = 0.0;

    app.world_mut().spawn((
        pid_reactor,
        make_sub(
            ship_pid,
            "Reactor",
            SubmoduleCategory::Reactor,
            1,
            1,
            5.0,
            0.0,
        ),
    ));
    app.world_mut().spawn((
        pid_on,
        make_sub(
            ship_pid,
            "Shield",
            SubmoduleCategory::Shield,
            2,
            1,
            0.0,
            4.0,
        ),
    ));
    app.world_mut().spawn((
        pid_shed,
        make_sub(
            ship_pid,
            "Weapon",
            SubmoduleCategory::Weapon,
            2,
            1,
            0.0,
            4.0,
        ),
    ));
    app.world_mut().spawn((pid_off, sub_off));
    app.world_mut().spawn((
        pid_disc,
        make_sub(
            ship_pid,
            "Cargo",
            SubmoduleCategory::CargoBay,
            6,
            1,
            0.0,
            1.0,
        ),
    ));
    app.world_mut().spawn((pid_dmg, sub_dmg));

    // Verify pure compute_power_telemetry matches without mutating any tile or submodule.
    let before_conn: Vec<bool> = app
        .world()
        .get::<ShipInteriorGrid>(ship_ent)
        .unwrap()
        .tiles
        .iter()
        .map(|t| t.power_connected)
        .collect();
    let before_shed: HashMap<PersistentId, bool> = {
        let mut q = app.world_mut().query::<(&PersistentId, &Submodule)>();
        q.iter(app.world())
            .filter(|(_, s)| s.ship_id == ship_pid)
            .map(|(p, s)| (*p, s.power_shed))
            .collect()
    };
    {
        let mut q = app.world_mut().query::<(&PersistentId, &Submodule)>();
        let world = app.world();
        let grid_ref = world.get::<ShipInteriorGrid>(ship_ent).unwrap();
        let policy_ref = world.get::<ShipPowerPolicy>(ship_ent).unwrap();
        let subs: Vec<(PersistentId, &Submodule)> = q
            .iter(world)
            .filter(|(_, s)| s.ship_id == ship_pid)
            .map(|(p, s)| (*p, s))
            .collect();
        let summary = compute_power_telemetry(grid_ref, Some(ship_pid), policy_ref, &subs);
        assert_eq!(summary.total_supply_mw, 5.0);
        assert_eq!(summary.total_demand_mw, 8.0);
        assert_eq!(summary.shed_submodules, vec![pid_shed]);
    }
    let after_conn: Vec<bool> = app
        .world()
        .get::<ShipInteriorGrid>(ship_ent)
        .unwrap()
        .tiles
        .iter()
        .map(|t| t.power_connected)
        .collect();
    let after_shed: HashMap<PersistentId, bool> = {
        let mut q = app.world_mut().query::<(&PersistentId, &Submodule)>();
        q.iter(app.world())
            .filter(|(_, s)| s.ship_id == ship_pid)
            .map(|(p, s)| (*p, s.power_shed))
            .collect()
    };
    assert_eq!(before_conn, after_conn);
    assert_eq!(before_shed, after_shed);

    // Pause, open power panel, and advance enough updates for FixedUpdate power_flood_fill_system.
    app.world_mut().resource_mut::<PowerPanelState>().expanded = true;
    for _ in 0..8 {
        app.update();
    }

    let header_text = app
        .world_mut()
        .query_filtered::<&Text, With<PowerTelemetryText>>()
        .single(app.world())
        .expect("telemetry text")
        .0
        .clone();
    assert!(
        header_text.contains("DEFICIT")
            && header_text.contains("SUP 5.0 / DEM 8.0 MW")
            && header_text.contains("SHED:1"),
        "unexpected header text: {header_text}"
    );

    let mut badge_texts: HashMap<PersistentId, String> = HashMap::new();
    let mut bq = app.world_mut().query::<(&PowerSubmoduleBadgeText, &Text)>();
    for (marker, text) in bq.iter(app.world()) {
        badge_texts.insert(marker.submodule_id, text.0.clone());
    }

    assert_eq!(
        badge_texts.get(&pid_reactor).map(String::as_str),
        Some("[+] ON")
    );
    assert_eq!(badge_texts.get(&pid_on).map(String::as_str), Some("[+] ON"));
    assert_eq!(
        badge_texts.get(&pid_shed).map(String::as_str),
        Some("[!] SHED")
    );
    assert_eq!(
        badge_texts.get(&pid_off).map(String::as_str),
        Some("[-] OFF")
    );
    assert_eq!(
        badge_texts.get(&pid_disc).map(String::as_str),
        Some("[X] NO CONDUIT")
    );
    assert_eq!(
        badge_texts.get(&pid_dmg).map(String::as_str),
        Some("[#] DMG")
    );

    // Steady frame must NOT spuriously mark telemetry/submodule UI colors as Changed.
    app.update();
    app.update();
    let changed_header_bg = app
        .world_mut()
        .query_filtered::<(), (With<PowerTelemetryBadge>, Changed<BackgroundColor>)>()
        .iter(app.world())
        .count();
    let changed_sub_bg = app
        .world_mut()
        .query_filtered::<(), (With<PowerSubmoduleBadge>, Changed<BackgroundColor>)>()
        .iter(app.world())
        .count();
    assert_eq!(
        changed_header_bg, 0,
        "steady frame must not dirty header bg"
    );
    assert_eq!(
        changed_sub_bg, 0,
        "steady frame must not dirty submodule badge bg"
    );

    // Despawning the active ship resets telemetry to OFFLINE and clears dynamic rows.
    app.world_mut().despawn(ship_ent);
    app.update();
    let offline_text = app
        .world_mut()
        .query_filtered::<&Text, With<PowerTelemetryText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert!(offline_text.contains("OFFLINE"), "got: {offline_text}");
    let cat_empty = app
        .world_mut()
        .query::<&PowerCategoriesContainer>()
        .single(app.world())
        .unwrap()
        .populated_order
        .is_empty();
    let sub_empty = app
        .world_mut()
        .query::<&PowerSubmodulesContainer>()
        .single(app.world())
        .unwrap()
        .populated_pids
        .is_empty();
    assert!(
        cat_empty && sub_empty,
        "dynamic containers must clear on ship despawn"
    );
}

#[test]
fn power_panel_buttons_emit_decoupled_policy_and_breaker_commands() {
    let mut app = setup_paused_sim_ui_app();
    app.world_mut().resource_mut::<PowerPanelState>().expanded = true;
    app.update();

    let ship_entity = app
        .world_mut()
        .query_filtered::<Entity, (With<ShipInteriorGrid>, With<PersistentId>)>()
        .single(app.world())
        .expect("starter ship");
    let target_sub_pid = {
        let mut q = app.world_mut().query::<(&PersistentId, &Submodule)>();
        let mut ids: Vec<PersistentId> = q
            .iter(app.world())
            .filter(|(_, s)| s.category == SubmoduleCategory::Weapon)
            .map(|(p, _)| *p)
            .collect();
        ids.sort_by_key(|p| p.0);
        ids[0]
    };

    // 1. Click Combat preset button -> emits ApplyPreset(Combat).
    let combat_btn = {
        let mut q = app.world_mut().query::<(Entity, &PowerPresetButton)>();
        q.iter(app.world())
            .find(|(_, b)| b.preset == PowerPolicyPreset::Combat)
            .expect("Combat preset button")
            .0
    };
    app.world_mut().trigger(Activate { entity: combat_btn });
    app.update();

    let policy_msgs = read_all_messages::<SetPowerPolicy>(app.world());
    assert!(policy_msgs.contains(&SetPowerPolicy::ApplyPreset {
        ship_entity,
        preset: PowerPolicyPreset::Combat,
        clear_overrides: false,
    }));
    assert_eq!(
        app.world()
            .get::<ShipPowerPolicy>(ship_entity)
            .unwrap()
            .preset,
        PowerPolicyPreset::Combat
    );
    let preset_badge = app
        .world_mut()
        .query_filtered::<&Text, With<PowerPresetBadgeText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert_eq!(preset_badge, "[CMB]");

    // 2. Click category move button (move FireControl up above Shield) -> emits SetCategoryOrder.
    let move_btn = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PowerCategoryMoveButton)>();
        q.iter(app.world())
            .find(|(_, b)| b.category == SubmoduleCategory::FireControl && b.delta == -1)
            .expect("FireControl move up button")
            .0
    };
    app.world_mut().trigger(Activate { entity: move_btn });
    app.update();

    let policy_after_move = app.world().get::<ShipPowerPolicy>(ship_entity).unwrap();
    assert_eq!(policy_after_move.preset, PowerPolicyPreset::Custom);
    assert_eq!(
        policy_after_move.category_order[0],
        SubmoduleCategory::FireControl
    );
    let custom_badge = app
        .world_mut()
        .query_filtered::<&Text, With<PowerPresetBadgeText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert_eq!(custom_badge, "[CUSTOM]");

    // 3. Click submodule breaker button -> emits ToggleSubmodulePower::Toggle.
    let breaker_btn = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PowerSubmoduleBreakerButton)>();
        q.iter(app.world())
            .find(|(_, b)| b.submodule_id == target_sub_pid)
            .expect("target breaker button")
            .0
    };
    app.world_mut().trigger(Activate {
        entity: breaker_btn,
    });
    app.update();

    let toggle_msgs = read_all_messages::<ToggleSubmodulePower>(app.world());
    assert!(toggle_msgs.contains(&ToggleSubmodulePower::Toggle {
        submodule_id: target_sub_pid,
    }));
    let brk_text = {
        let mut q = app
            .world_mut()
            .query::<(&PowerSubmoduleBreakerText, &Text)>();
        q.iter(app.world())
            .find(|(m, _)| m.submodule_id == target_sub_pid)
            .expect("breaker text")
            .1
            .0
            .clone()
    };
    assert_eq!(brk_text, "OFF");

    // 4. Click submodule priority override button twice -> Critical, then High.
    let ov_btn = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PowerSubmoduleOverrideButton)>();
        q.iter(app.world())
            .find(|(_, b)| b.submodule_id == target_sub_pid)
            .expect("override button")
            .0
    };
    app.world_mut().trigger(Activate { entity: ov_btn });
    app.update();
    let policy_msgs = read_all_messages::<SetPowerPolicy>(app.world());
    assert!(policy_msgs.contains(&SetPowerPolicy::SetSubmoduleOverride {
        ship_entity,
        submodule_id: target_sub_pid,
        priority: Some(PowerPriorityOverride::Critical),
    }));
    let ov_text = {
        let mut q = app
            .world_mut()
            .query::<(&PowerSubmoduleOverrideText, &Text)>();
        q.iter(app.world())
            .find(|(m, _)| m.submodule_id == target_sub_pid)
            .expect("override text")
            .1
            .0
            .clone()
    };
    assert_eq!(ov_text, "CRIT");

    app.world_mut().trigger(Activate { entity: ov_btn });
    app.update();
    let ov_text = {
        let mut q = app
            .world_mut()
            .query::<(&PowerSubmoduleOverrideText, &Text)>();
        q.iter(app.world())
            .find(|(m, _)| m.submodule_id == target_sub_pid)
            .expect("override text")
            .1
            .0
            .clone()
    };
    assert_eq!(ov_text, "HIGH");

    // Clear Overrides button displays count and emits ClearOverrides.
    let clear_text = app
        .world_mut()
        .query_filtered::<&Text, With<ClearPowerOverridesText>>()
        .single(app.world())
        .unwrap()
        .0
        .clone();
    assert_eq!(clear_text, "Clear Overrides (1)");

    let clear_btn = app
        .world_mut()
        .query_filtered::<Entity, With<ClearPowerOverridesButton>>()
        .single(app.world())
        .expect("clear overrides button");
    app.world_mut().trigger(Activate { entity: clear_btn });
    app.update();
    let policy_msgs = read_all_messages::<SetPowerPolicy>(app.world());
    assert!(policy_msgs.contains(&SetPowerPolicy::ClearOverrides { ship_entity }));
    assert!(
        app.world()
            .get::<ShipPowerPolicy>(ship_entity)
            .unwrap()
            .submodule_overrides
            .is_empty()
    );

    // 5. Scrolling over PowerSubmodulesScrollBody updates ScrollPosition.y.
    let scroll_ent = app
        .world_mut()
        .query_filtered::<Entity, With<PowerSubmodulesScrollBody>>()
        .single(app.world())
        .expect("scroll body");
    app.world_mut().entity_mut(scroll_ent).insert(Hovered(true));
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Line,
        x: 0.0,
        y: -2.0,
        window: Entity::PLACEHOLDER,
        phase: TouchPhase::Moved,
    });
    app.update();
    let scroll_y = app.world().get::<ScrollPosition>(scroll_ent).unwrap().y;
    assert!(scroll_y > 0.0, "expected scroll_y > 0, got {scroll_y}");
}
