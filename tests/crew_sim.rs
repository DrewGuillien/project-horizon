use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    CrewExertion, CrewLocation, CrewMember, CrewOrder, CrewRank, Department, GridPos, GridSize,
    PersistentId, ShipInteriorGrid, ShipTile, Submodule, SubmoduleCategory, TileKind,
};
use project_horizon::resources::SimClock;
use project_horizon::systems::{CrewSimConfig, SimPlugin, find_crew_path, step_crew_o2_and_health};
use std::collections::{HashMap, HashSet};

fn make_sim_tile(kind: TileKind, door_open: bool, oxygen_pct: f32) -> ShipTile {
    let mut gases = HashMap::new();
    if oxygen_pct > 0.0 {
        gases.insert("oxygen".to_string(), oxygen_pct);
    }
    ShipTile {
        kind,
        door_open,
        gases,
        fire_intensity: 0.0,
        power_connected: false,
        conduit_intact: matches!(
            kind,
            TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Hardpoint
        ),
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: None,
    }
}

fn build_test_grid(width: u16, height: u16, rows: &[&str]) -> ShipInteriorGrid {
    assert_eq!(rows.len(), usize::from(height));
    let mut tiles = Vec::with_capacity(usize::from(width) * usize::from(height));
    for row in rows {
        assert_eq!(row.chars().count(), usize::from(width));
        for ch in row.chars() {
            let kind = TileKind::from_layout_char(ch).expect("valid layout char");
            let oxygen_pct = match kind {
                TileKind::Floor | TileKind::Corridor => 100.0,
                _ => 0.0,
            };
            tiles.push(make_sim_tile(kind, false, oxygen_pct));
        }
    }
    ShipInteriorGrid {
        width,
        height,
        tiles,
    }
}

#[test]
fn sim_plugin_spawns_five_starter_crew_with_persistent_ids_departments_ranks_and_walkable_positions()
 {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin));

    app.update();

    let (ship_pid, grid) = {
        let mut q = app
            .world_mut()
            .query::<(&PersistentId, &ShipInteriorGrid)>();
        let (pid, g) = q.single(app.world()).expect("one starter ship");
        (*pid, g.clone())
    };

    // Collect ship + submodule IDs so we verify crew IDs don't collide with them or each other.
    let mut non_crew_pids: HashSet<PersistentId> = HashSet::new();
    non_crew_pids.insert(ship_pid);
    {
        let mut sub_q = app
            .world_mut()
            .query_filtered::<&PersistentId, With<Submodule>>();
        for &pid in sub_q.iter(app.world()) {
            assert!(
                non_crew_pids.insert(pid),
                "duplicate PersistentId on submodule"
            );
        }
    }

    let mut crew_q = app
        .world_mut()
        .query::<(&PersistentId, &CrewMember, &CrewLocation, &CrewExertion)>();
    let crew: Vec<(PersistentId, CrewMember, CrewLocation, CrewExertion)> = crew_q
        .iter(app.world())
        .map(|(pid, m, loc, ex)| (*pid, m.clone(), loc.clone(), *ex))
        .collect();

    assert_eq!(crew.len(), 5, "starter courier must spawn 5 crew members");

    let mut crew_pids = HashSet::new();
    let mut departments = HashSet::new();
    let mut has_senior = false;
    let mut has_specialist = false;
    let mut has_junior = false;

    for (pid, member, loc, exertion) in &crew {
        assert!(
            !non_crew_pids.contains(pid),
            "crew PersistentId {:?} must not collide with ship/submodule",
            pid
        );
        assert!(
            crew_pids.insert(*pid),
            "crew PersistentId {:?} must be unique",
            pid
        );
        assert_eq!(loc.ship_id, ship_pid);
        assert_eq!(*exertion, CrewExertion::Idle);
        assert_eq!(member.health, 100.0);
        assert_eq!(member.current_order, CrewOrder::FollowDepartmentStance);
        assert!(loc.tile.x() < grid.width);
        assert!(loc.tile.y() < grid.height);

        let tile = grid
            .get(loc.tile.x(), loc.tile.y())
            .expect("crew spawn tile in bounds");
        assert!(
            matches!(tile.kind, TileKind::Floor | TileKind::Corridor),
            "starter crew `{}` spawned on non-walkable tile {:?} at ({}, {})",
            member.name,
            tile.kind,
            loc.tile.x(),
            loc.tile.y()
        );

        departments.insert(member.department);
        match member.rank {
            CrewRank::SeniorOfficer => has_senior = true,
            CrewRank::Specialist => has_specialist = true,
            CrewRank::Junior => has_junior = true,
        }

        // Verify serde RON and bincode round-trip for CrewLocation and CrewExertion.
        let loc_ron = ron::to_string(loc).expect("serialize CrewLocation to RON");
        let loc_dec: CrewLocation =
            ron::from_str(&loc_ron).expect("deserialize CrewLocation from RON");
        assert_eq!(&loc_dec, loc);

        let bin = bincode::serde::encode_to_vec((loc, exertion), bincode::config::standard())
            .expect("serialize crew placement/exertion to bincode");
        let ((bin_loc, bin_ex), _): ((CrewLocation, CrewExertion), usize) =
            bincode::serde::decode_from_slice(&bin, bincode::config::standard())
                .expect("deserialize crew placement/exertion from bincode");
        assert_eq!(&bin_loc, loc);
        assert_eq!(bin_ex, *exertion);
    }

    assert_eq!(
        departments,
        HashSet::from([
            Department::Helm,
            Department::Engineering,
            Department::Gunnery,
            Department::Medbay,
            Department::Logistics,
        ]),
        "starter crew must cover all 5 departments"
    );
    assert!(has_senior && has_specialist && has_junior);
}

