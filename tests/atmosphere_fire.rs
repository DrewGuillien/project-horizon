use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{ShipInteriorGrid, ShipTile, TileKind};
use project_horizon::resources::GasDef;
use project_horizon::systems::{AtmosphereFireConfig, SimPlugin, step_atmosphere_and_fire};
use std::collections::HashMap;

fn make_tile(kind: TileKind, door_open: bool, oxygen_pct: f32) -> ShipTile {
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

fn build_grid(width: u16, height: u16, rows: &[&str]) -> ShipInteriorGrid {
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
            tiles.push(make_tile(kind, false, oxygen_pct));
        }
    }
    ShipInteriorGrid {
        width,
        height,
        tiles,
    }
}

fn setup_headless_sim_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin));
    let fixed_timestep = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_timestep));
    // Run one update to execute Startup systems cleanly before tests spawn custom grids.
    app.update();
    app
}

fn step_ticks(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.update();
    }
}

#[test]
fn o2_diffusion_respects_walls_and_closed_doors_and_equilibrates_when_opened() {
    let mut app = setup_headless_sim_app();

    // 9x3 grid: Room A (x=1..=2) | BulkheadDoor (3) | Room B (4..=5) | Airlock (6) | Room C (7)
    let mut grid = build_grid(9, 3, &["#########", "#..+..A.#", "#########"]);
    // Room B starts in vacuum (0% O2), Room A & C at 100% O2, doors closed at 0% O2.
    grid.get_mut(4, 1).expect("tile").set_gas_pct("oxygen", 0.0);
    grid.get_mut(5, 1).expect("tile").set_gas_pct("oxygen", 0.0);

    let ship = app.world_mut().spawn(grid).id();

    // 1 second (64 ticks at 1x) with both BulkheadDoor and Airlock closed.
    step_ticks(&mut app, 64);

    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert_eq!(g.get(0, 0).expect("wall").gas_pct("oxygen"), 0.0);
        assert_eq!(g.get(1, 1).expect("room A").gas_pct("oxygen"), 100.0);
        assert_eq!(g.get(2, 1).expect("room A").gas_pct("oxygen"), 100.0);
        assert_eq!(g.get(3, 1).expect("closed door").gas_pct("oxygen"), 0.0);
        assert_eq!(g.get(4, 1).expect("room B").gas_pct("oxygen"), 0.0);
        assert_eq!(g.get(5, 1).expect("room B").gas_pct("oxygen"), 0.0);
        assert_eq!(g.get(6, 1).expect("closed airlock").gas_pct("oxygen"), 0.0);
        assert_eq!(g.get(7, 1).expect("room C").gas_pct("oxygen"), 100.0);
    }

    // Open BulkheadDoor at (3, 1); keep Airlock at (6, 1) closed.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(3, 1)
        .expect("door")
        .door_open = true;

    step_ticks(&mut app, 256); // 4.0 seconds

    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        let room_ab: Vec<f32> = (1..=5)
            .map(|x| g.get(x, 1).expect("tile").gas_pct("oxygen"))
            .collect();
        let sum_ab: f32 = room_ab.iter().sum();
        assert!(
            (sum_ab - 200.0).abs() < 0.05,
            "total O2 across Room A + Door + Room B must be conserved (~200.0), got {sum_ab}"
        );
        for (idx, &o2) in room_ab.iter().enumerate() {
            assert!(
                o2 > 25.0 && o2 < 60.0,
                "tile {} should smoothly approach ~40% equilibrium, got {o2}",
                idx + 1
            );
        }
        // Closed Airlock still seals Room C at 100% O2.
        assert_eq!(g.get(6, 1).expect("closed airlock").gas_pct("oxygen"), 0.0);
        assert_eq!(g.get(7, 1).expect("room C").gas_pct("oxygen"), 100.0);
    }

    // Open Airlock at (6, 1) and verify Room C equilibrates with Rooms A & B.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(6, 1)
        .expect("airlock")
        .door_open = true;

    step_ticks(&mut app, 256);

    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        let total: f32 = (1..=7)
            .map(|x| g.get(x, 1).expect("tile").gas_pct("oxygen"))
            .sum();
        assert!(
            (total - 300.0).abs() < 0.05,
            "total O2 across all 7 connected tiles must be conserved (~300.0), got {total}"
        );
        let room_c_o2 = g.get(7, 1).expect("room C").gas_pct("oxygen");
        assert!(
            room_c_o2 < 85.0,
            "Room C should lose O2 once Airlock opens, got {room_c_o2}"
        );
    }
}

