//! Headless `SimPlugin` tests for explicit 2D `ConduitNode`/`ConduitSegment` power routing (`ADR-013`).

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    ConduitNode, ConduitSegment, FireNode, GridPos, GridSize, PersistentId, PowerPolicyPreset,
    PowerPriorityOverride, Room, RoomKind, ShipDeckplan, ShipPowerPolicy, Submodule,
    SubmoduleCategory,
};
use project_horizon::resources::SimClock;
use project_horizon::systems::{
    DeckplanPowerState, PowerFloodFillStats, SetConduitSegmentIntact, SetPowerPolicy, SimPlugin,
    SubmodulePowerState, ToggleSubmodulePower, deckplan_submodule_power_state,
    recompute_deckplan_power_budget,
};
use std::collections::HashMap;

fn make_node(id: u64, pos: [f32; 2], submodule_id: Option<u64>) -> ConduitNode {
    ConduitNode {
        id: PersistentId(id),
        pos,
        room_id: None,
        submodule_id: submodule_id.map(PersistentId),
    }
}

fn make_seg(id: u64, node_a: u64, node_b: u64, intact: bool) -> ConduitSegment {
    ConduitSegment {
        id: PersistentId(id),
        node_a: PersistentId(node_a),
        node_b: PersistentId(node_b),
        intact,
    }
}

fn make_sub(
    ship_id: PersistentId,
    category: SubmoduleCategory,
    output_mw: f32,
    draw_mw: f32,
) -> Submodule {
    Submodule {
        def_id: format!("test_{category:?}").to_lowercase(),
        display_name: format!("Test {category:?}"),
        manufacturer_id: "aegis_vanguard".to_string(),
        category,
        ship_id,
        grid_pos: GridPos(0, 0),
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

fn setup_headless_sim_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin));
    let fixed_timestep = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_timestep));
    app.update();
    app
}

fn linear_deckplan() -> ShipDeckplan {
    // Reactor(100) -> N1 -> S10 -> N2 -> S11 -> N3 -> Shield(200)
    ShipDeckplan {
        conduit_nodes: vec![
            make_node(1, [-64.0, 0.0], Some(100)),
            make_node(2, [0.0, 0.0], None),
            make_node(3, [64.0, 0.0], Some(200)),
        ],
        conduit_segments: vec![make_seg(10, 1, 2, true), make_seg(11, 2, 3, true)],
        ..Default::default()
    }
}

#[test]
fn sole_path_sever_deenergizes_and_repair_restores_on_next_fixed_update() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(500);
    let ship = app
        .world_mut()
        .spawn((ship_pid, linear_deckplan(), ShipPowerPolicy::default()))
        .id();
    let reactor = app
        .world_mut()
        .spawn((
            PersistentId(100),
            make_sub(ship_pid, SubmoduleCategory::Reactor, 10.0, 0.0),
        ))
        .id();
    let shield = app
        .world_mut()
        .spawn((
            PersistentId(200),
            make_sub(ship_pid, SubmoduleCategory::Shield, 0.0, 4.0),
        ))
        .id();

    app.update();

    let state = app
        .world()
        .get::<DeckplanPowerState>(ship)
        .expect("DeckplanPowerState inserted");
    assert!(state.is_node_connected(PersistentId(1)));
    assert!(state.is_node_connected(PersistentId(2)));
    assert!(state.is_node_connected(PersistentId(3)));
    assert!(state.is_submodule_powered(PersistentId(100)));
    assert!(state.is_submodule_powered(PersistentId(200)));
    assert_eq!(
        state.submodule_power_state(
            PersistentId(200),
            app.world().get::<Submodule>(shield).expect("shield"),
        ),
        SubmodulePowerState::Powered
    );

    // Sever sole path segment 11 directly on ShipDeckplan.
    assert!(
        app.world_mut()
            .get_mut::<ShipDeckplan>(ship)
            .expect("deckplan")
            .sever_conduit_segment(PersistentId(11))
    );

    app.update();

    let state = app
        .world()
        .get::<DeckplanPowerState>(ship)
        .expect("DeckplanPowerState");
    assert!(state.is_node_connected(PersistentId(1)));
    assert!(state.is_node_connected(PersistentId(2)));
    assert!(!state.is_node_connected(PersistentId(3)));
    assert!(state.is_submodule_powered(PersistentId(100)));
    assert!(!state.is_submodule_connected(PersistentId(200)));
    assert!(!state.is_submodule_powered(PersistentId(200)));

    let shield_sub = app.world().get::<Submodule>(shield).expect("shield");
    assert!(shield_sub.active, "severing must not flip manual breaker");
    assert!(
        !shield_sub.power_shed,
        "disconnected submodule must not be flagged LoadShed"
    );
    assert_eq!(
        state.submodule_power_state(PersistentId(200), shield_sub),
        SubmodulePowerState::Disconnected
    );
    assert!(
        app.world()
            .get::<Submodule>(reactor)
            .expect("reactor")
            .active
    );

    // Repair segment 11 directly; next FixedUpdate tick restores downstream power.
    assert!(
        app.world_mut()
            .get_mut::<ShipDeckplan>(ship)
            .expect("deckplan")
            .repair_conduit_segment(PersistentId(11))
    );

    app.update();

    let state = app
        .world()
        .get::<DeckplanPowerState>(ship)
        .expect("DeckplanPowerState");
    assert!(state.is_node_connected(PersistentId(3)));
    assert!(state.is_submodule_powered(PersistentId(200)));
    assert_eq!(
        state.submodule_power_state(
            PersistentId(200),
            app.world().get::<Submodule>(shield).expect("shield"),
        ),
        SubmodulePowerState::Powered
    );
}

