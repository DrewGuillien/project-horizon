//! Headless `SimPlugin` tests for `ShipPowerPolicy` two-tier MW load-shedding and breaker commands.

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    BezierFlightPlan, GridPos, GridSize, HardpointMount, HardpointSlotType, PersistentId,
    PowerPolicyPreset, PowerPriorityOverride, ShieldArcs, ShipHull, ShipInteriorGrid,
    ShipPowerPolicy, ShipTile, SpaceTransform, SpaceVelocity, Submodule, SubmoduleCategory,
    TileKind, WeaponFiringMode, WeaponHardpointState, WeaponStatusFlags,
};
use project_horizon::resources::{DataRegistry, PersistentIdGenerator, SimClock};
use project_horizon::systems::{
    PowerFloodFillStats, SetPowerPolicy, SimPlugin, SpaceFlightConfig, SubmodulePowerState,
    ToggleSubmodulePower, compute_ship_thrust_authority, recompute_ship_power_budget, spawn_ship,
    submodule_power_state, sync_ship_shield_arcs,
};
use std::collections::HashMap;

fn make_tile(kind: TileKind, oxygen_pct: f32) -> ShipTile {
    let mut tile = ShipTile::new(kind);
    if oxygen_pct > 0.0 && kind.is_pressurized() {
        tile.set_gas_pct("oxygen", oxygen_pct);
    }
    tile
}

fn build_grid(width: u16, height: u16, rows: &[&str]) -> ShipInteriorGrid {
    assert_eq!(rows.len(), usize::from(height));
    let mut tiles = Vec::with_capacity(usize::from(width) * usize::from(height));
    for row in rows {
        assert_eq!(row.chars().count(), usize::from(width));
        for ch in row.chars() {
            let kind = TileKind::from_layout_char(ch).expect("valid layout char");
            tiles.push(make_tile(kind, 0.0));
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
    category: SubmoduleCategory,
    x: u16,
    y: u16,
    output_mw: f32,
    draw_mw: f32,
) -> Submodule {
    let mut gas_generation = HashMap::new();
    if category == SubmoduleCategory::LifeSupport {
        gas_generation.insert("oxygen".to_string(), 12.0);
    }
    Submodule {
        def_id: format!("test_{category:?}").to_lowercase(),
        display_name: format!("Test {category:?}"),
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
        gas_generation,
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

fn step_ticks(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.update();
    }
}

fn total_o2(grid: &ShipInteriorGrid) -> f32 {
    grid.tiles.iter().map(|t| t.gas_pct("oxygen")).sum()
}

#[test]
fn power_budget_sheds_lowest_priority_and_tie_breaks_by_persistent_id_without_mutating_active() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(9001);
    let grid = build_grid(8, 3, &["########", "#......#", "########"]);
    let ship = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();

    // 6.0 MW reactor feeds two identical LifeSupport scrubbers (3.5 MW each) -> 7.0 MW demand.
    let reactor = app
        .world_mut()
        .spawn((
            PersistentId(9010),
            make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 6.0, 0.0),
        ))
        .id();
    let ls_low_pid = app
        .world_mut()
        .spawn((
            PersistentId(9020),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 2, 1, 0.0, 3.5),
        ))
        .id();
    let ls_high_pid = app
        .world_mut()
        .spawn((
            PersistentId(9021),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 5, 1, 0.0, 3.5),
        ))
        .id();

    step_ticks(&mut app, 64);

    let sub_low = app.world().get::<Submodule>(ls_low_pid).expect("ls_low");
    let sub_high = app.world().get::<Submodule>(ls_high_pid).expect("ls_high");
    let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");

    assert!(!sub_low.power_shed, "lower PersistentId must stay powered");
    assert!(sub_low.active);
    assert!(sub_high.power_shed, "higher PersistentId must be load-shed");
    assert!(
        sub_high.active,
        "load-shedding must never mutate manual breaker Submodule.active"
    );
    assert!(
        g.get(5, 1).expect("ls_high tile").power_connected,
        "load-shed tile remains conduit-connected"
    );
    assert_eq!(
        submodule_power_state(g, sub_low),
        SubmodulePowerState::Powered
    );
    assert_eq!(
        submodule_power_state(g, sub_high),
        SubmodulePowerState::LoadShed
    );

    // Only 1 scrubber generates O2 (~12.0 over 1.0s, not ~24.0).
    let o2_after_1s = total_o2(g);
    assert!(
        (o2_after_1s - 12.0).abs() < 0.15,
        "expected ~12.0 O2 from 1 powered scrubber, got {o2_after_1s}"
    );

    // Increase supply to 7.0 MW (exact boundary match): both scrubbers restore cleanly.
    app.world_mut()
        .get_mut::<Submodule>(reactor)
        .expect("reactor")
        .power_output_mw = 7.0;
    step_ticks(&mut app, 64);

    let sub_high = app.world().get::<Submodule>(ls_high_pid).expect("ls_high");
    assert!(
        !sub_high.power_shed,
        "exact MW supply match must restore previously shed submodule"
    );
    let o2_after_2s = total_o2(app.world().get::<ShipInteriorGrid>(ship).expect("grid"));
    assert!(
        (o2_after_2s - 36.0).abs() < 0.25,
        "expected ~36.0 O2 after both scrubbers run for 1s, got {o2_after_2s}"
    );
}