#[test]
fn astar_routes_around_walls_closed_doors_and_hazards_unless_ordered_directly() {
    let config = CrewSimConfig::default();

    // 7x5 grid:
    // y=0: #######
    // y=1: #..+..#  <- upper door (3, 1) initially closed
    // y=2: #.###.#
    // y=3: #..A..#  <- lower airlock (3, 3) closed
    // y=4: #######
    let mut grid = build_test_grid(
        7,
        5,
        &["#######", "#..+..#", "#.###.#", "#..A..#", "#######"],
    );

    // Both BulkheadDoor (3, 1) and Airlock (3, 3) are closed -> no path between (1, 1) and (5, 1).
    assert_eq!(
        find_crew_path(&grid, GridPos(1, 1), GridPos(5, 1), false, &config),
        None
    );

    // Open Airlock (3, 3) -> path must route around HullWall & closed BulkheadDoor via (3, 3).
    grid.get_mut(3, 3).expect("airlock").door_open = true;
    grid.get_mut(3, 3)
        .expect("airlock")
        .set_gas_pct("oxygen", 100.0);

    let path_via_airlock = find_crew_path(&grid, GridPos(1, 1), GridPos(5, 1), false, &config)
        .expect("path through open airlock");
    assert!(!path_via_airlock.contains(&GridPos(3, 1)));
    assert!(path_via_airlock.contains(&GridPos(3, 3)));
    assert_eq!(path_via_airlock.last().copied(), Some(GridPos(5, 1)));

    // Open BulkheadDoor (3, 1) too -> shorter upper route is now chosen, and fire on (2, 1) forces detour via (3, 3).
    grid.get_mut(3, 1).expect("door").door_open = true;
    grid.get_mut(3, 1)
        .expect("door")
        .set_gas_pct("oxygen", 100.0);
    let short_path = find_crew_path(&grid, GridPos(1, 1), GridPos(5, 1), false, &config)
        .expect("short upper path");
    assert_eq!(
        short_path,
        vec![GridPos(2, 1), GridPos(3, 1), GridPos(4, 1), GridPos(5, 1)]
    );

    // Put fire on (2, 1): even with direct order (allow_hazards = true), A* prefers the safe detour via (3, 3).
    grid.get_mut(2, 1).expect("fire tile").fire_intensity = 50.0;
    let safe_detour_passive = find_crew_path(&grid, GridPos(1, 1), GridPos(5, 1), false, &config)
        .expect("safe detour without hazard");
    let safe_detour_direct = find_crew_path(&grid, GridPos(1, 1), GridPos(5, 1), true, &config)
        .expect("direct order still prefers safe detour");
    assert!(!safe_detour_passive.contains(&GridPos(2, 1)));
    assert_eq!(safe_detour_passive, safe_detour_direct);
    assert!(safe_detour_direct.contains(&GridPos(3, 3)));

    // Now block the lower airlock again and put vacuum at (4, 1) -> only route goes through fire (2, 1) and vacuum (4, 1).
    grid.get_mut(3, 3).expect("airlock").door_open = false;
    grid.get_mut(4, 1)
        .expect("vacuum tile")
        .set_gas_pct("oxygen", 0.0);
    assert_eq!(
        find_crew_path(&grid, GridPos(1, 1), GridPos(5, 1), false, &config),
        None,
        "non-direct path must not enter fire/vacuum tiles"
    );
    let forced_direct = find_crew_path(&grid, GridPos(1, 1), GridPos(5, 1), true, &config)
        .expect("direct CrewOrder may traverse fire/vacuum when no safe path exists");
    assert_eq!(
        forced_direct,
        vec![GridPos(2, 1), GridPos(3, 1), GridPos(4, 1), GridPos(5, 1)]
    );

    // Out-of-bounds and malformed grids return None cleanly without panicking.
    assert_eq!(
        find_crew_path(&grid, GridPos(1, 1), GridPos(99, 99), true, &config),
        None
    );
    let malformed = ShipInteriorGrid {
        width: 5,
        height: 5,
        tiles: vec![make_sim_tile(TileKind::Floor, false, 100.0)],
    };
    assert_eq!(
        find_crew_path(&malformed, GridPos(0, 0), GridPos(1, 0), true, &config),
        None
    );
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

fn make_crew_member(name: &str, department: Department, rank: CrewRank) -> CrewMember {
    CrewMember {
        name: name.to_string(),
        department,
        rank,
        mentor_id: None,
        skills: HashMap::new(),
        traits: Vec::new(),
        health: 100.0,
        morale: 85.0,
        fatigue: 0.0,
        current_order: CrewOrder::FollowDepartmentStance,
    }
}

fn spawn_test_crew(
    app: &mut App,
    pid: u64,
    ship_id: PersistentId,
    tile: GridPos,
    order: CrewOrder,
) -> Entity {
    let mut member = make_crew_member("Test Crew", Department::Engineering, CrewRank::Specialist);
    member.current_order = order;
    app.world_mut()
        .spawn((
            PersistentId(pid),
            member,
            CrewLocation {
                ship_id,
                tile,
                move_progress: 0.0,
                path: Vec::new(),
                work_progress: 0.0,
            },
            CrewExertion::Idle,
        ))
        .id()
}

#[test]
fn crew_o2_drain_scales_with_exertion_and_sim_clock_deterministically() {
    let config = CrewSimConfig::default();

    // 1. Direct exertion scaling check: Idle < Moving < Working < FightingFire.
    let exertions = [
        CrewExertion::Idle,
        CrewExertion::Moving,
        CrewExertion::Working,
        CrewExertion::FightingFire,
    ];
    let mut remaining_o2 = Vec::new();
    for exertion in exertions {
        let mut grid = build_test_grid(3, 3, &["###", "#.#", "###"]);
        let mut member =
            make_crew_member("Breather", Department::Engineering, CrewRank::Specialist);
        let loc = CrewLocation {
            ship_id: PersistentId(1),
            tile: GridPos(1, 1),
            move_progress: 0.0,
            path: Vec::new(),
            work_progress: 0.0,
        };
        step_crew_o2_and_health(&mut grid, &mut member, &loc, exertion, 2.0, &config);
        remaining_o2.push(grid.get(1, 1).expect("tile").gas_pct("oxygen"));
    }
    assert!(remaining_o2[0] < 100.0, "idle crew must consume O2");
    assert!(
        remaining_o2[0] > remaining_o2[1]
            && remaining_o2[1] > remaining_o2[2]
            && remaining_o2[2] > remaining_o2[3],
        "O2 remaining must strictly decrease as exertion increases: {:?}",
        remaining_o2
    );

    // 2. Full FixedUpdate SimClock determinism across 0x, 1x, 4x, 16x.
    let setup_clock_case = |paused: bool, speed: u8| -> (App, Entity) {
        let mut app = setup_headless_sim_app();
        let ship_pid = PersistentId(7001);
        let grid = build_test_grid(4, 3, &["####", "#..#", "####"]);
        let ship = app.world_mut().spawn((ship_pid, grid)).id();
        spawn_test_crew(
            &mut app,
            7002,
            ship_pid,
            GridPos(1, 1),
            CrewOrder::FollowDepartmentStance,
        );
        {
            let mut clk = app.world_mut().resource_mut::<SimClock>();
            clk.paused = paused;
            clk.speed_multiplier = speed;
        }
        (app, ship)
    };

    let (mut app_0x, ship_0x) = setup_clock_case(true, 16);
    let (mut app_1x, ship_1x) = setup_clock_case(false, 1);
    let (mut app_4x, ship_4x) = setup_clock_case(false, 4);
    let (mut app_16x, ship_16x) = setup_clock_case(false, 16);

    step_ticks(&mut app_0x, 64);
    step_ticks(&mut app_1x, 128); // 2.0s
    step_ticks(&mut app_4x, 32); // 2.0s
    step_ticks(&mut app_16x, 8); // 2.0s

    let g0 = app_0x.world().get::<ShipInteriorGrid>(ship_0x).expect("0x");
    assert_eq!(g0.get(1, 1).expect("tile").gas_pct("oxygen"), 100.0);
    assert_eq!(g0.get(2, 1).expect("tile").gas_pct("oxygen"), 100.0);

    let g1 = app_1x.world().get::<ShipInteriorGrid>(ship_1x).expect("1x");
    let g4 = app_4x.world().get::<ShipInteriorGrid>(ship_4x).expect("4x");
    let g16 = app_16x
        .world()
        .get::<ShipInteriorGrid>(ship_16x)
        .expect("16x");

    let total_1x: f32 = g1.tiles.iter().map(|t| t.gas_pct("oxygen")).sum();
    assert!(
        total_1x < 200.0,
        "crew must consume room O2 over 2.0s, got total {total_1x}"
    );
    for (idx, ((t1, t4), t16)) in g1
        .tiles
        .iter()
        .zip(g4.tiles.iter())
        .zip(g16.tiles.iter())
        .enumerate()
    {
        assert_eq!(
            t1.gas_pct("oxygen"),
            t4.gas_pct("oxygen"),
            "1x vs 4x crew O2 mismatch at tile {idx}"
        );
        assert_eq!(
            t1.gas_pct("oxygen"),
            t16.gas_pct("oxygen"),
            "1x vs 16x crew O2 mismatch at tile {idx}"
        );
    }
}

#[test]
fn prolonged_low_o2_and_fire_reduce_crew_health_and_incapacitated_crew_stop_draining() {
    let mut app = setup_headless_sim_app();

    // Ship A: vacuum room (0% O2)
    let vac_pid = PersistentId(7101);
    let mut vac_grid = build_test_grid(3, 3, &["###", "#.#", "###"]);
    vac_grid
        .get_mut(1, 1)
        .expect("tile")
        .set_gas_pct("oxygen", 0.0);
    app.world_mut().spawn((vac_pid, vac_grid));
    let vac_crew = spawn_test_crew(
        &mut app,
        7102,
        vac_pid,
        GridPos(1, 1),
        CrewOrder::FollowDepartmentStance,
    );

    // Ship B: active fire (intensity 60.0) in oxygenated room
    let fire_pid = PersistentId(7103);
    let mut fire_grid = build_test_grid(3, 3, &["###", "#.#", "###"]);
    fire_grid.get_mut(1, 1).expect("tile").fire_intensity = 60.0;
    app.world_mut().spawn((fire_pid, fire_grid));
    let fire_crew = spawn_test_crew(
        &mut app,
        7104,
        fire_pid,
        GridPos(1, 1),
        CrewOrder::FollowDepartmentStance,
    );

    // Ship C: healthy control room (100% O2, no fire)
    let safe_pid = PersistentId(7105);
    let safe_grid = build_test_grid(3, 3, &["###", "#.#", "###"]);
    app.world_mut().spawn((safe_pid, safe_grid));
    let safe_crew = spawn_test_crew(
        &mut app,
        7106,
        safe_pid,
        GridPos(1, 1),
        CrewOrder::FollowDepartmentStance,
    );

    // Paused (0x): no health damage should occur.
    app.world_mut().resource_mut::<SimClock>().paused = true;
    step_ticks(&mut app, 64);
    assert_eq!(
        app.world()
            .get::<CrewMember>(vac_crew)
            .expect("crew")
            .health,
        100.0
    );
    assert_eq!(
        app.world()
            .get::<CrewMember>(fire_crew)
            .expect("crew")
            .health,
        100.0
    );

    // Unpause for 3 seconds (192 ticks): vacuum & fire reduce health; control stays 100.
    app.world_mut().resource_mut::<SimClock>().paused = false;
    step_ticks(&mut app, 192);

    let vac_hp = app
        .world()
        .get::<CrewMember>(vac_crew)
        .expect("vac crew")
        .health;
    let fire_hp = app
        .world()
        .get::<CrewMember>(fire_crew)
        .expect("fire crew")
        .health;
    let safe_hp = app
        .world()
        .get::<CrewMember>(safe_crew)
        .expect("safe crew")
        .health;
    assert!(
        vac_hp < 90.0 && vac_hp > 0.0,
        "vacuum exposure should reduce health, got {vac_hp}"
    );
    assert!(
        fire_hp < 90.0 && fire_hp > 0.0,
        "fire exposure should reduce health, got {fire_hp}"
    );
    assert_eq!(safe_hp, 100.0);

    // Prolonged vacuum (20 more seconds) clamps health at 0.0, and dead crew stop draining O2.
    step_ticks(&mut app, 64 * 20);
    assert_eq!(
        app.world()
            .get::<CrewMember>(vac_crew)
            .expect("vac crew")
            .health,
        0.0
    );

    // Put a fresh oxygenated room with an incapacitated (health = 0) crew member: O2 must stay 100%.
    let dead_pid = PersistentId(7107);
    let dead_grid = build_test_grid(3, 3, &["###", "#.#", "###"]);
    let dead_ship = app.world_mut().spawn((dead_pid, dead_grid)).id();
    let dead_crew = spawn_test_crew(
        &mut app,
        7108,
        dead_pid,
        GridPos(1, 1),
        CrewOrder::FollowDepartmentStance,
    );
    app.world_mut()
        .get_mut::<CrewMember>(dead_crew)
        .expect("dead crew")
        .health = 0.0;

    step_ticks(&mut app, 64);
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(dead_ship)
            .expect("grid")
            .get(1, 1)
            .expect("tile")
            .gas_pct("oxygen"),
        100.0
    );
}

