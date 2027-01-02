//! Integration tests for continuous `ShipDeckplan` crew navigation via room-portal A*,
//! deterministic local clearance steering, reach-radius interactions, and room-based
//! respiration/species/trait modifiers (`ADR-005`, `ADR-013`, Issue #125).

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    BreachNode, ConduitNode, ConduitSegment, CrewExertion, CrewMember, CrewOrder, CrewRank,
    CrewStatModifiers, DEFAULT_CREW_COLLISION_RADIUS, DEFAULT_CREW_REACH_RADIUS,
    DeckplanCrewLocation, DeckplanCrewOrder, DeckplanFootprint, DeckplanNavStatus,
    DeckplanSubmodulePose, Department, DoorPortal, DoorPortalKind, FireNode, GridPos, GridSize,
    PersistentId, Room, RoomKind, ShipDeckplan, ShipPowerPolicy, Submodule, SubmoduleCategory,
    WallSegment, point_in_polygon, point_to_segment_distance,
};
use project_horizon::resources::{
    BreathableGasSpec, DataRegistry, DeckplanSubmoduleDef, FootprintShapeDef, GasByproductSpec,
    ShipDeckplanDef, SimClock, SpeciesDef, ToxicGasSpec,
};
use project_horizon::systems::{
    AssignDeckplanCrewOrder, CrewSimConfig, DECKPLAN_REF_ROOM_AREA, DeckplanPowerState, SimPlugin,
    apply_assign_deckplan_crew_order, find_deckplan_portal_path, find_enclosing_room,
    step_deckplan_crew_on_ship,
};
use std::collections::HashMap;

fn load_starter_registry() -> DataRegistry {
    DataRegistry::load_from_dir("assets/data")
        .expect("starter assets/data RON catalogs should load cleanly")
}

fn def_to_runtime_deckplan(def: &ShipDeckplanDef) -> ShipDeckplan {
    ShipDeckplan {
        hull_polygon: def.hull_polygon.clone(),
        rooms: def.rooms.clone(),
        walls: def.walls.clone(),
        doors: def.doors.clone(),
        conduit_nodes: def.conduit_nodes.clone(),
        conduit_segments: def.conduit_segments.clone(),
        fire_nodes: Vec::new(),
        breach_nodes: Vec::new(),
        scar_nodes: Vec::new(),
    }
}

fn footprint_from_def(fp: FootprintShapeDef) -> DeckplanFootprint {
    match fp {
        FootprintShapeDef::Rect { width, height } => DeckplanFootprint::Rect { width, height },
        FootprintShapeDef::Circle { radius } => DeckplanFootprint::Circle { radius },
    }
}

fn make_crew_member(name: &str, species_id: &str, traits: Vec<String>) -> CrewMember {
    CrewMember {
        name: name.to_string(),
        species_id: species_id.to_string(),
        department: Department::Engineering,
        rank: CrewRank::Specialist,
        mentor_id: None,
        skills: HashMap::new(),
        traits,
        health: 100.0,
        max_health: 100.0,
        morale: 80.0,
        fatigue: 0.0,
        current_order: CrewOrder::FollowDepartmentStance,
    }
}

fn make_deckplan_crew_loc(ship_id: PersistentId, pos: [f32; 2]) -> DeckplanCrewLocation {
    DeckplanCrewLocation {
        ship_id,
        pos,
        collision_radius: DEFAULT_CREW_COLLISION_RADIUS,
        room_id: None,
        portal_path: Vec::new(),
        room_path: Vec::new(),
        order: DeckplanCrewOrder::Idle,
        nav_status: DeckplanNavStatus::Idle,
        work_progress: 0.0,
    }
}

fn setup_headless_sim_app(registry: DataRegistry) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin));
    app.insert_resource(registry);
    let fixed_dt = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_dt));
    app.update();
    app
}

