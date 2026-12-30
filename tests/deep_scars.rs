//! Behavior tests for Deep Scars (`deep_scar_level` `1..=3`), thresholds, persistent penalties,
//! field repair caps, conduit reliability, serde compatibility, and `1x`/`4x`/`16x` determinism.

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    CrewExertion, CrewLocation, CrewMember, CrewOrder, CrewRank,
    DEEP_SCAR_CONDUIT_RELIABILITY_MULTS, DEEP_SCAR_INTEGRITY_CAP_MULTS, DamageProfile, Department,
    GridPos, GridSize, HullClass, MAX_DEEP_SCAR_LEVEL, PersistentId, Projectile, ShieldArcs,
    ShipHull, ShipInteriorGrid, ShipTile, SpaceTransform, SpaceVelocity, Submodule,
    SubmoduleCategory, TileKind, WeaponRole,
};
use project_horizon::resources::{DataRegistry, SimClock};
use project_horizon::systems::{
    AssignCrewOrder, AtmosphereFireConfig, CrewSimConfig, SetSimClock, SimPlugin, TILE_WORLD_SIZE,
    apply_projectile_interior_raycast_with_scar, compute_ship_power_reliability,
    hardpoint_world_position, recompute_ship_power, step_atmosphere_and_fire, step_life_support,
};
use std::collections::HashMap;
use std::time::Duration;

fn setup_sim_app(speed_multiplier: u8, paused: bool) -> App {
    let mut app = App::new();
    let fixed_dt = Duration::from_secs_f64(1.0 / 32.0);
    app.add_plugins(MinimalPlugins)
        .add_plugins(SimPlugin)
        .insert_resource(Time::<Fixed>::from_duration(fixed_dt))
        .insert_resource(TimeUpdateStrategy::ManualDuration(fixed_dt))
        .insert_resource(SimClock {
            paused,
            speed_multiplier,
            total_elapsed_seconds: 0.0,
        });
    app.update();
    // Clear starter ship/crew spawned by Startup so tests run in isolation.
    let entities: Vec<Entity> = app
        .world_mut()
        .query_filtered::<Entity, Or<(With<ShipInteriorGrid>, With<CrewMember>, With<Submodule>)>>()
        .iter(app.world())
        .collect();
    for ent in entities {
        app.world_mut().despawn(ent);
    }
    app
}

fn build_armored_box_grid(width: u16, height: u16, o2_pct: f32) -> ShipInteriorGrid {
    let mut tiles = Vec::with_capacity(usize::from(width) * usize::from(height));
    for y in 0..height {
        for x in 0..width {
            let is_edge = x == 0 || y == 0 || x + 1 == width || y + 1 == height;
            let kind = if is_edge {
                TileKind::HullWall
            } else {
                TileKind::Floor
            };
            let mut tile = ShipTile::new(kind);
            if !is_edge && o2_pct > 0.0 {
                tile.set_gas_pct("oxygen", o2_pct);
            }
            tiles.push(tile);
        }
    }
    ShipInteriorGrid {
        width,
        height,
        tiles,
    }
}

fn make_submodule(
    ship_id: PersistentId,
    category: SubmoduleCategory,
    pos: GridPos,
    gas_gen_o2: f32,
) -> Submodule {
    let mut gas_generation = HashMap::new();
    if gas_gen_o2 > 0.0 {
        gas_generation.insert("oxygen".to_string(), gas_gen_o2);
    }
    Submodule {
        def_id: format!("test_{category:?}").to_lowercase(),
        display_name: format!("Test {category:?}"),
        manufacturer_id: "aegis_vanguard".to_string(),
        category,
        grid_pos: pos,
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: if category == SubmoduleCategory::Reactor {
            20.0
        } else {
            0.0
        },
        power_draw_mw: 0.0,
        supports_automation: false,
        health: 100.0,
        active: true,
        power_shed: false,
        ship_id,
        gas_generation,
        gas_scrubbing: HashMap::new(),
        hardpoint_id: None,
        thermal: Default::default(),
    }
}

