use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    GridPos, GridSize, PersistentId, ShipInteriorGrid, ShipTile, Submodule, SubmoduleCategory,
    TileKind,
};
use project_horizon::resources::SimClock;
use project_horizon::systems::SimPlugin;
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
        conduit_intact: matches!(
            kind,
            TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Hardpoint
        ),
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

fn make_reactor(ship_id: PersistentId, x: u16, y: u16, width: u16, height: u16) -> Submodule {
    Submodule {
        def_id: "test_reactor".to_string(),
        display_name: "Test Reactor".to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        category: SubmoduleCategory::Reactor,
        ship_id,
        grid_pos: GridPos(x, y),
        footprint: GridSize { width, height },
        power_output_mw: 18.0,
        power_draw_mw: 0.0,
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

fn step_ticks(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.update();
    }
}

#[test]
fn single_path_flood_fill_and_corridor_severance_cuts_downstream_power() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(1001);

    // 9x3 grid: Reactor room (1..=2) | closed BulkheadDoor (3) | Corridor (4..=5) | Room B (6..=7)
    // Plus an Airlock at (4, 2) which has conduit_intact = false.
    let mut grid = build_grid(9, 3, &["#########", "#..+==..#", "####A####"]);
    // Pre-mark an isolated tile as power_connected = true to verify stale power is cleared.
    grid.get_mut(7, 1).expect("tile").power_connected = true;

    let ship = app.world_mut().spawn((ship_pid, grid)).id();
    let reactor_ent = app
        .world_mut()
        .spawn((PersistentId(1002), make_reactor(ship_pid, 1, 1, 1, 1)))
        .id();

    step_ticks(&mut app, 1);

    // Every intact-conduit tile reachable from (1, 1) (including closed BulkheadDoor) is powered;
    // walls and Airlock remain unpowered.
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        for x in 1..=7 {
            assert!(
                g.get(x, 1).expect("tile").power_connected,
                "tile ({x}, 1) should be powered through intact conduits"
            );
        }
        assert!(!g.get(0, 1).expect("wall").power_connected);
        assert!(!g.get(4, 2).expect("airlock").power_connected);
    }

    // Sever single corridor conduit at (4, 1): downstream (4..=7, 1) loses power immediately.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(4, 1)
        .expect("corridor")
        .conduit_intact = false;

    step_ticks(&mut app, 1);

    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        for x in 1..=3 {
            assert!(
                g.get(x, 1).expect("upstream").power_connected,
                "upstream tile ({x}, 1) should stay powered"
            );
        }
        for x in 4..=7 {
            assert!(
                !g.get(x, 1).expect("downstream").power_connected,
                "severed/downstream tile ({x}, 1) must lose power immediately"
            );
        }
    }

    // Repair conduit at (4, 1) -> downstream power restores immediately.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(4, 1)
        .expect("corridor")
        .conduit_intact = true;

    step_ticks(&mut app, 1);
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(7, 1)
            .expect("room B")
            .power_connected
    );

    // Deactivate reactor -> entire ship loses power immediately.
    app.world_mut()
        .get_mut::<Submodule>(reactor_ent)
        .expect("reactor")
        .active = false;

    step_ticks(&mut app, 1);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        for x in 1..=7 {
            assert!(
                !g.get(x, 1).expect("tile").power_connected,
                "tile ({x}, 1) must lose power when reactor is inactive"
            );
        }
    }

    // Reactivate reactor, then destroy it (health = 0.0) -> no power.
    {
        let mut r = app
            .world_mut()
            .get_mut::<Submodule>(reactor_ent)
            .expect("reactor");
        r.active = true;
        r.health = 0.0;
    }

    step_ticks(&mut app, 1);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        for x in 1..=7 {
            assert!(
                !g.get(x, 1).expect("tile").power_connected,
                "tile ({x}, 1) must lose power when reactor health <= 0.0"
            );
        }
    }

    // Even when SimClock is paused (0x), topological power_connected still updates cleanly.
    app.world_mut().resource_mut::<SimClock>().paused = true;
    app.world_mut()
        .get_mut::<Submodule>(reactor_ent)
        .expect("reactor")
        .health = 50.0;
    step_ticks(&mut app, 1);
    assert!(
        app.world()
            .get::<ShipInteriorGrid>(ship)
            .expect("grid")
            .get(7, 1)
            .expect("room B")
            .power_connected
    );
}