#[test]
fn redundant_parallel_path_keeps_downstream_powered_until_all_paths_severed() {
    let ship_pid = PersistentId(600);
    let mut deckplan = ShipDeckplan {
        conduit_nodes: vec![
            make_node(1, [-64.0, 0.0], Some(100)), // Reactor
            make_node(2, [0.0, 32.0], None),       // Upper branch junction
            make_node(3, [0.0, -32.0], None),      // Lower branch junction
            make_node(4, [64.0, 0.0], Some(200)),  // Shield
        ],
        // Diamond loop with cross-link forming cycles.
        conduit_segments: vec![
            make_seg(10, 1, 2, true),
            make_seg(11, 2, 4, true),
            make_seg(20, 1, 3, true),
            make_seg(21, 3, 4, true),
            make_seg(30, 2, 3, true),
        ],
        ..Default::default()
    };

    let mut reactor = make_sub(ship_pid, SubmoduleCategory::Reactor, 10.0, 0.0);
    let mut shield = make_sub(ship_pid, SubmoduleCategory::Shield, 0.0, 5.0);
    let policy = ShipPowerPolicy::default();

    // Sever upper feed (10) -> still energized via lower feed (20 -> 21 and 20 -> 30 -> 11).
    assert!(deckplan.sever_conduit_segment(PersistentId(10)));
    let mut subs = vec![
        (PersistentId(100), &mut reactor),
        (PersistentId(200), &mut shield),
    ];
    let state = recompute_deckplan_power_budget(&deckplan, Some(ship_pid), &policy, &mut subs);
    assert!(state.is_node_connected(PersistentId(4)));
    assert!(state.is_submodule_powered(PersistentId(200)));
    assert_eq!(state.summary.island_count, 1);

    // Sever lower feed (20) -> all paths from reactor severed; entire downstream loop goes dark.
    assert!(deckplan.sever_conduit_segment(PersistentId(20)));
    let state = recompute_deckplan_power_budget(&deckplan, Some(ship_pid), &policy, &mut subs);
    assert!(!state.is_node_connected(PersistentId(2)));
    assert!(!state.is_node_connected(PersistentId(3)));
    assert!(!state.is_node_connected(PersistentId(4)));
    assert!(!state.is_submodule_powered(PersistentId(200)));

    // Restore upper feed (10) -> downstream loop & cross-link re-energize cleanly.
    assert!(deckplan.repair_conduit_segment(PersistentId(10)));
    let state = recompute_deckplan_power_budget(&deckplan, Some(ship_pid), &policy, &mut subs);
    assert!(state.is_node_connected(PersistentId(2)));
    assert!(state.is_node_connected(PersistentId(3)));
    assert!(state.is_node_connected(PersistentId(4)));
    assert!(state.is_submodule_powered(PersistentId(200)));
}

