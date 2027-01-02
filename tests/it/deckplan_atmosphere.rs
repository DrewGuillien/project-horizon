//! Headless `SimPlugin` tests for continuous per-room multi-gas atmosphere, `FireNode`, and
//! `BreachNode` simulation on `ShipDeckplan` (`ADR-004`, `ADR-013`).

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    BreachNode, DoorPortal, DoorPortalKind, FireNode, PersistentId, Room, RoomKind, ShipDeckplan,
    WallSegment,
};
use project_horizon::resources::{GasDef, PersistentIdGenerator, SimClock};
use project_horizon::systems::{
    AtmosphereFireConfig, SimPlugin, deckplan_atmosphere_and_fire_system,
    step_deckplan_atmosphere_and_fire,
};
use std::collections::HashMap;

fn rect_polygon(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<[f32; 2]> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

fn make_room(id: u64, name: &str, polygon: Vec<[f32; 2]>, gases: &[(&str, f32)]) -> Room {
    let mut gas_map = HashMap::new();
    for &(gas_id, pct) in gases {
        gas_map.insert(gas_id.to_string(), pct);
    }
    Room {
        id: PersistentId(id),
        name: name.to_string(),
        kind: RoomKind::Bay,
        polygon,
        gases: gas_map,
        temperature_c: 20.0,
    }
}

fn make_door(
    id: u64,
    kind: DoorPortalKind,
    wall_id: u64,
    door_open: bool,
    room_a: u64,
    room_b: Option<u64>,
) -> DoorPortal {
    DoorPortal {
        id: PersistentId(id),
        kind,
        wall_segment_id: PersistentId(wall_id),
        offset_t: 0.5,
        width: 40.0,
        door_open,
        room_a: PersistentId(room_a),
        room_b: room_b.map(PersistentId),
    }
}

fn make_fire(id: u64, pos: [f32; 2], radius: f32, intensity: f32, room_id: u64) -> FireNode {
    FireNode {
        id: PersistentId(id),
        pos,
        radius,
        intensity,
        room_id: PersistentId(room_id),
    }
}

fn make_breach(id: u64, pos: [f32; 2], severity: f32, room_id: u64) -> BreachNode {
    BreachNode {
        id: PersistentId(id),
        pos,
        wall_segment_id: None,
        severity,
        room_id: PersistentId(room_id),
    }
}

fn room_by_id(deckplan: &ShipDeckplan, id: u64) -> &Room {
    deckplan
        .rooms
        .iter()
        .find(|r| r.id == PersistentId(id))
        .expect("room present")
}

fn total_gas_mass(deckplan: &ShipDeckplan, room_ids: &[u64], gas_id: &str) -> f64 {
    room_ids
        .iter()
        .map(|&id| {
            let r = room_by_id(deckplan, id);
            f64::from(r.area()) * f64::from(r.gas_pct(gas_id))
        })
        .sum()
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
fn open_portal_diffuses_multiple_gases_area_weighted_and_conserves_mass() {
    let mut app = setup_headless_sim_app();

    // Room 1: 64x64 (area 4096), Room 2: 192x64 (area 12288) -> 1:3 area ratio.
    let deckplan = ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "Small Bay",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 80.0), ("carbon_dioxide", 80.0)],
            ),
            make_room(
                2,
                "Large Bay",
                rect_polygon(64.0, 0.0, 256.0, 64.0),
                &[("nitrogen", 40.0)],
            ),
        ],
        walls: vec![WallSegment::new(
            PersistentId(10),
            [64.0, 0.0],
            [64.0, 64.0],
            false,
        )],
        doors: vec![make_door(
            20,
            DoorPortalKind::BulkheadDoor,
            10,
            true,
            1,
            Some(2),
        )],
        ..Default::default()
    };

    let init_o2_mass = total_gas_mass(&deckplan, &[1, 2], "oxygen");
    let init_co2_mass = total_gas_mass(&deckplan, &[1, 2], "carbon_dioxide");
    let init_n2_mass = total_gas_mass(&deckplan, &[1, 2], "nitrogen");

    let ship = app.world_mut().spawn(deckplan).id();

    // Early snapshot: CO2 (diffusion_rate_mult: 0.9) must diffuse slower than O2 (1.0).
    step_ticks(&mut app, 8);
    {
        let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
        let r2 = room_by_id(dp, 2);
        assert!(
            r2.gas_pct("oxygen") > r2.gas_pct("carbon_dioxide"),
            "O2 ({}) should diffuse faster than CO2 ({})",
            r2.gas_pct("oxygen"),
            r2.gas_pct("carbon_dioxide")
        );
    }

    // Run ~4 seconds total so rooms closely approach area-weighted equilibrium.
    step_ticks(&mut app, 248);

    let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    let end_o2_mass = total_gas_mass(dp, &[1, 2], "oxygen");
    let end_co2_mass = total_gas_mass(dp, &[1, 2], "carbon_dioxide");
    let end_n2_mass = total_gas_mass(dp, &[1, 2], "nitrogen");

    assert!(
        (end_o2_mass - init_o2_mass).abs() < 1.0,
        "O2 mass must be conserved: init={init_o2_mass}, end={end_o2_mass}"
    );
    assert!(
        (end_co2_mass - init_co2_mass).abs() < 1.0,
        "CO2 mass must be conserved: init={init_co2_mass}, end={end_co2_mass}"
    );
    assert!(
        (end_n2_mass - init_n2_mass).abs() < 1.0,
        "N2 mass must be conserved: init={init_n2_mass}, end={end_n2_mass}"
    );

    // Area-weighted equilibrium:
    // O2 & CO2: (1*80 + 3*0)/4 = 20.0%
    // N2:       (1*0  + 3*40)/4 = 30.0%
    let r1 = room_by_id(dp, 1);
    let r2 = room_by_id(dp, 2);
    assert!(
        (r1.gas_pct("oxygen") - 20.0).abs() < 0.2 && (r2.gas_pct("oxygen") - 20.0).abs() < 0.2,
        "expected O2 equilibrium ~20%, got r1={}, r2={}",
        r1.gas_pct("oxygen"),
        r2.gas_pct("oxygen")
    );
    assert!(
        (r1.gas_pct("carbon_dioxide") - 20.0).abs() < 0.2
            && (r2.gas_pct("carbon_dioxide") - 20.0).abs() < 0.2,
        "expected CO2 equilibrium ~20%, got r1={}, r2={}",
        r1.gas_pct("carbon_dioxide"),
        r2.gas_pct("carbon_dioxide")
    );
    assert!(
        (r1.gas_pct("nitrogen") - 30.0).abs() < 0.2 && (r2.gas_pct("nitrogen") - 30.0).abs() < 0.2,
        "expected N2 equilibrium ~30%, got r1={}, r2={}",
        r1.gas_pct("nitrogen"),
        r2.gas_pct("nitrogen")
    );
}