#[test]
fn manual_breaker_toggle_frees_mw_and_restores_shed_module_even_while_paused() {
    let mut app = setup_headless_sim_app();
    app.world_mut().resource_mut::<SimClock>().paused = true;

    let ship_pid = PersistentId(9101);
    let grid = build_grid(7, 3, &["#######", "#.....#", "#######"]);
    let ship = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();

    app.world_mut().spawn((
        PersistentId(9110),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
    ));
    let ls1 = app
        .world_mut()
        .spawn((
            PersistentId(9120),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 2, 1, 0.0, 3.5),
        ))
        .id();
    let ls2 = app
        .world_mut()
        .spawn((
            PersistentId(9121),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 3, 1, 0.0, 3.5),
        ))
        .id();
    let weapon = app
        .world_mut()
        .spawn((
            PersistentId(9130),
            make_sub(ship_pid, SubmoduleCategory::Weapon, 4, 1, 0.0, 4.5),
        ))
        .id();

    // First tick settles initial deficit while paused.
    step_ticks(&mut app, 1);
    assert!(app.world().get::<Submodule>(weapon).expect("w").power_shed);
    assert!(app.world().get::<Submodule>(weapon).expect("w").active);

    // Toggle redundant second LifeSupport breaker off -> frees 3.5 MW -> Weapon restores immediately.
    app.world_mut().write_message(ToggleSubmodulePower::Toggle {
        submodule_id: PersistentId(9121),
    });
    app.update();

    let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
    let s_ls1 = app.world().get::<Submodule>(ls1).expect("ls1");
    let s_ls2 = app.world().get::<Submodule>(ls2).expect("ls2");
    let s_w = app.world().get::<Submodule>(weapon).expect("w");

    assert_eq!(
        submodule_power_state(g, s_ls1),
        SubmodulePowerState::Powered
    );
    assert!(!s_ls2.active);
    assert!(!s_ls2.power_shed);
    assert_eq!(
        submodule_power_state(g, s_ls2),
        SubmodulePowerState::ManualOff
    );
    assert!(!s_w.power_shed);
    assert_eq!(submodule_power_state(g, s_w), SubmodulePowerState::Powered);

    // Re-enable redundant scrubber via SetActive(true) -> Weapon sheds again.
    app.world_mut()
        .write_message(ToggleSubmodulePower::SetActive {
            submodule_id: PersistentId(9121),
            active: true,
        });
    app.update();

    assert!(app.world().get::<Submodule>(ls2).expect("ls2").active);
    assert!(!app.world().get::<Submodule>(ls2).expect("ls2").power_shed);
    assert!(app.world().get::<Submodule>(weapon).expect("w").power_shed);
}

#[test]
fn macro_preset_shift_and_per_submodule_override_divert_mw_immediately_while_paused() {
    let mut app = setup_headless_sim_app();
    app.world_mut().resource_mut::<SimClock>().paused = true;

    let ship_pid = PersistentId(9201);
    let grid = build_grid(8, 3, &["########", "#......#", "########"]);
    let ship = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();

    app.world_mut().spawn((
        PersistentId(9210),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
    ));
    let ls1 = app
        .world_mut()
        .spawn((
            PersistentId(9220),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 2, 1, 0.0, 3.5),
        ))
        .id();
    let ls2 = app
        .world_mut()
        .spawn((
            PersistentId(9221),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 3, 1, 0.0, 3.5),
        ))
        .id();
    let shield = app
        .world_mut()
        .spawn((
            PersistentId(9230),
            make_sub(ship_pid, SubmoduleCategory::Shield, 4, 1, 0.0, 4.5),
        ))
        .id();
    let weapon = app
        .world_mut()
        .spawn((
            PersistentId(9240),
            make_sub(ship_pid, SubmoduleCategory::Weapon, 5, 1, 0.0, 3.0),
        ))
        .id();

    step_ticks(&mut app, 1);
    // Balanced (10.0 MW): LS1 (3.5) + LS2 (3.5) = 7.0; Shield (4.5) shed; Weapon (3.0) fits!
    assert!(!app.world().get::<Submodule>(ls1).expect("ls1").power_shed);
    assert!(!app.world().get::<Submodule>(ls2).expect("ls2").power_shed);
    assert!(app.world().get::<Submodule>(shield).expect("sh").power_shed);
    assert!(!app.world().get::<Submodule>(weapon).expect("w").power_shed);

    // Shift to Combat preset: Shield (4.5) + Weapon (3.0) = 7.5; both LS (3.5 each) shed.
    app.world_mut().write_message(SetPowerPolicy::ApplyPreset {
        ship_entity: ship,
        preset: PowerPolicyPreset::Combat,
        clear_overrides: false,
    });
    app.update();
    assert!(!app.world().get::<Submodule>(shield).expect("sh").power_shed);
    assert!(!app.world().get::<Submodule>(weapon).expect("w").power_shed);
    assert!(app.world().get::<Submodule>(ls1).expect("ls1").power_shed);
    assert!(app.world().get::<Submodule>(ls2).expect("ls2").power_shed);

    // Override LS1 to Critical: LS1 (3.5) + Shield (4.5) = 8.0; Weapon (3.0) and LS2 (3.5) shed.
    app.world_mut()
        .write_message(SetPowerPolicy::SetSubmoduleOverride {
            ship_entity: ship,
            submodule_id: PersistentId(9220),
            priority: Some(PowerPriorityOverride::Critical),
        });
    app.update();
    assert!(!app.world().get::<Submodule>(ls1).expect("ls1").power_shed);
    assert!(!app.world().get::<Submodule>(shield).expect("sh").power_shed);
    assert!(app.world().get::<Submodule>(weapon).expect("w").power_shed);
    assert!(app.world().get::<Submodule>(ls2).expect("ls2").power_shed);

    // Clear override -> reverts to pure Combat preset.
    app.world_mut()
        .write_message(SetPowerPolicy::SetSubmoduleOverride {
            ship_entity: ship,
            submodule_id: PersistentId(9220),
            priority: None,
        });
    app.update();
    assert!(app.world().get::<Submodule>(ls1).expect("ls1").power_shed);
    assert!(!app.world().get::<Submodule>(weapon).expect("w").power_shed);

    // Custom category order putting Weapon above Shield and LifeSupport.
    app.world_mut()
        .write_message(SetPowerPolicy::SetCategoryOrder {
            ship_entity: ship,
            category_order: vec![
                SubmoduleCategory::Weapon,
                SubmoduleCategory::LifeSupport,
                SubmoduleCategory::Shield,
            ],
        });
    app.update();
    assert_eq!(
        app.world()
            .get::<ShipPowerPolicy>(ship)
            .expect("policy")
            .preset,
        PowerPolicyPreset::Custom
    );
    assert!(!app.world().get::<Submodule>(weapon).expect("w").power_shed);
    assert!(!app.world().get::<Submodule>(ls1).expect("ls1").power_shed);
    assert!(!app.world().get::<Submodule>(ls2).expect("ls2").power_shed);
    assert!(app.world().get::<Submodule>(shield).expect("sh").power_shed);
}