#[test]
fn cyclic_loop_and_permuted_order_produce_identical_routing() {
    let ship_pid = PersistentId(610);
    let nodes_a = vec![
        make_node(1, [0.0, 0.0], Some(10)),
        make_node(2, [32.0, 0.0], Some(20)),
        make_node(3, [64.0, 0.0], Some(30)),
        make_node(4, [32.0, 32.0], None),
    ];
    let segs_a = vec![
        make_seg(100, 1, 2, true),
        make_seg(101, 2, 3, true),
        make_seg(102, 3, 4, true),
        make_seg(103, 4, 1, true),
        // Parallel duplicate edge with distinct PersistentId.
        make_seg(104, 1, 2, true),
    ];

    let mut nodes_b = nodes_a.clone();
    nodes_b.reverse();
    let mut segs_b = segs_a.clone();
    segs_b.reverse();

    let dp_a = ShipDeckplan {
        conduit_nodes: nodes_a,
        conduit_segments: segs_a,
        ..Default::default()
    };
    let dp_b = ShipDeckplan {
        conduit_nodes: nodes_b,
        conduit_segments: segs_b,
        ..Default::default()
    };

    let mut r_a = make_sub(ship_pid, SubmoduleCategory::Reactor, 5.0, 0.0);
    let mut s1_a = make_sub(ship_pid, SubmoduleCategory::LifeSupport, 0.0, 3.0);
    let mut s2_a = make_sub(ship_pid, SubmoduleCategory::LifeSupport, 0.0, 3.0);
    let mut subs_a = vec![
        (PersistentId(10), &mut r_a),
        (PersistentId(20), &mut s1_a),
        (PersistentId(30), &mut s2_a),
    ];

    let mut r_b = make_sub(ship_pid, SubmoduleCategory::Reactor, 5.0, 0.0);
    let mut s1_b = make_sub(ship_pid, SubmoduleCategory::LifeSupport, 0.0, 3.0);
    let mut s2_b = make_sub(ship_pid, SubmoduleCategory::LifeSupport, 0.0, 3.0);
    let mut subs_b = vec![
        (PersistentId(30), &mut s2_b),
        (PersistentId(20), &mut s1_b),
        (PersistentId(10), &mut r_b),
    ];

    let policy = ShipPowerPolicy::default();
    let state_a = recompute_deckplan_power_budget(&dp_a, Some(ship_pid), &policy, &mut subs_a);
    let state_b = recompute_deckplan_power_budget(&dp_b, Some(ship_pid), &policy, &mut subs_b);

    assert_eq!(state_a, state_b);
    // Tie-break by ascending PersistentId: 20 powered, 30 shed.
    assert!(state_a.is_submodule_powered(PersistentId(20)));
    assert!(!state_a.is_submodule_powered(PersistentId(30)));
    assert_eq!(state_a.summary.shed_submodules, vec![PersistentId(30)]);
}