fn spawn_test_ship(
    app: &mut App,
    pid: PersistentId,
    grid: ShipInteriorGrid,
    tf: SpaceTransform,
    shields: Option<ShieldArcs>,
) -> Entity {
    let mut entity = app.world_mut().spawn((
        pid,
        ShipHull {
            hull_id: "test_hull".to_string(),
            manufacturer_id: "aegis_vanguard".to_string(),
            display_name: "Test Hull".to_string(),
            hull_class: HullClass::LightCourier,
            base_hull_hp: 500.0,
            current_hull_hp: 500.0,
            mass_tons: 180.0,
            hardpoints: Vec::new(),
        },
        grid,
        tf,
        SpaceVelocity::default(),
        project_horizon::components::BezierFlightPlan::default(),
    ));
    if let Some(s) = shields {
        entity.insert(s);
    }
    entity.id()
}

fn spawn_test_engineer(
    app: &mut App,
    ship_pid: PersistentId,
    crew_pid: PersistentId,
    tile: GridPos,
) -> Entity {
    let member = CrewMember {
        name: "Ada".to_string(),
        species_id: "human".to_string(),
        department: Department::Engineering,
        rank: CrewRank::Specialist,
        mentor_id: None,
        skills: HashMap::new(),
        traits: Vec::new(),
        health: 100.0,
        max_health: 100.0,
        morale: 100.0,
        fatigue: 0.0,
        current_order: CrewOrder::FollowDepartmentStance,
    };
    app.world_mut()
        .spawn((
            crew_pid,
            member,
            CrewLocation {
                ship_id: ship_pid,
                tile,
                path: Vec::new(),
                move_progress: 0.0,
                work_progress: 0.0,
            },
            CrewExertion::Idle,
        ))
        .id()
}

#[test]
fn heavy_impact_scales_with_scar_impulse_and_clamps_at_level_3() {
    let ship_pid = PersistentId(1);
    let ship_tf = SpaceTransform::default();
    let mut no_subs: Vec<(&PersistentId, &mut Submodule)> = Vec::new();

    // Zero scar_impulse never scars even on heavy impact.
    let mut zero_imp_grid = build_armored_box_grid(8, 5, 100.0);
    let entry_world = hardpoint_world_position(&ship_tf, &zero_imp_grid, GridPos(7, 2));
    let zero_report = apply_projectile_interior_raycast_with_scar(
        ship_pid,
        &mut zero_imp_grid,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        80.0,
        0.80,
        0.0,
        DamageProfile::Kinetic,
        &mut no_subs,
        None,
        15.0,
    );
    assert_eq!(zero_report.scars_inflicted, 0);
    assert!(zero_imp_grid.tiles.iter().all(|t| t.deep_scar_level == 0));

    // Point-defense shot (low energy + tiny scar_impulse) never scars.
    let mut pd_grid = build_armored_box_grid(8, 5, 100.0);
    let pd_report = apply_projectile_interior_raycast_with_scar(
        ship_pid,
        &mut pd_grid,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        5.0,
        0.10,
        0.05,
        DamageProfile::Kinetic,
        &mut no_subs,
        None,
        15.0,
    );
    assert_eq!(pd_report.scars_inflicted, 0);
    assert!(pd_grid.tiles.iter().all(|t| t.deep_scar_level == 0));

    // Helios-class heavy railgun hit immediately inflicts Deep Scar Lv.1+.
    let mut heavy_grid = build_armored_box_grid(8, 5, 100.0);
    let heavy_report = apply_projectile_interior_raycast_with_scar(
        ship_pid,
        &mut heavy_grid,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        58.0,
        0.80,
        0.75,
        DamageProfile::Kinetic,
        &mut no_subs,
        None,
        15.0,
    );
    assert!(heavy_report.scars_inflicted >= 1);
    let wall = heavy_grid.get(7, 2).unwrap();
    assert!(wall.deep_scar_level >= 1 && wall.deep_scar_level <= MAX_DEEP_SCAR_LEVEL);
    assert!(wall.integrity <= wall.effective_max_integrity());

    // Repeated heavy impacts advance cleanly up to MAX_DEEP_SCAR_LEVEL (3) and never overflow.
    for _ in 0..8 {
        apply_projectile_interior_raycast_with_scar(
            ship_pid,
            &mut heavy_grid,
            &ship_tf,
            entry_world,
            [-1.0, 0.0],
            58.0,
            0.80,
            0.75,
            DamageProfile::Kinetic,
            &mut no_subs,
            None,
            15.0,
        );
    }
    let scarred_wall = heavy_grid.get(7, 2).unwrap();
    assert_eq!(scarred_wall.deep_scar_level, MAX_DEEP_SCAR_LEVEL);
    assert!(scarred_wall.integrity <= scarred_wall.effective_max_integrity());
    assert_eq!(scarred_wall.scar_stress, 0.0);
}