#[test]
fn three_way_separation_manual_off_disconnected_destroyed_and_load_shed() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(9301);
    let mut grid = build_grid(8, 3, &["########", "#.=...=#", "########"]);
    // Sever conduit at (6, 1) to isolate tile (6, 1) -> (6, 1) disconnected; wait use (5, 1) severed so (6, 1) disconnected.
    grid.get_mut(5, 1).expect("cut").conduit_intact = false;

    let ship = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();

    app.world_mut().spawn((
        PersistentId(9310),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 4.0, 0.0),
    ));
    let powered = app
        .world_mut()
        .spawn((
            PersistentId(9320),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 2, 1, 0.0, 3.5),
        ))
        .id();
    let load_shed = app
        .world_mut()
        .spawn((
            PersistentId(9321),
            make_sub(ship_pid, SubmoduleCategory::CargoBay, 3, 1, 0.0, 2.0),
        ))
        .id();
    let mut off_sub = make_sub(ship_pid, SubmoduleCategory::Medbay, 4, 1, 0.0, 2.0);
    off_sub.active = false;
    let manual_off = app.world_mut().spawn((PersistentId(9322), off_sub)).id();
    let disconnected = app
        .world_mut()
        .spawn((
            PersistentId(9323),
            make_sub(ship_pid, SubmoduleCategory::CargoBay, 6, 1, 0.0, 1.0),
        ))
        .id();
    let mut broken_sub = make_sub(ship_pid, SubmoduleCategory::Thruster, 2, 1, 0.0, 4.0);
    broken_sub.health = 0.0;
    let destroyed = app.world_mut().spawn((PersistentId(9324), broken_sub)).id();

    step_ticks(&mut app, 1);

    let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
    assert_eq!(
        submodule_power_state(g, app.world().get::<Submodule>(powered).expect("p")),
        SubmodulePowerState::Powered
    );
    assert_eq!(
        submodule_power_state(g, app.world().get::<Submodule>(load_shed).expect("ls")),
        SubmodulePowerState::LoadShed
    );
    assert_eq!(
        submodule_power_state(g, app.world().get::<Submodule>(manual_off).expect("mo")),
        SubmodulePowerState::ManualOff
    );
    assert_eq!(
        submodule_power_state(g, app.world().get::<Submodule>(disconnected).expect("dc")),
        SubmodulePowerState::Disconnected
    );
    assert_eq!(
        submodule_power_state(g, app.world().get::<Submodule>(destroyed).expect("d")),
        SubmodulePowerState::Destroyed
    );
}

#[test]
fn separate_reactor_islands_budget_independently_and_merge_on_repair() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(9401);
    let mut grid = build_grid(9, 3, &["#########", "#...=...#", "#########"]);
    // Sever middle corridor (4, 1) -> Island 0 (x=1..=3), Island 1 (x=5..=7).
    grid.get_mut(4, 1).expect("mid").conduit_intact = false;

    let ship = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();

    // Island 0: 5 MW supply, 3.5 + 3.5 = 7.0 demand -> Cargo sheds.
    app.world_mut().spawn((
        PersistentId(9410),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 5.0, 0.0),
    ));
    let ls_a = app
        .world_mut()
        .spawn((
            PersistentId(9411),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 2, 1, 0.0, 3.5),
        ))
        .id();
    let cargo_a = app
        .world_mut()
        .spawn((
            PersistentId(9412),
            make_sub(ship_pid, SubmoduleCategory::CargoBay, 3, 1, 0.0, 3.5),
        ))
        .id();

    // Island 1: 12 MW supply, 3.5 + 4.5 = 8.0 demand -> both powered!
    app.world_mut().spawn((
        PersistentId(9420),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 7, 1, 12.0, 0.0),
    ));
    let ls_b = app
        .world_mut()
        .spawn((
            PersistentId(9421),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 5, 1, 0.0, 3.5),
        ))
        .id();
    let shield_b = app
        .world_mut()
        .spawn((
            PersistentId(9422),
            make_sub(ship_pid, SubmoduleCategory::Shield, 6, 1, 0.0, 4.5),
        ))
        .id();

    step_ticks(&mut app, 1);

    assert!(!app.world().get::<Submodule>(ls_a).expect("ls_a").power_shed);
    assert!(
        app.world()
            .get::<Submodule>(cargo_a)
            .expect("cargo_a")
            .power_shed
    );
    assert!(!app.world().get::<Submodule>(ls_b).expect("ls_b").power_shed);
    assert!(
        !app.world()
            .get::<Submodule>(shield_b)
            .expect("shield_b")
            .power_shed
    );

    // Repair middle corridor -> single island with 17 MW supply vs 15 MW demand -> Cargo restores!
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(4, 1)
        .expect("mid")
        .conduit_intact = true;
    step_ticks(&mut app, 1);

    assert!(
        !app.world()
            .get::<Submodule>(cargo_a)
            .expect("cargo_a restored")
            .power_shed
    );
}