#[test]
fn closed_bulkhead_door_and_airlock_completely_isolate_gas_and_fire() {
    let mut app = setup_headless_sim_app();

    let deckplan = ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "Burning Bay",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 100.0)],
            ),
            make_room(2, "Vacuum Bay", rect_polygon(64.0, 0.0, 128.0, 64.0), &[]),
            make_room(
                3,
                "Pressurized Bay",
                rect_polygon(-64.0, 0.0, 0.0, 64.0),
                &[("oxygen", 50.0), ("nitrogen", 50.0)],
            ),
        ],
        walls: vec![
            WallSegment::new(PersistentId(10), [64.0, 0.0], [64.0, 64.0], false),
            WallSegment::new(PersistentId(11), [0.0, 0.0], [0.0, 64.0], false),
            WallSegment::new(PersistentId(12), [0.0, 64.0], [64.0, 64.0], true),
        ],
        doors: vec![
            make_door(20, DoorPortalKind::BulkheadDoor, 10, false, 1, Some(2)),
            make_door(21, DoorPortalKind::BulkheadDoor, 11, false, 1, Some(3)),
            make_door(22, DoorPortalKind::Airlock, 12, false, 1, None),
        ],
        fire_nodes: vec![make_fire(100, [32.0, 32.0], 16.0, 80.0, 1)],
        ..Default::default()
    };

    let ship = app.world_mut().spawn(deckplan).id();
    step_ticks(&mut app, 64);

    let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    let r2 = room_by_id(dp, 2);
    let r3 = room_by_id(dp, 3);
    assert_eq!(r2.gas_pct("oxygen"), 0.0);
    assert_eq!(r3.gas_pct("oxygen"), 50.0);
    assert_eq!(r3.gas_pct("nitrogen"), 50.0);
    assert!(
        dp.fire_nodes
            .iter()
            .all(|f| f.room_id != PersistentId(2) && f.room_id != PersistentId(3)),
        "fire must never propagate across closed BulkheadDoor portals"
    );

    // Closed Airlock must not vent Room 1 (Room 1 O2 dropped only from fire combustion).
    let r1_after_closed = room_by_id(dp, 1).gas_pct("oxygen");
    assert!(
        r1_after_closed > 80.0,
        "closed airlock must not vent Room 1, got O2={r1_after_closed}"
    );

    // Open the Airlock to vacuum -> Room 1 must vent sharply.
    app.world_mut()
        .get_mut::<ShipDeckplan>(ship)
        .expect("deckplan")
        .doors
        .iter_mut()
        .find(|d| d.id == PersistentId(22))
        .expect("airlock")
        .door_open = true;

    step_ticks(&mut app, 64);
    let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    let r1_after_open = room_by_id(dp, 1).gas_pct("oxygen");
    assert!(
        r1_after_open < 5.0,
        "open airlock must vent Room 1 to vacuum, got O2={r1_after_open}"
    );
    // Room 3 behind its closed BulkheadDoor remains untouched.
    assert_eq!(room_by_id(dp, 3).gas_pct("oxygen"), 50.0);
    assert_eq!(room_by_id(dp, 3).gas_pct("nitrogen"), 50.0);
}

#[test]
fn breach_node_vents_all_gases_proportionally_scaled_by_room_area() {
    let mut app = setup_headless_sim_app();

    let mix = [
        ("oxygen", 60.0),
        ("nitrogen", 30.0),
        ("carbon_dioxide", 10.0),
    ];
    let deckplan = ShipDeckplan {
        rooms: vec![
            // Area = 4096 (1x legacy tile)
            make_room(1, "Small", rect_polygon(0.0, 0.0, 64.0, 64.0), &mix),
            // Area = 16384 (4x legacy tile)
            make_room(2, "Large", rect_polygon(200.0, 0.0, 328.0, 128.0), &mix),
        ],
        breach_nodes: vec![
            make_breach(100, [0.0, 32.0], 0.25, 1),
            make_breach(101, [200.0, 64.0], 0.25, 2),
        ],
        ..Default::default()
    };

    let ship = app.world_mut().spawn(deckplan).id();
    step_ticks(&mut app, 16);

    let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    let small = room_by_id(dp, 1);
    let large = room_by_id(dp, 2);

    assert!(
        small.gas_pct("oxygen") < large.gas_pct("oxygen"),
        "small room ({}) must vent faster than 4x larger room ({})",
        small.gas_pct("oxygen"),
        large.gas_pct("oxygen")
    );
    assert!(
        large.gas_pct("oxygen") < 60.0,
        "large room must still vent, got {}",
        large.gas_pct("oxygen")
    );

    for (label, room) in [("small", small), ("large", large)] {
        let o2 = room.gas_pct("oxygen");
        let n2 = room.gas_pct("nitrogen");
        let co2 = room.gas_pct("carbon_dioxide");
        assert!(
            (o2 / n2 - 2.0).abs() < 1e-4,
            "{label} O2/N2 ratio drifted: {o2}/{n2}"
        );
        assert!(
            (o2 / co2 - 6.0).abs() < 1e-4,
            "{label} O2/CO2 ratio drifted: {o2}/{co2}"
        );
    }

    // Prolonged venting reaches exact vacuum with no negative/NaN values.
    step_ticks(&mut app, 512);
    let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    let small = room_by_id(dp, 1);
    assert_eq!(small.gas_pct("oxygen"), 0.0);
    assert_eq!(small.gas_pct("nitrogen"), 0.0);
    assert_eq!(small.gas_pct("carbon_dioxide"), 0.0);
}