#[test]
fn dangling_node_ids_empty_graph_and_duplicate_ids_never_panic() {
    let ship_pid = PersistentId(700);
    let policy = ShipPowerPolicy::default();

    // 1. Empty conduit graph clears stale power_shed flags.
    let empty = ShipDeckplan::default();
    let mut ls = make_sub(ship_pid, SubmoduleCategory::LifeSupport, 0.0, 4.0);
    ls.power_shed = true;
    let mut empty_subs = vec![(PersistentId(200), &mut ls)];
    let empty_state =
        recompute_deckplan_power_budget(&empty, Some(ship_pid), &policy, &mut empty_subs);
    assert_eq!(empty_state, DeckplanPowerState::default());
    assert!(!empty_subs[0].1.power_shed);

    // 2. Dangling segment endpoints, self-loops, dangling submodule_id, duplicate node/segment IDs.
    let malformed = ShipDeckplan {
        conduit_nodes: vec![
            make_node(1, [0.0, 0.0], Some(100)),
            make_node(1, [9.0, 9.0], Some(999)), // Duplicate node id (ignored)
            make_node(2, [32.0, 0.0], Some(888)), // Dangling submodule_id (still traverses!)
            make_node(3, [64.0, 0.0], Some(200)),
            make_node(4, [96.0, 0.0], Some(300)), // Belongs to another ship
        ],
        conduit_segments: vec![
            make_seg(10, 1, 9999, true), // Dangling node_b
            make_seg(11, 8888, 3, true), // Dangling node_a
            make_seg(12, 1, 1, true),    // Self-loop
            make_seg(13, 1, 2, true),
            make_seg(13, 2, 3, true), // Duplicate segment id
            make_seg(14, 3, 4, true),
        ],
        ..Default::default()
    };

    let mut reactor = make_sub(ship_pid, SubmoduleCategory::Reactor, 10.0, 0.0);
    let mut shield = make_sub(ship_pid, SubmoduleCategory::Shield, 0.0, 4.0);
    let mut foreign = make_sub(PersistentId(999), SubmoduleCategory::Weapon, 0.0, 4.0);
    let mut subs = vec![
        (PersistentId(100), &mut reactor),
        (PersistentId(200), &mut shield),
        (PersistentId(300), &mut foreign),
    ];

    let state = recompute_deckplan_power_budget(&malformed, Some(ship_pid), &policy, &mut subs);
    assert!(state.is_node_connected(PersistentId(1)));
    assert!(state.is_node_connected(PersistentId(2)));
    assert!(state.is_node_connected(PersistentId(3)));
    assert!(state.is_node_connected(PersistentId(4)));
    assert!(!state.is_submodule_connected(PersistentId(888)));
    assert!(!state.is_submodule_connected(PersistentId(300)));
    assert!(state.is_submodule_powered(PersistentId(100)));
    assert!(state.is_submodule_powered(PersistentId(200)));
    assert!(!state.is_submodule_powered(PersistentId(300)));

    // 3. None ship_pid returns empty state safely.
    assert_eq!(
        recompute_deckplan_power_budget(&malformed, None, &policy, &mut subs),
        DeckplanPowerState::default()
    );
}

#[test]
fn power_policy_priority_overrides_and_manual_breakers_preserved_while_paused() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(800);
    let deckplan = ShipDeckplan {
        conduit_nodes: vec![
            make_node(1, [-64.0, 0.0], Some(100)), // Reactor 10 MW
            make_node(2, [0.0, 0.0], Some(201)),   // LifeSupport 4 MW
            make_node(3, [64.0, 0.0], Some(202)),  // Shield 4 MW
            make_node(4, [128.0, 0.0], Some(203)), // Weapon 4 MW
        ],
        conduit_segments: vec![
            make_seg(10, 1, 2, true),
            make_seg(11, 2, 3, true),
            make_seg(12, 3, 4, true),
        ],
        ..Default::default()
    };

    let ship = app
        .world_mut()
        .spawn((ship_pid, deckplan, ShipPowerPolicy::default()))
        .id();
    app.world_mut().spawn((
        PersistentId(100),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 10.0, 0.0),
    ));
    let ls = app
        .world_mut()
        .spawn((
            PersistentId(201),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 0.0, 4.0),
        ))
        .id();
    let shield = app
        .world_mut()
        .spawn((
            PersistentId(202),
            make_sub(ship_pid, SubmoduleCategory::Shield, 0.0, 4.0),
        ))
        .id();
    let weapon = app
        .world_mut()
        .spawn((
            PersistentId(203),
            make_sub(ship_pid, SubmoduleCategory::Weapon, 0.0, 4.0),
        ))
        .id();

    app.update();

    // Balanced: LifeSupport + Shield funded, Weapon LoadShed.
    let state = app.world().get::<DeckplanPowerState>(ship).expect("state");
    assert!(state.is_submodule_powered(PersistentId(201)));
    assert!(state.is_submodule_powered(PersistentId(202)));
    assert!(!state.is_submodule_powered(PersistentId(203)));
    assert_eq!(state.summary.shed_submodules, vec![PersistentId(203)]);
    assert_eq!(
        deckplan_submodule_power_state(
            state,
            PersistentId(203),
            app.world().get::<Submodule>(weapon).expect("weapon"),
        ),
        SubmodulePowerState::LoadShed
    );

    // Pause simulation clock; commands must still apply immediately on Update.
    app.world_mut().resource_mut::<SimClock>().paused = true;

    app.world_mut().write_message(SetPowerPolicy::ApplyPreset {
        ship_entity: ship,
        preset: PowerPolicyPreset::Combat,
        clear_overrides: true,
    });
    app.update();

    let state = app.world().get::<DeckplanPowerState>(ship).expect("state");
    assert!(!state.is_submodule_powered(PersistentId(201)));
    assert!(state.is_submodule_powered(PersistentId(202)));
    assert!(state.is_submodule_powered(PersistentId(203)));
    assert_eq!(
        state.submodule_power_state(
            PersistentId(201),
            app.world().get::<Submodule>(ls).expect("ls"),
        ),
        SubmodulePowerState::LoadShed
    );

    // Critical override pulls LifeSupport back above Weapon.
    app.world_mut()
        .write_message(SetPowerPolicy::SetSubmoduleOverride {
            ship_entity: ship,
            submodule_id: PersistentId(201),
            priority: Some(PowerPriorityOverride::Critical),
        });
    app.update();

    let state = app.world().get::<DeckplanPowerState>(ship).expect("state");
    assert!(state.is_submodule_powered(PersistentId(201)));
    assert!(state.is_submodule_powered(PersistentId(202)));
    assert!(!state.is_submodule_powered(PersistentId(203)));

    // Manual breaker off on Shield frees 4 MW so Weapon powers back up while Shield stays connected.
    app.world_mut()
        .write_message(ToggleSubmodulePower::SetActive {
            submodule_id: PersistentId(202),
            active: false,
        });
    app.update();

    let state = app.world().get::<DeckplanPowerState>(ship).expect("state");
    assert!(state.is_submodule_powered(PersistentId(201)));
    assert!(state.is_submodule_connected(PersistentId(202)));
    assert!(!state.is_submodule_powered(PersistentId(202)));
    assert!(state.is_submodule_powered(PersistentId(203)));
    assert_eq!(
        state.submodule_power_state(
            PersistentId(202),
            app.world().get::<Submodule>(shield).expect("shield"),
        ),
        SubmodulePowerState::ManualOff
    );
    assert!(
        !app.world()
            .get::<Submodule>(shield)
            .expect("shield")
            .power_shed
    );
}