#[test]
fn set_power_policy_validation_and_malformed_values_are_safe() {
    let mut app = setup_headless_sim_app();
    let ship_a_pid = PersistentId(9501);
    let ship_b_pid = PersistentId(9502);
    let grid_a = build_grid(5, 3, &["#####", "#...#", "#####"]);
    let grid_b = build_grid(5, 3, &["#####", "#...#", "#####"]);

    let ship_a = app
        .world_mut()
        .spawn((ship_a_pid, grid_a, ShipPowerPolicy::default()))
        .id();
    app.world_mut()
        .spawn((ship_b_pid, grid_b, ShipPowerPolicy::default()));
    app.world_mut().spawn((
        PersistentId(9510),
        make_sub(ship_b_pid, SubmoduleCategory::Weapon, 1, 1, 0.0, 2.0),
    ));

    // Empty SetCategoryOrder is rejected.
    app.world_mut()
        .write_message(SetPowerPolicy::SetCategoryOrder {
            ship_entity: ship_a,
            category_order: Vec::new(),
        });
    // Cross-ship override is rejected.
    app.world_mut()
        .write_message(SetPowerPolicy::SetSubmoduleOverride {
            ship_entity: ship_a,
            submodule_id: PersistentId(9510),
            priority: Some(PowerPriorityOverride::Critical),
        });
    // Nonexistent toggle is a safe no-op.
    app.world_mut().write_message(ToggleSubmodulePower::Toggle {
        submodule_id: PersistentId(99999),
    });
    app.update();

    let policy_a = app.world().get::<ShipPowerPolicy>(ship_a).expect("policy");
    assert_eq!(policy_a.preset, PowerPolicyPreset::Balanced);
    assert!(policy_a.submodule_overrides.is_empty());

    // Duplicate categories are deduplicated preserving first-seen order.
    app.world_mut()
        .write_message(SetPowerPolicy::SetCategoryOrder {
            ship_entity: ship_a,
            category_order: vec![
                SubmoduleCategory::Shield,
                SubmoduleCategory::Weapon,
                SubmoduleCategory::Shield,
            ],
        });
    app.update();
    assert_eq!(
        app.world()
            .get::<ShipPowerPolicy>(ship_a)
            .expect("policy")
            .category_order,
        vec![SubmoduleCategory::Shield, SubmoduleCategory::Weapon]
    );

    // Non-finite reactor output / consumer draw and huge footprint never panic.
    let mut g = build_grid(4, 3, &["####", "#..#", "####"]);
    let mut r = make_sub(ship_a_pid, SubmoduleCategory::Reactor, 1, 1, f32::NAN, 0.0);
    r.footprint = GridSize {
        width: u16::MAX,
        height: u16::MAX,
    };
    let mut c = make_sub(
        ship_a_pid,
        SubmoduleCategory::Weapon,
        2,
        1,
        0.0,
        f32::INFINITY,
    );
    let mut subs = [(PersistentId(1), &mut r), (PersistentId(2), &mut c)];
    let summary = recompute_ship_power_budget(
        &mut g,
        Some(ship_a_pid),
        &ShipPowerPolicy::default(),
        &mut subs,
    );
    assert_eq!(summary.total_supply_mw, 0.0);
    assert_eq!(summary.total_demand_mw, 0.0);
    assert_eq!(summary.island_count, 1);
}

#[test]
fn load_shed_thruster_shield_and_weapon_lose_operational_authority() {
    let mut app = setup_headless_sim_app();
    let registry = app.world().resource::<DataRegistry>().clone();

    let ship_pid = PersistentId(9601);
    let grid = build_grid(7, 3, &["#######", "#.....#", "#######"]);
    let hull = ShipHull {
        hull_id: "test_hull".to_string(),
        display_name: "Test Hull".to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        hull_class: project_horizon::components::HullClass::LightCourier,
        base_hull_hp: 100.0,
        current_hull_hp: 100.0,
        mass_tons: 100.0,
        hardpoints: vec![HardpointMount {
            id: "hp_test".to_string(),
            slot_type: HardpointSlotType::MediumWeapon,
            grid_pos: GridPos(4, 0),
            mount_facing_deg: 0.0,
            max_swivel_arc_deg: 360.0,
            allowed_mounts: project_horizon::components::AllowedMountKind::Any,
        }],
    };

    let mut r = make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 1.0, 0.0);
    let mut thruster = make_sub(ship_pid, SubmoduleCategory::Thruster, 2, 1, 0.0, 4.0);
    thruster.def_id = "aegis_thruster_s1".to_string();
    let mut shield = make_sub(ship_pid, SubmoduleCategory::Shield, 3, 1, 0.0, 4.5);
    shield.def_id = "aegis_shield_s1".to_string();

    let mut grid_mut = grid.clone();
    let policy = ShipPowerPolicy::default();
    let summary = recompute_ship_power_budget(
        &mut grid_mut,
        Some(ship_pid),
        &policy,
        &mut [
            (PersistentId(9610), &mut r),
            (PersistentId(9611), &mut thruster),
            (PersistentId(9612), &mut shield),
        ],
    );
    assert_eq!(
        summary.shed_submodules,
        vec![PersistentId(9611), PersistentId(9612)]
    );

    let sub_refs: Vec<&Submodule> = vec![&r, &thruster, &shield];
    let authority = compute_ship_thrust_authority(
        &hull,
        &grid_mut,
        &sub_refs,
        Some(&registry),
        &SpaceFlightConfig::default(),
    );
    assert_eq!(authority.total_thrust_kn, 0.0);

    let mut shields = ShieldArcs::default();
    sync_ship_shield_arcs(
        Some(&hull),
        &grid_mut,
        &mut shields,
        &sub_refs,
        Some(&registry),
    );
    assert_eq!(shields.total_max(), 0.0);

    // Full SimPlugin run verifies a load-shed weapon sets WeaponStatusFlags::NO_POWER.
    app.world_mut().spawn((
        ship_pid,
        hull,
        grid,
        policy,
        SpaceTransform::default(),
        SpaceVelocity::default(),
        BezierFlightPlan::default(),
        ShieldArcs::default(),
    ));
    app.world_mut().spawn((
        PersistentId(9620),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 1.0, 0.0),
    ));
    let mut weapon = make_sub(ship_pid, SubmoduleCategory::Weapon, 4, 1, 0.0, 4.0);
    weapon.def_id = "aegis_skirmish_turret_m1".to_string();
    weapon.hardpoint_id = Some("hp_test".to_string());
    let weapon_ent = app
        .world_mut()
        .spawn((
            PersistentId(9621),
            weapon,
            WeaponHardpointState {
                hardpoint_id: "hp_test".to_string(),
                submodule_id: PersistentId(9621),
                current_turret_angle_deg: 0.0,
                cooldown_remaining: 0.0,
                firing_mode: WeaponFiringMode::FireAtWill,
                status_flags: WeaponStatusFlags::NONE,
                shots_fired: 0,
            },
        ))
        .id();
    step_ticks(&mut app, 1);
    let w_sub = app.world().get::<Submodule>(weapon_ent).expect("weapon");
    let w_state = app
        .world()
        .get::<WeaponHardpointState>(weapon_ent)
        .expect("weapon state");
    assert!(w_sub.power_shed, "underfunded weapon must be load-shed");
    assert!(
        w_state.status_flags.contains(WeaponStatusFlags::NO_POWER),
        "load-shed weapon must report WeaponStatusFlags::NO_POWER"
    );
}