#[test]
fn shield_absorbed_shot_does_not_inflict_deep_scar() {
    let mut app = setup_sim_app(1, false);
    let ship_pid = PersistentId(10);
    let grid = build_armored_box_grid(6, 5, 100.0);
    let ship_x = 2000.0;
    let ship_ent = spawn_test_ship(
        &mut app,
        ship_pid,
        grid,
        SpaceTransform {
            x: ship_x,
            y: 0.0,
            rotation: 0.0,
        },
        Some(ShieldArcs::uniform(200.0, 0.0, 5.0)),
    );
    let mut reactor = make_submodule(ship_pid, SubmoduleCategory::Reactor, GridPos(2, 2), 0.0);
    reactor.def_id = "aegis_reactor_s1".to_string();
    reactor.power_output_mw = 18.0;
    let mut shield = make_submodule(ship_pid, SubmoduleCategory::Shield, GridPos(3, 2), 0.0);
    shield.def_id = "aegis_shield_s1".to_string();
    shield.power_draw_mw = 4.5;
    app.world_mut().spawn((PersistentId(11), reactor));
    app.world_mut().spawn((PersistentId(12), shield));
    app.world_mut().spawn((
        PersistentId(100),
        Projectile {
            owner_id: PersistentId(99),
            source_weapon_id: PersistentId(98),
            target_id: Some(ship_pid),
            damage_profile: DamageProfile::Kinetic,
            weapon_role: WeaponRole::AntiLargeCraft,
            x: ship_x + f64::from(TILE_WORLD_SIZE) * 3.5,
            y: 0.0,
            vx: -800.0,
            vy: 0.0,
            damage: 80.0,
            armor_penetration: 0.90,
            scar_impulse: 1.0,
            shield_penetration_mult: 0.0,
            shield_drain_mult: 1.0,
            heat_impulse: 0.0,
            remaining_range: 500.0,
            is_guided_ordnance: false,
            ordnance_hp: 0.0,
        },
    ));

    for _ in 0..8 {
        app.update();
    }

    let grid = app.world().get::<ShipInteriorGrid>(ship_ent).unwrap();
    assert!(grid.tiles.iter().all(|t| t.deep_scar_level == 0));
    assert!(grid.tiles.iter().all(|t| t.scar_stress == 0.0));
}

#[test]
fn prolonged_high_intensity_fire_triggers_deep_scar_and_low_fire_does_not() {
    // Isolate exact fire intensity threshold.
    let cfg = AtmosphereFireConfig {
        fire_growth_rate_per_sec: 0.0,
        fire_spread_rate_per_sec: 0.0,
        fire_o2_consumption_at_max: 0.0,
        ..Default::default()
    };

    // Low-intensity fire (< 60.0) never triggers a scar even after 20s.
    let mut low_grid = build_armored_box_grid(5, 5, 100.0);
    low_grid.get_mut(2, 2).unwrap().fire_intensity = 40.0;
    for _ in 0..640 {
        step_atmosphere_and_fire(&mut low_grid, 1.0 / 32.0, &cfg, None);
    }
    let low_tile = low_grid.get(2, 2).unwrap();
    assert_eq!(low_tile.deep_scar_level, 0);
    assert_eq!(low_tile.scar_stress, 0.0);

    // High-intensity fire (100.0) crosses Lv.1 at ~4s and clamps at Lv.3 eventually.
    let mut high_grid = build_armored_box_grid(5, 5, 100.0);
    high_grid.get_mut(2, 2).unwrap().fire_intensity = 100.0;
    for _ in 0..160 {
        // 5.0 seconds
        step_atmosphere_and_fire(&mut high_grid, 1.0 / 32.0, &cfg, None);
    }
    let mid_tile = high_grid.get(2, 2).unwrap();
    assert_eq!(mid_tile.deep_scar_level, 1);
    assert!(
        mid_tile.integrity <= mid_tile.effective_max_integrity() + 1e-4,
        "integrity {} must clamp to cap {}",
        mid_tile.integrity,
        mid_tile.effective_max_integrity()
    );

    for _ in 0..640 {
        // +20.0 seconds
        step_atmosphere_and_fire(&mut high_grid, 1.0 / 32.0, &cfg, None);
    }
    let max_tile = high_grid.get(2, 2).unwrap();
    assert_eq!(max_tile.deep_scar_level, MAX_DEEP_SCAR_LEVEL);
    assert!(max_tile.integrity <= max_tile.effective_max_integrity() + 1e-4);
}

