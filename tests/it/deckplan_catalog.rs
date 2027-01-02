use project_horizon::components::{
    AllowedMountKind, ConduitNode, ConduitSegment, DoorPortal, DoorPortalKind, HardpointSlotType,
    PersistentId, Room, RoomKind, WallSegment,
};
use project_horizon::resources::{
    DataLoadError, DataRegistry, DeckplanHardpointDef, DeckplanSubmoduleDef, FootprintShapeDef,
    ShipDeckplanDef, validate_deckplan,
};
use std::collections::HashMap;

const MANUFACTURERS_RON: &str = include_str!("../../assets/data/manufacturers.ron");
const SUBMODULES_RON: &str = include_str!("../../assets/data/submodules.ron");
const GASES_RON: &str = include_str!("../../assets/data/gases.ron");
const SPECIES_RON: &str = include_str!("../../assets/data/species.ron");

/// Builds a valid starter continuous deckplan featuring a chamfered angled hull and angled
/// non-rectangular rooms (trapezoidal Bridge, sloped-aft Engineering Bay, and Spine Corridor).
fn valid_angled_deckplan() -> ShipDeckplanDef {
    let mut bridge_gases = HashMap::new();
    bridge_gases.insert("oxygen".to_string(), 100.0);

    ShipDeckplanDef {
        // CCW 7-vertex chamfered cruiser silhouette (centered near origin).
        hull_polygon: vec![
            [-256.0, -96.0],
            [128.0, -128.0],
            [256.0, -64.0],
            [288.0, 0.0],
            [256.0, 64.0],
            [128.0, 128.0],
            [-256.0, 96.0],
        ],
        rooms: vec![
            // Sloped trapezoidal Bridge (non-rectangular CCW polygon).
            Room {
                id: PersistentId(100),
                name: "Bridge".to_string(),
                kind: RoomKind::Bay,
                polygon: vec![
                    [96.0, -64.0],
                    [224.0, -48.0],
                    [256.0, 0.0],
                    [224.0, 48.0],
                    [96.0, 64.0],
                ],
                gases: bridge_gases,
                temperature_c: 21.0,
            },
            // Central Spine Corridor.
            Room {
                id: PersistentId(101),
                name: "Spine Corridor".to_string(),
                kind: RoomKind::Corridor,
                polygon: vec![[-96.0, -32.0], [96.0, -32.0], [96.0, 32.0], [-96.0, 32.0]],
                gases: HashMap::new(),
                temperature_c: 20.0,
            },
            // Sloped trapezoidal Engineering Bay (non-rectangular CCW polygon).
            Room {
                id: PersistentId(102),
                name: "Engineering".to_string(),
                kind: RoomKind::Bay,
                polygon: vec![
                    [-240.0, -80.0],
                    [-96.0, -96.0],
                    [-96.0, 96.0],
                    [-240.0, 80.0],
                ],
                gases: HashMap::new(),
                temperature_c: 24.0,
            },
        ],
        walls: vec![
            // Aft bulkhead separating Engineering and Spine Corridor.
            WallSegment::new(PersistentId(200), [-96.0, -96.0], [-96.0, 96.0], false),
            // Fore bulkhead separating Spine Corridor and Bridge.
            WallSegment::new(PersistentId(201), [96.0, -64.0], [96.0, 64.0], false),
            // Exterior airlock wall segment along port side of Spine Corridor.
            WallSegment::new(PersistentId(202), [-96.0, -96.0], [128.0, -128.0], true),
        ],
        doors: vec![
            DoorPortal {
                id: PersistentId(300),
                kind: DoorPortalKind::BulkheadDoor,
                wall_segment_id: PersistentId(200),
                offset_t: 0.5,
                width: 40.0,
                door_open: true,
                room_a: PersistentId(102),
                room_b: Some(PersistentId(101)),
            },
            DoorPortal {
                id: PersistentId(301),
                kind: DoorPortalKind::BulkheadDoor,
                wall_segment_id: PersistentId(201),
                offset_t: 0.5,
                width: 40.0,
                door_open: true,
                room_a: PersistentId(101),
                room_b: Some(PersistentId(100)),
            },
            DoorPortal {
                id: PersistentId(302),
                kind: DoorPortalKind::Airlock,
                wall_segment_id: PersistentId(202),
                offset_t: 0.5,
                width: 48.0,
                door_open: false,
                room_a: PersistentId(101),
                room_b: None,
            },
        ],
        conduit_nodes: vec![
            ConduitNode {
                id: PersistentId(400),
                pos: [-168.0, 0.0],
                room_id: Some(PersistentId(102)),
                submodule_id: Some(PersistentId(600)),
            },
            ConduitNode {
                id: PersistentId(401),
                pos: [0.0, 0.0],
                room_id: Some(PersistentId(101)),
                submodule_id: None,
            },
            ConduitNode {
                id: PersistentId(402),
                pos: [192.0, 0.0],
                room_id: Some(PersistentId(100)),
                submodule_id: Some(PersistentId(601)),
            },
        ],
        conduit_segments: vec![
            ConduitSegment {
                id: PersistentId(500),
                node_a: PersistentId(400),
                node_b: PersistentId(401),
                intact: true,
            },
            ConduitSegment {
                id: PersistentId(501),
                node_a: PersistentId(401),
                node_b: PersistentId(402),
                intact: true,
            },
        ],
        hardpoints: vec![
            DeckplanHardpointDef {
                id: "hp_bow_cannon".to_string(),
                slot_type: HardpointSlotType::SmallWeapon,
                pos: [272.0, -32.0],
                mount_facing_deg: 0.0,
                max_swivel_arc_deg: 10.0,
                allowed_mounts: AllowedMountKind::Fixed,
            },
            DeckplanHardpointDef {
                id: "hp_dorsal_turret".to_string(),
                slot_type: HardpointSlotType::MediumWeapon,
                pos: [0.0, 0.0],
                mount_facing_deg: 0.0,
                max_swivel_arc_deg: 360.0,
                allowed_mounts: AllowedMountKind::Turret,
            },
        ],
        submodules: vec![
            DeckplanSubmoduleDef {
                id: PersistentId(600),
                submodule_id: "aegis_reactor_s2".to_string(),
                pos: [-168.0, 0.0],
                rotation_deg: 0.0,
                footprint: FootprintShapeDef::Rect {
                    width: 64.0,
                    height: 64.0,
                },
                station_anchor: None,
                room_id: Some(PersistentId(102)),
                hardpoint_id: None,
            },
            DeckplanSubmoduleDef {
                id: PersistentId(601),
                submodule_id: "aegis_helm_console".to_string(),
                pos: [192.0, -16.0],
                rotation_deg: 12.5,
                footprint: FootprintShapeDef::Rect {
                    width: 32.0,
                    height: 24.0,
                },
                station_anchor: Some([176.0, -16.0]),
                room_id: Some(PersistentId(100)),
                hardpoint_id: None,
            },
            DeckplanSubmoduleDef {
                id: PersistentId(602),
                submodule_id: "aegis_fire_control_console".to_string(),
                pos: [192.0, 16.0],
                rotation_deg: -12.5,
                footprint: FootprintShapeDef::Rect {
                    width: 32.0,
                    height: 24.0,
                },
                station_anchor: Some([176.0, 16.0]),
                room_id: Some(PersistentId(100)),
                hardpoint_id: None,
            },
            DeckplanSubmoduleDef {
                id: PersistentId(603),
                submodule_id: "aegis_autocannon_fixed_s1".to_string(),
                pos: [216.0, -32.0],
                rotation_deg: 0.0,
                footprint: FootprintShapeDef::Rect {
                    width: 40.0,
                    height: 24.0,
                },
                station_anchor: Some([200.0, -24.0]),
                room_id: Some(PersistentId(100)),
                hardpoint_id: Some("hp_bow_cannon".to_string()),
            },
            DeckplanSubmoduleDef {
                id: PersistentId(604),
                submodule_id: "aegis_skirmish_turret_m1".to_string(),
                pos: [0.0, 0.0],
                rotation_deg: 45.0,
                footprint: FootprintShapeDef::Circle { radius: 22.0 },
                station_anchor: Some([-24.0, 0.0]),
                room_id: Some(PersistentId(101)),
                hardpoint_id: Some("hp_dorsal_turret".to_string()),
            },
        ],
    }
}