#[test]
fn redundant_corridor_loop_preserves_downstream_power_until_all_paths_severed() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(2001);

    // Reactor at (1, 2); upper corridor y=1 and lower corridor y=3 both feed downstream room x=5.
    let grid = build_grid(
        7,
        5,
        &["#######", "#====.#", "#.###.#", "#====.#", "#######"],
    );
    let ship = app.world_mut().spawn((ship_pid, grid)).id();
    app.world_mut()
        .spawn((PersistentId(2002), make_reactor(ship_pid, 1, 2, 1, 1)));

    step_ticks(&mut app, 1);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(5, 2).expect("downstream").power_connected);
    }

    // Sever upper branch only -> downstream (5, 2) stays powered via lower branch.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(3, 1)
        .expect("upper corridor")
        .conduit_intact = false;

    step_ticks(&mut app, 1);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(!g.get(3, 1).expect("severed upper").power_connected);
        assert!(g.get(4, 1).expect("backfed upper").power_connected);
        assert!(
            g.get(5, 2)
                .expect("downstream via lower loop")
                .power_connected
        );
    }

    // Sever lower branch as well -> downstream (5, 2) loses power immediately.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(3, 3)
        .expect("lower corridor")
        .conduit_intact = false;

    step_ticks(&mut app, 1);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(1, 2).expect("reactor").power_connected);
        assert!(g.get(2, 1).expect("upstream upper").power_connected);
        assert!(g.get(2, 3).expect("upstream lower").power_connected);
        assert!(!g.get(4, 1).expect("isolated upper").power_connected);
        assert!(!g.get(4, 3).expect("isolated lower").power_connected);
        assert!(!g.get(5, 2).expect("downstream cut").power_connected);
    }
}

#[test]
fn multi_tile_reactor_orthogonal_only_and_multi_ship_isolation() {
    let mut app = setup_headless_sim_app();
    let ship_a_pid = PersistentId(3001);
    let ship_b_pid = PersistentId(3002);

    // 2x2 reactor at (1, 1)..=(2, 2); (3, 3) is only diagonally adjacent to (2, 2) through walls.
    let grid_a = build_grid(5, 5, &["#####", "#..##", "#..##", "###.#", "#####"]);
    let grid_b = build_grid(4, 3, &["####", "#..#", "####"]);

    let ship_a = app.world_mut().spawn((ship_a_pid, grid_a)).id();
    let ship_b = app.world_mut().spawn((ship_b_pid, grid_b)).id();

    app.world_mut()
        .spawn((PersistentId(3003), make_reactor(ship_a_pid, 1, 1, 2, 2)));

    step_ticks(&mut app, 1);

    let ga = app.world().get::<ShipInteriorGrid>(ship_a).expect("ship A");
    assert!(ga.get(1, 1).expect("r00").power_connected);
    assert!(ga.get(2, 1).expect("r10").power_connected);
    assert!(ga.get(1, 2).expect("r01").power_connected);
    assert!(ga.get(2, 2).expect("r11").power_connected);
    assert!(
        !ga.get(3, 3).expect("diagonal pocket").power_connected,
        "diagonal adjacency across walls must not conduct power"
    );

    let gb = app.world().get::<ShipInteriorGrid>(ship_b).expect("ship B");
    assert!(!gb.get(1, 1).expect("ship B").power_connected);
    assert!(!gb.get(2, 1).expect("ship B").power_connected);
}