#[test]
fn starter_hulls_have_surplus_mw_and_zero_brownouts() {
    for hull_id in ["aegis_mule_mk1", "helios_gladius_mk1"] {
        let mut app = setup_headless_sim_app();
        let registry = app.world().resource::<DataRegistry>().clone();
        let mut id_gen = PersistentIdGenerator::default();
        let ship_ent = spawn_ship(
            &mut app.world_mut().commands(),
            &registry,
            hull_id,
            &mut id_gen,
        )
        .expect("spawn hull");
        app.update();

        assert!(
            app.world().get::<ShipPowerPolicy>(ship_ent).is_some(),
            "{hull_id} must spawn with ShipPowerPolicy"
        );
        let ship_pid = *app.world().get::<PersistentId>(ship_ent).expect("pid");

        let mut subs_q = app.world_mut().query::<&Submodule>();
        for sub in subs_q.iter(app.world()) {
            if sub.ship_id == ship_pid {
                assert!(
                    !sub.power_shed,
                    "{hull_id} factory submodule `{}` must not brownout",
                    sub.def_id
                );
            }
        }
    }
}

#[test]
fn power_budget_is_deterministic_across_1x_4x_16x_and_clean_on_steady_state() {
    let run_at_speed = |speed: u8, ticks: usize| -> (Vec<bool>, Vec<bool>, f32) {
        let mut app = setup_headless_sim_app();
        let ship_pid = PersistentId(9701);
        let grid = build_grid(7, 3, &["#######", "#.....#", "#######"]);
        let ship = app
            .world_mut()
            .spawn((ship_pid, grid, ShipPowerPolicy::default()))
            .id();
        app.world_mut().spawn((
            PersistentId(9710),
            make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 6.0, 0.0),
        ));
        let ls1 = app
            .world_mut()
            .spawn((
                PersistentId(9720),
                make_sub(ship_pid, SubmoduleCategory::LifeSupport, 2, 1, 0.0, 3.5),
            ))
            .id();
        let ls2 = app
            .world_mut()
            .spawn((
                PersistentId(9721),
                make_sub(ship_pid, SubmoduleCategory::LifeSupport, 3, 1, 0.0, 3.5),
            ))
            .id();
        {
            let mut clock = app.world_mut().resource_mut::<SimClock>();
            clock.paused = false;
            clock.speed_multiplier = speed;
        }
        step_ticks(&mut app, ticks);
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        let connected: Vec<bool> = g.tiles.iter().map(|t| t.power_connected).collect();
        let shed = vec![
            app.world().get::<Submodule>(ls1).expect("ls1").power_shed,
            app.world().get::<Submodule>(ls2).expect("ls2").power_shed,
        ];
        (connected, shed, total_o2(g))
    };

    let r1 = run_at_speed(1, 64);
    let r4 = run_at_speed(4, 16);
    let r16 = run_at_speed(16, 4);
    assert_eq!(r1.0, r4.0);
    assert_eq!(r1.0, r16.0);
    assert_eq!(r1.1, r4.1);
    assert_eq!(r1.1, r16.1);
    assert_eq!(r1.2, r4.2);
    assert_eq!(r1.2, r16.2);
}

#[test]
fn steady_state_power_flood_fill_avoids_spurious_change_detection() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins,));
    app.add_systems(Update, project_horizon::systems::power_flood_fill_system);

    let ship_pid = PersistentId(9801);
    let grid = build_grid(5, 3, &["#####", "#...#", "#####"]);
    let ship = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();
    let ls = app
        .world_mut()
        .spawn((
            PersistentId(9820),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 2, 1, 0.0, 3.5),
        ))
        .id();
    app.world_mut().spawn((
        PersistentId(9810),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 3.0, 0.0),
    ));

    // Tick 1 establishes connectivity and load-shed state.
    app.update();
    assert!(app.world().get::<Submodule>(ls).expect("ls").power_shed);

    // Clear change trackers, run tick 2 with no mutations: nothing should report Changed.
    app.world_mut().clear_trackers();
    app.update();

    let grid_ref = app
        .world()
        .entity(ship)
        .get_ref::<ShipInteriorGrid>()
        .expect("grid ref");
    let sub_ref = app
        .world()
        .entity(ls)
        .get_ref::<Submodule>()
        .expect("sub ref");
    assert!(
        !grid_ref.is_changed(),
        "steady-state power_flood_fill_system must not mark ShipInteriorGrid changed"
    );
    assert!(
        !sub_ref.is_changed(),
        "steady-state power_flood_fill_system must not mark Submodule changed"
    );
}