#[test]
fn split_bus_reactor_and_bridge_merge_split_islands_correctly() {
    let ship_pid = PersistentId(850);
    let policy = ShipPowerPolicy::default();

    // One reactor linked to two nodes (1, 2) serving two disconnected branches.
    let mut deckplan = ShipDeckplan {
        conduit_nodes: vec![
            make_node(1, [0.0, 16.0], Some(100)),
            make_node(2, [0.0, -16.0], Some(100)),
            make_node(3, [64.0, 16.0], Some(201)),
            make_node(4, [64.0, -16.0], Some(202)),
        ],
        conduit_segments: vec![
            make_seg(10, 1, 3, true),
            make_seg(11, 2, 4, true),
            make_seg(12, 3, 4, false), // Bridge starts severed
        ],
        ..Default::default()
    };

    let mut reactor = make_sub(ship_pid, SubmoduleCategory::Reactor, 10.0, 0.0);
    let mut ls = make_sub(ship_pid, SubmoduleCategory::LifeSupport, 0.0, 6.0);
    let mut shield = make_sub(ship_pid, SubmoduleCategory::Shield, 0.0, 4.0);
    let mut subs = vec![
        (PersistentId(100), &mut reactor),
        (PersistentId(201), &mut ls),
        (PersistentId(202), &mut shield),
    ];

    // Split bus: 10 MW / 2 = 5 MW per island -> 6 MW LifeSupport shed, 4 MW Shield powered.
    let state = recompute_deckplan_power_budget(&deckplan, Some(ship_pid), &policy, &mut subs);
    assert_eq!(state.summary.island_count, 2);
    assert!(!state.is_submodule_powered(PersistentId(201)));
    assert!(state.is_submodule_powered(PersistentId(202)));
    assert_eq!(state.summary.shed_submodules, vec![PersistentId(201)]);

    // Repair bridge (12) -> single 10 MW island powers both 6 MW + 4 MW = 10 MW!
    assert!(deckplan.repair_conduit_segment(PersistentId(12)));
    let state = recompute_deckplan_power_budget(&deckplan, Some(ship_pid), &policy, &mut subs);
    assert_eq!(state.summary.island_count, 1);
    assert!(state.is_submodule_powered(PersistentId(201)));
    assert!(state.is_submodule_powered(PersistentId(202)));
    assert!(state.summary.shed_submodules.is_empty());
}