#[test]
fn fire_combustion_gated_by_gases_ron_supports_combustion() {
    let config = AtmosphereFireConfig::default();
    let mut gas_defs = HashMap::new();
    gas_defs.insert(
        "oxidizer_x".to_string(),
        GasDef {
            id: "oxidizer_x".to_string(),
            display_name: "Oxidizer X".to_string(),
            supports_combustion: true,
            diffusion_rate_mult: 1.0,
        },
    );
    gas_defs.insert(
        "inert_y".to_string(),
        GasDef {
            id: "inert_y".to_string(),
            display_name: "Inert Y".to_string(),
            supports_combustion: false,
            diffusion_rate_mult: 1.0,
        },
    );

    // Room 1: custom oxidizer + inert gas -> fire grows & consumes ONLY oxidizer_x.
    // Room 2: inert gas only -> fire extinguishes & inert_y stays untouched.
    let mut deckplan = ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "Oxidizer",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxidizer_x", 80.0), ("inert_y", 20.0)],
            ),
            make_room(
                2,
                "Inert",
                rect_polygon(100.0, 0.0, 164.0, 64.0),
                &[("inert_y", 100.0)],
            ),
        ],
        fire_nodes: vec![
            make_fire(1, [32.0, 32.0], 16.0, 40.0, 1),
            make_fire(2, [132.0, 32.0], 16.0, 40.0, 2),
        ],
        ..Default::default()
    };

    for _ in 0..64 {
        step_deckplan_atmosphere_and_fire(&mut deckplan, 1.0 / 64.0, &config, Some(&gas_defs));
    }

    let r1 = room_by_id(&deckplan, 1);
    let r2 = room_by_id(&deckplan, 2);
    assert!(
        r1.gas_pct("oxidizer_x") < 80.0,
        "oxidizer_x must be consumed by fire"
    );
    assert_eq!(
        r1.gas_pct("inert_y"),
        20.0,
        "inert_y must not be consumed by fire"
    );
    assert_eq!(
        r2.gas_pct("inert_y"),
        100.0,
        "inert_y must remain untouched in inert room"
    );
    let f1 = deckplan
        .fire_nodes
        .iter()
        .find(|f| f.room_id == PersistentId(1))
        .expect("oxidizer fire still burning");
    assert!(
        f1.intensity > 40.0,
        "custom oxidizer must grow fire, got {}",
        f1.intensity
    );
    assert!(
        deckplan
            .fire_nodes
            .iter()
            .all(|f| f.room_id != PersistentId(2)),
        "fire in inert room must extinguish"
    );

    // Also verify via headless SimPlugin with loaded assets/data/gases.ron.
    let mut app = setup_headless_sim_app();
    let ship = app
        .world_mut()
        .spawn(ShipDeckplan {
            rooms: vec![
                make_room(
                    1,
                    "Nitrogen Only",
                    rect_polygon(0.0, 0.0, 64.0, 64.0),
                    &[("nitrogen", 100.0)],
                ),
                make_room(
                    2,
                    "Oxygen Only",
                    rect_polygon(100.0, 0.0, 164.0, 64.0),
                    &[("oxygen", 20.0)],
                ),
            ],
            fire_nodes: vec![
                make_fire(10, [32.0, 32.0], 16.0, 50.0, 1),
                make_fire(11, [132.0, 32.0], 16.0, 100.0, 2),
            ],
            ..Default::default()
        })
        .id();

    step_ticks(&mut app, 192); // 3 seconds: nitrogen fire extinguished, oxygen depleted & extinguished.
    let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    assert_eq!(room_by_id(dp, 1).gas_pct("nitrogen"), 100.0);
    assert!(
        room_by_id(dp, 2).gas_pct("oxygen") < 15.0,
        "oxygen should burn below combustion threshold, got {}",
        room_by_id(dp, 2).gas_pct("oxygen")
    );
    assert!(
        dp.fire_nodes.is_empty(),
        "both fires should be extinguished once oxidizer is gone/below threshold: {:?}",
        dp.fire_nodes
    );
}

#[test]
fn fire_propagates_across_open_portal_only_and_respects_spread_threshold() {
    let mut app = setup_headless_sim_app();

    let deckplan = ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "Source",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 100.0)],
            ),
            make_room(
                2,
                "Open Neighbor",
                rect_polygon(64.0, 0.0, 128.0, 64.0),
                &[("oxygen", 100.0)],
            ),
            make_room(
                3,
                "Sealed Neighbor",
                rect_polygon(-64.0, 0.0, 0.0, 64.0),
                &[("oxygen", 100.0)],
            ),
        ],
        walls: vec![
            WallSegment::new(PersistentId(10), [64.0, 0.0], [64.0, 64.0], false),
            WallSegment::new(PersistentId(11), [0.0, 0.0], [0.0, 64.0], false),
        ],
        doors: vec![
            make_door(20, DoorPortalKind::BulkheadDoor, 10, true, 1, Some(2)),
            make_door(21, DoorPortalKind::BulkheadDoor, 11, false, 1, Some(3)),
        ],
        // Starts below default fire_spread_threshold (25.0).
        fire_nodes: vec![make_fire(100, [32.0, 32.0], 16.0, 10.0, 1)],
        ..Default::default()
    };

    let ship = app.world_mut().spawn(deckplan).id();

    // 0.5s: fire grows from 10.0 -> ~18.0 (< 25.0 spread threshold), so no spread yet.
    step_ticks(&mut app, 32);
    {
        let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
        assert!(
            dp.fire_nodes.iter().all(|f| f.room_id != PersistentId(2)),
            "fire below spread threshold must not spread yet: {:?}",
            dp.fire_nodes
        );
    }

    // Run 2.0s more so fire crosses spread threshold and ignites Room 2 (exactly one node).
    step_ticks(&mut app, 128);
    let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    let room2_fires: Vec<&FireNode> = dp
        .fire_nodes
        .iter()
        .filter(|f| f.room_id == PersistentId(2))
        .collect();
    assert_eq!(
        room2_fires.len(),
        1,
        "spread must create exactly one FireNode in Room 2, got {:?}",
        room2_fires
    );
    assert!(room2_fires[0].intensity > 10.0);
    assert!(
        dp.fire_nodes.iter().all(|f| f.room_id != PersistentId(3)),
        "sealed Room 3 must stay fire-free"
    );
}

