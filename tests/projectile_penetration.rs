use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    BezierFlightPlan, DamageProfile, GridPos, GridSize, HullClass, PersistentId, Projectile,
    ShieldArcs, ShipHull, ShipInteriorGrid, ShipTile, SpaceTransform, SpaceVelocity, Submodule,
    SubmoduleCategory, ThermalState, TileKind, WeaponRole,
};
use project_horizon::resources::{DataRegistry, SimClock};
use project_horizon::systems::{
    SetSimClock, SimPlugin, TILE_WORLD_SIZE, apply_projectile_interior_raycast,
    hardpoint_world_position, raycast_grid_cells, world_to_grid_ray,
};
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};
use std::time::Duration;

fn build_armored_box_grid(width: u16, height: u16, oxygen_pct: f32) -> ShipInteriorGrid {
    let mut tiles = Vec::with_capacity(usize::from(width) * usize::from(height));
    for y in 0..height {
        for x in 0..width {
            let is_border = x == 0 || y == 0 || x + 1 == width || y + 1 == height;
            let kind = if is_border {
                TileKind::HullWall
            } else {
                TileKind::Floor
            };
            let mut tile = ShipTile::new(kind);
            if kind.is_pressurized() && oxygen_pct > 0.0 {
                tile.set_gas_pct("oxygen", oxygen_pct);
            }
            if kind.supports_conduit() {
                tile.power_connected = true;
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

fn make_submodule(ship_pid: PersistentId, grid_pos: GridPos, health: f32) -> Submodule {
    Submodule {
        def_id: "cargo_rack_standard".to_string(),
        display_name: "Test Rack".to_string(),
        manufacturer_id: "civilian_contractors".to_string(),
        category: SubmoduleCategory::CargoBay,
        ship_id: ship_pid,
        grid_pos,
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: 0.0,
        power_draw_mw: 0.5,
        gas_generation: HashMap::new(),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: None,
        active: true,
        power_shed: false,
        health,
        thermal: ThermalState::default(),
    }
}

fn setup_sim_app(paused: bool, speed_multiplier: u8) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(SimPlugin)
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 32.0,
        )));
    app.update();
    app.world_mut().write_message(SetSimClock::SetSpeed {
        multiplier: speed_multiplier,
        unpause: !paused,
    });
    if paused {
        app.world_mut().write_message(SetSimClock::SetPaused(true));
    }
    app.update();
    app
}

fn spawn_test_ship(
    app: &mut App,
    ship_pid: PersistentId,
    grid: ShipInteriorGrid,
    tf: SpaceTransform,
    shields: Option<ShieldArcs>,
) -> Entity {
    let hull = ShipHull {
        hull_id: "test_hull".to_string(),
        display_name: "Test Hull".to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        hull_class: HullClass::LightCourier,
        base_hull_hp: 500.0,
        current_hull_hp: 500.0,
        mass_tons: 180.0,
        hardpoints: Vec::new(),
    };
    let ent = app
        .world_mut()
        .spawn((
            ship_pid,
            hull,
            grid,
            tf,
            SpaceVelocity::default(),
            BezierFlightPlan::default(),
        ))
        .id();
    if let Some(s) = shields {
        app.world_mut().entity_mut(ent).insert(s);
    }
    ent
}

#[test]
fn ship_tile_new_sets_integrity_and_armor_defaults_per_tile_kind() {
    let wall = ShipTile::new(TileKind::HullWall);
    let hp = ShipTile::new(TileKind::Hardpoint);
    let door = ShipTile::new(TileKind::BulkheadDoor);
    let airlock = ShipTile::new(TileKind::Airlock);
    let floor = ShipTile::new(TileKind::Floor);
    let corridor = ShipTile::new(TileKind::Corridor);

    assert!(wall.armor > 0.0 && wall.integrity == wall.max_integrity && wall.max_integrity > 0.0);
    assert!(hp.armor >= wall.armor && hp.integrity == hp.max_integrity);
    assert!(airlock.armor > 0.0 && airlock.armor < wall.armor);
    assert!(door.armor > 0.0 && door.armor < wall.armor);
    assert_eq!(floor.armor, 0.0);
    assert_eq!(corridor.armor, 0.0);
    assert!(floor.integrity == floor.max_integrity && floor.max_integrity > 0.0);
    assert!(corridor.integrity == corridor.max_integrity && corridor.max_integrity > 0.0);
    assert!(wall.max_integrity > floor.max_integrity);
    assert_eq!(wall.deep_scar_level, 0);
}

