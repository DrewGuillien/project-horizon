use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{ShipInteriorGrid, ShipTile, TileKind};
use project_horizon::systems::SimPlugin;

fn make_tile(kind: TileKind, door_open: bool, oxygen_pct: f32) -> ShipTile {
    ShipTile {
        kind,
        door_open,
        oxygen_pct,
        fire_intensity: 0.0,
        power_connected: false,
        conduit_intact: !matches!(kind, TileKind::HullWall | TileKind::Airlock),
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: None,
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
    grid.get_mut(4, 1).expect("tile").oxygen_pct = 0.0;
    grid.get_mut(5, 1).expect("tile").oxygen_pct = 0.0;

    let ship = app.world_mut().spawn(grid).id();

    // 1 second (64 ticks at 1x) with both BulkheadDoor and Airlock closed.
    step_ticks(&mut app, 64);

    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert_eq!(g.get(0, 0).expect("wall").oxygen_pct, 0.0);
        assert_eq!(g.get(1, 1).expect("room A").oxygen_pct, 100.0);
        assert_eq!(g.get(2, 1).expect("room A").oxygen_pct, 100.0);
        assert_eq!(g.get(3, 1).expect("closed door").oxygen_pct, 0.0);
        assert_eq!(g.get(4, 1).expect("room B").oxygen_pct, 0.0);
        assert_eq!(g.get(5, 1).expect("room B").oxygen_pct, 0.0);
        assert_eq!(g.get(6, 1).expect("closed airlock").oxygen_pct, 0.0);
        assert_eq!(g.get(7, 1).expect("room C").oxygen_pct, 100.0);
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
            .map(|x| g.get(x, 1).expect("tile").oxygen_pct)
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
        assert_eq!(g.get(6, 1).expect("closed airlock").oxygen_pct, 0.0);
        assert_eq!(g.get(7, 1).expect("room C").oxygen_pct, 100.0);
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
        let total: f32 = (1..=7).map(|x| g.get(x, 1).expect("tile").oxygen_pct).sum();
        assert!(
            (total - 300.0).abs() < 0.05,
            "total O2 across all 7 connected tiles must be conserved (~300.0), got {total}"
        );
        let room_c_o2 = g.get(7, 1).expect("room C").oxygen_pct;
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
    grid.get_mut(3, 1).expect("door").oxygen_pct = 100.0;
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
        let breached_o2 = g.get(1, 1).expect("breached").oxygen_pct;
        let neighbor_o2 = g.get(2, 1).expect("neighbor").oxygen_pct;
        assert!(
            breached_o2 < 15.0,
            "breached tile should vent rapidly (<15% after 1s), got {breached_o2}"
        );
        assert!(
            neighbor_o2 < 75.0,
            "unsealed neighbor should vent via diffusion (<75% after 1s), got {neighbor_o2}"
        );
        assert_eq!(g.get(3, 1).expect("closed door").oxygen_pct, 100.0);
        assert_eq!(g.get(4, 1).expect("room B").oxygen_pct, 100.0);
        assert_eq!(g.get(5, 1).expect("room B").oxygen_pct, 100.0);

        let wg = app
            .world()
            .get::<ShipInteriorGrid>(wall_ship)
            .expect("wall ship");
        assert!(
            wg.get(1, 1)
                .expect("floor next to breached wall")
                .oxygen_pct
                < 25.0,
            "floor adjacent to breached HullWall must vent rapidly"
        );

        let severe_o2 = app
            .world()
            .get::<ShipInteriorGrid>(severe_ship)
            .expect("severe")
            .get(1, 1)
            .expect("tile")
            .oxygen_pct;
        let mild_o2 = app
            .world()
            .get::<ShipInteriorGrid>(mild_ship)
            .expect("mild")
            .get(1, 1)
            .expect("tile")
            .oxygen_pct;
        assert!(
            severe_o2 < mild_o2,
            "higher breach_severity ({severe_o2}) must vent faster than lower ({mild_o2})"
        );
    }

    // After 5 more seconds, Room A drains near 0% while Room B remains sealed at 100%.
    step_ticks(&mut app, 320);

    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(1, 1).expect("breached").oxygen_pct < 1.0);
        assert!(g.get(2, 1).expect("neighbor").oxygen_pct < 2.0);
        assert_eq!(g.get(4, 1).expect("room B").oxygen_pct, 100.0);
        assert_eq!(g.get(5, 1).expect("room B").oxygen_pct, 100.0);
    }
}