#[test]
fn open_portal_to_vacuum_room_does_not_ignite_until_o2_diffuses_above_threshold() {
    let mut app = setup_headless_sim_app();

    let deckplan = ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "Source",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 100.0)],
            ),
            make_room(2, "Vacuum", rect_polygon(64.0, 0.0, 128.0, 64.0), &[]),
        ],
        walls: vec![WallSegment::new(
            PersistentId(10),
            [64.0, 0.0],
            [64.0, 64.0],
            false,
        )],
        doors: vec![make_door(
            20,
            DoorPortalKind::BulkheadDoor,
            10,
            true,
            1,
            Some(2),
        )],
        fire_nodes: vec![make_fire(100, [32.0, 32.0], 16.0, 80.0, 1)],
        ..Default::default()
    };

    let ship = app.world_mut().spawn(deckplan).id();

    // First tick: Room 2 O2 is still far below 15%, so fire must NOT ignite in Room 2.
    step_ticks(&mut app, 1);
    {
        let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
        assert!(
            room_by_id(dp, 2).gas_pct("oxygen") < 15.0,
            "expected Room 2 O2 below threshold after 1 tick"
        );
        assert!(
            dp.fire_nodes.iter().all(|f| f.room_id != PersistentId(2)),
            "fire must not ignite in low-O2 room"
        );
    }

    // After ~1.5s, diffused O2 crosses 15% and fire propagates across the open portal.
    step_ticks(&mut app, 95);
    let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    assert!(
        room_by_id(dp, 2).gas_pct("oxygen") >= 15.0,
        "Room 2 O2 should diffuse above threshold, got {}",
        room_by_id(dp, 2).gas_pct("oxygen")
    );
    assert!(
        dp.fire_nodes.iter().any(|f| f.room_id == PersistentId(2)),
        "fire should ignite Room 2 once O2 crosses threshold"
    );
}

#[test]
fn fire_spreads_to_overlapping_fire_node_within_same_room() {
    let config = AtmosphereFireConfig::default();
    let mut with_overlap = ShipDeckplan {
        rooms: vec![make_room(
            1,
            "Bay",
            rect_polygon(0.0, 0.0, 128.0, 128.0),
            &[("oxygen", 100.0)],
        )],
        fire_nodes: vec![
            make_fire(1, [40.0, 40.0], 24.0, 80.0, 1),
            make_fire(2, [60.0, 40.0], 12.0, 5.0, 1),
        ],
        ..Default::default()
    };
    let mut isolated = ShipDeckplan {
        rooms: vec![make_room(
            1,
            "Bay",
            rect_polygon(0.0, 0.0, 128.0, 128.0),
            &[("oxygen", 100.0)],
        )],
        fire_nodes: vec![make_fire(2, [60.0, 40.0], 12.0, 5.0, 1)],
        ..Default::default()
    };

    for _ in 0..16 {
        step_deckplan_atmosphere_and_fire(&mut with_overlap, 1.0 / 64.0, &config, None);
        step_deckplan_atmosphere_and_fire(&mut isolated, 1.0 / 64.0, &config, None);
    }

    let overlap_target = with_overlap
        .fire_nodes
        .iter()
        .find(|f| f.id == PersistentId(2))
        .expect("overlapping fire");
    let isolated_target = isolated
        .fire_nodes
        .iter()
        .find(|f| f.id == PersistentId(2))
        .expect("isolated fire");
    assert!(
        overlap_target.intensity > isolated_target.intensity + 1.0,
        "overlapping fire ({}) must grow faster than isolated fire ({})",
        overlap_target.intensity,
        isolated_target.intensity
    );
}

#[test]
fn determinism_across_1x_4x_and_16x_sim_clock_speeds() {
    let base_deckplan = ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "Bridge",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 90.0), ("carbon_dioxide", 10.0)],
            ),
            make_room(
                2,
                "Corridor",
                rect_polygon(64.0, 0.0, 192.0, 64.0),
                &[("oxygen", 35.0), ("nitrogen", 50.0)],
            ),
            make_room(
                3,
                "Cargo",
                rect_polygon(192.0, 0.0, 320.0, 128.0),
                &[("nitrogen", 80.0), ("carbon_dioxide", 5.0)],
            ),
        ],
        walls: vec![
            WallSegment::new(PersistentId(10), [64.0, 0.0], [64.0, 64.0], false),
            WallSegment::new(PersistentId(11), [192.0, 0.0], [192.0, 64.0], false),
        ],
        doors: vec![
            make_door(20, DoorPortalKind::BulkheadDoor, 10, true, 1, Some(2)),
            make_door(21, DoorPortalKind::BulkheadDoor, 11, true, 2, Some(3)),
        ],
        fire_nodes: vec![make_fire(100, [32.0, 32.0], 16.0, 60.0, 1)],
        breach_nodes: vec![make_breach(200, [320.0, 64.0], 0.35, 3)],
        ..Default::default()
    };

    let run = |speed: u8, ticks: usize| -> (f64, ShipDeckplan) {
        let mut app = setup_headless_sim_app();
        app.world_mut().resource_mut::<SimClock>().speed_multiplier = speed;
        let ship = app.world_mut().spawn(base_deckplan.clone()).id();
        step_ticks(&mut app, ticks);
        let elapsed = app.world().resource::<SimClock>().total_elapsed_seconds;
        let dp = app
            .world()
            .get::<ShipDeckplan>(ship)
            .expect("deckplan")
            .clone();
        (elapsed, dp)
    };

    let (t1, dp1) = run(1, 64);
    let (t4, dp4) = run(4, 16);
    let (t16, dp16) = run(16, 4);

    assert_eq!(t1, t4);
    assert_eq!(t1, t16);
    assert_eq!(dp1, dp4, "1x and 4x ShipDeckplan states must match exactly");
    assert_eq!(
        dp1, dp16,
        "1x and 16x ShipDeckplan states must match exactly"
    );
}