#[test]
fn hull_breach_vents_room_rapidly_while_closed_bulkhead_protects_adjacent_room() {
    let mut app = setup_headless_sim_app();

    // 7x3 grid: Room A (1..=2) | closed BulkheadDoor (3) | Room B (4..=5)
    let mut grid = build_grid(7, 3, &["#######", "#..+..#", "#######"]);
    grid.get_mut(3, 1)
        .expect("door")
        .set_gas_pct("oxygen", 100.0);
    grid.get_mut(1, 1).expect("breached tile").breach_severity = 1.0;

    // Second ship with a breached HullWall at (1, 0) bordering Floor (1, 1), and a third
    // with higher breach_severity = 2.0 to verify severity scaling.
    let mut wall_breach_grid = build_grid(4, 3, &["####", "#..#", "####"]);
    wall_breach_grid
        .get_mut(1, 0)
        .expect("wall")
        .breach_severity = 1.0;

    let mut severe_breach_grid = build_grid(4, 3, &["####", "#..#", "####"]);
    severe_breach_grid
        .get_mut(1, 1)
        .expect("tile")
        .breach_severity = 2.0;

    let mut mild_breach_grid = build_grid(4, 3, &["####", "#..#", "####"]);
    mild_breach_grid
        .get_mut(1, 1)
        .expect("tile")
        .breach_severity = 0.5;

    let ship = app.world_mut().spawn(grid).id();
    let wall_ship = app.world_mut().spawn(wall_breach_grid).id();
    let severe_ship = app.world_mut().spawn(severe_breach_grid).id();
    let mild_ship = app.world_mut().spawn(mild_breach_grid).id();

    // 1 second at 1x.
    step_ticks(&mut app, 64);

    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        let breached_o2 = g.get(1, 1).expect("breached").gas_pct("oxygen");
        let neighbor_o2 = g.get(2, 1).expect("neighbor").gas_pct("oxygen");
        assert!(
            breached_o2 < 15.0,
            "breached tile should vent rapidly (<15% after 1s), got {breached_o2}"
        );
        assert!(
            neighbor_o2 < 75.0,
            "unsealed neighbor should vent via diffusion (<75% after 1s), got {neighbor_o2}"
        );
        assert_eq!(g.get(3, 1).expect("closed door").gas_pct("oxygen"), 100.0);
        assert_eq!(g.get(4, 1).expect("room B").gas_pct("oxygen"), 100.0);
        assert_eq!(g.get(5, 1).expect("room B").gas_pct("oxygen"), 100.0);

        let wg = app
            .world()
            .get::<ShipInteriorGrid>(wall_ship)
            .expect("wall ship");
        assert!(
            wg.get(1, 1)
                .expect("floor next to breached wall")
                .gas_pct("oxygen")
                < 25.0,
            "floor adjacent to breached HullWall must vent rapidly"
        );

        let severe_o2 = app
            .world()
            .get::<ShipInteriorGrid>(severe_ship)
            .expect("severe")
            .get(1, 1)
            .expect("tile")
            .gas_pct("oxygen");
        let mild_o2 = app
            .world()
            .get::<ShipInteriorGrid>(mild_ship)
            .expect("mild")
            .get(1, 1)
            .expect("tile")
            .gas_pct("oxygen");
        assert!(
            severe_o2 < mild_o2,
            "higher breach_severity ({severe_o2}) must vent faster than lower ({mild_o2})"
        );
    }

    // After 5 more seconds, Room A drains near 0% while Room B remains sealed at 100%.
    step_ticks(&mut app, 320);

    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(1, 1).expect("breached").gas_pct("oxygen") < 1.0);
        assert!(g.get(2, 1).expect("neighbor").gas_pct("oxygen") < 2.0);
        assert_eq!(g.get(4, 1).expect("room B").gas_pct("oxygen"), 100.0);
        assert_eq!(g.get(5, 1).expect("room B").gas_pct("oxygen"), 100.0);
    }
}