fn load_starter_registry() -> DataRegistry {
    DataRegistry::load_default().expect("default catalog should load")
}

fn hull_ron_with_deckplan(deckplan_ron: &str) -> String {
    format!(
        "[\n\
            (\n\
                id: \"test_continuous_hull\",\n\
                display_name: \"Test Continuous Hull\",\n\
                manufacturer_id: \"aegis_vanguard\",\n\
                hull_class: LightCourier,\n\
                recommended_crew: (min: 2, optimal: 4, max_life_support_rating: 6),\n\
                base_hull_hp: 400.0,\n\
                mass_tons: 150.0,\n\
                grid_size: (width: 3, height: 3),\n\
                layout: [\n\
                    \"###\",\n\
                    \"#.#\",\n\
                    \"###\",\n\
                ],\n\
                hardpoints: [],\n\
                factory_loadout: [],\n\
                deckplan: Some({deckplan_ron}),\n\
            ),\n\
        ]"
    )
}

fn assert_invalid_hull(err: DataLoadError, needle: &str) {
    match err {
        DataLoadError::InvalidHullDefinition { reason, .. } => {
            assert!(
                reason
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase()),
                "expected error reason to contain `{needle}`, got: `{reason}`"
            );
        }
        other => panic!("expected InvalidHullDefinition containing `{needle}`, got {other:?}"),
    }
}