#[test]
fn move_to_tile_executes_astar_reroutes_on_door_toggle_and_drains_moving_o2() {
    let mut app = setup_headless_sim_app();

    // 7x5 grid: upper BulkheadDoor (3, 1) open, lower Airlock (3, 3) open.
    let ship_pid = PersistentId(8001);
    let mut grid = build_test_grid(
        7,
        5,
        &["#######", "#..+..#", "#.###.#", "#..A..#", "#######"],
    );
    grid.get_mut(3, 1).expect("door").door_open = true;
    grid.get_mut(3, 1)
        .expect("door")
        .set_gas_pct("oxygen", 100.0);
    grid.get_mut(3, 3).expect("airlock").door_open = true;
    grid.get_mut(3, 3)
        .expect("airlock")
        .set_gas_pct("oxygen", 100.0);
    let ship = app.world_mut().spawn((ship_pid, grid)).id();
    let crew = spawn_test_crew(
        &mut app,
        8002,
        ship_pid,
        GridPos(1, 1),
        CrewOrder::MoveToTile { x: 5, y: 1 },
    );

    // Run 0.5s (32 ticks): crew should be moving east (around x=2, y=1) with Moving exertion.
    step_ticks(&mut app, 32);
    {
        let loc = app.world().get::<CrewLocation>(crew).expect("loc");
        let ex = *app.world().get::<CrewExertion>(crew).expect("ex");
        assert_eq!(ex, CrewExertion::Moving);
        assert_eq!(loc.tile, GridPos(2, 1));
    }

    // Close upper BulkheadDoor (3, 1) mid-walk!
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(3, 1)
        .expect("door")
        .door_open = false;

    // Run 6.0s (384 ticks): crew must reroute via lower Airlock (3, 3) and reach (5, 1).
    step_ticks(&mut app, 384);
    {
        let loc = app.world().get::<CrewLocation>(crew).expect("loc");
        let member = app.world().get::<CrewMember>(crew).expect("member");
        let ex = *app.world().get::<CrewExertion>(crew).expect("ex");
        assert_eq!(loc.tile, GridPos(5, 1));
        assert!(loc.path.is_empty());
        assert_eq!(member.current_order, CrewOrder::FollowDepartmentStance);
        assert_eq!(ex, CrewExertion::Idle);
    }

    // Compare O2 consumed in two identical sealed 12-tile corridors: Idle vs MoveToTile.
    let idle_pid = PersistentId(8010);
    let move_pid = PersistentId(8011);
    let idle_grid = build_test_grid(12, 3, &["############", "#..........#", "############"]);
    let move_grid = idle_grid.clone();
    let idle_ship = app.world_mut().spawn((idle_pid, idle_grid)).id();
    let move_ship = app.world_mut().spawn((move_pid, move_grid)).id();
    spawn_test_crew(
        &mut app,
        8012,
        idle_pid,
        GridPos(1, 1),
        CrewOrder::FollowDepartmentStance,
    );
    spawn_test_crew(
        &mut app,
        8013,
        move_pid,
        GridPos(1, 1),
        CrewOrder::MoveToTile { x: 10, y: 1 },
    );

    step_ticks(&mut app, 192); // 3.0s (moving 6 tiles of 9-tile trip)
    let idle_o2: f32 = app
        .world()
        .get::<ShipInteriorGrid>(idle_ship)
        .expect("idle")
        .tiles
        .iter()
        .map(|t| t.gas_pct("oxygen"))
        .sum();
    let move_o2: f32 = app
        .world()
        .get::<ShipInteriorGrid>(move_ship)
        .expect("move")
        .tiles
        .iter()
        .map(|t| t.gas_pct("oxygen"))
        .sum();
    assert!(
        move_o2 < idle_o2 - 1.0,
        "moving crew must consume strictly more O2 ({move_o2}) than idle crew ({idle_o2})"
    );
}