fn make_life_support(ship_id: PersistentId, x: u16, y: u16, o2_per_sec: f32) -> Submodule {
    let mut gas_generation = HashMap::new();
    if o2_per_sec != 0.0 {
        gas_generation.insert("oxygen".to_string(), o2_per_sec);
    }
    Submodule {
        def_id: "test_lifesupport".to_string(),
        display_name: "Test Life Support".to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        category: SubmoduleCategory::LifeSupport,
        ship_id,
        grid_pos: GridPos(x, y),
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: 0.0,
        power_draw_mw: 3.5,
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

fn total_interior_o2(grid: &ShipInteriorGrid) -> f32 {
    grid.tiles.iter().map(|t| t.gas_pct("oxygen")).sum()
}

fn total_interior_gas(grid: &ShipInteriorGrid, gas_id: &str) -> f32 {
    grid.tiles.iter().map(|t| t.gas_pct(gas_id)).sum()
}

#[test]
fn life_support_replenishes_local_o2_only_when_powered_active_healthy_and_unbreached() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(4001);

    // Reactor (1,1) -> Corridor (2,1) -> Life Support (3,1) -> Floor (4,1).
    let mut grid = build_grid(6, 3, &["######", "#.=..#", "######"]);
    for x in 1..=4 {
        grid.get_mut(x, 1).expect("tile").set_gas_pct("oxygen", 0.0);
    }

    let ship = app.world_mut().spawn((ship_pid, grid)).id();
    let reactor_ent = app
        .world_mut()
        .spawn((PersistentId(4002), make_reactor(ship_pid, 1, 1, 1, 1)))
        .id();
    let ls_ent = app
        .world_mut()
        .spawn((PersistentId(4003), make_life_support(ship_pid, 3, 1, 12.0)))
        .id();

    // 1.0s at 1x: Life Support generates 12.0% O2 total and diffusion spreads it locally.
    step_ticks(&mut app, 64);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        let total = total_interior_o2(g);
        assert!(
            (total - 12.0).abs() < 0.01,
            "expected ~12.0 total O2 after 1.0s, got {total}"
        );
        assert!(g.get(3, 1).expect("ls tile").gas_pct("oxygen") > 0.0);
        assert!(g.get(4, 1).expect("neighbor").gas_pct("oxygen") > 0.0);
    }

    // Sever conduit at (2, 1): power_connected drops on (3, 1) and O2 stops increasing.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(2, 1)
        .expect("corridor")
        .conduit_intact = false;
    step_ticks(&mut app, 64);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(!g.get(3, 1).expect("ls tile").power_connected);
        let total = total_interior_o2(g);
        assert!(
            (total - 12.0).abs() < 0.01,
            "unpowered Life Support must not generate O2, got {total}"
        );
    }

    // Repair conduit at (2, 1): O2 generation resumes (+12.0 -> ~24.0).
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(2, 1)
        .expect("corridor")
        .conduit_intact = true;
    step_ticks(&mut app, 64);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(3, 1).expect("ls tile").power_connected);
        let total = total_interior_o2(g);
        assert!(
            (total - 24.0).abs() < 0.01,
            "repowered Life Support must resume O2 generation (~24.0), got {total}"
        );
    }

    // Deactivate Life Support -> O2 generation stops.
    app.world_mut()
        .get_mut::<Submodule>(ls_ent)
        .expect("ls")
        .active = false;
    step_ticks(&mut app, 64);
    {
        let total = total_interior_o2(app.world().get::<ShipInteriorGrid>(ship).expect("grid"));
        assert!(
            (total - 24.0).abs() < 0.01,
            "inactive Life Support must stop O2 generation, got {total}"
        );
    }

    // Reactivate, then damage Life Support (health = 0.0) -> O2 generation stops.
    {
        let mut ls = app.world_mut().get_mut::<Submodule>(ls_ent).expect("ls");
        ls.active = true;
        ls.health = 0.0;
    }
    step_ticks(&mut app, 64);
    {
        let total = total_interior_o2(app.world().get::<ShipInteriorGrid>(ship).expect("grid"));
        assert!(
            (total - 24.0).abs() < 0.01,
            "damaged Life Support (health == 0.0) must stop O2 generation, got {total}"
        );
    }

    // Restore Life Support health, then deactivate Reactor -> unpowered Life Support stops.
    app.world_mut()
        .get_mut::<Submodule>(ls_ent)
        .expect("ls")
        .health = 100.0;
    app.world_mut()
        .get_mut::<Submodule>(reactor_ent)
        .expect("reactor")
        .active = false;
    step_ticks(&mut app, 64);
    {
        let total = total_interior_o2(app.world().get::<ShipInteriorGrid>(ship).expect("grid"));
        assert!(
            (total - 24.0).abs() < 0.01,
            "Life Support with inactive Reactor must stop O2 generation, got {total}"
        );
    }

    // Separate breached check: 4x3 ship with Reactor (1,1) + Life Support (2,1) at 0% O2 and breach_severity = 0.5.
    let breach_pid = PersistentId(4010);
    let mut breach_grid = build_grid(4, 3, &["####", "#..#", "####"]);
    breach_grid
        .get_mut(1, 1)
        .expect("r")
        .set_gas_pct("oxygen", 0.0);
    breach_grid
        .get_mut(2, 1)
        .expect("ls")
        .set_gas_pct("oxygen", 0.0);
    breach_grid.get_mut(2, 1).expect("ls").breach_severity = 0.5;
    let breach_ship = app.world_mut().spawn((breach_pid, breach_grid)).id();
    app.world_mut()
        .spawn((PersistentId(4011), make_reactor(breach_pid, 1, 1, 1, 1)));
    app.world_mut().spawn((
        PersistentId(4012),
        make_life_support(breach_pid, 2, 1, 12.0),
    ));

    step_ticks(&mut app, 64);
    {
        let g = app
            .world()
            .get::<ShipInteriorGrid>(breach_ship)
            .expect("breach grid");
        assert_eq!(
            g.get(2, 1).expect("breached ls").gas_pct("oxygen"),
            0.0,
            "breached Life Support tile must not generate O2"
        );
        assert_eq!(
            g.get(1, 1).expect("reactor tile").gas_pct("oxygen"),
            0.0,
            "no O2 should leak in from breached Life Support"
        );
    }

    // Patch the breach -> O2 generation begins immediately.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(breach_ship)
        .expect("breach grid")
        .get_mut(2, 1)
        .expect("ls")
        .breach_severity = 0.0;
    step_ticks(&mut app, 64);
    {
        let total = total_interior_o2(
            app.world()
                .get::<ShipInteriorGrid>(breach_ship)
                .expect("breach grid"),
        );
        assert!(
            (total - 12.0).abs() < 0.01,
            "patched Life Support must begin generating O2 (~12.0), got {total}"
        );
    }
}