#[test]
fn power_flood_fill_skips_unchanged_and_non_topology_ticks() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(9901);
    let grid = build_grid(6, 3, &["######", "#....#", "######"]);
    let ship = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();
    let reactor = app
        .world_mut()
        .spawn((
            PersistentId(9910),
            make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
        ))
        .id();
    let ls = app
        .world_mut()
        .spawn((
            PersistentId(9920),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 3, 1, 0.0, 4.0),
        ))
        .id();

    // Pause simulation so we confirm skipping works while paused too.
    app.world_mut().resource_mut::<SimClock>().paused = true;
    app.update();

    let after_initial = *app.world().resource::<PowerFloodFillStats>();
    assert!(
        after_initial.recompute_count >= 1,
        "initial spawn tick must compute power topology"
    );

    // Pure unchanged ticks must skip BFS completely.
    step_ticks(&mut app, 5);
    let after_idle = *app.world().resource::<PowerFloodFillStats>();
    assert_eq!(
        after_idle.recompute_count, after_initial.recompute_count,
        "unchanged ticks must not re-run BFS"
    );
    assert!(
        after_idle.skipped_count >= after_initial.skipped_count + 5,
        "each unchanged tick must record a skipped evaluation"
    );

    // Unrelated ShipTile mutations (gases, fire, breach, scars, door, integrity)
    // and unrelated Submodule mutations (thermal heat, overheat, non-lethal health)
    // must NOT trigger power BFS recomputation.
    {
        let mut grid_mut = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship)
            .expect("grid");
        let tile = grid_mut.get_mut(2, 1).expect("tile");
        tile.set_gas_pct("oxygen", 42.0);
        tile.fire_intensity = 30.0;
        tile.breach_severity = 0.5;
        tile.deep_scar_level = 2;
        tile.scar_stress = 0.4;
        tile.integrity = 35.0;
        tile.door_open = true;
    }
    {
        let mut sub_mut = app.world_mut().get_mut::<Submodule>(ls).expect("ls");
        sub_mut.thermal.heat = 55.0;
        sub_mut.thermal.overheated = true;
        sub_mut.health = 60.0;
    }
    {
        let mut r_mut = app.world_mut().get_mut::<Submodule>(reactor).expect("r");
        r_mut.thermal.heat = 80.0;
        r_mut.health = 25.0;
    }
    app.update();

    let after_noise = *app.world().resource::<PowerFloodFillStats>();
    assert_eq!(
        after_noise.recompute_count, after_initial.recompute_count,
        "non-topology tile/submodule changes must not trigger BFS recomputation"
    );
    assert!(
        after_noise.skipped_count > after_idle.skipped_count,
        "non-topology tick must be skipped"
    );

    // Running live atmosphere + life support ticks (unpaused) must also skip BFS.
    app.world_mut().resource_mut::<SimClock>().paused = false;
    let before_live = *app.world().resource::<PowerFloodFillStats>();
    let o2_before = total_o2(app.world().get::<ShipInteriorGrid>(ship).expect("grid"));
    let fire_before = app
        .world()
        .get::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get(2, 1)
        .expect("tile")
        .fire_intensity;
    step_ticks(&mut app, 6);
    let o2_after = total_o2(app.world().get::<ShipInteriorGrid>(ship).expect("grid"));
    let fire_after = app
        .world()
        .get::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get(2, 1)
        .expect("tile")
        .fire_intensity;
    assert!(
        o2_after != o2_before || fire_after != fire_before,
        "live atmosphere + life support must actively mutate ShipInteriorGrid"
    );
    let after_live = *app.world().resource::<PowerFloodFillStats>();
    assert_eq!(
        after_live.recompute_count, before_live.recompute_count,
        "live atmosphere ticks mutating gases must not trigger power BFS recomputation"
    );
    assert!(
        after_live.skipped_count >= before_live.skipped_count + 6,
        "each live atmosphere tick must skip power BFS"
    );
}