#[test]
fn fire_consumes_o2_spreads_across_open_tiles_and_self_extinguishes_below_threshold() {
    let mut app = setup_headless_sim_app();

    // 8x3 grid: Room A (1..=2) | open BulkheadDoor (3) | Room B (4) | closed Airlock (5) | Room C (6)
    let mut grid = build_grid(8, 3, &["########", "#..+.A.#", "########"]);
    grid.get_mut(3, 1).expect("door").door_open = true;
    grid.get_mut(3, 1).expect("door").oxygen_pct = 100.0;
    grid.get_mut(5, 1).expect("airlock").oxygen_pct = 100.0;
    // Start a small fire (intensity 5.0 < spread threshold 25.0) at (1, 1).
    grid.get_mut(1, 1).expect("fire origin").fire_intensity = 5.0;

    let ship = app.world_mut().spawn(grid).id();

    // After 1 tick (1/64s), fire is still below spread threshold so neighbor (2, 1) has not ignited yet.
    step_ticks(&mut app, 1);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(1, 1).expect("origin").fire_intensity > 5.0);
        assert!(g.get(1, 1).expect("origin").oxygen_pct < 100.0);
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
                tile.oxygen_pct < 15.0,
                "tile ({x}, 1) O2 should be depleted below combustion threshold, got {}",
                tile.oxygen_pct
            );
            assert_eq!(
                tile.fire_intensity, 0.0,
                "fire on tile ({x}, 1) must self-extinguish once O2 drops below combustion threshold"
            );
        }
        assert_eq!(g.get(6, 1).expect("room C").oxygen_pct, 100.0);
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
    assert!(g.get(1, 1).expect("tile").oxygen_pct < 5.0);
    assert!(g.get(2, 1).expect("tile").oxygen_pct < 5.0);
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
            tile.oxygen_pct = 20.0;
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
            before.oxygen_pct, after.oxygen_pct,
            "paused O2 changed at tile {idx}"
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
        assert_eq!(
            t1.oxygen_pct, t4.oxygen_pct,
            "1x vs 4x O2 mismatch at tile {idx}"
        );
        assert_eq!(
            t1.oxygen_pct, t16.oxygen_pct,
            "1x vs 16x O2 mismatch at tile {idx}"
        );
        assert_eq!(
            t1.oxygen_pct, tm.oxygen_pct,
            "1x vs mixed+pause O2 mismatch at tile {idx}"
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
    assert!(g_1x.get(8, 3).expect("breached").oxygen_pct < 10.0);
}

#[test]
fn non_finite_values_and_malformed_grids_never_panic() {
    use project_horizon::resources::SimClock;

    let mut app = setup_headless_sim_app();

    let mut bad_grid = build_grid(4, 3, &["####", "#..#", "####"]);
    bad_grid.get_mut(1, 1).expect("tile").oxygen_pct = f32::NAN;
    bad_grid.get_mut(1, 1).expect("tile").fire_intensity = f32::INFINITY;
    bad_grid.get_mut(2, 1).expect("tile").oxygen_pct = 250.0;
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
        assert!(tile.oxygen_pct.is_finite());
        assert!((0.0..=100.0).contains(&tile.oxygen_pct));
        assert!(tile.fire_intensity.is_finite());
        assert!((0.0..=100.0).contains(&tile.fire_intensity));
    }

    let mg = app
        .world()
        .get::<ShipInteriorGrid>(malformed_ship)
        .expect("malformed ship");
    assert_eq!(mg.tiles.len(), 1);
}