#[test]
fn world_to_grid_ray_inverts_translation_and_rotation_and_rejects_invalid_inputs() {
    let grid = build_armored_box_grid(8, 6, 100.0);
    let ship_tf = SpaceTransform {
        x: 240.0,
        y: -120.0,
        rotation: FRAC_PI_2,
    };

    let tile_pos = GridPos(2, 1);
    let world_center = hardpoint_world_position(&ship_tf, &grid, tile_pos);
    // World +Y maps to local +X when ship is rotated +90 deg.
    let (origin, dir) =
        world_to_grid_ray(world_center, [0.0, 2.0], &ship_tf, &grid).expect("valid ray");
    assert!((origin[0] - 2.5).abs() < 1e-3, "origin={origin:?}");
    assert!((origin[1] - 1.5).abs() < 1e-3, "origin={origin:?}");
    assert!((dir[0] - 1.0).abs() < 1e-4, "dir={dir:?}");
    assert!(dir[1].abs() < 1e-4, "dir={dir:?}");

    // Zero-length and non-finite inputs safely return None.
    assert!(world_to_grid_ray(world_center, [0.0, 0.0], &ship_tf, &grid).is_none());
    assert!(world_to_grid_ray(world_center, [f32::NAN, 1.0], &ship_tf, &grid).is_none());
    assert!(world_to_grid_ray([f64::INFINITY, 0.0], [1.0, 0.0], &ship_tf, &grid).is_none());
    let bad_tf = SpaceTransform {
        x: f64::NAN,
        y: 0.0,
        rotation: 0.0,
    };
    assert!(world_to_grid_ray(world_center, [1.0, 0.0], &bad_tf, &grid).is_none());
    let empty_grid = ShipInteriorGrid {
        width: 0,
        height: 0,
        tiles: Vec::new(),
    };
    assert!(world_to_grid_ray(world_center, [1.0, 0.0], &ship_tf, &empty_grid).is_none());
}

#[test]
fn raycast_grid_cells_is_bounded_and_safe_for_u16_max_and_zero_length_directions() {
    let cells = raycast_grid_cells([6.0, 2.5], [-1.0, 0.0], 6, 5);
    assert_eq!(
        cells,
        vec![
            GridPos(5, 2),
            GridPos(4, 2),
            GridPos(3, 2),
            GridPos(2, 2),
            GridPos(1, 2),
            GridPos(0, 2),
        ]
    );

    // Zero-length / NaN / zero-sized / out-of-bounds rays return empty.
    assert!(raycast_grid_cells([1.0, 1.0], [0.0, 0.0], 6, 5).is_empty());
    assert!(raycast_grid_cells([1.0, 1.0], [f32::NAN, 0.0], 6, 5).is_empty());
    assert!(raycast_grid_cells([f32::INFINITY, 1.0], [1.0, 0.0], 6, 5).is_empty());
    assert!(raycast_grid_cells([1.0, 1.0], [1.0, 0.0], 0, 5).is_empty());
    assert!(raycast_grid_cells([-2.0, -2.0], [-1.0, 0.0], 6, 5).is_empty());

    // u16::MAX bounds must not overflow or runaway-loop.
    let huge = raycast_grid_cells([0.0, 0.5], [1.0, 0.0], u16::MAX, u16::MAX);
    assert!(!huge.is_empty());
    assert!(huge.len() <= 4096);
    assert_eq!(huge[0], GridPos(0, 0));
}