fn setup_life_support_clock_scenario(paused: bool, speed_multiplier: u8) -> (App, Entity) {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(5001);
    let mut grid = build_grid(6, 3, &["######", "#.=..#", "######"]);
    for x in 1..=4 {
        grid.get_mut(x, 1).expect("tile").set_gas_pct("oxygen", 0.0);
    }

    let ship = app.world_mut().spawn((ship_pid, grid)).id();
    app.world_mut()
        .spawn((PersistentId(5002), make_reactor(ship_pid, 1, 1, 1, 1)));
    app.world_mut()
        .spawn((PersistentId(5003), make_life_support(ship_pid, 3, 1, 12.0)));

    {
        let mut clock = app.world_mut().resource_mut::<SimClock>();
        clock.paused = paused;
        clock.speed_multiplier = speed_multiplier;
    }

    (app, ship)
}

#[test]
fn life_support_scales_with_sim_clock_0x_1x_4x_16x_and_is_deterministic() {
    let (mut app_0x, ship_0x) = setup_life_support_clock_scenario(true, 16);
    let (mut app_1x, ship_1x) = setup_life_support_clock_scenario(false, 1);
    let (mut app_4x, ship_4x) = setup_life_support_clock_scenario(false, 4);
    let (mut app_16x, ship_16x) = setup_life_support_clock_scenario(false, 16);

    step_ticks(&mut app_0x, 64);
    step_ticks(&mut app_1x, 64);
    step_ticks(&mut app_4x, 16);
    step_ticks(&mut app_16x, 4);

    let g_0x = app_0x.world().get::<ShipInteriorGrid>(ship_0x).expect("0x");
    assert_eq!(
        total_interior_o2(g_0x),
        0.0,
        "paused SimClock (0x) must not generate O2"
    );

    let g_1x = app_1x.world().get::<ShipInteriorGrid>(ship_1x).expect("1x");
    let g_4x = app_4x.world().get::<ShipInteriorGrid>(ship_4x).expect("4x");
    let g_16x = app_16x
        .world()
        .get::<ShipInteriorGrid>(ship_16x)
        .expect("16x");

    assert!((total_interior_o2(g_1x) - 12.0).abs() < 0.01);

    for (idx, ((t1, t4), t16)) in g_1x
        .tiles
        .iter()
        .zip(g_4x.tiles.iter())
        .zip(g_16x.tiles.iter())
        .enumerate()
    {
        assert_eq!(t1.gases, t4.gases, "1x vs 4x mismatch at tile {idx}");
        assert_eq!(t1.gases, t16.gases, "1x vs 16x mismatch at tile {idx}");
    }
}