#[test]
fn fire_consumes_o2_spreads_across_open_tiles_and_self_extinguishes_below_threshold() {
    let mut app = setup_headless_sim_app();

    // 8x3 grid: Room A (1..=2) | open BulkheadDoor (3) | Room B (4) | closed Airlock (5) | Room C (6)
    let mut grid = build_grid(8, 3, &["########", "#..+.A.#", "########"]);
    grid.get_mut(3, 1).expect("door").door_open = true;
    grid.get_mut(3, 1)
        .expect("door")
        .set_gas_pct("oxygen", 100.0);
    grid.get_mut(5, 1)
        .expect("airlock")
        .set_gas_pct("oxygen", 100.0);
    // Start a small fire (intensity 5.0 < spread threshold 25.0) at (1, 1).
    grid.get_mut(1, 1).expect("fire origin").fire_intensity = 5.0;

    let ship = app.world_mut().spawn(grid).id();

    // After 1 tick (1/64s), fire is still below spread threshold so neighbor (2, 1) has not ignited yet.
    step_ticks(&mut app, 1);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(1, 1).expect("origin").fire_intensity > 5.0);
        assert!(g.get(1, 1).expect("origin").gas_pct("oxygen") < 100.0);
        assert_eq!(g.get(2, 1).expect("neighbor").fire_intensity, 0.0);
    }

    // After 5 seconds (320 ticks), fire should have grown past threshold and spread through open door (3, 1) to (4, 1).
    step_ticks(&mut app, 320);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(
            g.get(2, 1).expect("neighbor").fire_intensity > 0.0,
            "fire must spread to adjacent Floor tile"
        );
        assert!(
            g.get(4, 1).expect("room B").fire_intensity > 0.0,
            "fire must spread across open BulkheadDoor into Room B"
        );
        assert_eq!(g.get(5, 1).expect("closed airlock").fire_intensity, 0.0);
        assert_eq!(g.get(6, 1).expect("room C").fire_intensity, 0.0);
        assert_eq!(g.get(0, 1).expect("wall").fire_intensity, 0.0);
    }

    // Run another 15 seconds (960 ticks): sealed compartment O2 depletes below combustion threshold
    // and fire self-extinguishes cleanly while Room C stays untouched at 100% O2.
    step_ticks(&mut app, 960);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        for x in 1..=4 {
            let tile = g.get(x, 1).expect("tile");
            assert!(
                tile.gas_pct("oxygen") < 15.0,
                "tile ({x}, 1) O2 should be depleted below combustion threshold, got {}",
                tile.gas_pct("oxygen")
            );
            assert_eq!(
                tile.fire_intensity, 0.0,
                "fire on tile ({x}, 1) must self-extinguish once O2 drops below combustion threshold"
            );
        }
        assert_eq!(g.get(6, 1).expect("room C").gas_pct("oxygen"), 100.0);
        assert_eq!(g.get(6, 1).expect("room C").fire_intensity, 0.0);
    }
}

#[test]
fn vacuum_breach_starves_and_extinguishes_fire() {
    let mut app = setup_headless_sim_app();

    let mut grid = build_grid(4, 3, &["####", "#..#", "####"]);
    grid.get_mut(1, 1).expect("fire").fire_intensity = 80.0;
    grid.get_mut(2, 1).expect("fire").fire_intensity = 80.0;
    grid.get_mut(1, 1).expect("breach").breach_severity = 1.0;

    let ship = app.world_mut().spawn(grid).id();

    step_ticks(&mut app, 256); // 4.0 seconds

    let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
    assert!(g.get(1, 1).expect("tile").gas_pct("oxygen") < 5.0);
    assert!(g.get(2, 1).expect("tile").gas_pct("oxygen") < 5.0);
    assert_eq!(g.get(1, 1).expect("tile").fire_intensity, 0.0);
    assert_eq!(g.get(2, 1).expect("tile").fire_intensity, 0.0);
}