#[test]
fn fixed_anti_large_penetrates_exterior_armor_while_point_defense_is_blocked() {
    let ship_pid = PersistentId(1);
    let ship_tf = SpaceTransform::default();
    let mut pd_grid = build_armored_box_grid(8, 5, 100.0);
    let mut heavy_grid = build_armored_box_grid(8, 5, 100.0);

    let entry_world = hardpoint_world_position(&ship_tf, &pd_grid, GridPos(7, 2));
    let mut no_subs: Vec<(&PersistentId, &mut Submodule)> = Vec::new();

    // Equal raw damage (20.0) isolates armor_penetration (PointDefense 0.10 vs Fixed AntiLarge 0.80).
    let pd_report = apply_projectile_interior_raycast(
        ship_pid,
        &mut pd_grid,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        20.0,
        0.10,
        DamageProfile::Kinetic,
        &mut no_subs,
        None,
        15.0,
    );
    let heavy_report = apply_projectile_interior_raycast(
        ship_pid,
        &mut heavy_grid,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        20.0,
        0.80,
        DamageProfile::Kinetic,
        &mut no_subs,
        None,
        15.0,
    );

    assert_eq!(pd_report.tiles_hit, vec![GridPos(7, 2)]);
    assert_eq!(pd_report.breaches_caused, 0);
    assert_eq!(pd_grid.get(6, 2).unwrap().integrity, 60.0);

    assert!(heavy_report.tiles_hit.len() >= 3);
    assert!(heavy_report.tiles_hit.contains(&GridPos(6, 2)));
    assert!(heavy_grid.get(6, 2).unwrap().integrity < 60.0);
    assert!(heavy_report.breaches_caused >= 1);
}

#[test]
fn kinetic_severs_conduits_while_thermal_ignites_fire_respecting_oxidizer() {
    let registry = DataRegistry::load_default().expect("load default catalog");
    let ship_pid = PersistentId(1);
    let ship_tf = SpaceTransform::default();

    let mut kin_grid = build_armored_box_grid(8, 5, 100.0);
    let mut thm_o2_grid = build_armored_box_grid(8, 5, 100.0);
    let mut thm_n2_grid = build_armored_box_grid(8, 5, 0.0);
    for y in 1..4 {
        for x in 1..7 {
            thm_n2_grid
                .get_mut(x, y)
                .unwrap()
                .set_gas_pct("nitrogen", 100.0);
        }
    }

    let entry_world = hardpoint_world_position(&ship_tf, &kin_grid, GridPos(7, 2));
    let mut no_subs: Vec<(&PersistentId, &mut Submodule)> = Vec::new();

    let kin_report = apply_projectile_interior_raycast(
        ship_pid,
        &mut kin_grid,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        28.0,
        0.70,
        DamageProfile::Kinetic,
        &mut no_subs,
        Some(&registry.gases),
        15.0,
    );
    let thm_o2_report = apply_projectile_interior_raycast(
        ship_pid,
        &mut thm_o2_grid,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        28.0,
        0.70,
        DamageProfile::Thermal,
        &mut no_subs,
        Some(&registry.gases),
        15.0,
    );
    let thm_n2_report = apply_projectile_interior_raycast(
        ship_pid,
        &mut thm_n2_grid,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        28.0,
        0.70,
        DamageProfile::Thermal,
        &mut no_subs,
        Some(&registry.gases),
        15.0,
    );

    let kin_floor = kin_grid.get(6, 2).unwrap();
    let thm_o2_floor = thm_o2_grid.get(6, 2).unwrap();
    let thm_n2_floor = thm_n2_grid.get(6, 2).unwrap();

    // Kinetic severs conduit and causes less fire than Thermal.
    assert!(!kin_floor.conduit_intact);
    assert!(kin_report.conduits_severed >= 1);
    assert!(thm_o2_floor.conduit_intact);
    assert_eq!(thm_o2_report.conduits_severed, 0);

    // Thermal ignites strong fire in oxygenated tile, none in pure N2.
    assert!(thm_o2_floor.fire_intensity > kin_floor.fire_intensity);
    assert!(thm_o2_floor.fire_intensity >= 20.0);
    assert!(thm_o2_report.fires_ignited >= 1);
    assert_eq!(thm_n2_floor.fire_intensity, 0.0);
    assert_eq!(thm_n2_report.fires_ignited, 0);

    // A single moderate 28.0-energy hit does not yet cross the Deep Scar threshold.
    for tile in &kin_grid.tiles {
        assert_eq!(tile.deep_scar_level, 0);
    }
    for tile in &thm_o2_grid.tiles {
        assert_eq!(tile.deep_scar_level, 0);
    }
}

