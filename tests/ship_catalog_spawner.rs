use bevy::prelude::*;
use project_horizon::components::{
    PersistentId, ShipHull, ShipInteriorGrid, ShipTile, Submodule, TileKind,
};
use project_horizon::resources::{
    DataLoadError, DataRegistry, HullClass, PersistentIdGenerator, SubmoduleCategory,
    validate_asset_path,
};
use project_horizon::systems::{STARTER_HULL_ID, SimPlugin, SpawnShipError, spawn_ship};
use std::collections::{HashMap, HashSet};

#[test]
fn bulkhead_door_tile_ron_and_bincode_round_trip() {
    let mut tile = ShipTile {
        kind: TileKind::BulkheadDoor,
        door_open: true,
        gases: HashMap::new(),
        fire_intensity: 0.0,
        power_connected: true,
        conduit_intact: true,
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: Some(PersistentId(42)),
    };
    tile.set_gas_pct("oxygen", 98.5);
    tile.set_gas_pct("nitrogen", 1.5);
    tile.set_gas_pct("carbon_dioxide", 0.0);
    assert_eq!(tile.gas_pct("oxygen"), 98.5);
    assert_eq!(tile.gas_pct("nitrogen"), 1.5);
    assert_eq!(tile.gas_pct("carbon_dioxide"), 0.0);

    let ron_str = ron::to_string(&tile).expect("serialize ShipTile to RON");
    let decoded_ron: ShipTile = ron::from_str(&ron_str).expect("deserialize ShipTile from RON");
    assert_eq!(decoded_ron.kind, TileKind::BulkheadDoor);
    assert!(decoded_ron.door_open);
    assert_eq!(decoded_ron.gas_pct("oxygen"), 98.5);
    assert_eq!(decoded_ron.gas_pct("nitrogen"), 1.5);
    assert_eq!(decoded_ron.gas_pct("carbon_dioxide"), 0.0);
    assert_eq!(decoded_ron.submodule_id, Some(PersistentId(42)));

    let bytes = bincode::serde::encode_to_vec(&tile, bincode::config::standard())
        .expect("serialize ShipTile to bincode");
    let (decoded_bin, _): (ShipTile, usize) =
        bincode::serde::decode_from_slice(&bytes, bincode::config::standard())
            .expect("deserialize ShipTile from bincode");
    assert_eq!(decoded_bin.kind, TileKind::BulkheadDoor);
    assert!(decoded_bin.door_open);
    assert_eq!(decoded_bin.gas_pct("oxygen"), 98.5);
    assert_eq!(decoded_bin.gas_pct("nitrogen"), 1.5);
    assert_eq!(decoded_bin.submodule_id, Some(PersistentId(42)));
}

#[test]
fn legacy_ship_tile_ron_without_door_open_or_gases_uses_defaults() {
    let legacy_ron = r#"(
        kind: Airlock,
        fire_intensity: 0.0,
        power_connected: true,
        conduit_intact: true,
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: None,
    )"#;

    let decoded: ShipTile =
        ron::from_str(legacy_ron).expect("deserialize ShipTile RON without door_open/gases");
    assert_eq!(decoded.kind, TileKind::Airlock);
    assert!(!decoded.door_open);
    assert!(decoded.gases.is_empty());
    assert_eq!(decoded.gas_pct("oxygen"), 0.0);
}

#[test]
fn validate_asset_path_accepts_lowercase_snake_case_forward_slashes() {
    assert!(validate_asset_path("assets/data/manufacturers.ron").is_ok());
    assert!(validate_asset_path("assets/data/hulls.ron").is_ok());
    assert!(validate_asset_path("assets/data/gases.ron").is_ok());
    assert!(validate_asset_path("assets/sprites/aegis_mule_mk1.png").is_ok());
}

#[test]
fn validate_asset_path_rejects_backslashes_uppercase_and_invalid_segments() {
    let bad_paths = [
        "",
        "assets\\data\\hulls.ron",
        "assets/data/Hulls.ron",
        "Assets/data/hulls.ron",
        "assets/data/aegis-mule.ron",
        "assets/data/aegis mule.ron",
        "/assets/data/hulls.ron",
        "assets/../data/hulls.ron",
        "assets/data/",
        "C:/assets/data/hulls.ron",
    ];

    for bad in bad_paths {
        let err =
            validate_asset_path(bad).expect_err(&format!("expected path `{bad}` to be rejected"));
        assert!(
            matches!(err, DataLoadError::InvalidAssetPath { .. }),
            "expected InvalidAssetPath for `{bad}`, got {err:?}"
        );
    }
}