fn setup_determinism_scenario() -> (App, Entity) {
    let mut app = setup_headless_sim_app();

    // Clone the starter ship's ShipInteriorGrid or build a multi-hazard scenario on it.
    let starter_entity = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<ShipInteriorGrid>>();
        q.single(app.world()).expect("starter ship spawned")
    };

    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(starter_entity)
            .expect("starter ship grid");

        // Inject mixed hazards: low O2 pocket, a breach, a fire, and an open corridor.
        if let Some(tile) = grid.get_mut(1, 1) {
            tile.fire_intensity = 40.0;
        }
        if let Some(tile) = grid.get_mut(7, 1) {
            tile.set_gas_pct("oxygen", 20.0);
        }
        if let Some(tile) = grid.get_mut(8, 3) {
            tile.breach_severity = 0.8;
        }
    }

    (app, starter_entity)
}

#[test]
fn atmosphere_and_fire_are_deterministic_across_1x_4x_16x_and_pause_toggles() {
    use project_horizon::resources::SimClock;

    let (mut app_1x, ship_1x) = setup_determinism_scenario();
    let (mut app_4x, ship_4x) = setup_determinism_scenario();
    let (mut app_16x, ship_16x) = setup_determinism_scenario();
    let (mut app_mixed, ship_mixed) = setup_determinism_scenario();

    let base_elapsed = app_1x.world().resource::<SimClock>().total_elapsed_seconds;
    assert_eq!(
        app_4x.world().resource::<SimClock>().total_elapsed_seconds,
        base_elapsed
    );

    // Run 320 base ticks (5.0 seconds) at 1x, 4x (80 ticks), and 16x (20 ticks).
    app_1x
        .world_mut()
        .resource_mut::<SimClock>()
        .speed_multiplier = 1;
    step_ticks(&mut app_1x, 320);

    app_4x
        .world_mut()
        .resource_mut::<SimClock>()
        .speed_multiplier = 4;
    step_ticks(&mut app_4x, 80);

    app_16x
        .world_mut()
        .resource_mut::<SimClock>()
        .speed_multiplier = 16;
    step_ticks(&mut app_16x, 20);

    // Mixed run with pause toggles: 32*1 + 50*0 + 24*4 + 10*0 + 12*16 = 320 simulated ticks.
    app_mixed
        .world_mut()
        .resource_mut::<SimClock>()
        .speed_multiplier = 1;
    step_ticks(&mut app_mixed, 32);

    let snapshot_before_pause = app_mixed
        .world()
        .get::<ShipInteriorGrid>(ship_mixed)
        .expect("grid")
        .clone();
    let clock_before_pause = app_mixed
        .world()
        .resource::<SimClock>()
        .total_elapsed_seconds;

    app_mixed.world_mut().resource_mut::<SimClock>().paused = true;
    step_ticks(&mut app_mixed, 50);

    let snapshot_during_pause = app_mixed
        .world()
        .get::<ShipInteriorGrid>(ship_mixed)
        .expect("grid");
    assert_eq!(
        app_mixed
            .world()
            .resource::<SimClock>()
            .total_elapsed_seconds,
        clock_before_pause,
        "paused SimClock must not advance elapsed seconds"
    );
    for (idx, (before, after)) in snapshot_before_pause
        .tiles
        .iter()
        .zip(snapshot_during_pause.tiles.iter())
        .enumerate()
    {
        assert_eq!(
            before.gases, after.gases,
            "paused gases changed at tile {idx}"
        );
        assert_eq!(
            before.fire_intensity, after.fire_intensity,
            "paused fire changed at tile {idx}"
        );
    }

    {
        let mut clk = app_mixed.world_mut().resource_mut::<SimClock>();
        clk.paused = false;
        clk.speed_multiplier = 4;
    }
    step_ticks(&mut app_mixed, 24);

    app_mixed.world_mut().resource_mut::<SimClock>().paused = true;
    step_ticks(&mut app_mixed, 10);

    {
        let mut clk = app_mixed.world_mut().resource_mut::<SimClock>();
        clk.paused = false;
        clk.speed_multiplier = 16;
    }
    step_ticks(&mut app_mixed, 12);

    let g_1x = app_1x.world().get::<ShipInteriorGrid>(ship_1x).expect("1x");
    let g_4x = app_4x.world().get::<ShipInteriorGrid>(ship_4x).expect("4x");
    let g_16x = app_16x
        .world()
        .get::<ShipInteriorGrid>(ship_16x)
        .expect("16x");
    let g_mix = app_mixed
        .world()
        .get::<ShipInteriorGrid>(ship_mixed)
        .expect("mixed");

    for (idx, (((t1, t4), t16), tm)) in g_1x
        .tiles
        .iter()
        .zip(g_4x.tiles.iter())
        .zip(g_16x.tiles.iter())
        .zip(g_mix.tiles.iter())
        .enumerate()
    {
        assert_eq!(t1.gases, t4.gases, "1x vs 4x gases mismatch at tile {idx}");
        assert_eq!(
            t1.gases, t16.gases,
            "1x vs 16x gases mismatch at tile {idx}"
        );
        assert_eq!(
            t1.gases, tm.gases,
            "1x vs mixed+pause gases mismatch at tile {idx}"
        );
        assert_eq!(
            t1.fire_intensity, t4.fire_intensity,
            "1x vs 4x fire mismatch at tile {idx}"
        );
        assert_eq!(
            t1.fire_intensity, t16.fire_intensity,
            "1x vs 16x fire mismatch at tile {idx}"
        );
        assert_eq!(
            t1.fire_intensity, tm.fire_intensity,
            "1x vs mixed+pause fire mismatch at tile {idx}"
        );
    }

    // Verify simulation actually progressed meaningfully during those 5 seconds.
    assert!(g_1x.get(1, 1).expect("fire").fire_intensity > 40.0);
    assert!(g_1x.get(2, 1).expect("fire spread").fire_intensity > 0.0);
    assert!(g_1x.get(8, 3).expect("breached").gas_pct("oxygen") < 10.0);
}