#[test]
fn penetrating_shot_damages_tile_and_submodule_and_clamps_bounds() {
    let ship_pid = PersistentId(1);
    let sub_pid = PersistentId(42);
    let ship_tf = SpaceTransform::default();
    let mut grid = build_armored_box_grid(6, 5, 100.0);
    grid.get_mut(4, 2).unwrap().submodule_id = Some(sub_pid);

    let mut sub = make_submodule(ship_pid, GridPos(4, 2), 15.0);
    let mut subs = vec![(&sub_pid, &mut sub)];
    let entry_world = hardpoint_world_position(&ship_tf, &grid, GridPos(5, 2));

    let report = apply_projectile_interior_raycast(
        ship_pid,
        &mut grid,
        &ship_tf,
        entry_world,
        [-1.0, 0.0],
        500.0,
        0.95,
        DamageProfile::Thermal,
        &mut subs,
        None,
        15.0,
    );

    assert!(report.submodules_damaged.contains(&sub_pid));
    assert!(sub.health >= 0.0 && sub.health < 15.0);
    assert!(report.scars_inflicted >= 1);
    for tile in &grid.tiles {
        assert!(tile.integrity >= 0.0);
        assert!(tile.integrity <= tile.effective_max_integrity());
        assert!((0.0..=1.0).contains(&tile.breach_severity));
        assert!((0.0..=100.0).contains(&tile.fire_intensity));
        assert!(tile.deep_scar_level <= 3);
    }
}