#[test]
fn all_assets_on_disk_use_lowercase_snake_case() {
    fn walk_dir(dir: &std::path::Path) {
        let entries = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()));
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk_dir(&path);
                continue;
            }
            if path.file_name().and_then(|n| n.to_str()) == Some(".gitkeep") {
                continue;
            }
            let rel = path
                .to_str()
                .unwrap_or_else(|| panic!("non-UTF8 asset path: {}", path.display()))
                .replace('\\', "/");
            validate_asset_path(&rel).unwrap_or_else(|e| {
                panic!("asset `{rel}` violates lowercase snake_case invariant: {e}")
            });
        }
    }

    walk_dir(std::path::Path::new("assets"));
}

const VALID_MANUFACTURERS_RON: &str = r##"[
    (
        id: "aegis_vanguard",
        display_name: "Aegis-Vanguard Industrial",
        supported_hull_classes: [LightCourier, MediumFreighter],
        supported_categories: [Reactor, LifeSupport, CargoBay],
        cross_brand_penalty_exempt: true,
    ),
    (
        id: "helios_dynamics",
        display_name: "Helios Dynamics",
        supported_hull_classes: [Gunship],
        supported_categories: [Reactor, Thruster, Shield, Weapon],
        cross_brand_penalty_exempt: false,
    ),
]"##;

const VALID_SUBMODULES_RON: &str = r##"[
    (
        id: "aegis_reactor_s1",
        display_name: "Aegis S1 Standard Reactor",
        manufacturer_id: "aegis_vanguard",
        category: Reactor,
        footprint: (width: 1, height: 1),
        power_output_mw: 15.0,
    ),
]"##;

const VALID_HULLS_RON: &str = r######"[
    (
        id: "test_courier",
        display_name: "Test Courier",
        manufacturer_id: "aegis_vanguard",
        hull_class: LightCourier,
        recommended_crew: (min: 2, optimal: 4, max_life_support_rating: 6),
        base_hull_hp: 300.0,
        mass_tons: 120.0,
        grid_size: (width: 5, height: 4),
        layout: [
            "#####",
            "H..+#",
            "#=.=#",
            "##A##",
        ],
        hardpoints: [
            (id: "hp_engine", slot_type: MainThruster, grid_pos: (0, 1)),
        ],
        factory_loadout: [
            (submodule_id: "aegis_reactor_s1", grid_pos: (1, 1)),
        ],
        sprite_path: Some("assets/sprites/test_courier.png"),
    ),
]"######;

const VALID_GASES_RON: &str = r##"[
    (
        id: "oxygen",
        display_name: "Oxygen (O2)",
        supports_combustion: true,
        diffusion_rate_mult: 1.0,
    ),
    (
        id: "nitrogen",
        display_name: "Nitrogen (N2)",
        supports_combustion: false,
        diffusion_rate_mult: 1.0,
    ),
    (
        id: "carbon_dioxide",
        display_name: "Carbon Dioxide (CO2)",
        supports_combustion: false,
        diffusion_rate_mult: 0.9,
    ),
]"##;

#[test]
fn catalog_accepts_valid_manufacturer_hull_and_submodules() {
    let registry = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
    )
    .expect("valid catalog should load");

    assert_eq!(
        registry
            .hull("test_courier")
            .expect("hull present")
            .hull_class,
        HullClass::LightCourier
    );
    assert_eq!(
        registry
            .submodule("aegis_reactor_s1")
            .expect("submodule present")
            .category,
        SubmoduleCategory::Reactor
    );
    assert!(
        registry
            .gas("oxygen")
            .expect("oxygen present")
            .supports_combustion
    );
}

#[test]
fn catalog_rejects_unknown_manufacturer_on_hull_and_submodule() {
    let bad_hull_ron = VALID_HULLS_RON.replace("aegis_vanguard", "mystery_corp");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        &bad_hull_ron,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
    )
    .expect_err("unknown hull manufacturer should fail");
    assert!(matches!(
        err,
        DataLoadError::UnknownManufacturer {
            item_kind: "hull",
            ..
        }
    ));

    let bad_sub_ron = VALID_SUBMODULES_RON.replace("aegis_vanguard", "mystery_corp");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        &bad_sub_ron,
        VALID_GASES_RON,
    )
    .expect_err("unknown submodule manufacturer should fail");
    assert!(matches!(
        err,
        DataLoadError::UnknownManufacturer {
            item_kind: "submodule",
            ..
        }
    ));
}