#[test]
fn power_flood_fill_recomputes_immediately_while_paused_for_all_topology_changes() {
    let mut app = setup_headless_sim_app();
    app.world_mut().resource_mut::<SimClock>().paused = true;

    let ship_pid = PersistentId(9950);
    let grid = build_grid(7, 3, &["#######", "#.....#", "#######"]);
    let ship = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();
    let reactor = app
        .world_mut()
        .spawn((
            PersistentId(9951),
            make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
        ))
        .id();
    let ls = app
        .world_mut()
        .spawn((
            PersistentId(9952),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 4, 1, 0.0, 6.0),
        ))
        .id();
    let shield = app
        .world_mut()
        .spawn((
            PersistentId(9953),
            make_sub(ship_pid, SubmoduleCategory::Shield, 5, 1, 0.0, 6.0),
        ))
        .id();

    app.update();
    let mut prev_recomputes = app
        .world()
        .resource::<PowerFloodFillStats>()
        .recompute_count;
    // Balanced default prioritizes LifeSupport over Shield; 10 MW covers 6 MW LS and sheds 6 MW Shield.
    assert!(
        !app.world().get::<Submodule>(ls).expect("ls").power_shed
            && app
                .world()
                .get::<Submodule>(shield)
                .expect("shield")
                .power_shed
    );

    // 1. Direct conduit cut while paused.
    {
        let mut g = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship)
            .expect("grid");
        g.get_mut(2, 1).expect("tile").conduit_intact = false;
    }
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);
    prev_recomputes = stats.recompute_count;
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(4, 1)
            .expect("tile")
            .power_connected
    );
    assert!(
        !app.world().get::<Submodule>(ls).expect("ls").power_shed,
        "disconnected submodule must not be marked load-shed"
    );

    // 2. Conduit restore while paused.
    {
        let mut g = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship)
            .expect("grid");
        g.get_mut(2, 1).expect("tile").conduit_intact = true;
    }
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);
    prev_recomputes = stats.recompute_count;
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(4, 1)
            .expect("tile")
            .power_connected
    );
    assert!(
        app.world()
            .get::<Submodule>(shield)
            .expect("shield")
            .power_shed
    );

    // 3. ShipPowerPolicy change via SetPowerPolicy command while paused.
    // `apply_power_commands_system` updates state on this frame (`Update`), and
    // `power_flood_fill_system` syncs its cache on the next `FixedUpdate` tick.
    app.world_mut().write_message(SetPowerPolicy::ApplyPreset {
        ship_entity: ship,
        preset: PowerPolicyPreset::Combat,
        clear_overrides: false,
    });
    app.update();
    assert!(app.world().get::<Submodule>(ls).expect("ls").power_shed);
    assert!(
        !app.world()
            .get::<Submodule>(shield)
            .expect("shield")
            .power_shed
    );
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);
    prev_recomputes = stats.recompute_count;

    // 4. Reactor toggle off via ToggleSubmodulePower while paused.
    app.world_mut()
        .write_message(ToggleSubmodulePower::SetActive {
            submodule_id: PersistentId(9951),
            active: false,
        });
    app.update();
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(1, 1)
            .expect("tile")
            .power_connected
    );
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);

    // 5. Reactor toggled back on, then destroyed (health -> 0.0 and NaN) while paused.
    app.world_mut()
        .get_mut::<Submodule>(reactor)
        .expect("reactor")
        .active = true;
    app.update();
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(1, 1)
            .expect("tile")
            .power_connected
    );
    prev_recomputes = app
        .world()
        .resource::<PowerFloodFillStats>()
        .recompute_count;

    app.world_mut()
        .get_mut::<Submodule>(reactor)
        .expect("reactor")
        .health = 0.0;
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);
    prev_recomputes = stats.recompute_count;
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(1, 1)
            .expect("tile")
            .power_connected
    );

    // Restore reactor with NaN health -> still dead, no change.
    app.world_mut()
        .get_mut::<Submodule>(reactor)
        .expect("reactor")
        .health = f32::NAN;
    app.update();
    assert_eq!(
        app.world()
            .resource::<PowerFloodFillStats>()
            .recompute_count,
        prev_recomputes,
        "transitioning 0.0 -> NaN keeps reactor non-intact and should not trigger BFS"
    );

    // Restore reactor to healthy and raise power output so neither consumer is shed.
    {
        let mut r = app.world_mut().get_mut::<Submodule>(reactor).expect("r");
        r.health = 100.0;
        r.power_output_mw = 12.0;
    }
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);
    prev_recomputes = stats.recompute_count;
    assert!(!app.world().get::<Submodule>(ls).expect("ls").power_shed);
    assert!(
        !app.world()
            .get::<Submodule>(shield)
            .expect("shield")
            .power_shed
    );

    // 6. Consumer power_draw_mw increased -> triggers shed immediately while paused.
    app.world_mut()
        .get_mut::<Submodule>(ls)
        .expect("ls")
        .power_draw_mw = 8.0;
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);
    prev_recomputes = stats.recompute_count;
    assert!(app.world().get::<Submodule>(ls).expect("ls").power_shed);

    // 7. Submodule despawn while paused (removing Shield restores LifeSupport).
    app.world_mut().despawn(shield);
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);
    prev_recomputes = stats.recompute_count;
    assert!(!app.world().get::<Submodule>(ls).expect("ls").power_shed);

    // 8. Removing ShipPowerPolicy (was Combat != Balanced default) recomputes immediately.
    app.world_mut().entity_mut(ship).remove::<ShipPowerPolicy>();
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);
    prev_recomputes = stats.recompute_count;

    // 9. Removing ship PersistentId clears power_connected immediately.
    app.world_mut().entity_mut(ship).remove::<PersistentId>();
    app.update();
    let stats = *app.world().resource::<PowerFloodFillStats>();
    assert!(stats.recompute_count > prev_recomputes);
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(1, 1)
            .expect("tile")
            .power_connected
    );
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_hazard_toggle_conduit_recomputes_immediately_while_paused() {
    use project_horizon::systems::{DevHazardAction, DevHazardCommand};

    let mut app = setup_headless_sim_app();
    app.world_mut().resource_mut::<SimClock>().paused = true;

    let ship_pid = PersistentId(9970);
    let grid = build_grid(5, 3, &["#####", "#...#", "#####"]);
    let ship = app
        .world_mut()
        .spawn((ship_pid, grid, ShipPowerPolicy::default()))
        .id();
    app.world_mut().spawn((
        PersistentId(9971),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
    ));
    app.world_mut().spawn((
        PersistentId(9972),
        make_sub(ship_pid, SubmoduleCategory::LifeSupport, 3, 1, 0.0, 3.0),
    ));

    app.update();
    let initial = app
        .world()
        .resource::<PowerFloodFillStats>()
        .recompute_count;
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(3, 1)
            .expect("tile")
            .power_connected
    );

    // Sever conduit via dev-tools while paused: takes effect on the same frame via
    // `apply_dev_hazard_commands_system`, and `power_flood_fill_system` syncs its cache
    // on the next `FixedUpdate` tick, then skips steady-state ticks after.
    app.world_mut().write_message(DevHazardCommand {
        ship_entity: ship,
        tile: GridPos(2, 1),
        action: DevHazardAction::ToggleConduit,
    });
    app.update();
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(3, 1)
            .expect("tile")
            .power_connected
    );
    app.update();
    let after_cut = *app.world().resource::<PowerFloodFillStats>();
    assert!(after_cut.recompute_count > initial);

    // Steady-state tick after cut must skip BFS.
    app.update();
    let after_cut_idle = *app.world().resource::<PowerFloodFillStats>();
    assert_eq!(after_cut_idle.recompute_count, after_cut.recompute_count);
    assert!(after_cut_idle.skipped_count > after_cut.skipped_count);

    // Restore conduit via dev-tools while paused.
    app.world_mut().write_message(DevHazardCommand {
        ship_entity: ship,
        tile: GridPos(2, 1),
        action: DevHazardAction::ToggleConduit,
    });
    app.update();
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(3, 1)
            .expect("tile")
            .power_connected
    );
    app.update();
    let after_restore = *app.world().resource::<PowerFloodFillStats>();
    assert!(after_restore.recompute_count > after_cut.recompute_count);
}