fn spawn_deckplan_ship(
    app: &mut App,
    registry: &DataRegistry,
    hull_id: &str,
    ship_pid: PersistentId,
) -> (Entity, Vec<(PersistentId, DeckplanSubmoduleDef)>) {
    let hull = registry.hull(hull_id).expect("hull exists");
    let def = hull.deckplan.as_ref().expect("hull has deckplan");
    let ship = app
        .world_mut()
        .spawn((
            ship_pid,
            def_to_runtime_deckplan(def),
            ShipPowerPolicy::default(),
        ))
        .id();

    let mut subs = Vec::with_capacity(def.submodules.len());
    for entry in &def.submodules {
        let sub_def = registry
            .submodule(&entry.submodule_id)
            .expect("submodule def exists");
        app.world_mut().spawn((
            entry.id,
            Submodule {
                def_id: sub_def.id.clone(),
                display_name: sub_def.display_name.clone(),
                manufacturer_id: sub_def.manufacturer_id.clone(),
                category: sub_def.category,
                ship_id: ship_pid,
                grid_pos: GridPos(0, 0),
                footprint: GridSize {
                    width: 1,
                    height: 1,
                },
                power_output_mw: sub_def.power_output_mw,
                power_draw_mw: sub_def.power_draw_mw,
                gas_generation: sub_def.gas_generation.clone(),
                gas_scrubbing: sub_def.gas_scrubbing.clone(),
                supports_automation: sub_def.supports_automation,
                hardpoint_id: entry.hardpoint_id.clone(),
                active: true,
                power_shed: false,
                health: 100.0,
                thermal: Default::default(),
            },
            DeckplanSubmodulePose {
                ship_id: ship_pid,
                pos: entry.pos,
                rotation_deg: entry.rotation_deg,
                footprint: footprint_from_def(entry.footprint),
                station_anchor: entry.station_anchor,
                room_id: entry.room_id,
                hardpoint_id: entry.hardpoint_id.clone(),
            },
        ));
        subs.push((entry.id, entry.clone()));
    }
    (ship, subs)
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn make_two_room_deckplan(door_open: bool, door_width: f32) -> ShipDeckplan {
    let mut g1 = HashMap::new();
    g1.insert("oxygen".to_string(), 100.0);
    let mut g2 = HashMap::new();
    g2.insert("oxygen".to_string(), 100.0);

    ShipDeckplan {
        hull_polygon: vec![
            [-128.0, -64.0],
            [128.0, -64.0],
            [128.0, 64.0],
            [-128.0, 64.0],
        ],
        rooms: vec![
            Room {
                id: PersistentId(1),
                name: "Aft Bay".to_string(),
                kind: RoomKind::Bay,
                polygon: vec![[-128.0, -64.0], [0.0, -64.0], [0.0, 64.0], [-128.0, 64.0]],
                gases: g1,
                temperature_c: 20.0,
            },
            Room {
                id: PersistentId(2),
                name: "Fore Bay".to_string(),
                kind: RoomKind::Bay,
                polygon: vec![[0.0, -64.0], [128.0, -64.0], [128.0, 64.0], [0.0, 64.0]],
                gases: g2,
                temperature_c: 20.0,
            },
        ],
        walls: vec![
            WallSegment::new(PersistentId(10), [-128.0, -64.0], [128.0, -64.0], true),
            WallSegment::new(PersistentId(11), [128.0, -64.0], [128.0, 64.0], true),
            WallSegment::new(PersistentId(12), [128.0, 64.0], [-128.0, 64.0], true),
            WallSegment::new(PersistentId(13), [-128.0, 64.0], [-128.0, -64.0], true),
            WallSegment::new(PersistentId(14), [0.0, -64.0], [0.0, 64.0], false),
        ],
        doors: vec![DoorPortal {
            id: PersistentId(20),
            kind: DoorPortalKind::BulkheadDoor,
            wall_segment_id: PersistentId(14),
            offset_t: 0.5,
            width: door_width,
            door_open,
            room_a: PersistentId(1),
            room_b: Some(PersistentId(2)),
        }],
        conduit_nodes: Vec::new(),
        conduit_segments: Vec::new(),
        fire_nodes: Vec::new(),
        breach_nodes: Vec::new(),
        scar_nodes: Vec::new(),
    }
}

fn make_single_room_deckplan(half_w: f32, half_h: f32) -> ShipDeckplan {
    let mut gases = HashMap::new();
    gases.insert("oxygen".to_string(), 100.0);

    ShipDeckplan {
        hull_polygon: vec![
            [-half_w, -half_h],
            [half_w, -half_h],
            [half_w, half_h],
            [-half_w, half_h],
        ],
        rooms: vec![Room {
            id: PersistentId(1),
            name: "Test Bay".to_string(),
            kind: RoomKind::Bay,
            polygon: vec![
                [-half_w, -half_h],
                [half_w, -half_h],
                [half_w, half_h],
                [-half_w, half_h],
            ],
            gases,
            temperature_c: 20.0,
        }],
        walls: vec![
            WallSegment::new(
                PersistentId(10),
                [-half_w, -half_h],
                [half_w, -half_h],
                true,
            ),
            WallSegment::new(PersistentId(11), [half_w, -half_h], [half_w, half_h], true),
            WallSegment::new(PersistentId(12), [half_w, half_h], [-half_w, half_h], true),
            WallSegment::new(
                PersistentId(13),
                [-half_w, half_h],
                [-half_w, -half_h],
                true,
            ),
        ],
        doors: Vec::new(),
        conduit_nodes: Vec::new(),
        conduit_segments: Vec::new(),
        fire_nodes: Vec::new(),
        breach_nodes: Vec::new(),
        scar_nodes: Vec::new(),
    }
}

fn assert_no_wall_or_submodule_clipping(
    label: &str,
    deckplan: &ShipDeckplan,
    poses: &[DeckplanSubmodulePose],
    pos: [f32; 2],
    radius: f32,
) {
    assert!(
        pos[0].is_finite() && pos[1].is_finite(),
        "{label}: non-finite crew pos {pos:?}"
    );
    assert!(
        point_in_polygon(pos, &deckplan.hull_polygon),
        "{label}: crew pos {pos:?} escaped hull_polygon"
    );
    for pose in poses {
        if let Some((sd, _)) =
            pose.footprint
                .signed_distance_and_normal(pos, pose.pos, pose.rotation_deg)
        {
            assert!(
                sd >= radius - 0.15,
                "{label}: crew at {pos:?} (r={radius}) clipped submodule at {:?} (sd={sd:.3})",
                pose.pos
            );
        }
    }
    // Check solid walls (skipping points inside open interior doorway spans).
    for wall in &deckplan.walls {
        let len = wall.length();
        if len <= 1e-4 {
            continue;
        }
        let d = point_to_segment_distance(pos, wall.p0, wall.p1);
        let min_clear = radius + 0.5 * wall.thickness - 0.25;
        if d >= min_clear {
            continue;
        }
        let in_open_portal = deckplan.doors.iter().any(|portal| {
            portal.door_open
                && portal.room_b.is_some()
                && portal.wall_segment_id == wall.id
                && dist(pos, wall.point_at(portal.offset_t)) <= 0.5 * portal.width + 1.0
        });
        assert!(
            in_open_portal,
            "{label}: crew at {pos:?} clipped wall {:?} ({:?} -> {:?}, d={d:.3}, min={min_clear:.3})",
            wall.id, wall.p0, wall.p1
        );
    }
}

#[test]
fn astar_routes_across_angled_rooms_and_reaches_all_starter_station_anchors_without_clipping() {
    let registry = load_starter_registry();

    let test_cases = [
        ("aegis_mule_mk1", PersistentId(100), [-136.0, 0.0]),
        ("helios_gladius_mk1", PersistentId(200), [-248.0, 0.0]),
    ];

    for (hull_id, ship_pid, start_pos) in test_cases {
        let mut app = setup_headless_sim_app(registry.clone());
        let (ship_ent, subs) = spawn_deckplan_ship(&mut app, &registry, hull_id, ship_pid);
        let station_subs: Vec<_> = subs
            .iter()
            .filter(|(_, def)| def.station_anchor.is_some())
            .collect();
        assert!(
            station_subs.len() >= 7,
            "{hull_id} should expose all authored station anchors"
        );

        let crew_pid = PersistentId(ship_pid.0 + 900);
        let crew_ent = app
            .world_mut()
            .spawn((
                crew_pid,
                make_crew_member("Ensign Tester", "human", Vec::new()),
                make_deckplan_crew_loc(ship_pid, start_pos),
                CrewExertion::Idle,
            ))
            .id();

        app.update(); // let DeckplanPowerState initialize

        let poses: Vec<DeckplanSubmodulePose> = {
            let mut q = app.world_mut().query::<&DeckplanSubmodulePose>();
            q.iter(app.world()).cloned().collect()
        };

        for &&(sub_pid, ref sub_def) in &station_subs {
            let anchor = sub_def.station_anchor.expect("filtered to Some");

            // Reset crew back to start so every station requires a full multi-room route!
            {
                let mut loc = app
                    .world_mut()
                    .get_mut::<DeckplanCrewLocation>(crew_ent)
                    .expect("crew loc");
                loc.pos = start_pos;
                loc.room_id = None;
                loc.portal_path.clear();
                loc.room_path.clear();
                loc.order = DeckplanCrewOrder::ManStation(sub_pid);
                loc.nav_status = DeckplanNavStatus::Idle;
                loc.work_progress = 0.0;
            }

            // Route must succeed cleanly across open portals.
            let mut arrived = false;
            for tick in 0..480 {
                app.update();
                let dp = app
                    .world()
                    .get::<ShipDeckplan>(ship_ent)
                    .expect("deckplan")
                    .clone();
                let loc = app
                    .world()
                    .get::<DeckplanCrewLocation>(crew_ent)
                    .expect("crew loc")
                    .clone();
                let exertion = *app.world().get::<CrewExertion>(crew_ent).expect("exertion");

                assert_no_wall_or_submodule_clipping(
                    &format!("{hull_id} -> {} (tick {tick})", sub_def.submodule_id),
                    &dp,
                    &poses,
                    loc.pos,
                    loc.collision_radius,
                );
                assert_ne!(
                    loc.nav_status,
                    DeckplanNavStatus::Blocked,
                    "{hull_id}: route to {} ({anchor:?}) unexpectedly blocked at {:?} (tick {tick})",
                    sub_def.submodule_id,
                    loc.pos
                );
                if loc.nav_status == DeckplanNavStatus::Arrived && dist(loc.pos, anchor) <= 3.0 {
                    assert_eq!(
                        exertion,
                        CrewExertion::Working,
                        "{hull_id}: powered station {} should set CrewExertion::Working",
                        sub_def.submodule_id
                    );
                    arrived = true;
                    break;
                }
            }
            assert!(
                arrived,
                "{hull_id}: crew failed to reach station {} at {anchor:?} within 480 ticks (pos={:?})",
                sub_def.submodule_id,
                app.world()
                    .get::<DeckplanCrewLocation>(crew_ent)
                    .expect("loc")
                    .pos
            );
        }
    }
}

#[test]
fn local_clearance_steering_deflects_around_solid_submodule_obstacle() {
    let registry = load_starter_registry();

    let obstacles = [
        (
            "circle",
            DeckplanFootprint::Circle { radius: 26.0 },
            0.0_f32,
        ),
        (
            "rotated_rect",
            DeckplanFootprint::Rect {
                width: 52.0,
                height: 30.0,
            },
            35.0_f32,
        ),
    ];

    for (label, footprint, rot_deg) in obstacles {
        let mut app = setup_headless_sim_app(registry.clone());
        let ship_pid = PersistentId(500);
        let ship_ent = app
            .world_mut()
            .spawn((ship_pid, make_single_room_deckplan(180.0, 96.0)))
            .id();
        let obstacle_pose = DeckplanSubmodulePose {
            ship_id: ship_pid,
            pos: [0.0, 0.0],
            rotation_deg: rot_deg,
            footprint,
            station_anchor: None,
            room_id: Some(PersistentId(1)),
            hardpoint_id: None,
        };
        app.world_mut()
            .spawn((PersistentId(501), obstacle_pose.clone()));

        let goal = [112.0, 0.0];
        let mut loc = make_deckplan_crew_loc(ship_pid, [-112.0, 0.0]);
        loc.order = DeckplanCrewOrder::MoveTo { pos: goal };
        let crew_ent = app
            .world_mut()
            .spawn((
                PersistentId(502),
                make_crew_member("Pathfinder", "human", Vec::new()),
                loc,
                CrewExertion::Idle,
            ))
            .id();

        let mut max_abs_y = 0.0_f32;
        let mut arrived = false;
        for tick in 0..240 {
            app.update();
            let dp = app
                .world()
                .get::<ShipDeckplan>(ship_ent)
                .expect("deckplan")
                .clone();
            let cur_loc = app
                .world()
                .get::<DeckplanCrewLocation>(crew_ent)
                .expect("loc")
                .clone();
            max_abs_y = max_abs_y.max(cur_loc.pos[1].abs());
            assert_no_wall_or_submodule_clipping(
                &format!("obstacle_{label}_tick_{tick}"),
                &dp,
                std::slice::from_ref(&obstacle_pose),
                cur_loc.pos,
                cur_loc.collision_radius,
            );
            if cur_loc.nav_status == DeckplanNavStatus::Arrived && dist(cur_loc.pos, goal) <= 3.0 {
                arrived = true;
                break;
            }
        }
        assert!(
            max_abs_y > 22.0,
            "{label}: crew should deflect laterally around center obstacle (max |y|={max_abs_y})"
        );
        assert!(
            arrived,
            "{label}: crew failed to reach goal behind obstacle (pos={:?})",
            app.world()
                .get::<DeckplanCrewLocation>(crew_ent)
                .expect("loc")
                .pos
        );
    }
}

#[test]
fn closed_locked_portals_and_disconnected_corridors_fail_cleanly_without_panicking_or_stalling() {
    let registry = load_starter_registry();

    // Case 1: closed portal blocks routing immediately.
    {
        let mut app = setup_headless_sim_app(registry.clone());
        let ship_pid = PersistentId(600);
        app.world_mut()
            .spawn((ship_pid, make_two_room_deckplan(false, 40.0)));
        let mut loc = make_deckplan_crew_loc(ship_pid, [-64.0, 0.0]);
        loc.order = DeckplanCrewOrder::MoveTo { pos: [64.0, 0.0] };
        let crew_ent = app
            .world_mut()
            .spawn((
                PersistentId(601),
                make_crew_member("Blocked Crew", "human", Vec::new()),
                loc,
                CrewExertion::Idle,
            ))
            .id();

        for _ in 0..20 {
            app.update();
            let cur = app
                .world()
                .get::<DeckplanCrewLocation>(crew_ent)
                .expect("loc");
            assert_eq!(cur.nav_status, DeckplanNavStatus::Blocked);
            assert!(cur.portal_path.is_empty());
            assert!(cur.pos[0] < 0.0, "crew must never cross closed portal");
            assert_eq!(
                *app.world().get::<CrewExertion>(crew_ent).expect("exertion"),
                CrewExertion::Idle
            );
        }
    }

    // Case 2: door closes mid-transit -> re-plans cleanly to Blocked without clipping.
    {
        let mut app = setup_headless_sim_app(registry.clone());
        let ship_pid = PersistentId(610);
        let ship_ent = app
            .world_mut()
            .spawn((ship_pid, make_two_room_deckplan(true, 40.0)))
            .id();
        let mut loc = make_deckplan_crew_loc(ship_pid, [-88.0, 0.0]);
        loc.order = DeckplanCrewOrder::MoveTo { pos: [64.0, 0.0] };
        let crew_ent = app
            .world_mut()
            .spawn((
                PersistentId(611),
                make_crew_member("Transit Crew", "human", Vec::new()),
                loc,
                CrewExertion::Idle,
            ))
            .id();

        // Advance a few ticks while open so crew is mid-route.
        for _ in 0..5 {
            app.update();
        }
        assert!(
            app.world()
                .get::<DeckplanCrewLocation>(crew_ent)
                .expect("loc")
                .pos[0]
                > -88.0
        );
        // Slam the door shut!
        app.world_mut()
            .get_mut::<ShipDeckplan>(ship_ent)
            .expect("dp")
            .doors[0]
            .door_open = false;

        for _ in 0..20 {
            app.update();
            let cur = app
                .world()
                .get::<DeckplanCrewLocation>(crew_ent)
                .expect("loc");
            assert_eq!(cur.nav_status, DeckplanNavStatus::Blocked);
            assert!(cur.portal_path.is_empty());
            assert!(
                cur.pos[0] < 0.0,
                "crew must stay on Aft side of closed door"
            );
        }
    }

    // Case 3: portal narrower than 2 * collision_radius is impassable.
    {
        let dp = make_two_room_deckplan(true, 12.0); // 12 < 2 * 8 = 16
        let route = find_deckplan_portal_path(
            &dp,
            [-64.0, 0.0],
            PersistentId(1),
            [64.0, 0.0],
            PersistentId(2),
            DEFAULT_CREW_COLLISION_RADIUS,
            &CrewSimConfig::default(),
            None,
        );
        assert!(route.is_none(), "narrow doorway must reject wider crew");
    }

    // Case 4: solid submodule completely plugging corridor fails cleanly without stalling.
    {
        let mut app = setup_headless_sim_app(registry);
        let ship_pid = PersistentId(620);
        app.world_mut()
            .spawn((ship_pid, make_single_room_deckplan(128.0, 32.0)));
        app.world_mut().spawn((
            PersistentId(621),
            DeckplanSubmodulePose {
                ship_id: ship_pid,
                pos: [0.0, 0.0],
                rotation_deg: 0.0,
                footprint: DeckplanFootprint::Rect {
                    width: 24.0,
                    height: 60.0,
                },
                station_anchor: None,
                room_id: Some(PersistentId(1)),
                hardpoint_id: None,
            },
        ));
        let mut loc = make_deckplan_crew_loc(ship_pid, [-64.0, 0.0]);
        loc.order = DeckplanCrewOrder::MoveTo { pos: [64.0, 0.0] };
        let crew_ent = app
            .world_mut()
            .spawn((
                PersistentId(622),
                make_crew_member("Stalled Crew", "human", Vec::new()),
                loc,
                CrewExertion::Idle,
            ))
            .id();

        let mut saw_blocked = false;
        for _ in 0..80 {
            app.update();
            let cur = app
                .world()
                .get::<DeckplanCrewLocation>(crew_ent)
                .expect("loc");
            assert!(
                cur.pos[0] < 0.0,
                "must not tunnel through bulkhead-wide obstacle"
            );
            if cur.nav_status == DeckplanNavStatus::Blocked {
                saw_blocked = true;
                break;
            }
        }
        assert!(
            saw_blocked,
            "blocked corridor should transition cleanly to Blocked"
        );
    }
}

#[test]
fn reach_radius_interactions_extinguish_fire_patch_breach_and_repair_conduit() {
    let registry = load_starter_registry();

    // 1. Extinguish FireNode within reach radius.
    {
        let mut app = setup_headless_sim_app(registry.clone());
        let ship_pid = PersistentId(700);
        let mut dp = make_two_room_deckplan(true, 40.0);
        let fire_id = PersistentId(701);
        dp.fire_nodes.push(FireNode {
            id: fire_id,
            pos: [64.0, 0.0],
            radius: 14.0,
            intensity: 45.0,
            room_id: PersistentId(2),
        });
        let ship_ent = app.world_mut().spawn((ship_pid, dp)).id();
        let mut loc = make_deckplan_crew_loc(ship_pid, [-64.0, 0.0]);
        loc.order = DeckplanCrewOrder::FightFire(fire_id);
        let crew_ent = app
            .world_mut()
            .spawn((
                PersistentId(702),
                make_crew_member("Firefighter", "human", Vec::new()),
                loc,
                CrewExertion::Idle,
            ))
            .id();

        let mut saw_fighting = false;
        for _ in 0..240 {
            app.update();
            if *app.world().get::<CrewExertion>(crew_ent).expect("ex") == CrewExertion::FightingFire
            {
                saw_fighting = true;
            }
            if !app
                .world()
                .get::<ShipDeckplan>(ship_ent)
                .expect("dp")
                .fire_nodes
                .iter()
                .any(|f| f.id == fire_id)
            {
                break;
            }
        }
        assert!(saw_fighting, "crew should enter FightingFire exertion");
        assert!(
            !app.world()
                .get::<ShipDeckplan>(ship_ent)
                .expect("dp")
                .fire_nodes
                .iter()
                .any(|f| f.id == fire_id),
            "targeted FireNode should be extinguished and removed"
        );
        let final_loc = app
            .world()
            .get::<DeckplanCrewLocation>(crew_ent)
            .expect("loc");
        assert_eq!(final_loc.order, DeckplanCrewOrder::Idle);
        assert!(dist(final_loc.pos, [64.0, 0.0]) <= DEFAULT_CREW_REACH_RADIUS + 14.0 + 1.0);
    }

    // 2. Patch/seal BreachNode on exterior wall within reach radius.
    {
        let mut app = setup_headless_sim_app(registry.clone());
        let ship_pid = PersistentId(710);
        let mut dp = make_two_room_deckplan(true, 40.0);
        let breach_id = PersistentId(711);
        dp.breach_nodes.push(BreachNode {
            id: breach_id,
            pos: [128.0, 0.0],
            wall_segment_id: Some(PersistentId(11)),
            severity: 0.4,
            room_id: PersistentId(2),
        });
        let ship_ent = app.world_mut().spawn((ship_pid, dp)).id();
        let mut loc = make_deckplan_crew_loc(ship_pid, [-64.0, 0.0]);
        loc.order = DeckplanCrewOrder::RepairBreach(breach_id);
        let crew_ent = app
            .world_mut()
            .spawn((
                PersistentId(712),
                make_crew_member("Sealer", "human", Vec::new()),
                loc,
                CrewExertion::Idle,
            ))
            .id();

        for _ in 0..240 {
            app.update();
            if app
                .world()
                .get::<ShipDeckplan>(ship_ent)
                .expect("dp")
                .breach_nodes
                .is_empty()
            {
                break;
            }
        }
        assert!(
            app.world()
                .get::<ShipDeckplan>(ship_ent)
                .expect("dp")
                .breach_nodes
                .is_empty(),
            "BreachNode should be sealed and removed"
        );
        let final_loc = app
            .world()
            .get::<DeckplanCrewLocation>(crew_ent)
            .expect("loc");
        assert_eq!(final_loc.order, DeckplanCrewOrder::Idle);
        assert!(dist(final_loc.pos, [128.0, 0.0]) <= DEFAULT_CREW_REACH_RADIUS + 1.0);
    }

    // 3. Repair severed ConduitSegment within reach radius and restore downstream power (#124 seam).
    {
        let mut app = setup_headless_sim_app(registry);
        let ship_pid = PersistentId(720);
        let reactor_id = PersistentId(721);
        let consumer_id = PersistentId(722);
        let seg_id = PersistentId(725);
        let mut dp = make_two_room_deckplan(true, 40.0);
        dp.conduit_nodes = vec![
            ConduitNode {
                id: PersistentId(723),
                pos: [-80.0, 0.0],
                room_id: Some(PersistentId(1)),
                submodule_id: Some(reactor_id),
            },
            ConduitNode {
                id: PersistentId(724),
                pos: [80.0, 0.0],
                room_id: Some(PersistentId(2)),
                submodule_id: Some(consumer_id),
            },
        ];
        dp.conduit_segments = vec![ConduitSegment {
            id: seg_id,
            node_a: PersistentId(723),
            node_b: PersistentId(724),
            intact: false,
        }];
        let ship_ent = app
            .world_mut()
            .spawn((ship_pid, dp, ShipPowerPolicy::default()))
            .id();
        app.world_mut().spawn((
            reactor_id,
            Submodule {
                def_id: "reactor".to_string(),
                display_name: "Reactor".to_string(),
                manufacturer_id: "aegis_vanguard".to_string(),
                category: SubmoduleCategory::Reactor,
                ship_id: ship_pid,
                grid_pos: GridPos(0, 0),
                footprint: GridSize {
                    width: 1,
                    height: 1,
                },
                power_output_mw: 30.0,
                power_draw_mw: 0.0,
                gas_generation: HashMap::new(),
                gas_scrubbing: HashMap::new(),
                supports_automation: false,
                hardpoint_id: None,
                active: true,
                power_shed: false,
                health: 100.0,
                thermal: Default::default(),
            },
        ));
        app.world_mut().spawn((
            consumer_id,
            Submodule {
                def_id: "lifesupport".to_string(),
                display_name: "Life Support".to_string(),
                manufacturer_id: "aegis_vanguard".to_string(),
                category: SubmoduleCategory::LifeSupport,
                ship_id: ship_pid,
                grid_pos: GridPos(0, 0),
                footprint: GridSize {
                    width: 1,
                    height: 1,
                },
                power_output_mw: 0.0,
                power_draw_mw: 10.0,
                gas_generation: HashMap::new(),
                gas_scrubbing: HashMap::new(),
                supports_automation: false,
                hardpoint_id: None,
                active: true,
                power_shed: false,
                health: 100.0,
                thermal: Default::default(),
            },
        ));

        let mut loc = make_deckplan_crew_loc(ship_pid, [-64.0, 32.0]);
        loc.order = DeckplanCrewOrder::RepairConduit(seg_id);
        let crew_ent = app
            .world_mut()
            .spawn((
                PersistentId(726),
                make_crew_member("Engineer", "human", Vec::new()),
                loc,
                CrewExertion::Idle,
            ))
            .id();

        app.update();
        assert!(
            !app.world()
                .get::<DeckplanPowerState>(ship_ent)
                .expect("power")
                .is_submodule_powered(consumer_id),
            "consumer starts unpowered while conduit is severed"
        );

        for _ in 0..240 {
            app.update();
            if app
                .world()
                .get::<ShipDeckplan>(ship_ent)
                .expect("dp")
                .conduit_segment_intact(seg_id)
                == Some(true)
            {
                break;
            }
        }
        assert_eq!(
            app.world()
                .get::<ShipDeckplan>(ship_ent)
                .expect("dp")
                .conduit_segment_intact(seg_id),
            Some(true),
            "crew should repair severed conduit"
        );
        app.update(); // let DeckplanPowerState recompute on next FixedUpdate
        assert!(
            app.world()
                .get::<DeckplanPowerState>(ship_ent)
                .expect("power")
                .is_submodule_powered(consumer_id),
            "repaired conduit should re-energize downstream submodule"
        );
        assert_eq!(
            app.world()
                .get::<DeckplanCrewLocation>(crew_ent)
                .expect("loc")
                .order,
            DeckplanCrewOrder::Idle
        );
    }
}

#[test]
fn room_gas_sampling_byproduct_emission_and_species_trait_modifier_scaling() {
    let custom_species = SpeciesDef {
        id: "verdan".to_string(),
        display_name: "Verdan".to_string(),
        silhouette_id: "verdan_std".to_string(),
        breathable_gas: Some(BreathableGasSpec {
            gas_id: "oxygen".to_string(),
            min_safe_pct: 25.0,
        }),
        toxic_gases: vec![ToxicGasSpec {
            gas_id: "carbon_dioxide".to_string(),
            max_safe_pct: 5.0,
            damage_per_sec: 10.0,
        }],
        respiratory_byproduct: Some(GasByproductSpec {
            gas_id: "carbon_dioxide".to_string(),
            emission_rate_per_sec: 4.0,
        }),
        modifiers: CrewStatModifiers {
            move_speed_mult: 1.5,
            gas_consumption_mult: 2.0,
            work_rate_mult: 1.25,
            firefighting_rate_mult: 1.5,
            hazard_damage_mult: 0.5,
            max_health_mult: 1.2,
        },
        default_traits: Vec::new(),
        sprite_path: None,
        portrait_path: None,
    };

    let mut species_defs = HashMap::new();
    species_defs.insert(custom_species.id.clone(), custom_species);

    let mut config = CrewSimConfig::default();
    config.trait_modifiers.insert(
        "hardy".to_string(),
        CrewStatModifiers {
            move_speed_mult: 1.0,
            gas_consumption_mult: 0.5,
            work_rate_mult: 2.0,
            firefighting_rate_mult: 1.0,
            hazard_damage_mult: 0.5,
            max_health_mult: 1.25,
        },
    );

    // Compare room area scaling: 64x64 (1x ref area) vs 128x64 (2x ref area).
    let run_area_sample = |half_w: f32, half_h: f32| -> (f32, f32, f32, f32) {
        let mut dp = make_single_room_deckplan(half_w, half_h);
        dp.rooms[0].set_gas_pct("oxygen", 80.0);
        dp.rooms[0].set_gas_pct("carbon_dioxide", 2.0);
        let ship_pid = PersistentId(800);
        let mut member = make_crew_member("Bio", "verdan", vec!["hardy".to_string()]);
        member.health = 150.0;
        let mut loc = make_deckplan_crew_loc(ship_pid, [0.0, 0.0]);
        let mut exertion = CrewExertion::Idle;
        let mut crew_refs = [(&mut member, &mut loc, &mut exertion)];
        step_deckplan_crew_on_ship(
            &mut dp,
            Some(ship_pid),
            &mut crew_refs,
            &[],
            1.0,
            &config,
            Some(&species_defs),
        );
        (
            80.0 - dp.rooms[0].gas_pct("oxygen"),
            dp.rooms[0].gas_pct("carbon_dioxide") - 2.0,
            member.max_health,
            member.health,
        )
    };

    // Ref room: 64x64 (half=32) -> area = 4096 == DECKPLAN_REF_ROOM_AREA.
    let (o2_drop_1x, co2_gain_1x, max_hp, hp_after) = run_area_sample(32.0, 32.0);
    // Double room: 128x64 (half_w=64, half_h=32) -> area = 8192 = 2x DECKPLAN_REF_ROOM_AREA.
    let (o2_drop_2x, co2_gain_2x, _, _) = run_area_sample(64.0, 32.0);

    // Effective gas_consumption_mult = 2.0 * 0.5 = 1.0 -> idle drain = 1.0%/s at 1x area.
    assert!(
        (o2_drop_1x - config.idle_o2_drain_per_sec).abs() <= 1e-4,
        "1x area O2 drop expected {}, got {o2_drop_1x}",
        config.idle_o2_drain_per_sec
    );
    assert!(
        (o2_drop_2x - 0.5 * o2_drop_1x).abs() <= 1e-4,
        "2x area O2 drop should halve (got {o2_drop_2x} vs {o2_drop_1x})"
    );
    assert!(
        (co2_gain_1x - 4.0).abs() <= 1e-4,
        "1x area CO2 emission expected 4.0, got {co2_gain_1x}"
    );
    assert!(
        (co2_gain_2x - 2.0).abs() <= 1e-4,
        "2x area CO2 emission should halve (got {co2_gain_2x})"
    );
    // Effective max_health_mult = 1.2 * 1.25 = 1.5 -> max_hp = 150.0.
    assert!((max_hp - 150.0).abs() <= 1e-4);
    // Step 1 started with CO2 at 2.0% (below max_safe_pct 5.0%), so zero toxic damage occurred
    // during step 1 while byproduct emission raised CO2 to 6.0%.
    assert!(
        (150.0 - hp_after).abs() <= 1e-5,
        "no toxic dmg while CO2 <= 5%"
    );

    // Step 2 verifies toxic gas damage once room CO2 exceeds max_safe_pct (scaled by species*trait).
    {
        let mut dp = make_single_room_deckplan(32.0, 32.0);
        dp.rooms[0].set_gas_pct("oxygen", 80.0);
        dp.rooms[0].set_gas_pct("carbon_dioxide", 6.0);
        let ship_pid = PersistentId(805);
        let mut member = make_crew_member("Bio", "verdan", vec!["hardy".to_string()]);
        member.health = 150.0;
        let mut loc = make_deckplan_crew_loc(ship_pid, [0.0, 0.0]);
        let mut exertion = CrewExertion::Idle;
        step_deckplan_crew_on_ship(
            &mut dp,
            Some(ship_pid),
            &mut [(&mut member, &mut loc, &mut exertion)],
            &[],
            1.0,
            &config,
            Some(&species_defs),
        );
        // excess_ratio = (6 - 5) / (100 - 5) = 1/95; damage = 10 * (1/95) * (0.5 * 0.5)
        let expected_toxic_loss = 10.0 * (1.0 / 95.0) * 0.25;
        assert!(
            ((150.0 - member.health) - expected_toxic_loss).abs() <= 1e-3,
            "toxic dmg scaled by species*trait hazard_damage_mult expected {expected_toxic_loss}, got {}",
            150.0 - member.health
        );
    }

    // Also verify room area constant matches 64*64.
    assert!((DECKPLAN_REF_ROOM_AREA - 4096.0).abs() <= f32::EPSILON);

    // Verify work_rate_mult scaling (1.25 * 2.0 = 2.5) accelerates breach sealing.
    let mut dp_mod = make_single_room_deckplan(64.0, 64.0);
    let breach_id = PersistentId(810);
    dp_mod.breach_nodes.push(BreachNode {
        id: breach_id,
        pos: [0.0, 64.0],
        wall_segment_id: None,
        severity: 2.0,
        room_id: PersistentId(1),
    });
    let mut dp_base = dp_mod.clone();
    let ship_pid = PersistentId(811);

    let mut m_mod = make_crew_member("Mod", "verdan", vec!["hardy".to_string()]);
    let mut l_mod = make_deckplan_crew_loc(ship_pid, [0.0, 48.0]);
    l_mod.order = DeckplanCrewOrder::RepairBreach(breach_id);
    let mut e_mod = CrewExertion::Idle;
    step_deckplan_crew_on_ship(
        &mut dp_mod,
        Some(ship_pid),
        &mut [(&mut m_mod, &mut l_mod, &mut e_mod)],
        &[],
        0.5,
        &config,
        Some(&species_defs),
    );

    let mut m_base = make_crew_member("Base", "human", Vec::new());
    let mut l_base = make_deckplan_crew_loc(ship_pid, [0.0, 48.0]);
    l_base.order = DeckplanCrewOrder::RepairBreach(breach_id);
    let mut e_base = CrewExertion::Idle;
    step_deckplan_crew_on_ship(
        &mut dp_base,
        Some(ship_pid),
        &mut [(&mut m_base, &mut l_base, &mut e_base)],
        &[],
        0.5,
        &config,
        Some(&species_defs),
    );

    let mod_repaired = 2.0 - dp_mod.breach_nodes[0].severity;
    let base_repaired = 2.0 - dp_base.breach_nodes[0].severity;
    assert!(
        (mod_repaired - 2.5 * base_repaired).abs() <= 1e-4,
        "species*trait work_rate_mult=2.5 should repair 2.5x faster ({mod_repaired} vs {base_repaired})"
    );
}

#[test]
fn deckplan_crew_and_atmosphere_are_deterministic_across_1x_4x_16x_and_paused() {
    let registry = load_starter_registry();

    let run = |speed: u8, ticks: usize| {
        let mut app = setup_headless_sim_app(registry.clone());
        let ship_pid = PersistentId(900);
        let mut dp = make_two_room_deckplan(true, 40.0);
        dp.rooms[0].set_gas_pct("oxygen", 95.0);
        dp.rooms[1].set_gas_pct("oxygen", 60.0);
        dp.fire_nodes.push(FireNode {
            id: PersistentId(901),
            pos: [64.0, 0.0],
            radius: 16.0,
            intensity: 40.0,
            room_id: PersistentId(2),
        });
        let ship_ent = app.world_mut().spawn((ship_pid, dp)).id();
        let mut loc = make_deckplan_crew_loc(ship_pid, [-64.0, 0.0]);
        loc.order = DeckplanCrewOrder::FightFire(PersistentId(901));
        let crew_ent = app
            .world_mut()
            .spawn((
                PersistentId(902),
                make_crew_member("Determinism", "human", Vec::new()),
                loc,
                CrewExertion::Idle,
            ))
            .id();
        {
            let mut clock = app.world_mut().resource_mut::<SimClock>();
            clock.paused = false;
            clock.speed_multiplier = speed;
        }
        for _ in 0..ticks {
            app.update();
        }
        let dp = app.world().get::<ShipDeckplan>(ship_ent).expect("dp");
        let loc = app
            .world()
            .get::<DeckplanCrewLocation>(crew_ent)
            .expect("loc");
        let member = app.world().get::<CrewMember>(crew_ent).expect("member");
        let exertion = *app.world().get::<CrewExertion>(crew_ent).expect("ex");
        (
            loc.pos,
            loc.nav_status,
            exertion,
            member.health,
            dp.rooms[0].gas_pct("oxygen"),
            dp.rooms[1].gas_pct("oxygen"),
            dp.fire_nodes.first().map_or(0.0, |f| f.intensity),
        )
    };

    let s1 = run(1, 32);
    let s4 = run(4, 8);
    let s16 = run(16, 2);

    for (label, other) in [("4x", s4), ("16x", s16)] {
        assert!(
            (s1.0[0] - other.0[0]).abs() <= 1e-4 && (s1.0[1] - other.0[1]).abs() <= 1e-4,
            "1x vs {label} pos mismatch: {:?} vs {:?}",
            s1.0,
            other.0
        );
        assert_eq!(s1.1, other.1, "1x vs {label} nav_status mismatch");
        assert_eq!(s1.2, other.2, "1x vs {label} exertion mismatch");
        assert!(
            (s1.3 - other.3).abs() <= 1e-4,
            "1x vs {label} health mismatch: {} vs {}",
            s1.3,
            other.3
        );
        assert!(
            (s1.4 - other.4).abs() <= 1e-4,
            "1x vs {label} room0 O2 mismatch: {} vs {}",
            s1.4,
            other.4
        );
        assert!(
            (s1.5 - other.5).abs() <= 1e-4,
            "1x vs {label} room1 O2 mismatch: {} vs {}",
            s1.5,
            other.5
        );
        assert!(
            (s1.6 - other.6).abs() <= 1e-4,
            "1x vs {label} fire mismatch: {} vs {}",
            s1.6,
            other.6
        );
    }

    // Verify paused clock freezes simulation while AssignDeckplanCrewOrder precomputes path!
    let mut app = setup_headless_sim_app(registry);
    let ship_pid = PersistentId(950);
    let mut dp = make_two_room_deckplan(true, 40.0);
    dp.rooms[0].set_gas_pct("oxygen", 90.0);
    let ship_ent = app.world_mut().spawn((ship_pid, dp)).id();
    let crew_ent = app
        .world_mut()
        .spawn((
            PersistentId(951),
            make_crew_member("Paused", "human", Vec::new()),
            make_deckplan_crew_loc(ship_pid, [-64.0, 0.0]),
            CrewExertion::Idle,
        ))
        .id();
    {
        let mut clock = app.world_mut().resource_mut::<SimClock>();
        clock.paused = true;
    }
    app.world_mut().write_message(AssignDeckplanCrewOrder {
        crew_entity: crew_ent,
        order: DeckplanCrewOrder::MoveTo { pos: [64.0, 0.0] },
    });
    app.update();
    let after_cmd = app
        .world()
        .get::<DeckplanCrewLocation>(crew_ent)
        .expect("loc")
        .clone();
    assert_eq!(after_cmd.pos, [-64.0, 0.0], "paused crew must not move");
    assert_eq!(
        after_cmd.portal_path,
        vec![PersistentId(20)],
        "paused order should precompute portal_path immediately"
    );
    let o2_before =
        app.world().get::<ShipDeckplan>(ship_ent).expect("dp").rooms[0].gas_pct("oxygen");
    for _ in 0..5 {
        app.update();
    }
    let after_wait = app
        .world()
        .get::<DeckplanCrewLocation>(crew_ent)
        .expect("loc");
    assert_eq!(after_wait.pos, [-64.0, 0.0]);
    assert!(
        (app.world().get::<ShipDeckplan>(ship_ent).expect("dp").rooms[0].gas_pct("oxygen")
            - o2_before)
            .abs()
            <= f32::EPSILON
    );
}

#[test]
fn degenerate_inputs_never_panic_and_handle_safely() {
    let mut empty_dp = ShipDeckplan::default();
    assert_eq!(find_enclosing_room(&[0.0, 0.0], &empty_dp), None);
    assert_eq!(find_enclosing_room(&[f32::NAN, 0.0], &empty_dp), None);

    let cfg = CrewSimConfig {
        move_tiles_per_sec: f32::NAN,
        ..Default::default()
    };
    let ship_pid = PersistentId(1);
    let mut member = make_crew_member("Degenerate", "missing_species", Vec::new());
    let mut loc = DeckplanCrewLocation {
        ship_id: ship_pid,
        pos: [f32::NAN, f32::INFINITY],
        collision_radius: -5.0,
        room_id: Some(PersistentId(999)),
        portal_path: vec![PersistentId(888)],
        room_path: vec![PersistentId(777)],
        order: DeckplanCrewOrder::ManStation(PersistentId(666)),
        nav_status: DeckplanNavStatus::Moving,
        work_progress: f32::NAN,
    };
    let mut ex = CrewExertion::Idle;

    step_deckplan_crew_on_ship(
        &mut empty_dp,
        Some(ship_pid),
        &mut [(&mut member, &mut loc, &mut ex)],
        &[],
        0.1,
        &cfg,
        None,
    );
    assert!(!loc.nav_status.eq(&DeckplanNavStatus::Moving));

    // Zero-area room polygon, dangling conduit endpoints, NaN dt, None ship_pid.
    let mut dp_zero = ShipDeckplan {
        rooms: vec![Room {
            id: PersistentId(1),
            polygon: vec![[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]], // collinear zero area
            ..Default::default()
        }],
        conduit_segments: vec![ConduitSegment {
            id: PersistentId(5),
            node_a: PersistentId(999),
            node_b: PersistentId(998),
            intact: false,
        }],
        ..Default::default()
    };
    loc.pos = [0.0, 0.0];
    loc.collision_radius = 0.0;
    loc.order = DeckplanCrewOrder::RepairConduit(PersistentId(5));
    let accepted = apply_assign_deckplan_crew_order(
        &dp_zero,
        &mut member,
        &mut loc,
        &mut ex,
        &DeckplanCrewOrder::RepairConduit(PersistentId(5)),
        &[],
        &cfg,
        None,
    );
    assert!(!accepted, "dangling conduit should be rejected cleanly");

    step_deckplan_crew_on_ship(
        &mut dp_zero,
        None,
        &mut [(&mut member, &mut loc, &mut ex)],
        &[],
        f32::NAN,
        &cfg,
        None,
    );
    step_deckplan_crew_on_ship(
        &mut dp_zero,
        Some(ship_pid),
        &mut [(&mut member, &mut loc, &mut ex)],
        &[],
        -1.0,
        &cfg,
        None,
    );
}

#[test]
fn deckplan_crew_types_ron_and_bincode_round_trip_and_legacy_defaults() {
    let pose = DeckplanSubmodulePose {
        ship_id: PersistentId(10),
        pos: [24.5, -12.25],
        rotation_deg: 45.0,
        footprint: DeckplanFootprint::Rect {
            width: 48.0,
            height: 24.0,
        },
        station_anchor: Some([0.0, -12.25]),
        room_id: Some(PersistentId(2)),
        hardpoint_id: Some("hp_port".to_string()),
    };
    let loc = DeckplanCrewLocation {
        ship_id: PersistentId(10),
        pos: [-32.0, 16.0],
        collision_radius: 9.0,
        room_id: Some(PersistentId(1)),
        portal_path: vec![PersistentId(20), PersistentId(21)],
        room_path: vec![PersistentId(2), PersistentId(3)],
        order: DeckplanCrewOrder::RepairConduit(PersistentId(55)),
        nav_status: DeckplanNavStatus::Moving,
        work_progress: 0.35,
    };

    for (label, value_ron) in [
        ("DeckplanSubmodulePose", ron::to_string(&pose).expect("ron")),
        ("DeckplanCrewLocation", ron::to_string(&loc).expect("ron")),
    ] {
        assert!(!value_ron.is_empty(), "{label} ron empty");
    }

    let pose_ron: DeckplanSubmodulePose =
        ron::from_str(&ron::to_string(&pose).expect("enc")).expect("dec");
    assert_eq!(pose_ron, pose);
    let loc_ron: DeckplanCrewLocation =
        ron::from_str(&ron::to_string(&loc).expect("enc")).expect("dec");
    assert_eq!(loc_ron, loc);

    // Minimal legacy RON with #[serde(default)].
    let legacy_loc: DeckplanCrewLocation = ron::from_str("()").expect("legacy loc default");
    assert_eq!(legacy_loc.collision_radius, DEFAULT_CREW_COLLISION_RADIUS);
    assert_eq!(legacy_loc.order, DeckplanCrewOrder::Idle);
    assert_eq!(legacy_loc.nav_status, DeckplanNavStatus::Idle);
    let legacy_pose: DeckplanSubmodulePose = ron::from_str("()").expect("legacy pose default");
    assert_eq!(legacy_pose.ship_id, PersistentId(0));

    let cfg = bincode::config::standard();
    let pose_bytes = bincode::serde::encode_to_vec(&pose, cfg).expect("bin enc pose");
    let (pose_dec, n): (DeckplanSubmodulePose, usize) =
        bincode::serde::decode_from_slice(&pose_bytes, cfg).expect("bin dec pose");
    assert_eq!(n, pose_bytes.len());
    assert_eq!(pose_dec, pose);

    let loc_bytes = bincode::serde::encode_to_vec(&loc, cfg).expect("bin enc loc");
    let (loc_dec, n): (DeckplanCrewLocation, usize) =
        bincode::serde::decode_from_slice(&loc_bytes, cfg).expect("bin dec loc");
    assert_eq!(n, loc_bytes.len());
    assert_eq!(loc_dec, loc);
}

#[test]
fn reach_radius_interactions_cannot_bypass_closed_bulkhead() {
    let fire_id = PersistentId(1101);
    let breach_id = PersistentId(1102);
    let seg_id = PersistentId(1105);
    let ship_pid = PersistentId(1100);
    let cfg = CrewSimConfig::default();

    let mut dp = make_two_room_deckplan(false, 40.0); // closed bulkhead at x = 0.0
    dp.fire_nodes.push(FireNode {
        id: fire_id,
        pos: [20.0, 0.0],
        radius: 14.0,
        intensity: 60.0,
        room_id: PersistentId(2),
    });
    dp.breach_nodes.push(BreachNode {
        id: breach_id,
        pos: [10.0, 0.0],
        wall_segment_id: None,
        severity: 0.75,
        room_id: PersistentId(2),
    });
    dp.conduit_nodes = vec![
        ConduitNode {
            id: PersistentId(1103),
            pos: [10.0, -20.0],
            room_id: Some(PersistentId(2)),
            submodule_id: None,
        },
        ConduitNode {
            id: PersistentId(1104),
            pos: [10.0, 20.0],
            room_id: Some(PersistentId(2)),
            submodule_id: None,
        },
    ];
    dp.conduit_segments = vec![ConduitSegment {
        id: seg_id,
        node_a: PersistentId(1103),
        node_b: PersistentId(1104),
        intact: false,
    }];

    for order in [
        DeckplanCrewOrder::FightFire(fire_id),
        DeckplanCrewOrder::RepairBreach(breach_id),
        DeckplanCrewOrder::RepairConduit(seg_id),
    ] {
        let mut test_dp = dp.clone();
        let mut member = make_crew_member("Sealed Tester", "human", Vec::new());
        let mut loc = make_deckplan_crew_loc(ship_pid, [-12.0, 0.0]);
        let mut exertion = CrewExertion::Idle;

        let accepted = apply_assign_deckplan_crew_order(
            &test_dp,
            &mut member,
            &mut loc,
            &mut exertion,
            &order,
            &[],
            &cfg,
            None,
        );
        assert!(
            !accepted,
            "{order:?} must be rejected across a closed bulkhead"
        );
        assert_eq!(loc.nav_status, DeckplanNavStatus::Blocked);

        for _ in 0..20 {
            step_deckplan_crew_on_ship(
                &mut test_dp,
                Some(ship_pid),
                &mut [(&mut member, &mut loc, &mut exertion)],
                &[],
                0.1,
                &cfg,
                None,
            );
            assert_eq!(loc.nav_status, DeckplanNavStatus::Blocked);
            assert_eq!(exertion, CrewExertion::Idle);
        }

        assert!(
            test_dp
                .fire_nodes
                .iter()
                .any(|f| f.id == fire_id && (f.intensity - 60.0).abs() <= f32::EPSILON),
            "{order:?} must not alter FireNode behind closed bulkhead"
        );
        assert!(
            test_dp
                .breach_nodes
                .iter()
                .any(|b| b.id == breach_id && (b.severity - 0.75).abs() <= f32::EPSILON),
            "{order:?} must not alter BreachNode behind closed bulkhead"
        );
        assert_eq!(
            test_dp.conduit_segment_intact(seg_id),
            Some(false),
            "{order:?} must not repair ConduitSegment behind closed bulkhead"
        );
    }
}

#[test]
fn portal_clearance_matches_wall_thickness_and_endpoint_clipping() {
    let cfg = CrewSimConfig::default();

    // Door width 20.0 satisfies 2 * r (16.0) but fails 2 * (r + half_thickness) = 24.0.
    let dp_thick_jamb = make_two_room_deckplan(true, 20.0);
    assert!(
        find_deckplan_portal_path(
            &dp_thick_jamb,
            [-64.0, 0.0],
            PersistentId(1),
            [64.0, 0.0],
            PersistentId(2),
            DEFAULT_CREW_COLLISION_RADIUS,
            &cfg,
            None,
        )
        .is_none(),
        "portal width 20.0 must reject r=8.0 with wall thickness=8.0 (needs >= 24.0)"
    );

    // Door width 40.0 anchored at offset_t=0.0 clips half the cutout off the wall endpoint,
    // leaving an effective cutout of 20.0 < 24.0.
    let mut dp_clipped = make_two_room_deckplan(true, 40.0);
    dp_clipped.doors[0].offset_t = 0.0;
    assert!(
        find_deckplan_portal_path(
            &dp_clipped,
            [-64.0, 0.0],
            PersistentId(1),
            [64.0, 0.0],
            PersistentId(2),
            DEFAULT_CREW_COLLISION_RADIUS,
            &cfg,
            None,
        )
        .is_none(),
        "near-endpoint portal clipped to 20.0 must be rejected for r=8.0, thickness=8.0"
    );

    // Verify exact boundary width 24.0 passes cleanly.
    let dp_exact = make_two_room_deckplan(true, 24.0);
    assert!(
        find_deckplan_portal_path(
            &dp_exact,
            [-64.0, 0.0],
            PersistentId(1),
            [64.0, 0.0],
            PersistentId(2),
            DEFAULT_CREW_COLLISION_RADIUS,
            &cfg,
            None,
        )
        .is_some(),
        "portal width 24.0 == 2 * (8.0 + 4.0) should remain passable"
    );
}

#[test]
fn unpowered_station_stays_idle_blocked_moveto_rejects_and_zero_speed_is_idle() {
    let registry = load_starter_registry();

    // Unpowered/disconnected station keeps CrewExertion::Idle on arrival.
    {
        let mut app = setup_headless_sim_app(registry);
        let ship_pid = PersistentId(1200);
        let sub_id = PersistentId(1201);
        app.world_mut().spawn((
            ship_pid,
            make_single_room_deckplan(128.0, 64.0),
            ShipPowerPolicy::default(),
        ));
        app.world_mut().spawn((
            sub_id,
            Submodule {
                def_id: "aegis_helm_console".to_string(),
                display_name: "Helm".to_string(),
                manufacturer_id: "aegis_vanguard".to_string(),
                category: SubmoduleCategory::Helm,
                ship_id: ship_pid,
                grid_pos: GridPos(0, 0),
                footprint: GridSize {
                    width: 1,
                    height: 1,
                },
                power_output_mw: 0.0,
                power_draw_mw: 5.0,
                gas_generation: HashMap::new(),
                gas_scrubbing: HashMap::new(),
                supports_automation: false,
                hardpoint_id: None,
                active: true,
                power_shed: false,
                health: 100.0,
                thermal: Default::default(),
            },
            DeckplanSubmodulePose {
                ship_id: ship_pid,
                pos: [40.0, 0.0],
                rotation_deg: 0.0,
                footprint: DeckplanFootprint::Rect {
                    width: 32.0,
                    height: 28.0,
                },
                station_anchor: Some([0.0, 0.0]),
                room_id: Some(PersistentId(1)),
                hardpoint_id: None,
            },
        ));
        let mut loc = make_deckplan_crew_loc(ship_pid, [0.0, 0.0]);
        loc.order = DeckplanCrewOrder::ManStation(sub_id);
        let crew_ent = app
            .world_mut()
            .spawn((
                PersistentId(1202),
                make_crew_member("Pilot", "human", Vec::new()),
                loc,
                CrewExertion::Working,
            ))
            .id();

        app.update();
        assert_eq!(
            app.world()
                .get::<DeckplanCrewLocation>(crew_ent)
                .expect("loc")
                .nav_status,
            DeckplanNavStatus::Arrived
        );
        assert_eq!(
            *app.world().get::<CrewExertion>(crew_ent).expect("ex"),
            CrewExertion::Idle,
            "unpowered/disconnected station must keep CrewExertion::Idle"
        );
    }

    // MoveTo into a solid submodule fails immediately in apply_assign_deckplan_crew_order.
    {
        let dp = make_single_room_deckplan(128.0, 64.0);
        let ship_pid = PersistentId(1210);
        let pose = DeckplanSubmodulePose {
            ship_id: ship_pid,
            pos: [0.0, 0.0],
            rotation_deg: 0.0,
            footprint: DeckplanFootprint::Circle { radius: 24.0 },
            station_anchor: None,
            room_id: Some(PersistentId(1)),
            hardpoint_id: None,
        };
        let sub_ref = project_horizon::systems::DeckplanSubmoduleRef {
            id: PersistentId(1211),
            pose: &pose,
            submodule: None,
        };
        let mut member = make_crew_member("BlockedMove", "human", Vec::new());
        let mut loc = make_deckplan_crew_loc(ship_pid, [-64.0, 0.0]);
        let mut ex = CrewExertion::Idle;
        let accepted = apply_assign_deckplan_crew_order(
            &dp,
            &mut member,
            &mut loc,
            &mut ex,
            &DeckplanCrewOrder::MoveTo { pos: [0.0, 0.0] },
            &[sub_ref],
            &CrewSimConfig::default(),
            None,
        );
        assert!(!accepted);
        assert_eq!(loc.nav_status, DeckplanNavStatus::Blocked);
    }

    // Zero move speed leaves nav_status and exertion Idle instead of falsely claiming Moving.
    {
        let mut dp = make_single_room_deckplan(128.0, 64.0);
        let ship_pid = PersistentId(1220);
        let mut member = make_crew_member("Stationary", "human", Vec::new());
        let mut loc = make_deckplan_crew_loc(ship_pid, [-64.0, 0.0]);
        loc.order = DeckplanCrewOrder::MoveTo { pos: [64.0, 0.0] };
        let mut ex = CrewExertion::Moving;
        let zero_cfg = CrewSimConfig {
            move_tiles_per_sec: 0.0,
            ..Default::default()
        };
        step_deckplan_crew_on_ship(
            &mut dp,
            Some(ship_pid),
            &mut [(&mut member, &mut loc, &mut ex)],
            &[],
            0.1,
            &zero_cfg,
            None,
        );
        assert_eq!(loc.nav_status, DeckplanNavStatus::Idle);
        assert_eq!(ex, CrewExertion::Idle);
        assert_eq!(loc.pos, [-64.0, 0.0]);
    }
}