#[test]
fn non_finite_values_and_malformed_grids_never_panic() {
    use project_horizon::resources::SimClock;

    let mut app = setup_headless_sim_app();

    let mut bad_grid = build_grid(4, 3, &["####", "#..#", "####"]);
    bad_grid
        .get_mut(1, 1)
        .expect("tile")
        .gases
        .insert("oxygen".to_string(), f32::NAN);
    bad_grid.get_mut(1, 1).expect("tile").fire_intensity = f32::INFINITY;
    bad_grid
        .get_mut(2, 1)
        .expect("tile")
        .gases
        .insert("oxygen".to_string(), 250.0);
    bad_grid
        .get_mut(2, 1)
        .expect("tile")
        .gases
        .insert("carbon_dioxide".to_string(), -5.0);
    bad_grid.get_mut(2, 1).expect("tile").breach_severity = f32::NEG_INFINITY;

    let malformed_grid = ShipInteriorGrid {
        width: 10,
        height: 10,
        tiles: vec![make_tile(TileKind::Floor, false, 100.0)],
    };

    let bad_ship = app.world_mut().spawn(bad_grid).id();
    let malformed_ship = app.world_mut().spawn(malformed_grid).id();

    app.world_mut().resource_mut::<SimClock>().speed_multiplier = 0;
    step_ticks(&mut app, 4);

    app.world_mut().resource_mut::<SimClock>().speed_multiplier = 4;
    step_ticks(&mut app, 16);

    let g = app
        .world()
        .get::<ShipInteriorGrid>(bad_ship)
        .expect("bad ship");
    for tile in &g.tiles {
        for &pct in tile.gases.values() {
            assert!(pct.is_finite());
            assert!((0.0..=100.0).contains(&pct));
        }
        assert!(tile.fire_intensity.is_finite());
        assert!((0.0..=100.0).contains(&tile.fire_intensity));
    }

    let mg = app
        .world()
        .get::<ShipInteriorGrid>(malformed_ship)
        .expect("malformed ship");
    assert_eq!(mg.tiles.len(), 1);
}