#[test]
fn sustained_hull_breach_triggers_deep_scar_on_floor_and_wall() {
    let cfg = AtmosphereFireConfig::default();
    let mut grid = build_armored_box_grid(5, 5, 100.0);
    // Minor breach below threshold does not accumulate scar stress.
    grid.get_mut(1, 2).unwrap().breach_severity = 0.20;
    // Severe sustained breach on Floor and HullWall.
    grid.get_mut(3, 2).unwrap().breach_severity = 1.0;
    grid.get_mut(4, 2).unwrap().breach_severity = 1.0;

    for _ in 0..224 {
        // 7.0 seconds at 32 Hz
        step_atmosphere_and_fire(&mut grid, 1.0 / 32.0, &cfg, None);
    }

    assert_eq!(grid.get(1, 2).unwrap().deep_scar_level, 0);
    assert_eq!(grid.get(1, 2).unwrap().scar_stress, 0.0);

    let floor = grid.get(3, 2).unwrap();
    let wall = grid.get(4, 2).unwrap();
    assert!(floor.deep_scar_level >= 1);
    assert!(wall.deep_scar_level >= 1);
    assert!(floor.integrity <= floor.effective_max_integrity() + 1e-4);
    assert!(wall.integrity <= wall.effective_max_integrity() + 1e-4);
}

#[test]
fn deep_scar_caps_field_repair_while_transient_repairs_still_work() {
    let mut app = setup_sim_app(1, false);
    let cfg = CrewSimConfig {
        hypoxia_damage_per_sec: 0.0,
        ..Default::default()
    };
    app.insert_resource(cfg);

    let ship_pid = PersistentId(50);
    let mut grid = build_armored_box_grid(6, 5, 100.0);

    // Scarred tile (Lv.2 => 70% cap = 42.0 HP on a 60.0 HP Floor) with all transient hazards + low integrity.
    {
        let t = grid.get_mut(2, 2).unwrap();
        t.deep_scar_level = 2;
        t.breach_severity = 0.5;
        t.conduit_intact = false;
        t.integrity = 10.0;
    }
    // Unscarred damaged tile on same ship repairs to full 60.0 HP.
    {
        let t = grid.get_mut(3, 2).unwrap();
        t.integrity = 10.0;
    }

    let ship_ent = spawn_test_ship(&mut app, ship_pid, grid, SpaceTransform::default(), None);
    let eng1 = spawn_test_engineer(&mut app, ship_pid, PersistentId(60), GridPos(2, 2));
    let eng2 = spawn_test_engineer(&mut app, ship_pid, PersistentId(61), GridPos(3, 2));

    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: eng1,
        order: CrewOrder::RepairTile { x: 2, y: 2 },
    });
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: eng2,
        order: CrewOrder::RepairTile { x: 3, y: 2 },
    });

    for _ in 0..256 {
        // 8.0 seconds
        app.update();
    }

    let grid = app.world().get::<ShipInteriorGrid>(ship_ent).unwrap();
    let scarred = grid.get(2, 2).unwrap();
    let expected_cap = 60.0 * DEEP_SCAR_INTEGRITY_CAP_MULTS[2];
    assert_eq!(scarred.breach_severity, 0.0, "breach must still repair");
    assert!(scarred.conduit_intact, "conduit must still repair");
    assert_eq!(
        scarred.deep_scar_level, 2,
        "field repair must never clear scar"
    );
    assert!(
        (scarred.integrity - expected_cap).abs() < 1e-3,
        "scarred tile must repair up to cap {expected_cap}, got {}",
        scarred.integrity
    );
    assert_eq!(
        app.world().get::<CrewMember>(eng1).unwrap().current_order,
        CrewOrder::FollowDepartmentStance
    );

    let clean = grid.get(3, 2).unwrap();
    assert!(
        (clean.integrity - 60.0).abs() < 1e-3,
        "unscarred tile must repair to full 60.0, got {}",
        clean.integrity
    );
}