#[test]
fn life_support_generates_and_scrubs_multiple_gases_when_powered_and_active() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(5501);

    let mut grid = build_grid(6, 3, &["######", "#.=..#", "######"]);
    for x in 1..=4 {
        let tile = grid.get_mut(x, 1).expect("tile");
        tile.gases.clear();
        tile.set_gas_pct("carbon_dioxide", 25.0);
    }

    let ship = app.world_mut().spawn((ship_pid, grid)).id();
    app.world_mut()
        .spawn((PersistentId(5502), make_reactor(ship_pid, 1, 1, 1, 1)));

    let mut ls = make_life_support(ship_pid, 3, 1, 10.0);
    ls.gas_generation.insert("nitrogen".to_string(), 6.0);
    ls.gas_scrubbing.insert("carbon_dioxide".to_string(), 15.0);
    let ls_ent = app.world_mut().spawn((PersistentId(5503), ls)).id();

    // Run 1.0s: generates 10.0 O2 and 6.0 N2 while scrubbing 15.0 CO2 (100.0 -> 85.0).
    step_ticks(&mut app, 64);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        let total_o2 = total_interior_gas(g, "oxygen");
        let total_n2 = total_interior_gas(g, "nitrogen");
        let total_co2 = total_interior_gas(g, "carbon_dioxide");
        assert!(
            (total_o2 - 10.0).abs() < 0.05,
            "expected ~10 O2, got {total_o2}"
        );
        assert!(
            (total_n2 - 6.0).abs() < 0.05,
            "expected ~6 N2, got {total_n2}"
        );
        assert!(
            (total_co2 - 85.0).abs() < 0.05,
            "expected ~85 CO2 after scrubbing 15, got {total_co2}"
        );
    }

    // Deactivating Life Support stops both generation and scrubbing.
    app.world_mut()
        .get_mut::<Submodule>(ls_ent)
        .expect("ls")
        .active = false;
    step_ticks(&mut app, 64);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!((total_interior_gas(g, "oxygen") - 10.0).abs() < 0.05);
        assert!((total_interior_gas(g, "nitrogen") - 6.0).abs() < 0.05);
        assert!((total_interior_gas(g, "carbon_dioxide") - 85.0).abs() < 0.05);
    }
}