#[test]
fn permuted_vec_order_produces_identical_results() {
    let config = AtmosphereFireConfig::default();

    let rooms = vec![
        make_room(
            1,
            "A",
            rect_polygon(0.0, 0.0, 64.0, 64.0),
            &[("oxygen", 95.0), ("carbon_dioxide", 5.0)],
        ),
        make_room(
            2,
            "B",
            rect_polygon(64.0, 0.0, 160.0, 64.0),
            &[("oxygen", 25.0), ("nitrogen", 40.0)],
        ),
        make_room(
            3,
            "C",
            rect_polygon(160.0, 0.0, 224.0, 64.0),
            &[("oxygen", 55.0)],
        ),
    ];
    let doors = vec![
        make_door(10, DoorPortalKind::BulkheadDoor, 100, true, 1, Some(2)),
        make_door(11, DoorPortalKind::BulkheadDoor, 101, true, 2, Some(3)),
    ];
    let fires = vec![
        make_fire(50, [32.0, 32.0], 16.0, 70.0, 1),
        make_fire(51, [192.0, 32.0], 16.0, 45.0, 3),
    ];
    let breaches = vec![
        make_breach(80, [100.0, 0.0], 0.2, 2),
        make_breach(81, [224.0, 32.0], 0.1, 3),
    ];

    let mut forward = ShipDeckplan {
        rooms: rooms.clone(),
        doors: doors.clone(),
        fire_nodes: fires.clone(),
        breach_nodes: breaches.clone(),
        ..Default::default()
    };
    let mut reversed = ShipDeckplan {
        rooms: rooms.into_iter().rev().collect(),
        doors: doors.into_iter().rev().collect(),
        fire_nodes: fires.into_iter().rev().collect(),
        breach_nodes: breaches.into_iter().rev().collect(),
        ..Default::default()
    };

    for _ in 0..32 {
        step_deckplan_atmosphere_and_fire(&mut forward, 1.0 / 64.0, &config, None);
        step_deckplan_atmosphere_and_fire(&mut reversed, 1.0 / 64.0, &config, None);
    }

    for id in [1, 2, 3] {
        assert_eq!(
            room_by_id(&forward, id).gases,
            room_by_id(&reversed, id).gases,
            "room {id} gases must match regardless of input order"
        );
    }
    let mut f_fires = forward.fire_nodes.clone();
    let mut r_fires = reversed.fire_nodes.clone();
    f_fires.sort_by_key(|f| f.id.0);
    r_fires.sort_by_key(|f| f.id.0);
    assert_eq!(f_fires, r_fires);
}

#[test]
fn degenerate_and_empty_inputs_never_panic() {
    let config = AtmosphereFireConfig::default();

    let mut bad_gases = HashMap::new();
    bad_gases.insert("oxygen".to_string(), f32::NAN);
    bad_gases.insert("nitrogen".to_string(), -50.0);
    bad_gases.insert("carbon_dioxide".to_string(), 999.0);

    let mut deckplan = ShipDeckplan {
        rooms: vec![
            Room {
                id: PersistentId(1),
                name: "Zero Area".to_string(),
                kind: RoomKind::Bay,
                polygon: vec![],
                gases: bad_gases.clone(),
                temperature_c: 20.0,
            },
            Room {
                id: PersistentId(2),
                name: "Collinear".to_string(),
                kind: RoomKind::Corridor,
                polygon: vec![[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]],
                gases: HashMap::new(),
                temperature_c: 20.0,
            },
            Room {
                id: PersistentId(3),
                name: "NaN Poly".to_string(),
                kind: RoomKind::Bay,
                polygon: vec![[0.0, 0.0], [f32::NAN, 10.0], [10.0, 10.0]],
                gases: bad_gases,
                temperature_c: f32::INFINITY,
            },
            // Duplicate Room ID.
            make_room(1, "Dup Room", rect_polygon(0.0, 0.0, 64.0, 64.0), &[]),
        ],
        doors: vec![
            // Dangling rooms
            make_door(10, DoorPortalKind::BulkheadDoor, 999, true, 777, Some(888)),
            // Self-loop
            make_door(11, DoorPortalKind::BulkheadDoor, 999, true, 1, Some(1)),
            // Invalid width
            DoorPortal {
                id: PersistentId(12),
                kind: DoorPortalKind::Airlock,
                wall_segment_id: PersistentId(999),
                offset_t: f32::NAN,
                width: f32::NEG_INFINITY,
                door_open: true,
                room_a: PersistentId(1),
                room_b: None,
            },
        ],
        fire_nodes: vec![
            make_fire(20, [f32::NAN, 0.0], -5.0, f32::NAN, 999),
            make_fire(21, [0.0, 0.0], 10.0, f32::INFINITY, 1),
        ],
        breach_nodes: vec![
            make_breach(30, [0.0, 0.0], f32::NAN, 999),
            make_breach(31, [0.0, 0.0], -3.0, 1),
            make_breach(32, [0.0, 0.0], 1.0, 2),
        ],
        ..Default::default()
    };

    step_deckplan_atmosphere_and_fire(&mut deckplan, 0.0, &config, None);
    step_deckplan_atmosphere_and_fire(&mut deckplan, -1.0, &config, None);
    step_deckplan_atmosphere_and_fire(&mut deckplan, f32::NAN, &config, None);
    step_deckplan_atmosphere_and_fire(&mut deckplan, 1.0 / 64.0, &config, None);

    // Also run empty & degenerate deckplans through headless SimPlugin.
    let mut app = setup_headless_sim_app();
    let empty_ship = app.world_mut().spawn(ShipDeckplan::default()).id();
    let deg_ship = app.world_mut().spawn(deckplan).id();
    step_ticks(&mut app, 10);

    assert!(
        app.world()
            .get::<ShipDeckplan>(empty_ship)
            .expect("empty")
            .rooms
            .is_empty()
    );
    let dp = app.world().get::<ShipDeckplan>(deg_ship).expect("deg");
    for room in &dp.rooms {
        for &val in room.gases.values() {
            assert!(val.is_finite() && (0.0..=100.0).contains(&val));
        }
    }
    for fire in &dp.fire_nodes {
        assert!(fire.intensity.is_finite() && (0.0..=100.0).contains(&fire.intensity));
        assert!(fire.radius.is_finite() && fire.radius >= 0.0);
    }
}