fn build_multi_gas_grid() -> ShipInteriorGrid {
    // 9x3 grid: Room A (1..=2) | BulkheadDoor (3) | Room B (4..=5) | Airlock (6) | Room C (7)
    let mut grid = build_grid(9, 3, &["#########", "#..+..A.#", "#########"]);
    for x in 1..=2 {
        let tile = grid.get_mut(x, 1).expect("room A");
        tile.set_gas_pct("oxygen", 80.0);
        tile.set_gas_pct("nitrogen", 60.0);
        tile.set_gas_pct("carbon_dioxide", 40.0);
    }
    for x in 4..=5 {
        grid.get_mut(x, 1).expect("room B").gases.clear();
    }
    let room_c = grid.get_mut(7, 1).expect("room C");
    room_c.set_gas_pct("oxygen", 50.0);
    room_c.set_gas_pct("nitrogen", 50.0);
    room_c.set_gas_pct("carbon_dioxide", 50.0);
    grid
}

#[test]
fn multi_gas_diffusion_respects_rate_multipliers_doors_and_1x_4x_16x_determinism() {
    use project_horizon::resources::SimClock;

    let mut app_1x = setup_headless_sim_app();
    let mut app_4x = setup_headless_sim_app();
    let mut app_16x = setup_headless_sim_app();

    let ship_1x = app_1x.world_mut().spawn(build_multi_gas_grid()).id();
    let ship_4x = app_4x.world_mut().spawn(build_multi_gas_grid()).id();
    let ship_16x = app_16x.world_mut().spawn(build_multi_gas_grid()).id();

    // Closed doors isolate all gases in Room B & Room C.
    step_ticks(&mut app_1x, 64);
    {
        let g = app_1x.world().get::<ShipInteriorGrid>(ship_1x).expect("1x");
        assert!(g.get(4, 1).expect("room B").gases.is_empty());
        assert_eq!(g.get(7, 1).expect("room C").gas_pct("oxygen"), 50.0);
        assert_eq!(g.get(7, 1).expect("room C").gas_pct("nitrogen"), 50.0);
        assert_eq!(g.get(7, 1).expect("room C").gas_pct("carbon_dioxide"), 50.0);
    }

    // Open BulkheadDoor (3, 1) across all 3 apps; keep Airlock (6, 1) closed.
    for (app, ship) in [
        (&mut app_1x, ship_1x),
        (&mut app_4x, ship_4x),
        (&mut app_16x, ship_16x),
    ] {
        app.world_mut()
            .get_mut::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get_mut(3, 1)
            .expect("door")
            .door_open = true;
    }

    app_1x
        .world_mut()
        .resource_mut::<SimClock>()
        .speed_multiplier = 1;
    app_4x
        .world_mut()
        .resource_mut::<SimClock>()
        .speed_multiplier = 4;
    app_16x
        .world_mut()
        .resource_mut::<SimClock>()
        .speed_multiplier = 16;

    // 1.0s simulated across all 3 speeds.
    step_ticks(&mut app_1x, 64);
    step_ticks(&mut app_4x, 16);
    step_ticks(&mut app_16x, 4);

    let g1 = app_1x.world().get::<ShipInteriorGrid>(ship_1x).expect("1x");
    let g4 = app_4x.world().get::<ShipInteriorGrid>(ship_4x).expect("4x");
    let g16 = app_16x
        .world()
        .get::<ShipInteriorGrid>(ship_16x)
        .expect("16x");

    for (idx, ((t1, t4), t16)) in g1
        .tiles
        .iter()
        .zip(g4.tiles.iter())
        .zip(g16.tiles.iter())
        .enumerate()
    {
        assert_eq!(
            t1.gases, t4.gases,
            "1x vs 4x multi-gas mismatch at tile {idx}"
        );
        assert_eq!(
            t1.gases, t16.gases,
            "1x vs 16x multi-gas mismatch at tile {idx}"
        );
    }

    // Conservation across Room A + Door + Room B (x=1..=5) for each gas.
    let sum_o2: f32 = (1..=5)
        .map(|x| g1.get(x, 1).expect("t").gas_pct("oxygen"))
        .sum();
    let sum_n2: f32 = (1..=5)
        .map(|x| g1.get(x, 1).expect("t").gas_pct("nitrogen"))
        .sum();
    let sum_co2: f32 = (1..=5)
        .map(|x| g1.get(x, 1).expect("t").gas_pct("carbon_dioxide"))
        .sum();
    assert!((sum_o2 - 160.0).abs() < 0.05, "O2 conserved: {sum_o2}");
    assert!((sum_n2 - 120.0).abs() < 0.05, "N2 conserved: {sum_n2}");
    assert!((sum_co2 - 80.0).abs() < 0.05, "CO2 conserved: {sum_co2}");

    // Normalized arrival fraction in Room B (5, 1): O2/N2 (mult 1.0) > CO2 (mult 0.9).
    let b_o2_frac = g1.get(5, 1).expect("b").gas_pct("oxygen") / 80.0;
    let b_n2_frac = g1.get(5, 1).expect("b").gas_pct("nitrogen") / 60.0;
    let b_co2_frac = g1.get(5, 1).expect("b").gas_pct("carbon_dioxide") / 40.0;
    assert!((b_o2_frac - b_n2_frac).abs() < 1e-4);
    assert!(
        b_co2_frac > 0.0 && b_co2_frac < b_o2_frac,
        "CO2 (mult 0.9 -> {b_co2_frac}) must diffuse slower than O2 (mult 1.0 -> {b_o2_frac})"
    );

    // Closed Airlock keeps Room C isolated across all gases.
    assert_eq!(g1.get(7, 1).expect("room C").gas_pct("oxygen"), 50.0);
    assert_eq!(g1.get(7, 1).expect("room C").gas_pct("nitrogen"), 50.0);
    assert_eq!(
        g1.get(7, 1).expect("room C").gas_pct("carbon_dioxide"),
        50.0
    );
}