#[test]
fn repair_tile_patches_floor_and_wall_breaches_and_restores_severed_conduit_power() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(8101);

    // 5x3 ship: Reactor at (1, 1), severed corridor at (2, 1), breached floor at (3, 1), breached wall at (3, 0).
    let mut grid = build_test_grid(5, 3, &["#####", "#.=+#", "#####"]);
    grid.get_mut(2, 1).expect("corridor").conduit_intact = false;
    grid.get_mut(3, 1).expect("door").door_open = true;
    grid.get_mut(3, 1)
        .expect("door")
        .set_gas_pct("oxygen", 100.0);
    grid.get_mut(3, 1).expect("door").breach_severity = 1.0;
    grid.get_mut(3, 0).expect("wall").breach_severity = 0.8;

    let ship = app.world_mut().spawn((ship_pid, grid)).id();
    app.world_mut().spawn((
        PersistentId(8102),
        Submodule {
            def_id: "test_reactor".into(),
            display_name: "Test Reactor".into(),
            manufacturer_id: "aegis_vanguard".into(),
            category: SubmoduleCategory::Reactor,
            ship_id: ship_pid,
            grid_pos: GridPos(1, 1),
            footprint: GridSize {
                width: 1,
                height: 1,
            },
            power_output_mw: 18.0,
            power_draw_mw: 0.0,
            gas_generation: HashMap::new(),
            gas_scrubbing: HashMap::new(),
            active: true,
            health: 100.0,
        },
    ));

    let crew = spawn_test_crew(
        &mut app,
        8103,
        ship_pid,
        GridPos(1, 1),
        CrewOrder::RepairTile { x: 2, y: 1 },
    );

    // Verify (3, 1) starts unpowered due to severed conduit at (2, 1).
    step_ticks(&mut app, 1);
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(3, 1)
            .expect("tile")
            .power_connected
    );

    // Run 3.5s (224 ticks): crew walks to (2, 1), repairs conduit, and downstream power restores!
    step_ticks(&mut app, 224);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(2, 1).expect("corridor").conduit_intact);
        assert!(g.get(3, 1).expect("downstream").power_connected);
        assert_eq!(
            app.world()
                .get::<CrewMember>(crew)
                .expect("crew")
                .current_order,
            CrewOrder::FollowDepartmentStance
        );
    }

    // Order crew to repair breached tile (3, 1).
    app.world_mut()
        .get_mut::<CrewMember>(crew)
        .expect("crew")
        .current_order = CrewOrder::RepairTile { x: 3, y: 1 };

    // After 0.75s (48 ticks), crew should have stepped onto (3, 1) and be actively working.
    step_ticks(&mut app, 48);
    {
        let ex = *app.world().get::<CrewExertion>(crew).expect("ex");
        assert_eq!(ex, CrewExertion::Working);
    }

    // Run 3.0s more (192 ticks): breach_severity reaches 0.0 and order completes.
    step_ticks(&mut app, 192);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert_eq!(g.get(3, 1).expect("tile").breach_severity, 0.0);
        assert_eq!(
            app.world()
                .get::<CrewMember>(crew)
                .expect("crew")
                .current_order,
            CrewOrder::FollowDepartmentStance
        );
        assert_eq!(
            *app.world().get::<CrewExertion>(crew).expect("ex"),
            CrewExertion::Idle
        );
    }

    // Order crew to repair breached HullWall at (3, 0): repairs from adjacent (3, 1) without conduit corruption.
    app.world_mut()
        .get_mut::<CrewMember>(crew)
        .expect("crew")
        .current_order = CrewOrder::RepairTile { x: 3, y: 0 };
    step_ticks(&mut app, 192);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        let wall = g.get(3, 0).expect("wall");
        assert_eq!(wall.breach_severity, 0.0);
        assert!(!wall.conduit_intact, "HullWall must never gain a conduit");
        assert_eq!(
            app.world()
                .get::<CrewMember>(crew)
                .expect("crew")
                .current_order,
            CrewOrder::FollowDepartmentStance
        );
    }
}