#[test]
fn paused_clock_does_not_advance_deckplan_atmosphere() {
    let mut app = setup_headless_sim_app();
    app.world_mut().resource_mut::<SimClock>().paused = true;

    let initial = ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "A",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 100.0)],
            ),
            make_room(2, "B", rect_polygon(64.0, 0.0, 128.0, 64.0), &[]),
        ],
        doors: vec![make_door(
            10,
            DoorPortalKind::BulkheadDoor,
            99,
            true,
            1,
            Some(2),
        )],
        fire_nodes: vec![make_fire(20, [32.0, 32.0], 16.0, 50.0, 1)],
        breach_nodes: vec![make_breach(30, [0.0, 32.0], 0.5, 1)],
        ..Default::default()
    };

    let ship = app.world_mut().spawn(initial.clone()).id();
    step_ticks(&mut app, 32);

    let after = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    assert_eq!(after, &initial);
}

#[test]
fn equilibrium_deckplan_without_hazards_skips_change_detection() {
    #[derive(Resource, Default)]
    struct ChangeTracker {
        changed_ticks: u32,
    }

    let mut app = setup_headless_sim_app();
    app.init_resource::<ChangeTracker>();
    app.add_systems(
        FixedUpdate,
        |mut tracker: ResMut<ChangeTracker>, q: Query<Ref<ShipDeckplan>>| {
            if q.iter().any(|r| r.is_changed()) {
                tracker.changed_ticks += 1;
            }
        },
    );

    app.world_mut().spawn(ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "A",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 50.0), ("nitrogen", 50.0)],
            ),
            make_room(
                2,
                "B",
                rect_polygon(64.0, 0.0, 128.0, 64.0),
                &[("oxygen", 50.0), ("nitrogen", 50.0)],
            ),
        ],
        doors: vec![make_door(
            10,
            DoorPortalKind::BulkheadDoor,
            99,
            true,
            1,
            Some(2),
        )],
        ..Default::default()
    });

    // First tick observes initial Added change detection.
    step_ticks(&mut app, 1);
    let baseline = app.world().resource::<ChangeTracker>().changed_ticks;

    // Subsequent ticks must not mark ShipDeckplan changed.
    step_ticks(&mut app, 10);
    assert_eq!(
        app.world().resource::<ChangeTracker>().changed_ticks,
        baseline,
        "steady-state equilibrium ShipDeckplan must not trigger spurious change detection"
    );
}

#[test]
fn multi_ship_determinism_across_1x_4x_and_16x_with_shared_id_generator() {
    let make_burning_ship = || ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "Origin",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 100.0)],
            ),
            make_room(
                2,
                "Adjacent",
                rect_polygon(64.0, 0.0, 128.0, 64.0),
                &[("oxygen", 100.0)],
            ),
        ],
        walls: vec![WallSegment::new(
            PersistentId(10),
            [64.0, 0.0],
            [64.0, 64.0],
            false,
        )],
        doors: vec![make_door(
            20,
            DoorPortalKind::BulkheadDoor,
            10,
            true,
            1,
            Some(2),
        )],
        fire_nodes: vec![make_fire(500, [32.0, 32.0], 16.0, 80.0, 1)],
        ..Default::default()
    };

    let run = |speed: u8, ticks: usize| -> (ShipDeckplan, ShipDeckplan, u64) {
        let mut app = setup_headless_sim_app();
        app.world_mut().resource_mut::<SimClock>().speed_multiplier = speed;
        let ship_a = app
            .world_mut()
            .spawn((PersistentId(1001), make_burning_ship()))
            .id();
        let ship_b = app
            .world_mut()
            .spawn((PersistentId(1002), make_burning_ship()))
            .id();
        step_ticks(&mut app, ticks);
        let dp_a = app
            .world()
            .get::<ShipDeckplan>(ship_a)
            .expect("ship a")
            .clone();
        let dp_b = app
            .world()
            .get::<ShipDeckplan>(ship_b)
            .expect("ship b")
            .clone();
        let next_id = app.world().resource::<PersistentIdGenerator>().next_id;
        (dp_a, dp_b, next_id)
    };

    let (a1, b1, id1) = run(1, 64);
    let (a4, b4, id4) = run(4, 16);
    let (a16, b16, id16) = run(16, 4);

    // Confirm both ships actually spread and allocated distinct IDs.
    let spread_a = a1
        .fire_nodes
        .iter()
        .find(|f| f.room_id == PersistentId(2))
        .expect("ship A spread fire");
    let spread_b = b1
        .fire_nodes
        .iter()
        .find(|f| f.room_id == PersistentId(2))
        .expect("ship B spread fire");
    assert_ne!(
        spread_a.id, spread_b.id,
        "shared PersistentIdGenerator must assign distinct IDs to both ships"
    );

    assert_eq!(id1, id4);
    assert_eq!(id1, id16);
    assert_eq!(a1, a4, "ship A 1x vs 4x must match bit-for-bit");
    assert_eq!(b1, b4, "ship B 1x vs 4x must match bit-for-bit");
    assert_eq!(a1, a16, "ship A 1x vs 16x must match bit-for-bit");
    assert_eq!(b1, b16, "ship B 1x vs 16x must match bit-for-bit");
}