#[test]
fn dead_or_manual_off_reactor_and_non_finite_values_are_safe() {
    let ship_pid = PersistentId(860);
    let policy = ShipPowerPolicy::default();
    let deckplan = linear_deckplan();

    // Dead reactor seeds zero islands.
    let mut dead_reactor = make_sub(ship_pid, SubmoduleCategory::Reactor, 10.0, 0.0);
    dead_reactor.health = 0.0;
    let mut shield = make_sub(ship_pid, SubmoduleCategory::Shield, 0.0, 4.0);
    let mut subs = vec![
        (PersistentId(100), &mut dead_reactor),
        (PersistentId(200), &mut shield),
    ];
    let state = recompute_deckplan_power_budget(&deckplan, Some(ship_pid), &policy, &mut subs);
    assert_eq!(state.summary.island_count, 0);
    assert!(!state.is_submodule_connected(PersistentId(200)));
    assert_eq!(
        state.submodule_power_state(PersistentId(100), subs[0].1),
        SubmodulePowerState::Destroyed
    );

    // Manual-off reactor seeds zero islands.
    subs[0].1.health = 100.0;
    subs[0].1.active = false;
    let state = recompute_deckplan_power_budget(&deckplan, Some(ship_pid), &policy, &mut subs);
    assert_eq!(state.summary.island_count, 0);
    assert_eq!(
        state.submodule_power_state(PersistentId(100), subs[0].1),
        SubmodulePowerState::ManualOff
    );

    // NaN / negative / inf MW values sanitize to 0.0 without panicking.
    subs[0].1.active = true;
    subs[0].1.power_output_mw = f32::NAN;
    subs[1].1.power_draw_mw = f32::INFINITY;
    let state = recompute_deckplan_power_budget(&deckplan, Some(ship_pid), &policy, &mut subs);
    assert!(state.summary.total_supply_mw.is_finite());
    assert!(state.summary.total_demand_mw.is_finite());
    assert_eq!(state.summary.total_supply_mw, 0.0);
    assert_eq!(state.summary.total_demand_mw, 0.0);
    assert!(state.is_submodule_powered(PersistentId(200)));
}