#[test]
fn catalog_rejects_unsupported_hull_class_for_manufacturer() {
    let gunship_as_aegis = VALID_HULLS_RON.replace("LightCourier", "Gunship");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        &gunship_as_aegis,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
    )
    .expect_err("Aegis should not support Gunship class");
    assert!(matches!(err, DataLoadError::UnsupportedHullClass { .. }));
}

#[test]
fn catalog_rejects_unsupported_submodule_category_for_manufacturer() {
    let weapon_as_aegis = VALID_SUBMODULES_RON.replace("Reactor", "Weapon");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        &weapon_as_aegis,
        VALID_GASES_RON,
    )
    .expect_err("Aegis should not support Weapon category");
    assert!(matches!(
        err,
        DataLoadError::UnsupportedSubmoduleCategory { .. }
    ));
}

#[test]
fn catalog_rejects_duplicate_invalid_gases_and_unknown_submodule_gas_refs() {
    let dup_gases = r#"[
        (id: "oxygen", display_name: "Oxygen", supports_combustion: true, diffusion_rate_mult: 1.0),
        (id: "oxygen", display_name: "Oxygen Dup", supports_combustion: true, diffusion_rate_mult: 1.0),
    ]"#;
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        dup_gases,
    )
    .expect_err("duplicate gas id should fail");
    assert!(matches!(
        err,
        DataLoadError::DuplicateId { kind: "gas", .. }
    ));

    let neg_mult_gases = r#"[
        (id: "oxygen", display_name: "Oxygen", supports_combustion: true, diffusion_rate_mult: -0.25),
    ]"#;
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        neg_mult_gases,
    )
    .expect_err("negative diffusion_rate_mult should fail");
    assert!(matches!(err, DataLoadError::InvalidGasDefinition { .. }));

    let empty_id_gases = r#"[
        (id: "", display_name: "Empty", supports_combustion: false, diffusion_rate_mult: 1.0),
    ]"#;
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        empty_id_gases,
    )
    .expect_err("empty gas id should fail");
    assert!(matches!(err, DataLoadError::InvalidGasDefinition { .. }));

    let unknown_gen_sub = r#"[
        (
            id: "aegis_reactor_s1",
            display_name: "Aegis S1 Standard Reactor",
            manufacturer_id: "aegis_vanguard",
            category: Reactor,
            footprint: (width: 1, height: 1),
            power_output_mw: 15.0,
            gas_generation: { "plasma_vapor": 4.0 },
        ),
    ]"#;
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        unknown_gen_sub,
        VALID_GASES_RON,
    )
    .expect_err("unknown gas in gas_generation should fail");
    assert!(matches!(err, DataLoadError::UnknownGas { .. }));

    let unknown_scrub_sub = r#"[
        (
            id: "aegis_reactor_s1",
            display_name: "Aegis S1 Standard Reactor",
            manufacturer_id: "aegis_vanguard",
            category: Reactor,
            footprint: (width: 1, height: 1),
            power_output_mw: 15.0,
            gas_scrubbing: { "methane": 2.0 },
        ),
    ]"#;
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        unknown_scrub_sub,
        VALID_GASES_RON,
    )
    .expect_err("unknown gas in gas_scrubbing should fail");
    assert!(matches!(err, DataLoadError::UnknownGas { .. }));

    let neg_rate_sub = r#"[
        (
            id: "aegis_reactor_s1",
            display_name: "Aegis S1 Standard Reactor",
            manufacturer_id: "aegis_vanguard",
            category: Reactor,
            footprint: (width: 1, height: 1),
            power_output_mw: 15.0,
            gas_generation: { "oxygen": -1.0 },
        ),
    ]"#;
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        neg_rate_sub,
        VALID_GASES_RON,
    )
    .expect_err("negative gas_generation rate should fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidSubmoduleDefinition { .. }
    ));
}

#[test]
fn catalog_rejects_non_lowercase_or_backslash_sprite_path_in_ron() {
    let upper_sprite = VALID_HULLS_RON.replace(
        "assets/sprites/test_courier.png",
        "assets/sprites/TestCourier.png",
    );
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        &upper_sprite,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
    )
    .expect_err("uppercase sprite_path should fail");
    assert!(matches!(err, DataLoadError::InvalidAssetPath { .. }));

    let backslash_sprite = VALID_HULLS_RON.replace(
        "assets/sprites/test_courier.png",
        "assets\\\\sprites\\\\test_courier.png",
    );
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        &backslash_sprite,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
    )
    .expect_err("backslash sprite_path should fail");
    assert!(matches!(err, DataLoadError::InvalidAssetPath { .. }));
}