#[test]
fn hull_breach_vents_all_gases_proportionally() {
    let mut app = setup_headless_sim_app();

    let mut grid = build_grid(3, 3, &["###", "#.#", "###"]);
    {
        let tile = grid.get_mut(1, 1).expect("tile");
        tile.gases.clear();
        tile.set_gas_pct("oxygen", 60.0);
        tile.set_gas_pct("nitrogen", 30.0);
        tile.set_gas_pct("carbon_dioxide", 10.0);
        tile.breach_severity = 1.0;
    }
    let ship = app.world_mut().spawn(grid).id();

    // Vent for 0.125s (8 ticks): partial depletion must preserve 60:30:10 proportions.
    step_ticks(&mut app, 8);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        let tile = g.get(1, 1).expect("tile");
        let o2 = tile.gas_pct("oxygen");
        let n2 = tile.gas_pct("nitrogen");
        let co2 = tile.gas_pct("carbon_dioxide");
        let total = o2 + n2 + co2;
        assert!(total > 5.0 && total < 80.0, "partial vent total={total}");
        assert!((o2 / total - 0.60).abs() < 1e-4, "O2 ratio {}", o2 / total);
        assert!((n2 / total - 0.30).abs() < 1e-4, "N2 ratio {}", n2 / total);
        assert!(
            (co2 / total - 0.10).abs() < 1e-4,
            "CO2 ratio {}",
            co2 / total
        );
    }

    // Vent for 3.0s more: all gases empty to 0.0.
    step_ticks(&mut app, 192);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        let tile = g.get(1, 1).expect("tile");
        assert_eq!(tile.gas_pct("oxygen"), 0.0);
        assert_eq!(tile.gas_pct("nitrogen"), 0.0);
        assert_eq!(tile.gas_pct("carbon_dioxide"), 0.0);
    }
}