#[test]
fn starter_hulls_load_with_validated_deckplans() {
    let registry = load_starter_registry();
    for hull_id in ["aegis_mule_mk1", "helios_gladius_mk1"] {
        let hull = registry.hull(hull_id).expect("starter hull exists");
        assert!(
            hull.deckplan.is_some(),
            "starter hull `{}` must define a validated ShipDeckplan",
            hull.id
        );
    }
}

#[test]
fn valid_angled_deckplan_passes_data_registry_and_round_trips() {
    let deckplan = valid_angled_deckplan();
    let deckplan_ron = ron::to_string(&deckplan).expect("serialize ShipDeckplanDef to RON");
    let hulls_ron = hull_ron_with_deckplan(&deckplan_ron);

    let registry = DataRegistry::from_ron_strs(
        MANUFACTURERS_RON,
        &hulls_ron,
        SUBMODULES_RON,
        GASES_RON,
        SPECIES_RON,
    )
    .expect("valid angled deckplan should pass DataRegistry validation");

    let loaded = registry
        .hull("test_continuous_hull")
        .expect("hull exists")
        .deckplan
        .as_ref()
        .expect("deckplan present");
    assert_eq!(loaded, &deckplan);

    let cfg = bincode::config::standard();
    let bytes = bincode::serde::encode_to_vec(&deckplan, cfg).expect("bincode encode");
    let (decoded, consumed): (ShipDeckplanDef, usize) =
        bincode::serde::decode_from_slice(&bytes, cfg).expect("bincode decode");
    assert_eq!(consumed, bytes.len());
    assert_eq!(decoded, deckplan);
}