#[test]
fn multi_ship_dirty_flag_recomputes_only_affected_ship_and_handles_despawn() {
    let mut app = setup_headless_sim_app();
    app.world_mut().resource_mut::<SimClock>().paused = true;

    let ship_a_pid = PersistentId(9980);
    let ship_a = app
        .world_mut()
        .spawn((
            ship_a_pid,
            build_grid(5, 3, &["#####", "#...#", "#####"]),
            ShipPowerPolicy::default(),
        ))
        .id();
    app.world_mut().spawn((
        PersistentId(9981),
        make_sub(ship_a_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
    ));

    let ship_b_pid = PersistentId(9990);
    let ship_b = app
        .world_mut()
        .spawn((
            ship_b_pid,
            build_grid(5, 3, &["#####", "#...#", "#####"]),
            ShipPowerPolicy::default(),
        ))
        .id();
    app.world_mut().spawn((
        PersistentId(9991),
        make_sub(ship_b_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
    ));

    app.update();
    let baseline = *app.world().resource::<PowerFloodFillStats>();
    let total_ships = app
        .world_mut()
        .query::<&ShipInteriorGrid>()
        .iter(app.world())
        .count() as u64;

    // Modify only ship A's conduit -> exactly 1 recompute (ship A) and all other ships skipped.
    {
        let mut g = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_a)
            .expect("grid a");
        g.get_mut(2, 1).expect("tile").conduit_intact = false;
    }
    app.update();
    let after_a = *app.world().resource::<PowerFloodFillStats>();
    assert_eq!(after_a.recompute_count - baseline.recompute_count, 1);
    assert_eq!(
        after_a.skipped_count - baseline.skipped_count,
        total_ships - 1
    );

    // Spawn a brand-new ship C while paused -> only ship C recomputes (existing ships skipped).
    let ship_c_pid = PersistentId(9995);
    let ship_c = app
        .world_mut()
        .spawn((
            ship_c_pid,
            build_grid(5, 3, &["#####", "#...#", "#####"]),
            ShipPowerPolicy::default(),
        ))
        .id();
    app.world_mut().spawn((
        PersistentId(9996),
        make_sub(ship_c_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
    ));
    app.update();
    let after_c = *app.world().resource::<PowerFloodFillStats>();
    assert_eq!(after_c.recompute_count - after_a.recompute_count, 1);
    assert_eq!(after_c.skipped_count - after_a.skipped_count, total_ships);
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_c)
            .expect("grid c")
            .get(3, 1)
            .expect("tile")
            .power_connected
    );

    // Despawn ship A cleanly and ensure remaining ships stay skipped without errors.
    app.world_mut().despawn(ship_a);
    app.update();
    let after_despawn = *app.world().resource::<PowerFloodFillStats>();
    assert_eq!(after_despawn.recompute_count, after_c.recompute_count);
    assert_eq!(
        after_despawn.skipped_count - after_c.skipped_count,
        total_ships
    );
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship_b)
            .expect("grid b")
            .get(3, 1)
            .expect("tile")
            .power_connected
    );
}

#[test]
fn power_flood_fill_handles_invalid_grid_dimensions_and_skips_steady_state() {
    let mut app = setup_headless_sim_app();
    app.world_mut().resource_mut::<SimClock>().paused = true;

    let ship_pid = PersistentId(9999);
    let mut tile = make_tile(TileKind::Floor, 0.0);
    tile.power_connected = true;
    let ship = app
        .world_mut()
        .spawn((
            ship_pid,
            ShipInteriorGrid {
                width: 2,
                height: 2,
                tiles: vec![tile],
            },
            ShipPowerPolicy::default(),
        ))
        .id();

    app.update();
    let after_first = *app.world().resource::<PowerFloodFillStats>();
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .tiles[0]
            .power_connected
    );

    app.update();
    let after_second = *app.world().resource::<PowerFloodFillStats>();
    assert_eq!(after_second.recompute_count, after_first.recompute_count);
    assert!(after_second.skipped_count > after_first.skipped_count);
}

#[test]
fn same_frame_remove_and_reinsert_policy_and_persistent_id_triggers_recompute() {
    let mut app = setup_headless_sim_app();
    app.world_mut().resource_mut::<SimClock>().paused = true;

    // 1. ShipPowerPolicy: start cached as default Balanced, then same-frame remove + insert(Combat).
    let ship_pid = PersistentId(9985);
    let ship = app
        .world_mut()
        .spawn((
            ship_pid,
            build_grid(7, 3, &["#######", "#.....#", "#######"]),
            ShipPowerPolicy::default(),
        ))
        .id();
    app.world_mut().spawn((
        PersistentId(9986),
        make_sub(ship_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
    ));
    let ls = app
        .world_mut()
        .spawn((
            PersistentId(9987),
            make_sub(ship_pid, SubmoduleCategory::LifeSupport, 3, 1, 0.0, 6.0),
        ))
        .id();
    let shield = app
        .world_mut()
        .spawn((
            PersistentId(9988),
            make_sub(ship_pid, SubmoduleCategory::Shield, 5, 1, 0.0, 6.0),
        ))
        .id();

    app.update();
    let after_init = app
        .world()
        .resource::<PowerFloodFillStats>()
        .recompute_count;
    assert!(!app.world().get::<Submodule>(ls).expect("ls").power_shed);
    assert!(
        app.world()
            .get::<Submodule>(shield)
            .expect("shield")
            .power_shed
    );

    // Same-frame remove + re-insert Combat policy on a ship cached with default Balanced.
    app.world_mut()
        .entity_mut(ship)
        .remove::<ShipPowerPolicy>()
        .insert(ShipPowerPolicy::from_preset(PowerPolicyPreset::Combat));
    app.update();
    let after_policy_swap = app
        .world()
        .resource::<PowerFloodFillStats>()
        .recompute_count;
    assert!(
        after_policy_swap > after_init,
        "same-frame remove + insert(Combat) must trigger recompute even when cached policy was default"
    );
    assert!(app.world().get::<Submodule>(ls).expect("ls").power_shed);
    assert!(
        !app.world()
            .get::<Submodule>(shield)
            .expect("shield")
            .power_shed
    );

    // 2. PersistentId: start cached as None, then same-frame insert + remove + insert.
    let anon_ship_pid = PersistentId(9989);
    let anon_ship = app
        .world_mut()
        .spawn((
            build_grid(5, 3, &["#####", "#...#", "#####"]),
            ShipPowerPolicy::default(),
        ))
        .id();
    app.world_mut().spawn((
        PersistentId(9992),
        make_sub(anon_ship_pid, SubmoduleCategory::Reactor, 1, 1, 10.0, 0.0),
    ));

    app.update();
    let after_anon_init = app
        .world()
        .resource::<PowerFloodFillStats>()
        .recompute_count;
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(anon_ship)
            .expect("anon grid")
            .get(3, 1)
            .expect("tile")
            .power_connected
    );

    // Same-frame insert -> remove -> insert PersistentId on a ship cached as None.
    app.world_mut()
        .entity_mut(anon_ship)
        .insert(anon_ship_pid)
        .remove::<PersistentId>()
        .insert(anon_ship_pid);
    app.update();
    let after_pid_swap = app
        .world()
        .resource::<PowerFloodFillStats>()
        .recompute_count;
    assert!(
        after_pid_swap > after_anon_init,
        "same-frame insert + remove + insert PersistentId must trigger recompute from cached None"
    );
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(anon_ship)
            .expect("anon grid")
            .get(3, 1)
            .expect("tile")
            .power_connected
    );
}