#[test]
fn fight_fire_navigates_to_blaze_and_suppresses_fire_intensity_over_fixed_ticks() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(8201);

    let mut grid = build_test_grid(6, 3, &["######", "#.=..#", "######"]);
    // Start fire at (4, 1) below spread threshold so it grows during the 1.0s walk without
    // igniting neighboring tiles before the crew arrives.
    grid.get_mut(4, 1).expect("fire").fire_intensity = 8.0;
    let ship = app.world_mut().spawn((ship_pid, grid)).id();
    let crew = spawn_test_crew(
        &mut app,
        8202,
        ship_pid,
        GridPos(2, 1),
        CrewOrder::FightFire { x: 4, y: 1 },
    );

    // Paused (0x): crew does not move or fight fire.
    app.world_mut().resource_mut::<SimClock>().paused = true;
    step_ticks(&mut app, 64);
    assert_eq!(
        app.world().get::<CrewLocation>(crew).expect("loc").tile,
        GridPos(2, 1)
    );
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(4, 1)
            .expect("fire")
            .fire_intensity,
        8.0
    );

    // Unpause for 1.25s (80 ticks): crew reaches (4, 1) and is actively fighting the fire.
    app.world_mut().resource_mut::<SimClock>().paused = false;
    step_ticks(&mut app, 80);
    {
        let loc = app.world().get::<CrewLocation>(crew).expect("loc");
        let ex = *app.world().get::<CrewExertion>(crew).expect("ex");
        assert_eq!(loc.tile, GridPos(4, 1));
        assert_eq!(ex, CrewExertion::FightingFire);
    }

    // Run 1.5s more (96 ticks): fire is completely extinguished and crew returns to Idle.
    step_ticks(&mut app, 96);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert_eq!(g.get(4, 1).expect("tile").fire_intensity, 0.0);
        assert_eq!(
            app.world()
                .get::<CrewMember>(crew)
                .expect("crew")
                .current_order,
            CrewOrder::FollowDepartmentStance
        );
        assert_eq!(
            *app.world().get::<CrewExertion>(crew).expect("ex"),
            CrewExertion::Idle
        );
    }

    // Out-of-bounds orders and non-finite tile values never panic.
    app.world_mut()
        .get_mut::<CrewMember>(crew)
        .expect("crew")
        .current_order = CrewOrder::RepairTile { x: 99, y: 99 };
    step_ticks(&mut app, 4);
    assert_eq!(
        app.world()
            .get::<CrewMember>(crew)
            .expect("crew")
            .current_order,
        CrewOrder::FollowDepartmentStance
    );
}