#[test]
fn rejects_invalid_hull_polygon_cases() {
    let reg = load_starter_registry();

    // < 3 vertices
    let mut dp = valid_angled_deckplan();
    dp.hull_polygon = vec![[0.0, 0.0], [100.0, 0.0]];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("too few vertices"),
        "at least 3 vertices",
    );

    // Non-finite coordinate
    let mut dp = valid_angled_deckplan();
    dp.hull_polygon[2] = [f32::NAN, -64.0];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("NaN vertex"),
        "finite",
    );

    // Duplicate consecutive vertices (middle)
    let mut dp = valid_angled_deckplan();
    let dup = dp.hull_polygon[1];
    dp.hull_polygon.insert(2, dup);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("duplicate vertex"),
        "duplicate",
    );

    // Duplicate consecutive vertices (wrap-around last == first)
    let mut dp = valid_angled_deckplan();
    let first = dp.hull_polygon[0];
    dp.hull_polygon.push(first);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("closing duplicate"),
        "duplicate",
    );

    // CW winding hull
    let mut dp = valid_angled_deckplan();
    dp.hull_polygon.reverse();
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("CW hull"),
        "ccw",
    );

    // Self-intersecting bow-tie hull
    let mut dp = valid_angled_deckplan();
    dp.hull_polygon = vec![
        [-200.0, -100.0],
        [200.0, 100.0],
        [200.0, -100.0],
        [-200.0, 100.0],
    ];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("self-intersecting hull"),
        "self-intersect",
    );

    // Collinear fold-back spike
    let mut dp = valid_angled_deckplan();
    dp.hull_polygon = vec![
        [-200.0, -100.0],
        [0.0, -100.0],
        [100.0, -100.0],
        [0.0, -100.0],
        [200.0, -100.0],
        [200.0, 100.0],
        [-200.0, 100.0],
    ];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("collinear fold-back"),
        "fold",
    );
}

#[test]
fn rejects_invalid_room_polygons_and_containment() {
    let reg = load_starter_registry();

    // Duplicate room ID
    let mut dp = valid_angled_deckplan();
    dp.rooms[1].id = dp.rooms[0].id;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("duplicate room id"),
        "duplicate room",
    );

    // < 3 vertices
    let mut dp = valid_angled_deckplan();
    dp.rooms[0].polygon = vec![[100.0, 0.0], [150.0, 0.0]];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("room < 3 verts"),
        "at least 3 vertices",
    );

    // Non-finite vertex
    let mut dp = valid_angled_deckplan();
    dp.rooms[0].polygon[0] = [f32::INFINITY, -64.0];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("room inf vertex"),
        "finite",
    );

    // Duplicate consecutive vertices
    let mut dp = valid_angled_deckplan();
    let v = dp.rooms[0].polygon[0];
    dp.rooms[0].polygon.insert(1, v);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("room dup vertex"),
        "duplicate",
    );

    // CW winding room
    let mut dp = valid_angled_deckplan();
    dp.rooms[0].polygon.reverse();
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("CW room"),
        "ccw",
    );

    // Self-intersecting room
    let mut dp = valid_angled_deckplan();
    dp.rooms[1].polygon = vec![[-50.0, -30.0], [50.0, 30.0], [50.0, -30.0], [-50.0, 30.0]];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("self-intersecting room"),
        "self-intersect",
    );

    // Room vertex outside hull
    let mut dp = valid_angled_deckplan();
    dp.rooms[0].polygon[2] = [400.0, 0.0];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("room vertex outside hull"),
        "outside",
    );

    // Concave U-shaped hull where room has all vertices on/inside hull but edge crosses outside notch.
    let mut dp = valid_angled_deckplan();
    dp.hull_polygon = vec![
        [-256.0, -128.0],
        [256.0, -128.0],
        [256.0, 128.0],
        [64.0, 128.0],
        [64.0, 48.0],
        [-64.0, 48.0],
        [-64.0, 128.0],
        [-256.0, 128.0],
    ];
    dp.rooms = vec![Room {
        id: PersistentId(1),
        name: "BridgeAcrossNotch".to_string(),
        kind: RoomKind::Bay,
        polygon: vec![[-128.0, 0.0], [128.0, 0.0], [128.0, 100.0], [-128.0, 100.0]],
        gases: HashMap::new(),
        temperature_c: 20.0,
    }];
    dp.walls.clear();
    dp.doors.clear();
    dp.conduit_nodes.clear();
    dp.conduit_segments.clear();
    dp.hardpoints.clear();
    dp.submodules.clear();
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("room crosses concave notch"),
        "crosses hull_polygon edge",
    );

    // Quad whose top edge connects (-64, 128) -> (64, 128) across the concave opening.
    dp.rooms[0].polygon = vec![[-64.0, 128.0], [-64.0, 16.0], [64.0, 16.0], [64.0, 128.0]];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("room chord across notch"),
        "exits hull_polygon at",
    );

    // Non-finite temperature_c
    let mut dp = valid_angled_deckplan();
    dp.rooms[0].temperature_c = f32::NAN;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("non-finite temperature"),
        "temperature_c",
    );
}