#[test]
fn catalog_rejects_invalid_factory_loadout_placement() {
    // Placing reactor on HullWall tile (0, 0) must be rejected.
    let bad_placement = VALID_HULLS_RON.replace("grid_pos: (1, 1)", "grid_pos: (0, 0)");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        &bad_placement,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
    )
    .expect_err("factory loadout on wall tile should fail");
    assert!(matches!(err, DataLoadError::InvalidHullDefinition { .. }));
}

#[test]
fn starter_ron_catalog_loads_and_validates_from_disk() {
    let registry = DataRegistry::load_default().expect("starter assets/data/*.ron should load");

    assert!(registry.manufacturer("aegis_vanguard").is_some());
    assert!(registry.manufacturer("helios_dynamics").is_some());
    assert!(registry.manufacturer("civilian_contractors").is_some());

    let o2 = registry.gas("oxygen").expect("oxygen in gases.ron");
    assert!(o2.supports_combustion);
    assert_eq!(o2.diffusion_rate_mult, 1.0);
    let n2 = registry.gas("nitrogen").expect("nitrogen in gases.ron");
    assert!(!n2.supports_combustion);
    assert_eq!(n2.diffusion_rate_mult, 1.0);
    let co2 = registry
        .gas("carbon_dioxide")
        .expect("carbon_dioxide in gases.ron");
    assert!(!co2.supports_combustion);
    assert_eq!(co2.diffusion_rate_mult, 0.9);

    let mule = registry
        .hull("aegis_mule_mk1")
        .expect("aegis_mule_mk1 should exist in hulls.ron");
    assert_eq!(mule.manufacturer_id, "aegis_vanguard");
    assert_eq!(mule.hull_class, HullClass::LightCourier);
    assert_eq!(mule.grid_size.width, 10);
    assert_eq!(mule.grid_size.height, 6);
    assert_eq!(mule.hardpoints.len(), 3);
    assert_eq!(mule.factory_loadout.len(), 4);

    assert!(registry.submodule("aegis_reactor_s1").is_some());
    let ls = registry
        .submodule("aegis_lifesupport_s1")
        .expect("aegis_lifesupport_s1");
    assert_eq!(ls.gas_generation.get("oxygen").copied(), Some(12.0));
    assert!(registry.submodule("med_autodoc_basic").is_some());
    assert!(registry.submodule("cargo_rack_standard").is_some());
    assert!(registry.submodule("helios_reactor_m2").is_some());
    assert!(registry.submodule("bus_adapter_universal").is_some());
}

#[test]
fn load_from_dir_rejects_non_lowercase_dir_and_exact_casing_mismatch() {
    let err = DataRegistry::load_from_dir("assets\\data")
        .expect_err("backslash directory path should fail");
    assert!(matches!(err, DataLoadError::InvalidAssetPath { .. }));

    let err = DataRegistry::load_from_dir("assets/Data")
        .expect_err("uppercase directory path should fail");
    assert!(matches!(err, DataLoadError::InvalidAssetPath { .. }));

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let temp_dir = std::env::temp_dir().join(format!("horizon_casing_test_{unique}"));
    std::fs::create_dir_all(&temp_dir).expect("create temp test dir");
    std::fs::write(temp_dir.join("manufacturers.ron"), VALID_MANUFACTURERS_RON)
        .expect("write manufacturers.ron");
    std::fs::write(temp_dir.join("hulls.ron"), VALID_HULLS_RON).expect("write hulls.ron");
    std::fs::write(temp_dir.join("submodules.ron"), VALID_SUBMODULES_RON)
        .expect("write submodules.ron");
    std::fs::write(temp_dir.join("Gases.ron"), VALID_GASES_RON).expect("write Gases.ron");

    let err = DataRegistry::load_from_dir_unvalidated_root(&temp_dir)
        .expect_err("exact filename casing mismatch on Gases.ron must fail");
    let _ = std::fs::remove_dir_all(&temp_dir);
    assert!(matches!(err, DataLoadError::IoError { .. }));
}