#[test]
fn dangling_fire_node_extinguishes_and_prunes_cleanly() {
    #[derive(Resource, Default)]
    struct ChangeTracker {
        changed_ticks: u32,
    }

    let mut app = setup_headless_sim_app();
    app.init_resource::<ChangeTracker>();
    app.add_systems(
        FixedUpdate,
        |mut tracker: ResMut<ChangeTracker>, q: Query<Ref<ShipDeckplan>>| {
            if q.iter().any(|r| r.is_changed()) {
                tracker.changed_ticks += 1;
            }
        },
    );

    let ship = app
        .world_mut()
        .spawn(ShipDeckplan {
            rooms: vec![make_room(
                1,
                "Bay",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 100.0)],
            )],
            fire_nodes: vec![make_fire(55, [0.0, 0.0], 12.0, 60.0, 999)],
            ..Default::default()
        })
        .id();

    // Default extinguish rate is 45/s -> 2.0s (128 ticks) fully extinguishes & prunes.
    step_ticks(&mut app, 128);
    assert!(
        app.world()
            .get::<ShipDeckplan>(ship)
            .expect("deckplan")
            .fire_nodes
            .is_empty(),
        "dangling FireNode must extinguish and be pruned"
    );

    let baseline = app.world().resource::<ChangeTracker>().changed_ticks;
    step_ticks(&mut app, 10);
    assert_eq!(
        app.world().resource::<ChangeTracker>().changed_ticks,
        baseline,
        "after dangling FireNode is pruned, deckplan must stop triggering change detection"
    );
}

#[test]
fn duplicate_fire_breach_and_door_ids_deduplicate_first_wins() {
    let config = AtmosphereFireConfig::default();

    // Duplicate FireNode ID: first (intensity 30.0) wins, second (intensity 90.0) dropped.
    let mut dup_fire = ShipDeckplan {
        rooms: vec![make_room(
            1,
            "Bay",
            rect_polygon(0.0, 0.0, 64.0, 64.0),
            &[("oxygen", 100.0)],
        )],
        fire_nodes: vec![
            make_fire(10, [16.0, 16.0], 12.0, 30.0, 1),
            make_fire(10, [48.0, 48.0], 12.0, 90.0, 1),
        ],
        ..Default::default()
    };
    let mut single_fire = ShipDeckplan {
        rooms: vec![make_room(
            1,
            "Bay",
            rect_polygon(0.0, 0.0, 64.0, 64.0),
            &[("oxygen", 100.0)],
        )],
        fire_nodes: vec![make_fire(10, [16.0, 16.0], 12.0, 30.0, 1)],
        ..Default::default()
    };
    step_deckplan_atmosphere_and_fire(&mut dup_fire, 1.0 / 64.0, &config, None);
    step_deckplan_atmosphere_and_fire(&mut single_fire, 1.0 / 64.0, &config, None);
    assert_eq!(dup_fire.fire_nodes, single_fire.fire_nodes);
    assert_eq!(dup_fire.rooms[0].gases, single_fire.rooms[0].gases);

    // Duplicate BreachNode ID: first (severity 0.2) wins, second (severity 5.0) ignored.
    let mut dup_breach = ShipDeckplan {
        rooms: vec![make_room(
            1,
            "Bay",
            rect_polygon(0.0, 0.0, 64.0, 64.0),
            &[("oxygen", 100.0)],
        )],
        breach_nodes: vec![
            make_breach(20, [0.0, 0.0], 0.2, 1),
            make_breach(20, [64.0, 0.0], 5.0, 1),
        ],
        ..Default::default()
    };
    let mut single_breach = ShipDeckplan {
        rooms: vec![make_room(
            1,
            "Bay",
            rect_polygon(0.0, 0.0, 64.0, 64.0),
            &[("oxygen", 100.0)],
        )],
        breach_nodes: vec![make_breach(20, [0.0, 0.0], 0.2, 1)],
        ..Default::default()
    };
    step_deckplan_atmosphere_and_fire(&mut dup_breach, 1.0 / 64.0, &config, None);
    step_deckplan_atmosphere_and_fire(&mut single_breach, 1.0 / 64.0, &config, None);
    assert_eq!(dup_breach.rooms[0].gases, single_breach.rooms[0].gases);

    // Duplicate DoorPortal ID: first (closed) wins over second (open).
    let mut dup_door = ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "A",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 100.0)],
            ),
            make_room(2, "B", rect_polygon(64.0, 0.0, 128.0, 64.0), &[]),
        ],
        doors: vec![
            make_door(30, DoorPortalKind::BulkheadDoor, 99, false, 1, Some(2)),
            make_door(30, DoorPortalKind::BulkheadDoor, 99, true, 1, Some(2)),
        ],
        ..Default::default()
    };
    step_deckplan_atmosphere_and_fire(&mut dup_door, 1.0 / 64.0, &config, None);
    assert_eq!(room_by_id(&dup_door, 1).gas_pct("oxygen"), 100.0);
    assert_eq!(room_by_id(&dup_door, 2).gas_pct("oxygen"), 0.0);
}

#[test]
fn extreme_non_finite_widths_and_breach_severities_never_panic() {
    let config = AtmosphereFireConfig::default();
    let bad_widths = [0.0, -10.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY];

    for (idx, width) in bad_widths.into_iter().enumerate() {
        let mut dp = ShipDeckplan {
            rooms: vec![
                make_room(
                    1,
                    "A",
                    rect_polygon(0.0, 0.0, 64.0, 64.0),
                    &[("oxygen", 80.0)],
                ),
                make_room(2, "B", rect_polygon(64.0, 0.0, 128.0, 64.0), &[]),
            ],
            doors: vec![
                DoorPortal {
                    id: PersistentId(10 + idx as u64),
                    kind: DoorPortalKind::BulkheadDoor,
                    wall_segment_id: PersistentId(99),
                    offset_t: 0.5,
                    width,
                    door_open: true,
                    room_a: PersistentId(1),
                    room_b: Some(PersistentId(2)),
                },
                DoorPortal {
                    id: PersistentId(20 + idx as u64),
                    kind: DoorPortalKind::Airlock,
                    wall_segment_id: PersistentId(99),
                    offset_t: 0.5,
                    width,
                    door_open: true,
                    room_a: PersistentId(1),
                    room_b: None,
                },
            ],
            breach_nodes: vec![make_breach(30 + idx as u64, [0.0, 0.0], f32::INFINITY, 1)],
            ..Default::default()
        };

        step_deckplan_atmosphere_and_fire(&mut dp, 1.0 / 64.0, &config, None);
        assert_eq!(room_by_id(&dp, 1).gas_pct("oxygen"), 80.0);
        assert_eq!(room_by_id(&dp, 2).gas_pct("oxygen"), 0.0);
    }
}