#[test]
fn rejects_invalid_walls_and_portals() {
    let reg = load_starter_registry();

    // Duplicate wall ID
    let mut dp = valid_angled_deckplan();
    dp.walls[1].id = dp.walls[0].id;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dup wall id"),
        "duplicate wall",
    );

    // Zero-length wall
    let mut dp = valid_angled_deckplan();
    dp.walls[2].p1 = dp.walls[2].p0;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("zero-length wall"),
        "length",
    );

    // Non-finite wall coordinate
    let mut dp = valid_angled_deckplan();
    dp.walls[0].p0 = [f32::NAN, -96.0];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("NaN wall endpoint"),
        "finite",
    );

    // Finite endpoints whose Euclidean length overflows f32 to INFINITY
    let mut dp = valid_angled_deckplan();
    dp.walls[0].p0 = [-2.0e38, 0.0];
    dp.walls[0].p1 = [2.0e38, 0.0];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("overflowed wall length"),
        "finite length",
    );

    // Non-positive wall thickness
    let mut dp = valid_angled_deckplan();
    dp.walls[0].thickness = 0.0;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("zero wall thickness"),
        "thickness",
    );

    // Invalid wall integrity / max_integrity / armor / scar_stress
    let mut dp = valid_angled_deckplan();
    dp.walls[0].max_integrity = 0.0;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("zero max_integrity"),
        "max_integrity",
    );
    let mut dp = valid_angled_deckplan();
    dp.walls[0].integrity = -1.0;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("negative integrity"),
        "integrity",
    );
    let mut dp = valid_angled_deckplan();
    dp.walls[0].armor = f32::NAN;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("NaN armor"),
        "armor",
    );
    let mut dp = valid_angled_deckplan();
    dp.walls[0].scar_stress = -0.5;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("negative scar_stress"),
        "scar_stress",
    );

    // Duplicate door ID
    let mut dp = valid_angled_deckplan();
    dp.doors[1].id = dp.doors[0].id;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dup door id"),
        "duplicate door",
    );

    // Dangling wall_segment_id
    let mut dp = valid_angled_deckplan();
    dp.doors[0].wall_segment_id = PersistentId(9999);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dangling wall id"),
        "wall_segment_id",
    );

    // Dangling room_a
    let mut dp = valid_angled_deckplan();
    dp.doors[0].room_a = PersistentId(9999);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dangling room_a"),
        "room_a",
    );

    // Dangling room_b
    let mut dp = valid_angled_deckplan();
    dp.doors[0].room_b = Some(PersistentId(9999));
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dangling room_b"),
        "room_b",
    );

    // Self-connecting door (room_a == room_b)
    let mut dp = valid_angled_deckplan();
    dp.doors[0].room_b = Some(dp.doors[0].room_a);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("same room_a/room_b"),
        "room_b",
    );

    // Invalid width / offset_t (zero, non-finite, out of bounds)
    let mut dp = valid_angled_deckplan();
    dp.doors[0].width = 0.0;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("zero door width"),
        "width",
    );
    let mut dp = valid_angled_deckplan();
    dp.doors[0].width = f32::INFINITY;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("infinite door width"),
        "width",
    );
    let mut dp = valid_angled_deckplan();
    dp.doors[0].offset_t = f32::NAN;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("NaN door offset_t"),
        "offset_t",
    );
    let mut dp = valid_angled_deckplan();
    dp.doors[0].offset_t = 1.2;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("offset_t > 1"),
        "offset_t",
    );

    // Tiny wall (length 1e-5) must reject a wider door (5e-5) without tolerance swallowing it.
    let mut dp = valid_angled_deckplan();
    dp.walls.push(WallSegment::new(
        PersistentId(299),
        [0.0, 0.0],
        [1.0e-5, 0.0],
        false,
    ));
    dp.doors.push(DoorPortal {
        id: PersistentId(399),
        kind: DoorPortalKind::BulkheadDoor,
        wall_segment_id: PersistentId(299),
        offset_t: 0.5,
        width: 5.0e-5,
        door_open: false,
        room_a: PersistentId(102),
        room_b: Some(PersistentId(101)),
    });
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("door wider than tiny wall"),
        "overhang",
    );

    // Full-wall-width portal centered at 0.5 (flush at exact start & end) must PASS.
    let mut dp = valid_angled_deckplan();
    dp.doors[1].offset_t = 0.5;
    dp.doors[1].width = 128.0; // wall 201 length is exact 128.0
    validate_deckplan("h", &dp, &reg.submodules)
        .expect("full-wall portal flush at exact endpoints should pass");

    // Overhanging portal past wall start and end
    let mut dp = valid_angled_deckplan();
    dp.doors[1].offset_t = 0.05; // wall 201 len = 128, width = 40 -> start = 6.4 - 20 = -13.6 < 0
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("overhanging portal start"),
        "overhang",
    );
    let mut dp = valid_angled_deckplan();
    dp.doors[1].offset_t = 0.9; // wall 201 len = 128, width = 40 -> end = 115.2 + 20 = 135.2 > 128
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("overhanging portal end"),
        "overhang",
    );

    // Flush edge-to-edge portals on same wall must PASS.
    let mut dp = valid_angled_deckplan();
    dp.doors[0].offset_t = 0.25; // [28, 68] on length 192
    dp.doors.push(DoorPortal {
        id: PersistentId(311),
        kind: DoorPortalKind::BulkheadDoor,
        wall_segment_id: PersistentId(200),
        offset_t: 88.0 / 192.0, // [68, 108] flush against [28, 68]
        width: 40.0,
        door_open: false,
        room_a: PersistentId(102),
        room_b: Some(PersistentId(101)),
    });
    validate_deckplan("h", &dp, &reg.submodules).expect("flush portals on same wall should pass");

    // Overlapping portals on same wall
    let mut dp = valid_angled_deckplan();
    dp.doors.push(DoorPortal {
        id: PersistentId(309),
        kind: DoorPortalKind::BulkheadDoor,
        wall_segment_id: PersistentId(200),
        offset_t: 0.6,
        width: 40.0,
        door_open: false,
        room_a: PersistentId(102),
        room_b: Some(PersistentId(101)),
    });
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("overlapping portals"),
        "overlap",
    );

    // Non-overlapping flush portals on same wall must PASS.
    let mut dp = valid_angled_deckplan();
    dp.doors[0].offset_t = 0.25; // [28, 68] on length 192
    dp.doors.push(DoorPortal {
        id: PersistentId(310),
        kind: DoorPortalKind::BulkheadDoor,
        wall_segment_id: PersistentId(200),
        offset_t: 0.75, // [124, 164] on length 192
        width: 40.0,
        door_open: false,
        room_a: PersistentId(102),
        room_b: Some(PersistentId(101)),
    });
    validate_deckplan("h", &dp, &reg.submodules)
        .expect("disjoint portals on same wall should pass");
}