#[test]
fn set_conduit_command_works_paused_skips_noops_and_unrelated_room_updates_skip_recompute() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(900);
    let mut deckplan = linear_deckplan();
    deckplan.rooms.push(Room {
        id: PersistentId(1),
        name: "Engineering".to_string(),
        kind: RoomKind::Bay,
        polygon: vec![
            [-100.0, -50.0],
            [100.0, -50.0],
            [100.0, 50.0],
            [-100.0, 50.0],
        ],
        gases: HashMap::new(),
        temperature_c: 20.0,
    });

    let ship = app
        .world_mut()
        .spawn((ship_pid, deckplan, ShipPowerPolicy::default()))
        .id();
    app.world_mut().spawn((
        PersistentId(100),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 10.0, 0.0),
    ));
    let shield = app
        .world_mut()
        .spawn((
            PersistentId(200),
            make_sub(ship_pid, SubmoduleCategory::Shield, 0.0, 4.0),
        ))
        .id();

    app.update();
    let baseline_recomputes = app
        .world()
        .resource::<PowerFloodFillStats>()
        .recompute_count;

    // Unrelated room gas / fire edits must NOT trigger a conduit BFS recompute.
    {
        let mut dp = app
            .world_mut()
            .get_mut::<ShipDeckplan>(ship)
            .expect("deckplan");
        dp.rooms[0].set_gas_pct("oxygen", 82.0);
        dp.fire_nodes.push(FireNode {
            id: PersistentId(77),
            pos: [0.0, 0.0],
            radius: 10.0,
            intensity: 40.0,
            room_id: PersistentId(1),
        });
    }
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert_eq!(stats.recompute_count, baseline_recomputes);
    assert!(stats.skipped_count >= 1);

    // Pause clock and sever via command message.
    app.world_mut().resource_mut::<SimClock>().paused = true;
    app.world_mut()
        .write_message(SetConduitSegmentIntact::Sever {
            ship_entity: ship,
            segment_id: PersistentId(10),
        });
    app.update();

    let state = app.world().get::<DeckplanPowerState>(ship).expect("state");
    assert!(!state.is_submodule_powered(PersistentId(200)));
    assert!(app.world().get::<Submodule>(shield).expect("shield").active);

    // Next FixedUpdate syncs deckplan_power_flood_fill_system's cache with the Update sever.
    app.update();
    let after_sever_recomputes = app
        .world()
        .resource::<PowerFloodFillStats>()
        .recompute_count;
    app.world_mut().clear_trackers();

    // Redundant sever and nonexistent segment must not mark ShipDeckplan changed or recompute.
    app.world_mut()
        .write_message(SetConduitSegmentIntact::Sever {
            ship_entity: ship,
            segment_id: PersistentId(10),
        });
    app.world_mut()
        .write_message(SetConduitSegmentIntact::Repair {
            ship_entity: ship,
            segment_id: PersistentId(9999),
        });
    app.update();
    assert_eq!(
        app.world()
            .resource::<PowerFloodFillStats>()
            .recompute_count,
        after_sever_recomputes
    );
    assert!(
        !app.world()
            .entity(ship)
            .get_ref::<ShipDeckplan>()
            .expect("deckplan ref")
            .is_changed(),
        "no-op conduit commands must not spuriously mark ShipDeckplan changed"
    );
    assert!(
        !app.world()
            .entity(ship)
            .get_ref::<DeckplanPowerState>()
            .expect("state ref")
            .is_changed(),
        "steady-state tick must not spuriously mark DeckplanPowerState changed"
    );
    assert!(
        !app.world()
            .entity(shield)
            .get_ref::<Submodule>()
            .expect("shield ref")
            .is_changed(),
        "steady-state tick must not spuriously mark Submodule changed"
    );

    // Repair via command restores power immediately while paused.
    app.world_mut()
        .write_message(SetConduitSegmentIntact::Repair {
            ship_entity: ship,
            segment_id: PersistentId(10),
        });
    app.update();
    let state = app.world().get::<DeckplanPowerState>(ship).expect("state");
    assert!(state.is_submodule_powered(PersistentId(200)));
}

#[test]
fn deterministic_across_1x_4x_16x_sim_clock_speeds() {
    let run_scenario = |speed: u8| -> Vec<DeckplanPowerState> {
        let mut app = setup_headless_sim_app();
        app.world_mut().resource_mut::<SimClock>().speed_multiplier = speed;
        let ship_pid = PersistentId(950);
        let ship = app
            .world_mut()
            .spawn((ship_pid, linear_deckplan(), ShipPowerPolicy::default()))
            .id();
        app.world_mut().spawn((
            PersistentId(100),
            make_sub(ship_pid, SubmoduleCategory::Reactor, 10.0, 0.0),
        ));
        app.world_mut().spawn((
            PersistentId(200),
            make_sub(ship_pid, SubmoduleCategory::Shield, 0.0, 4.0),
        ));

        app.update();
        let s_initial = app
            .world()
            .get::<DeckplanPowerState>(ship)
            .expect("initial state")
            .clone();

        app.world_mut()
            .get_mut::<ShipDeckplan>(ship)
            .expect("deckplan")
            .sever_conduit_segment(PersistentId(11));
        app.update();
        let s_severed = app
            .world()
            .get::<DeckplanPowerState>(ship)
            .expect("severed state")
            .clone();

        app.world_mut()
            .get_mut::<ShipDeckplan>(ship)
            .expect("deckplan")
            .repair_conduit_segment(PersistentId(11));
        app.update();
        let s_repaired = app
            .world()
            .get::<DeckplanPowerState>(ship)
            .expect("repaired state")
            .clone();

        vec![s_initial, s_severed, s_repaired]
    };

    let r1 = run_scenario(1);
    let r4 = run_scenario(4);
    let r16 = run_scenario(16);

    assert_eq!(r1, r4);
    assert_eq!(r4, r16);
    assert!(r1[0].is_submodule_powered(PersistentId(200)));
    assert!(!r1[1].is_submodule_powered(PersistentId(200)));
    assert!(r1[2].is_submodule_powered(PersistentId(200)));
}