#[test]
fn non_finite_submodules_out_of_bounds_and_malformed_grids_never_panic() {
    let mut app = setup_headless_sim_app();
    let ship_pid = PersistentId(6001);

    let mut grid = build_grid(4, 3, &["####", "#..#", "####"]);
    grid.get_mut(1, 1)
        .expect("tile")
        .gases
        .insert("oxygen".to_string(), f32::NAN);
    grid.get_mut(2, 1)
        .expect("tile")
        .gases
        .insert("oxygen".to_string(), 250.0);
    grid.get_mut(2, 1)
        .expect("tile")
        .gases
        .insert("carbon_dioxide".to_string(), -10.0);
    let ship = app.world_mut().spawn((ship_pid, grid)).id();

    // Malformed grid (width*height != tiles.len()) and grid without PersistentId.
    let malformed_pid = PersistentId(6002);
    let malformed_grid = ShipInteriorGrid {
        width: 8,
        height: 8,
        tiles: vec![make_tile(TileKind::Floor, false, 50.0)],
    };
    let malformed_ship = app.world_mut().spawn((malformed_pid, malformed_grid)).id();
    let no_pid_ship = app
        .world_mut()
        .spawn(build_grid(3, 3, &["###", "#.#", "###"]))
        .id();

    // Non-finite reactor health & O2 generation, plus out-of-bounds footprints.
    let mut bad_reactor = make_reactor(ship_pid, 1, 1, 1, 1);
    bad_reactor.health = f32::NAN;
    app.world_mut().spawn((PersistentId(6003), bad_reactor));

    let mut inf_reactor = make_reactor(ship_pid, 99, 99, u16::MAX, u16::MAX);
    inf_reactor.health = f32::INFINITY;
    app.world_mut().spawn((PersistentId(6004), inf_reactor));

    let mut valid_reactor = make_reactor(ship_pid, 1, 1, 1, 1);
    valid_reactor.health = 100.0;
    app.world_mut().spawn((PersistentId(6005), valid_reactor));

    let mut bad_ls = make_life_support(ship_pid, 2, 1, f32::INFINITY);
    bad_ls.health = f32::NAN;
    app.world_mut().spawn((PersistentId(6006), bad_ls));

    let oob_ls = make_life_support(malformed_pid, 2, 2, 20.0);
    app.world_mut().spawn((PersistentId(6007), oob_ls));

    // Healthy oversized (u16::MAX) Reactor & Life Support footprints must clamp to grid bounds without hanging.
    let huge_reactor = make_reactor(ship_pid, 1, 1, u16::MAX, u16::MAX);
    app.world_mut().spawn((PersistentId(6008), huge_reactor));

    let mut huge_ls = make_life_support(ship_pid, 1, 1, 12.0);
    huge_ls
        .gas_scrubbing
        .insert("carbon_dioxide".to_string(), 4.0);
    huge_ls.footprint = GridSize {
        width: u16::MAX,
        height: u16::MAX,
    };
    app.world_mut().spawn((PersistentId(6009), huge_ls));

    step_ticks(&mut app, 8);

    let g = app.world().get::<ShipInteriorGrid>(ship).expect("ship");
    for tile in &g.tiles {
        for &pct in tile.gases.values() {
            assert!(pct.is_finite());
            assert!((0.0..=100.0).contains(&pct));
        }
    }
    assert_eq!(
        app.world()
            .get::<ShipInteriorGrid>(malformed_ship)
            .expect("malformed")
            .tiles
            .len(),
        1
    );
    assert!(
        !app.world()
            .get::<ShipInteriorGrid>(no_pid_ship)
            .expect("no pid")
            .get(1, 1)
            .expect("tile")
            .power_connected
    );
}

#[test]
fn starter_aegis_mule_powers_factory_submodules_with_redundant_loop() {
    let mut app = setup_headless_sim_app();

    let ship = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<ShipInteriorGrid>>();
        q.single(app.world()).expect("starter ship spawned")
    };

    step_ticks(&mut app, 1);

    // Reactor (2,2), Life Support (4,1), Medbay (6,1), Cargo (5,3) are all powered.
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(2, 2).expect("reactor").power_connected);
        assert!(g.get(4, 1).expect("lifesupport").power_connected);
        assert!(g.get(6, 1).expect("medbay").power_connected);
        assert!(g.get(5, 3).expect("cargo").power_connected);
        assert!(!g.get(4, 5).expect("airlock").power_connected);
    }

    // Sever upper bulkhead conduit (3, 2) only: lower loop through (3, 4) preserves downstream power.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(3, 2)
        .expect("upper bulkhead")
        .conduit_intact = false;
    step_ticks(&mut app, 1);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(4, 1).expect("lifesupport via loop").power_connected);
        assert!(g.get(6, 1).expect("medbay via loop").power_connected);
        assert!(g.get(5, 3).expect("cargo via loop").power_connected);
    }

    // Sever lower bulkhead conduit (3, 4) too: forward sections lose power while engine room stays powered.
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship)
        .expect("grid")
        .get_mut(3, 4)
        .expect("lower bulkhead")
        .conduit_intact = false;
    step_ticks(&mut app, 1);
    {
        let g = app.world().get::<ShipInteriorGrid>(ship).expect("grid");
        assert!(g.get(2, 2).expect("reactor").power_connected);
        assert!(g.get(0, 2).expect("engine hardpoint").power_connected);
        assert!(!g.get(4, 1).expect("lifesupport cut").power_connected);
        assert!(!g.get(6, 1).expect("medbay cut").power_connected);
        assert!(!g.get(5, 3).expect("cargo cut").power_connected);
    }
}