#[test]
fn rejects_invalid_conduit_graph_cases() {
    let reg = load_starter_registry();

    // Duplicate conduit node ID
    let mut dp = valid_angled_deckplan();
    dp.conduit_nodes[1].id = dp.conduit_nodes[0].id;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dup conduit node"),
        "duplicate conduit node",
    );

    // Non-finite node pos
    let mut dp = valid_angled_deckplan();
    dp.conduit_nodes[0].pos = [f32::NEG_INFINITY, 0.0];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("non-finite conduit node"),
        "finite",
    );

    // Dangling room_id on conduit node
    let mut dp = valid_angled_deckplan();
    dp.conduit_nodes[0].room_id = Some(PersistentId(9999));
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dangling conduit room_id"),
        "room_id",
    );

    // Dangling submodule_id on conduit node
    let mut dp = valid_angled_deckplan();
    dp.conduit_nodes[0].submodule_id = Some(PersistentId(9999));
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dangling conduit submodule_id"),
        "submodule_id",
    );

    // Duplicate conduit segment ID
    let mut dp = valid_angled_deckplan();
    dp.conduit_segments[1].id = dp.conduit_segments[0].id;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dup conduit segment"),
        "duplicate conduit segment",
    );

    // Dangling node_a / node_b
    let mut dp = valid_angled_deckplan();
    dp.conduit_segments[0].node_a = PersistentId(9999);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dangling node_a"),
        "node_a",
    );

    let mut dp = valid_angled_deckplan();
    dp.conduit_segments[0].node_b = PersistentId(9999);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dangling node_b"),
        "node_b",
    );

    // Self-loop conduit segment
    let mut dp = valid_angled_deckplan();
    dp.conduit_segments[0].node_b = dp.conduit_segments[0].node_a;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("self-loop conduit"),
        "self-loop",
    );
}