#[test]
fn deep_scar_persistent_gas_leak_scales_with_level_and_never_negatives_or_nans() {
    let cfg = AtmosphereFireConfig::default();
    let mut grids = [0_u8, 1, 2, 3].map(|lv| {
        let mut g = build_armored_box_grid(3, 3, 0.0);
        let t = g.get_mut(1, 1).unwrap();
        t.deep_scar_level = lv;
        t.set_gas_pct("oxygen", 40.0);
        t.set_gas_pct("nitrogen", 60.0);
        g
    });

    for _ in 0..160 {
        // 5.0 seconds
        for g in &mut grids {
            step_atmosphere_and_fire(g, 1.0 / 32.0, &cfg, None);
        }
    }

    let totals: Vec<f32> = grids
        .iter()
        .map(|g| {
            let t = g.get(1, 1).unwrap();
            t.gas_pct("oxygen") + t.gas_pct("nitrogen")
        })
        .collect();
    assert!(
        (totals[0] - 100.0).abs() < 1e-4,
        "unscarred tile must not leak"
    );
    assert!(totals[1] < totals[0], "Lv.1 must leak slowly");
    assert!(totals[2] < totals[1], "Lv.2 must leak faster than Lv.1");
    assert!(totals[3] < totals[2], "Lv.3 must leak faster than Lv.2");

    // Verify gas mixture ratio preserved (40/60 O2/N2).
    let t2 = grids[2].get(1, 1).unwrap();
    let ratio_o2 = t2.gas_pct("oxygen") / (t2.gas_pct("oxygen") + t2.gas_pct("nitrogen"));
    assert!((ratio_o2 - 0.40).abs() < 1e-3);

    // Long simulation drains cleanly to exact 0.0, never negative or NaN.
    for _ in 0..2000 {
        step_atmosphere_and_fire(&mut grids[3], 1.0 / 32.0, &cfg, None);
    }
    let drained = grids[3].get(1, 1).unwrap();
    assert_eq!(drained.gas_pct("oxygen"), 0.0);
    assert_eq!(drained.gas_pct("nitrogen"), 0.0);
    assert!(drained.gases.values().all(|v| v.is_finite() && *v >= 0.0));
}