#[test]
fn system_without_persistent_id_generator_uses_deterministic_fallback_ids() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    let fixed_timestep = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_timestep));
    app.init_resource::<SimClock>();
    app.init_resource::<AtmosphereFireConfig>();
    app.add_systems(FixedUpdate, deckplan_atmosphere_and_fire_system);

    let ship = app
        .world_mut()
        .spawn(ShipDeckplan {
            rooms: vec![
                make_room(
                    1,
                    "A",
                    rect_polygon(0.0, 0.0, 64.0, 64.0),
                    &[("oxygen", 100.0)],
                ),
                make_room(
                    2,
                    "B",
                    rect_polygon(64.0, 0.0, 128.0, 64.0),
                    &[("oxygen", 100.0)],
                ),
            ],
            walls: vec![WallSegment::new(
                PersistentId(10),
                [64.0, 0.0],
                [64.0, 64.0],
                false,
            )],
            doors: vec![make_door(
                20,
                DoorPortalKind::BulkheadDoor,
                10,
                true,
                1,
                Some(2),
            )],
            fire_nodes: vec![make_fire(42, [32.0, 32.0], 16.0, 80.0, 1)],
            ..Default::default()
        })
        .id();

    step_ticks(&mut app, 4);
    let dp = app.world().get::<ShipDeckplan>(ship).expect("deckplan");
    let spawned = dp
        .fire_nodes
        .iter()
        .find(|f| f.room_id == PersistentId(2))
        .expect("fallback spread FireNode spawned");
    assert_eq!(spawned.id, PersistentId(43));
}

#[test]
fn exact_four_to_one_area_scaled_breach_drain_rate() {
    let config = AtmosphereFireConfig::default();
    let mix = [
        ("oxygen", 60.0),
        ("nitrogen", 30.0),
        ("carbon_dioxide", 10.0),
    ];
    let mut dp = ShipDeckplan {
        rooms: vec![
            // Area = 4096 (1x)
            make_room(1, "Small", rect_polygon(0.0, 0.0, 64.0, 64.0), &mix),
            // Area = 16384 (4x)
            make_room(2, "Large", rect_polygon(200.0, 0.0, 328.0, 128.0), &mix),
        ],
        breach_nodes: vec![
            make_breach(1, [0.0, 0.0], 0.25, 1),
            make_breach(2, [200.0, 0.0], 0.25, 2),
        ],
        ..Default::default()
    };

    step_deckplan_atmosphere_and_fire(&mut dp, 1.0 / 64.0, &config, None);

    let small_drain = 60.0 - room_by_id(&dp, 1).gas_pct("oxygen");
    let large_drain = 60.0 - room_by_id(&dp, 2).gas_pct("oxygen");
    assert!(large_drain > 0.0);
    let ratio = small_drain / large_drain;
    assert!(
        (ratio - 4.0).abs() < 1e-3,
        "small room drain ({small_drain}) must be exactly 4x large room drain ({large_drain}), got ratio {ratio}"
    );
}

#[test]
fn zero_rate_config_skips_change_detection_for_active_hazards_and_gradients() {
    #[derive(Resource, Default)]
    struct ChangeTracker {
        changed_ticks: u32,
    }

    let mut app = setup_headless_sim_app();
    app.insert_resource(AtmosphereFireConfig {
        o2_diffusion_rate_per_sec: 0.0,
        breach_vent_proportional_rate: 0.0,
        breach_vent_base_rate: 0.0,
        fire_growth_rate_per_sec: 0.0,
        fire_o2_consumption_at_max: 0.0,
        fire_spread_rate_per_sec: 0.0,
        fire_extinguish_rate_per_sec: 0.0,
        ..Default::default()
    });
    app.init_resource::<ChangeTracker>();
    app.add_systems(
        FixedUpdate,
        |mut tracker: ResMut<ChangeTracker>, q: Query<Ref<ShipDeckplan>>| {
            if q.iter().any(|r| r.is_changed()) {
                tracker.changed_ticks += 1;
            }
        },
    );

    app.world_mut().spawn(ShipDeckplan {
        rooms: vec![
            make_room(
                1,
                "A",
                rect_polygon(0.0, 0.0, 64.0, 64.0),
                &[("oxygen", 90.0)],
            ),
            make_room(2, "B", rect_polygon(64.0, 0.0, 128.0, 64.0), &[]),
        ],
        doors: vec![
            make_door(10, DoorPortalKind::BulkheadDoor, 99, true, 1, Some(2)),
            make_door(11, DoorPortalKind::Airlock, 99, true, 1, None),
        ],
        fire_nodes: vec![
            make_fire(20, [32.0, 32.0], 16.0, 50.0, 1),
            make_fire(21, [96.0, 32.0], 16.0, 50.0, 2),
        ],
        breach_nodes: vec![make_breach(30, [0.0, 32.0], 1.0, 1)],
        ..Default::default()
    });

    step_ticks(&mut app, 1);
    let baseline = app.world().resource::<ChangeTracker>().changed_ticks;
    step_ticks(&mut app, 10);
    assert_eq!(
        app.world().resource::<ChangeTracker>().changed_ticks,
        baseline,
        "zero-rate config must not trigger spurious change detection"
    );
}