#[test]
fn rejects_invalid_hardpoints_submodules_and_station_anchors() {
    let reg = load_starter_registry();

    // Empty / duplicate hardpoint ID
    let mut dp = valid_angled_deckplan();
    dp.hardpoints[0].id.clear();
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("empty hardpoint id"),
        "hardpoint id",
    );

    let mut dp = valid_angled_deckplan();
    dp.hardpoints[1].id = dp.hardpoints[0].id.clone();
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dup hardpoint id"),
        "duplicate hardpoint",
    );

    // Hardpoint outside hull
    let mut dp = valid_angled_deckplan();
    dp.hardpoints[0].pos = [500.0, 0.0];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("hardpoint outside hull"),
        "hull_polygon",
    );

    // Hardpoint non-finite pos / facing / invalid swivel arc
    let mut dp = valid_angled_deckplan();
    dp.hardpoints[0].pos = [f32::NAN, 0.0];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("NaN hardpoint pos"),
        "finite",
    );
    let mut dp = valid_angled_deckplan();
    dp.hardpoints[0].mount_facing_deg = f32::INFINITY;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("inf mount_facing_deg"),
        "mount_facing_deg",
    );
    let mut dp = valid_angled_deckplan();
    dp.hardpoints[0].max_swivel_arc_deg = 400.0;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("invalid max_swivel_arc_deg"),
        "max_swivel_arc_deg",
    );

    // Duplicate submodule PersistentId
    let mut dp = valid_angled_deckplan();
    dp.submodules[1].id = dp.submodules[0].id;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("dup submodule id"),
        "duplicate submodule",
    );

    // Unknown submodule catalog ID
    let mut dp = valid_angled_deckplan();
    dp.submodules[0].submodule_id = "nonexistent_mod".to_string();
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("unknown submodule_id"),
        "unknown submodule",
    );

    // Non-finite rotation_deg
    let mut dp = valid_angled_deckplan();
    dp.submodules[0].rotation_deg = f32::NAN;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("NaN rotation"),
        "rotation_deg",
    );

    // Zero / negative / non-finite footprint
    let mut dp = valid_angled_deckplan();
    dp.submodules[0].footprint = FootprintShapeDef::Rect {
        width: 0.0,
        height: 32.0,
    };
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("zero rect footprint"),
        "footprint",
    );

    let mut dp = valid_angled_deckplan();
    dp.submodules[4].footprint = FootprintShapeDef::Circle { radius: -5.0 };
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("negative circle footprint"),
        "footprint",
    );

    // Submodule pos outside hull
    let mut dp = valid_angled_deckplan();
    dp.submodules[0].pos = [-400.0, 0.0];
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("submodule outside hull"),
        "hull_polygon",
    );

    // Missing station_anchor on mandatory manned stations (Helm, FireControl, Weapon)
    for idx in [1, 2, 3, 4] {
        let mut dp = valid_angled_deckplan();
        dp.submodules[idx].station_anchor = None;
        assert_invalid_hull(
            validate_deckplan("h", &dp, &reg.submodules).expect_err("missing station_anchor"),
            "station_anchor",
        );
    }

    // Non-finite station_anchor
    let mut dp = valid_angled_deckplan();
    dp.submodules[1].station_anchor = Some([f32::NAN, -16.0]);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("NaN station_anchor"),
        "must be finite",
    );

    // Unknown submodule room_id
    let mut dp = valid_angled_deckplan();
    dp.submodules[0].room_id = Some(PersistentId(9999));
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("unknown submodule room_id"),
        "room_id",
    );

    // Incompatible hardpoint slot_type / allowed_mounts / non-weapon hardpoint slot
    let mut dp = valid_angled_deckplan();
    dp.hardpoints[0].allowed_mounts = AllowedMountKind::Turret; // fixed cannon on turret-only hp
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("disallowed mount kind"),
        "allowed_mounts",
    );
    let mut dp = valid_angled_deckplan();
    dp.hardpoints[1].slot_type = HardpointSlotType::SmallWeapon; // medium turret on small hp
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("incompatible slot type"),
        "slot",
    );
    let mut dp = valid_angled_deckplan();
    dp.hardpoints[0].slot_type = HardpointSlotType::UtilityPod; // weapon on non-weapon hp
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("weapon on utility hardpoint"),
        "non-weapon",
    );

    // station_anchor on declared room boundary must PASS.
    let mut dp = valid_angled_deckplan();
    dp.submodules[1].station_anchor = Some([96.0, 0.0]); // lies on Bridge aft boundary edge
    validate_deckplan("h", &dp, &reg.submodules)
        .expect("station_anchor on room boundary should pass");

    // station_anchor outside hull
    let mut dp = valid_angled_deckplan();
    dp.submodules[1].station_anchor = Some([500.0, 0.0]);
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("station_anchor outside hull"),
        "outside hull_polygon",
    );

    // station_anchor outside its declared room_id
    let mut dp = valid_angled_deckplan();
    dp.submodules[1].station_anchor = Some([0.0, 0.0]); // in corridor 101, not bridge 100
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("station_anchor outside room"),
        "outside room",
    );

    // Weapon missing hardpoint_id
    let mut dp = valid_angled_deckplan();
    dp.submodules[3].hardpoint_id = None;
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("weapon missing hardpoint_id"),
        "hardpoint_id",
    );

    // Weapon referencing unknown hardpoint_id
    let mut dp = valid_angled_deckplan();
    dp.submodules[3].hardpoint_id = Some("hp_missing".to_string());
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("unknown hardpoint_id"),
        "unknown hardpoint",
    );

    // Two weapons binding same hardpoint_id
    let mut dp = valid_angled_deckplan();
    dp.submodules[4].hardpoint_id = Some("hp_bow_cannon".to_string());
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("double-bound hardpoint"),
        "multiple submodules",
    );

    // Non-weapon specifying hardpoint_id
    let mut dp = valid_angled_deckplan();
    dp.hardpoints.push(DeckplanHardpointDef {
        id: "hp_extra".to_string(),
        slot_type: HardpointSlotType::UtilityPod,
        pos: [-200.0, 0.0],
        mount_facing_deg: 180.0,
        max_swivel_arc_deg: 0.0,
        allowed_mounts: AllowedMountKind::Fixed,
    });
    dp.submodules[0].hardpoint_id = Some("hp_extra".to_string());
    assert_invalid_hull(
        validate_deckplan("h", &dp, &reg.submodules).expect_err("non-weapon hardpoint"),
        "non-weapon",
    );
}