#[test]
fn deep_scar_conduit_reliability_attenuates_power_and_rewards_redundant_routing() {
    let ship_pid = PersistentId(70);
    // 5x5 interior with a single corridor connecting Reactor (1,1) -> Corridor (2,1) -> LifeSupport (3,1)
    let make_single_path = |scar_level: u8| {
        let mut g = ShipInteriorGrid {
            width: 5,
            height: 3,
            tiles: vec![ShipTile::new(TileKind::HullWall); 15],
        };
        for x in 1..=3 {
            let mut t = ShipTile::new(TileKind::Floor);
            t.set_gas_pct("oxygen", 0.0);
            *g.get_mut(x, 1).unwrap() = t;
        }
        g.get_mut(2, 1).unwrap().deep_scar_level = scar_level;
        g
    };

    let reactor = make_submodule(ship_pid, SubmoduleCategory::Reactor, GridPos(1, 1), 0.0);
    let ls = make_submodule(
        ship_pid,
        SubmoduleCategory::LifeSupport,
        GridPos(3, 1),
        16.0,
    );
    let subs = vec![&reactor, &ls];

    let mut clean_grid = make_single_path(0);
    recompute_ship_power(&mut clean_grid, Some(ship_pid), &subs);
    let clean_rel = compute_ship_power_reliability(&clean_grid, Some(ship_pid), &subs);
    assert_eq!(clean_rel[clean_grid.index(3, 1).unwrap()], 1.0);
    step_life_support(&mut clean_grid, Some(ship_pid), &subs, 1.0);
    let clean_o2 = clean_grid.get(3, 1).unwrap().gas_pct("oxygen");

    for lv in 1..=3_u8 {
        let mut scarred_grid = make_single_path(lv);
        recompute_ship_power(&mut scarred_grid, Some(ship_pid), &subs);
        let rel = compute_ship_power_reliability(&scarred_grid, Some(ship_pid), &subs);
        let expected_rel = DEEP_SCAR_CONDUIT_RELIABILITY_MULTS[usize::from(lv)];
        assert!(
            (rel[scarred_grid.index(3, 1).unwrap()] - expected_rel).abs() < 1e-4,
            "Lv.{lv} conduit reliability mismatch"
        );
        step_life_support(&mut scarred_grid, Some(ship_pid), &subs, 1.0);
        let got_o2 = scarred_grid.get(3, 1).unwrap().gas_pct("oxygen");
        assert!(
            (got_o2 - clean_o2 * expected_rel).abs() < 1e-3,
            "Lv.{lv} LifeSupport output {got_o2} expected {}",
            clean_o2 * expected_rel
        );
    }

    // Redundant unscarred bypass corridor restores full 1.0 reliability!
    let mut bypass_grid = ShipInteriorGrid {
        width: 5,
        height: 4,
        tiles: vec![ShipTile::new(TileKind::HullWall); 20],
    };
    for x in 1..=3 {
        *bypass_grid.get_mut(x, 1).unwrap() = ShipTile::new(TileKind::Floor);
        *bypass_grid.get_mut(x, 2).unwrap() = ShipTile::new(TileKind::Floor);
    }
    bypass_grid.get_mut(2, 1).unwrap().deep_scar_level = 3;
    recompute_ship_power(&mut bypass_grid, Some(ship_pid), &subs);
    let bypass_rel = compute_ship_power_reliability(&bypass_grid, Some(ship_pid), &subs);
    assert_eq!(bypass_rel[bypass_grid.index(3, 1).unwrap()], 1.0);

    // Conduit sever fragility: Lv.2 scarred tile severs at lower energy than unscarred tile.
    let ship_tf = SpaceTransform::default();
    let mut no_subs: Vec<(&PersistentId, &mut Submodule)> = Vec::new();
    let mut unscarred_ray = build_armored_box_grid(5, 3, 100.0);
    let mut scarred_ray = build_armored_box_grid(5, 3, 100.0);
    scarred_ray.get_mut(3, 1).unwrap().deep_scar_level = 2;
    let entry_world = hardpoint_world_position(&ship_tf, &unscarred_ray, GridPos(3, 1));
    // Energy 3.0 is below KINETIC_CONDUIT_SEVER_THRESHOLD (4.0), but above Lv.2 threshold (2.0).
    apply_projectile_interior_raycast_with_scar(
        ship_pid,
        &mut unscarred_ray,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        3.0,
        1.0,
        0.0,
        DamageProfile::Kinetic,
        &mut no_subs,
        None,
        15.0,
    );
    apply_projectile_interior_raycast_with_scar(
        ship_pid,
        &mut scarred_ray,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        3.0,
        1.0,
        0.0,
        DamageProfile::Kinetic,
        &mut no_subs,
        None,
        15.0,
    );
    assert!(unscarred_ray.get(3, 1).unwrap().conduit_intact);
    assert!(!scarred_ray.get(3, 1).unwrap().conduit_intact);
}

#[cfg(feature = "dev-tools")]
#[test]
fn clear_tile_hazards_preserves_deep_scar_level_and_stress() {
    use project_horizon::systems::{DevHazardAction, apply_dev_hazard_action};

    let mut grid = build_armored_box_grid(4, 4, 100.0);
    {
        let t = grid.get_mut(1, 1).unwrap();
        t.deep_scar_level = 2;
        t.scar_stress = 0.65;
        t.breach_severity = 0.8;
        t.fire_intensity = 75.0;
        t.conduit_intact = false;
        t.gases.clear();
    }

    assert!(apply_dev_hazard_action(
        &mut grid,
        GridPos(1, 1),
        &DevHazardAction::ClearTileHazards
    ));

    let t = grid.get(1, 1).unwrap();
    assert_eq!(t.breach_severity, 0.0);
    assert_eq!(t.fire_intensity, 0.0);
    assert!(t.conduit_intact);
    assert_eq!(t.gas_pct("oxygen"), 100.0);
    assert_eq!(t.deep_scar_level, 2);
    assert!((t.scar_stress - 0.65).abs() < 1e-6);
}