#[test]
fn fire_combustion_checks_supports_combustion_flag_across_gases() {
    let mut app = setup_headless_sim_app();

    // Room 1: 100% Nitrogen (supports_combustion: false) + fire 50.0.
    let mut n2_grid = build_grid(4, 3, &["####", "#..#", "####"]);
    for x in 1..=2 {
        let t = n2_grid.get_mut(x, 1).expect("tile");
        t.gases.clear();
        t.set_gas_pct("nitrogen", 100.0);
    }
    n2_grid.get_mut(1, 1).expect("fire").fire_intensity = 50.0;

    // Room 2: 50% Oxygen + 50% Nitrogen + fire 50.0.
    let mut mix_grid = build_grid(4, 3, &["####", "#..#", "####"]);
    for x in 1..=2 {
        let t = mix_grid.get_mut(x, 1).expect("tile");
        t.gases.clear();
        t.set_gas_pct("oxygen", 50.0);
        t.set_gas_pct("nitrogen", 50.0);
    }
    mix_grid.get_mut(1, 1).expect("fire").fire_intensity = 50.0;

    let n2_ship = app.world_mut().spawn(n2_grid).id();
    let mix_ship = app.world_mut().spawn(mix_grid).id();

    step_ticks(&mut app, 128); // 2.0s

    let g_n2 = app.world().get::<ShipInteriorGrid>(n2_ship).expect("n2");
    assert_eq!(
        g_n2.get(1, 1).expect("tile").fire_intensity,
        0.0,
        "fire in pure nitrogen must self-extinguish"
    );
    assert_eq!(g_n2.get(2, 1).expect("neighbor").fire_intensity, 0.0);
    assert_eq!(g_n2.get(1, 1).expect("tile").gas_pct("nitrogen"), 100.0);

    let g_mix = app.world().get::<ShipInteriorGrid>(mix_ship).expect("mix");
    assert!(
        g_mix.get(1, 1).expect("tile").fire_intensity > 50.0,
        "fire in O2+N2 mix must grow"
    );
    assert!(
        g_mix.get(1, 1).expect("tile").gas_pct("oxygen") < 50.0,
        "fire must consume oxygen"
    );
    assert!(
        (g_mix.get(1, 1).expect("tile").gas_pct("nitrogen") - 50.0).abs() < 1e-4,
        "fire must not consume non-combustible nitrogen"
    );

    // Custom GasDef with supports_combustion: true sustains combustion on non-"oxygen" gas.
    let mut custom_defs = HashMap::new();
    custom_defs.insert(
        "fluorine".to_string(),
        GasDef {
            id: "fluorine".to_string(),
            display_name: "Fluorine".to_string(),
            supports_combustion: true,
            diffusion_rate_mult: 1.0,
        },
    );
    let mut custom_grid = build_grid(3, 3, &["###", "#.#", "###"]);
    custom_grid.get_mut(1, 1).expect("tile").gases.clear();
    custom_grid
        .get_mut(1, 1)
        .expect("tile")
        .set_gas_pct("fluorine", 80.0);
    custom_grid.get_mut(1, 1).expect("tile").fire_intensity = 40.0;
    let cfg = AtmosphereFireConfig::default();
    step_atmosphere_and_fire(&mut custom_grid, 0.25, &cfg, Some(&custom_defs));
    assert!(custom_grid.get(1, 1).expect("tile").fire_intensity > 40.0);
    assert!(custom_grid.get(1, 1).expect("tile").gas_pct("fluorine") < 80.0);
}