#[test]
fn shield_absorbed_and_zero_damage_projectiles_do_not_penetrate() {
    let mut app = setup_sim_app(false, 1);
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
        Some(ShieldArcs::uniform(120.0, 0.0, 5.0)),
    );
    // Power the ship's shield array via real Reactor + Shield submodules so sync_ship_shield_arcs retains capacity.
    app.world_mut().spawn((
        PersistentId(11),
        Submodule {
            def_id: "aegis_reactor_s1".to_string(),
            display_name: "Test Reactor".to_string(),
            manufacturer_id: "aegis_vanguard".to_string(),
            category: SubmoduleCategory::Reactor,
            ship_id: ship_pid,
            grid_pos: GridPos(2, 2),
            footprint: GridSize {
                width: 1,
                height: 1,
            },
            power_output_mw: 18.0,
            power_draw_mw: 0.0,
            gas_generation: HashMap::new(),
            gas_scrubbing: HashMap::new(),
            supports_automation: false,
            hardpoint_id: None,
            active: true,
            power_shed: false,
            health: 100.0,
            thermal: ThermalState::default(),
        },
    ));
    app.world_mut().spawn((
        PersistentId(12),
        Submodule {
            def_id: "aegis_shield_s1".to_string(),
            display_name: "Test Shield".to_string(),
            manufacturer_id: "aegis_vanguard".to_string(),
            category: SubmoduleCategory::Shield,
            ship_id: ship_pid,
            grid_pos: GridPos(3, 2),
            footprint: GridSize {
                width: 1,
                height: 1,
            },
            power_output_mw: 0.0,
            power_draw_mw: 4.5,
            gas_generation: HashMap::new(),
            gas_scrubbing: HashMap::new(),
            supports_automation: false,
            hardpoint_id: None,
            active: true,
            power_shed: false,
            health: 100.0,
            thermal: ThermalState::default(),
        },
    ));

    // 1. Fully shield-absorbed projectile with zero bleed-through.
    app.world_mut().spawn((
        PersistentId(100),
        Projectile {
            owner_id: PersistentId(99),
            source_weapon_id: PersistentId(98),
            target_id: Some(ship_pid),
            damage_profile: DamageProfile::Thermal,
            weapon_role: WeaponRole::AntiLargeCraft,
            x: ship_x + f64::from(TILE_WORLD_SIZE) * 3.5,
            y: 0.0,
            vx: -800.0,
            vy: 0.0,
            damage: 40.0,
            armor_penetration: 0.90,
            scar_impulse: 0.5,
            shield_penetration_mult: 0.0,
            shield_drain_mult: 1.0,
            heat_impulse: 0.0,
            remaining_range: 500.0,
            is_guided_ordnance: false,
            ordnance_hp: 0.0,
        },
    ));
    // 2. Zero-damage projectile even after shields might drop.
    app.world_mut().spawn((
        PersistentId(101),
        Projectile {
            owner_id: PersistentId(99),
            source_weapon_id: PersistentId(97),
            target_id: Some(ship_pid),
            damage_profile: DamageProfile::Kinetic,
            weapon_role: WeaponRole::AntiLargeCraft,
            x: ship_x + f64::from(TILE_WORLD_SIZE) * 3.5,
            y: 0.0,
            vx: -800.0,
            vy: 0.0,
            damage: 0.0,
            armor_penetration: 1.0,
            scar_impulse: 0.5,
            shield_penetration_mult: 1.0,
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

    let shields = app.world().get::<ShieldArcs>(ship_ent).unwrap();
    assert!(
        (shields.fore.current - 80.0).abs() < 1e-3,
        "expected fore shield to absorb 40.0 damage (120 -> 80), got {}/{}",
        shields.fore.current,
        shields.fore.max
    );
    let hull = app.world().get::<ShipHull>(ship_ent).unwrap();
    assert_eq!(hull.current_hull_hp, 500.0);
    let grid = app.world().get::<ShipInteriorGrid>(ship_ent).unwrap();
    for tile in &grid.tiles {
        assert_eq!(tile.integrity, tile.max_integrity);
        assert_eq!(tile.breach_severity, 0.0);
        assert_eq!(tile.fire_intensity, 0.0);
        assert_eq!(tile.deep_scar_level, 0);
    }
}

#[derive(Debug, Clone, PartialEq)]
struct PenetrationSnapshot {
    hull_hp: f32,
    tile_integrities: Vec<f32>,
    tile_breaches: Vec<f32>,
    tile_fires: Vec<f32>,
    tile_conduits: Vec<bool>,
    sub_health: f32,
}

fn run_penetration_sim(speed_multiplier: u8, ticks: usize) -> PenetrationSnapshot {
    let mut app = setup_sim_app(true, 1);
    let ship_pid = PersistentId(20);
    let sub_pid = PersistentId(21);
    let mut grid = build_armored_box_grid(8, 5, 100.0);
    grid.get_mut(5, 2).unwrap().submodule_id = Some(sub_pid);

    let ship_tf = SpaceTransform {
        x: 2000.0,
        y: -150.0,
        rotation: FRAC_PI_4,
    };
    let ship_ent = spawn_test_ship(&mut app, ship_pid, grid, ship_tf, None);
    let sub_ent = app
        .world_mut()
        .spawn((sub_pid, make_submodule(ship_pid, GridPos(5, 2), 100.0)))
        .id();

    let (sin_r, cos_r) = ship_tf.rotation.sin_cos();
    let start_dist = f64::from(TILE_WORLD_SIZE) * 5.0;
    app.world_mut().spawn((
        PersistentId(200),
        Projectile {
            owner_id: PersistentId(99),
            source_weapon_id: PersistentId(98),
            target_id: Some(ship_pid),
            damage_profile: DamageProfile::Kinetic,
            weapon_role: WeaponRole::AntiLargeCraft,
            x: ship_tf.x + f64::from(cos_r) * start_dist,
            y: ship_tf.y + f64::from(sin_r) * start_dist,
            vx: -cos_r * 800.0,
            vy: -sin_r * 800.0,
            damage: 45.0,
            armor_penetration: 0.80,
            scar_impulse: 0.5,
            shield_penetration_mult: 0.25,
            shield_drain_mult: 1.0,
            heat_impulse: 0.0,
            remaining_range: 600.0,
            is_guided_ordnance: false,
            ordnance_hp: 0.0,
        },
    ));

    app.world_mut().write_message(SetSimClock::SetSpeed {
        multiplier: speed_multiplier,
        unpause: true,
    });
    app.update();

    for _ in 0..ticks {
        app.update();
    }

    let hull_hp = app
        .world()
        .get::<ShipHull>(ship_ent)
        .unwrap()
        .current_hull_hp;
    let grid = app.world().get::<ShipInteriorGrid>(ship_ent).unwrap();
    let sub_health = app.world().get::<Submodule>(sub_ent).unwrap().health;

    PenetrationSnapshot {
        hull_hp,
        tile_integrities: grid.tiles.iter().map(|t| t.integrity).collect(),
        tile_breaches: grid.tiles.iter().map(|t| t.breach_severity).collect(),
        tile_fires: grid.tiles.iter().map(|t| t.fire_intensity).collect(),
        tile_conduits: grid.tiles.iter().map(|t| t.conduit_intact).collect(),
        sub_health,
    }
}

#[test]
fn headless_sim_penetration_deterministic_across_1x_4x_16x_paused_and_rotated_ship() {
    let s1 = run_penetration_sim(1, 32);
    let s4 = run_penetration_sim(4, 8);
    let s16 = run_penetration_sim(16, 2);

    // Raycast-owned fields must match bit-identically across 1x, 4x, and 16x.
    // (`tile_fires` is subsequently stepped by `interior_simulation_system` on per-tick
    // batch boundaries when a separate system mutates atmosphere; exact fire ignition
    // determinism across 1x/4x/16x is tested directly in `space_flight_raycast_ignition_deterministic_across_1x_4x_16x`.)
    assert_eq!(s1.hull_hp, s4.hull_hp);
    assert_eq!(s1.hull_hp, s16.hull_hp);
    assert_eq!(s1.tile_integrities, s4.tile_integrities);
    assert_eq!(s1.tile_integrities, s16.tile_integrities);
    assert_eq!(s1.tile_breaches, s4.tile_breaches);
    assert_eq!(s1.tile_breaches, s16.tile_breaches);
    assert_eq!(s1.tile_conduits, s4.tile_conduits);
    assert_eq!(s1.tile_conduits, s16.tile_conduits);
    assert_eq!(s1.sub_health, s4.sub_health);
    assert_eq!(s1.sub_health, s16.sub_health);
    assert!(s1.hull_hp < 500.0, "expected hull damage on impact");
    assert!(
        s1.sub_health < 100.0,
        "expected submodule damage along rotated ray"
    );
    assert!(
        s1.tile_conduits.iter().any(|intact| !intact),
        "expected kinetic shot to sever at least one conduit"
    );
    assert!(
        s1.tile_breaches.iter().any(|&b| b > 0.0),
        "expected breach severity on penetrated tiles"
    );

    // Paused (0x) freezes projectile cleanly with zero interior damage.
    let mut paused_app = setup_sim_app(true, 16);
    assert!(paused_app.world().resource::<SimClock>().paused);
    let ship_pid = PersistentId(30);
    let ship_ent = spawn_test_ship(
        &mut paused_app,
        ship_pid,
        build_armored_box_grid(6, 5, 100.0),
        SpaceTransform {
            x: 2000.0,
            y: 0.0,
            rotation: 0.0,
        },
        None,
    );
    paused_app.world_mut().spawn((
        PersistentId(300),
        Projectile {
            owner_id: PersistentId(99),
            source_weapon_id: PersistentId(98),
            target_id: Some(ship_pid),
            damage_profile: DamageProfile::Thermal,
            weapon_role: WeaponRole::AntiLargeCraft,
            x: 2000.0 + f64::from(TILE_WORLD_SIZE) * 2.0,
            y: 0.0,
            vx: -800.0,
            vy: 0.0,
            damage: 50.0,
            armor_penetration: 0.85,
            scar_impulse: 0.5,
            shield_penetration_mult: 1.0,
            shield_drain_mult: 1.0,
            heat_impulse: 0.0,
            remaining_range: 500.0,
            is_guided_ordnance: false,
            ordnance_hp: 0.0,
        },
    ));
    for _ in 0..16 {
        paused_app.update();
    }
    let grid = paused_app
        .world()
        .get::<ShipInteriorGrid>(ship_ent)
        .unwrap();
    for tile in &grid.tiles {
        assert_eq!(tile.integrity, tile.max_integrity);
        assert_eq!(tile.breach_severity, 0.0);
        assert_eq!(tile.fire_intensity, 0.0);
    }
}

fn run_isolated_space_flight_raycast(speed_multiplier: u8, ticks: usize) -> PenetrationSnapshot {
    use project_horizon::resources::PersistentIdGenerator;
    use project_horizon::systems::{AtmosphereFireConfig, SpaceFlightConfig, space_flight_system};

    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .init_resource::<SimClock>()
        .init_resource::<PersistentIdGenerator>()
        .init_resource::<SpaceFlightConfig>()
        .init_resource::<AtmosphereFireConfig>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 32.0,
        )))
        .add_systems(FixedUpdate, space_flight_system);

    app.world_mut().resource_mut::<SimClock>().paused = false;
    app.world_mut().resource_mut::<SimClock>().speed_multiplier = speed_multiplier;

    let ship_pid = PersistentId(40);
    let sub_pid = PersistentId(41);
    let mut grid = build_armored_box_grid(8, 5, 100.0);
    grid.get_mut(5, 2).unwrap().submodule_id = Some(sub_pid);
    let ship_tf = SpaceTransform {
        x: 500.0,
        y: -200.0,
        rotation: FRAC_PI_4,
    };
    let ship_ent = spawn_test_ship(&mut app, ship_pid, grid, ship_tf, None);
    let sub_ent = app
        .world_mut()
        .spawn((sub_pid, make_submodule(ship_pid, GridPos(5, 2), 100.0)))
        .id();
    let (sin_r, cos_r) = ship_tf.rotation.sin_cos();
    let start_dist = f64::from(TILE_WORLD_SIZE) * 5.0;
    app.world_mut().spawn((
        PersistentId(400),
        Projectile {
            owner_id: PersistentId(99),
            source_weapon_id: PersistentId(98),
            target_id: Some(ship_pid),
            damage_profile: DamageProfile::Thermal,
            weapon_role: WeaponRole::AntiLargeCraft,
            x: ship_tf.x + f64::from(cos_r) * start_dist,
            y: ship_tf.y + f64::from(sin_r) * start_dist,
            vx: -cos_r * 800.0,
            vy: -sin_r * 800.0,
            damage: 45.0,
            armor_penetration: 0.80,
            scar_impulse: 0.5,
            shield_penetration_mult: 0.25,
            shield_drain_mult: 1.0,
            heat_impulse: 0.0,
            remaining_range: 600.0,
            is_guided_ordnance: false,
            ordnance_hp: 0.0,
        },
    ));

    for _ in 0..ticks {
        app.update();
    }

    let hull_hp = app
        .world()
        .get::<ShipHull>(ship_ent)
        .unwrap()
        .current_hull_hp;
    let grid = app.world().get::<ShipInteriorGrid>(ship_ent).unwrap();
    let sub_health = app.world().get::<Submodule>(sub_ent).unwrap().health;
    PenetrationSnapshot {
        hull_hp,
        tile_integrities: grid.tiles.iter().map(|t| t.integrity).collect(),
        tile_breaches: grid.tiles.iter().map(|t| t.breach_severity).collect(),
        tile_fires: grid.tiles.iter().map(|t| t.fire_intensity).collect(),
        tile_conduits: grid.tiles.iter().map(|t| t.conduit_intact).collect(),
        sub_health,
    }
}

#[test]
fn space_flight_raycast_ignition_deterministic_across_1x_4x_16x() {
    let s1 = run_isolated_space_flight_raycast(1, 32);
    let s4 = run_isolated_space_flight_raycast(4, 8);
    let s16 = run_isolated_space_flight_raycast(16, 2);

    assert_eq!(s1, s4, "1x and 4x thermal raycast diverged");
    assert_eq!(s1, s16, "1x and 16x thermal raycast diverged");
    assert!(s1.tile_fires.iter().any(|&f| f >= 20.0));
}