#[test]
fn deep_scar_simulation_is_deterministic_across_speeds_and_frozen_on_pause() {
    let run_scenario = |speed: u8, paused: bool, ticks: usize| -> (u8, f32, f32, f32) {
        let mut app = setup_sim_app(speed, paused);
        let ship_pid = PersistentId(80);
        let mut grid = build_armored_box_grid(5, 5, 100.0);
        {
            let t = grid.get_mut(2, 2).unwrap();
            t.fire_intensity = 90.0;
            t.breach_severity = 0.6;
        }
        // Prevent fire growth/venting from extinguishing immediately so stress accumulates cleanly.
        let cfg = AtmosphereFireConfig {
            breach_vent_proportional_rate: 0.0,
            breach_vent_base_rate: 0.0,
            fire_o2_consumption_at_max: 0.0,
            ..Default::default()
        };
        app.insert_resource(cfg);
        let ship_ent = spawn_test_ship(&mut app, ship_pid, grid, SpaceTransform::default(), None);
        for _ in 0..ticks {
            app.update();
        }
        let g = app.world().get::<ShipInteriorGrid>(ship_ent).unwrap();
        let t = g.get(2, 2).unwrap();
        (
            t.deep_scar_level,
            t.scar_stress,
            t.integrity,
            t.gas_pct("oxygen"),
        )
    };

    let (p_lv, p_stress, p_int, p_o2) = run_scenario(1, true, 32);
    assert_eq!(p_lv, 0);
    assert_eq!(p_stress, 0.0);
    assert_eq!(p_int, 60.0);
    assert_eq!(p_o2, 100.0);

    // Verify SetSimClock command transitions work cleanly.
    let mut app_clk = setup_sim_app(1, true);
    app_clk.world_mut().write_message(SetSimClock::SetSpeed {
        multiplier: 4,
        unpause: true,
    });
    app_clk.update();
    let clk = app_clk.world().resource::<SimClock>();
    assert_eq!(clk.speed_multiplier, 4);
    assert!(!clk.paused);

    // 1x * 160 ticks == 4x * 40 ticks == 16x * 10 ticks == 5.0s simulated time.
    let s1 = run_scenario(1, false, 160);
    let s4 = run_scenario(4, false, 40);
    let s16 = run_scenario(16, false, 10);
    assert_eq!(s1, s4, "1x and 4x must match bit-for-bit");
    assert_eq!(s1, s16, "1x and 16x must match bit-for-bit");
    assert!(
        s1.0 >= 1,
        "5.0s of intense fire + breach should inflict a scar"
    );
}

#[test]
fn ship_tile_scar_stress_serde_round_trip_and_legacy_ron() {
    let mut tile = ShipTile::new(TileKind::Floor);
    tile.deep_scar_level = 2;
    tile.scar_stress = 0.42;
    tile.integrity = 40.0;
    tile.set_gas_pct("oxygen", 75.0);

    let ron_str = ron::to_string(&tile).expect("serialize ShipTile to RON");
    let from_ron: ShipTile = ron::from_str(&ron_str).expect("deserialize ShipTile from RON");
    assert_eq!(from_ron.deep_scar_level, 2);
    assert!((from_ron.scar_stress - 0.42).abs() < 1e-6);
    assert_eq!(from_ron.integrity, 40.0);

    let bin = bincode::serde::encode_to_vec(&tile, bincode::config::standard())
        .expect("serialize ShipTile to bincode");
    let (from_bin, len): (ShipTile, usize) =
        bincode::serde::decode_from_slice(&bin, bincode::config::standard())
            .expect("deserialize ShipTile from bincode");
    assert_eq!(len, bin.len());
    assert_eq!(from_bin.deep_scar_level, 2);
    assert!((from_bin.scar_stress - 0.42).abs() < 1e-6);

    // Legacy RON omitting scar_stress defaults cleanly to 0.0.
    let legacy_ron = r#"(
        kind: HullWall,
        door_open: false,
        gases: {},
        fire_intensity: 0.0,
        power_connected: false,
        conduit_intact: false,
        breach_severity: 0.0,
        deep_scar_level: 1,
        submodule_id: None,
        integrity: 90.0,
        max_integrity: 120.0,
        armor: 25.0,
    )"#;
    let decoded: ShipTile = ron::from_str(legacy_ron).expect("legacy RON omitting scar_stress");
    assert_eq!(decoded.deep_scar_level, 1);
    assert_eq!(decoded.scar_stress, 0.0);

    // Non-finite / negative stress never corrupts state.
    let mut edge = ShipTile::new(TileKind::Floor);
    assert_eq!(edge.add_scar_stress(f32::NAN), 0);
    assert_eq!(edge.add_scar_stress(f32::INFINITY), 0);
    assert_eq!(edge.add_scar_stress(-5.0), 0);
    assert_eq!(edge.deep_scar_level, 0);
    assert_eq!(edge.scar_stress, 0.0);

    // DataRegistry sanity check: default catalog loads cleanly alongside new scar code.
    let _registry = DataRegistry::load_default().expect("load default catalog");
}