#[test]
fn spawn_aegis_mule_mk1_populates_grid_tiles_and_persistent_submodules() {
    let registry = DataRegistry::load_default().expect("load starter catalog");
    let mut world = World::new();
    let mut id_gen = PersistentIdGenerator::default();

    let mut queue = bevy::ecs::world::CommandQueue::default();
    let mut commands = Commands::new(&mut queue, &world);
    let ship_entity = spawn_ship(&mut commands, &registry, STARTER_HULL_ID, &mut id_gen)
        .expect("aegis_mule_mk1 should spawn cleanly");
    queue.apply(&mut world);

    let ship_pid = *world
        .get::<PersistentId>(ship_entity)
        .expect("ship should have PersistentId");
    let hull = world
        .get::<ShipHull>(ship_entity)
        .expect("ship should have ShipHull");
    assert_eq!(hull.hull_id, "aegis_mule_mk1");
    assert_eq!(hull.hardpoints.len(), 3);

    let grid = world
        .get::<ShipInteriorGrid>(ship_entity)
        .expect("ship should have ShipInteriorGrid")
        .clone();
    assert_eq!(grid.width, 10);
    assert_eq!(grid.height, 6);
    assert_eq!(grid.tiles.len(), 60);

    assert!(grid.tiles.iter().any(|t| t.kind == TileKind::HullWall));
    assert!(grid.tiles.iter().any(|t| t.kind == TileKind::Floor));
    assert!(grid.tiles.iter().any(|t| t.kind == TileKind::Corridor));
    assert!(
        grid.tiles
            .iter()
            .any(|t| t.kind == TileKind::BulkheadDoor && t.door_open)
    );
    assert!(
        grid.tiles
            .iter()
            .any(|t| t.kind == TileKind::Airlock && !t.door_open)
    );
    assert_eq!(
        grid.tiles
            .iter()
            .filter(|t| t.kind == TileKind::Hardpoint)
            .count(),
        3
    );
    for tile in &grid.tiles {
        if matches!(
            tile.kind,
            TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Airlock
        ) {
            assert_eq!(tile.gas_pct("oxygen"), 100.0);
        } else {
            assert!(tile.gases.is_empty());
        }
    }

    let mut sub_query = world.query::<(&PersistentId, &Submodule)>();
    let spawned_subs: Vec<(PersistentId, Submodule)> = sub_query
        .iter(&world)
        .map(|(pid, sub)| (*pid, sub.clone()))
        .collect();
    assert_eq!(spawned_subs.len(), 4);
    let ls = spawned_subs
        .iter()
        .find(|(_, sub)| sub.def_id == "aegis_lifesupport_s1")
        .expect("spawned life support");
    assert_eq!(ls.1.gas_generation.get("oxygen").copied(), Some(12.0));

    let mut seen_pids = HashSet::new();
    seen_pids.insert(ship_pid);
    for (sub_pid, sub) in &spawned_subs {
        assert!(seen_pids.insert(*sub_pid), "PersistentId must be unique");
        assert_eq!(sub.ship_id, ship_pid);
        let tile = grid
            .get(sub.grid_pos.x(), sub.grid_pos.y())
            .expect("submodule tile in bounds");
        assert_eq!(tile.submodule_id, Some(*sub_pid));
    }
}

#[test]
fn spawn_unknown_hull_returns_error_without_panicking() {
    let registry = DataRegistry::load_default().expect("load starter catalog");
    let world = World::new();
    let mut id_gen = PersistentIdGenerator::default();
    let mut queue = bevy::ecs::world::CommandQueue::default();
    let mut commands = Commands::new(&mut queue, &world);

    let err = spawn_ship(&mut commands, &registry, "unknown_hull_id", &mut id_gen)
        .expect_err("unknown hull id should return Err");
    assert!(matches!(err, SpawnShipError::HullNotFound { .. }));
}

#[test]
fn sim_plugin_loads_catalog_and_spawns_starter_ship_headlessly() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin));

    app.update();

    assert!(app.world().contains_resource::<DataRegistry>());

    let mut ship_query = app.world_mut().query::<(&ShipHull, &ShipInteriorGrid)>();
    let ships: Vec<_> = ship_query.iter(app.world()).collect();
    assert_eq!(ships.len(), 1);
    assert_eq!(ships[0].0.hull_id, STARTER_HULL_ID);

    let mut sub_query = app.world_mut().query::<&Submodule>();
    assert_eq!(sub_query.iter(app.world()).count(), 4);
}
