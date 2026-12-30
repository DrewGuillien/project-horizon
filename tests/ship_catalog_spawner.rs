use bevy::prelude::*;
use project_horizon::components::{
    AllowedMountKind, CrewMember, CrewOrder, CrewRank, CrewStatModifiers, DamageProfile,
    Department, DroneBehavior, GridPos, GridSize, HardpointMount, HardpointSlotType, MountKind,
    PersistentId, ShipHull, ShipInteriorGrid, ShipTile, Submodule, TileKind, WeaponRole,
};
use project_horizon::resources::{
    BreathableGasSpec, DataLoadError, DataRegistry, FlightControlConfig, GasByproductSpec,
    HullClass, PersistentIdGenerator, SpeciesDef, SubmoduleCategory, TileSetPaths, ToxicGasSpec,
    validate_asset_path, validate_flight_control_config,
};
use project_horizon::systems::{STARTER_HULL_ID, SimPlugin, SpawnShipError, spawn_ship};
use project_horizon::ui::UiPlugin;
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
        integrity: 72.5,
        max_integrity: 80.0,
        armor: 5.0,
        scar_stress: 0.0,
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
    assert_eq!(decoded_ron.integrity, 72.5);
    assert_eq!(decoded_ron.max_integrity, 80.0);
    assert_eq!(decoded_ron.armor, 5.0);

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
    assert_eq!(decoded_bin.integrity, 72.5);
    assert_eq!(decoded_bin.max_integrity, 80.0);
    assert_eq!(decoded_bin.armor, 5.0);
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
    assert_eq!(decoded.integrity, 100.0);
    assert_eq!(decoded.max_integrity, 100.0);
    assert_eq!(decoded.armor, 0.0);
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

const VALID_SPECIES_RON: &str = r##"[
    (
        id: "human",
        display_name: "Human",
        silhouette_id: "humanoid_standard",
        breathable_gas: Some((
            gas_id: "oxygen",
            min_safe_pct: 20.0,
        )),
        toxic_gases: [
            (
                gas_id: "carbon_dioxide",
                max_safe_pct: 10.0,
                damage_per_sec: 8.0,
            ),
        ],
        respiratory_byproduct: None,
        modifiers: (
            move_speed_mult: 1.0,
            gas_consumption_mult: 1.0,
            work_rate_mult: 1.0,
            firefighting_rate_mult: 1.0,
            hazard_damage_mult: 1.0,
            max_health_mult: 1.0,
        ),
        default_traits: [],
    ),
]"##;

#[test]
fn crew_member_ron_and_bincode_round_trip_and_legacy_defaults() {
    let mut member = CrewMember {
        name: "Lt. Ada".to_string(),
        species_id: "human".to_string(),
        department: Department::Engineering,
        rank: CrewRank::Specialist,
        mentor_id: Some(PersistentId(7)),
        skills: HashMap::new(),
        traits: vec!["void_adapted".to_string()],
        health: 92.5,
        max_health: 120.0,
        morale: 88.0,
        fatigue: 12.0,
        current_order: CrewOrder::FollowDepartmentStance,
    };
    member
        .skills
        .insert(project_horizon::components::SkillType::Engineering, 3.0);

    let encoded_ron = ron::to_string(&member).expect("serialize CrewMember to RON");
    let decoded_ron: CrewMember =
        ron::from_str(&encoded_ron).expect("deserialize CrewMember from RON");
    assert_eq!(decoded_ron.species_id, "human");
    assert_eq!(decoded_ron.max_health, 120.0);
    assert_eq!(decoded_ron.health, 92.5);
    assert_eq!(decoded_ron.traits, vec!["void_adapted".to_string()]);
    assert_eq!(decoded_ron.mentor_id, Some(PersistentId(7)));

    let bin = bincode::serde::encode_to_vec(&member, bincode::config::standard())
        .expect("serialize CrewMember to bincode");
    let (decoded_bin, _): (CrewMember, usize) =
        bincode::serde::decode_from_slice(&bin, bincode::config::standard())
            .expect("deserialize CrewMember from bincode");
    assert_eq!(decoded_bin.species_id, "human");
    assert_eq!(decoded_bin.max_health, 120.0);
    assert_eq!(decoded_bin.health, 92.5);

    let legacy_ron = r#"(
        name: "Legacy Crew",
        department: Helm,
        rank: Junior,
        mentor_id: None,
        skills: {},
        traits: [],
        health: 80.0,
        morale: 75.0,
        fatigue: 5.0,
        current_order: FollowDepartmentStance,
    )"#;
    let migrated: CrewMember =
        ron::from_str(legacy_ron).expect("legacy CrewMember RON without species_id/max_health");
    assert_eq!(migrated.species_id, "human");
    assert_eq!(migrated.max_health, 100.0);
    assert_eq!(migrated.health, 80.0);
}

#[test]
fn hardpoint_mount_and_submodule_ron_and_bincode_round_trip_and_legacy_defaults() {
    let mount = HardpointMount {
        id: "hp_dorsal_turret".to_string(),
        slot_type: HardpointSlotType::MediumWeapon,
        grid_pos: GridPos(4, 3),
        mount_facing_deg: 90.0,
        max_swivel_arc_deg: 270.0,
        allowed_mounts: AllowedMountKind::Turret,
    };

    let encoded_mount_ron = ron::to_string(&mount).expect("serialize HardpointMount to RON");
    let decoded_mount_ron: HardpointMount =
        ron::from_str(&encoded_mount_ron).expect("deserialize HardpointMount from RON");
    assert_eq!(decoded_mount_ron, mount);

    let mount_bin = bincode::serde::encode_to_vec(&mount, bincode::config::standard())
        .expect("serialize HardpointMount to bincode");
    let (decoded_mount_bin, _): (HardpointMount, usize) =
        bincode::serde::decode_from_slice(&mount_bin, bincode::config::standard())
            .expect("deserialize HardpointMount from bincode");
    assert_eq!(decoded_mount_bin, mount);

    let legacy_mount_ron = r#"(
        id: "hp_legacy",
        slot_type: SmallWeapon,
        grid_pos: (2, 1),
    )"#;
    let legacy_mount: HardpointMount =
        ron::from_str(legacy_mount_ron).expect("legacy HardpointMount RON uses defaults");
    assert_eq!(legacy_mount.id, "hp_legacy");
    assert_eq!(legacy_mount.slot_type, HardpointSlotType::SmallWeapon);
    assert_eq!(legacy_mount.grid_pos, GridPos(2, 1));
    assert_eq!(legacy_mount.mount_facing_deg, 0.0);
    assert_eq!(legacy_mount.max_swivel_arc_deg, 0.0);
    assert_eq!(legacy_mount.allowed_mounts, AllowedMountKind::Any);

    let mut gas_generation = HashMap::new();
    gas_generation.insert("oxygen".to_string(), 0.5);
    let mut gas_scrubbing = HashMap::new();
    gas_scrubbing.insert("carbon_dioxide".to_string(), 0.25);
    let submodule = Submodule {
        def_id: "helios_autocannon_m".to_string(),
        display_name: "Helios Medium Autocannon".to_string(),
        manufacturer_id: "helios_dynamics".to_string(),
        category: SubmoduleCategory::Weapon,
        ship_id: PersistentId(101),
        grid_pos: GridPos(3, 2),
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: 0.0,
        power_draw_mw: 4.5,
        gas_generation,
        gas_scrubbing,
        supports_automation: true,
        hardpoint_id: Some("hp_dorsal_turret".to_string()),
        active: true,
        power_shed: false,
        health: 95.0,
        thermal: Default::default(),
    };

    let encoded_sub_ron = ron::to_string(&submodule).expect("serialize Submodule to RON");
    let decoded_sub_ron: Submodule =
        ron::from_str(&encoded_sub_ron).expect("deserialize Submodule from RON");
    assert_eq!(decoded_sub_ron.def_id, "helios_autocannon_m");
    assert_eq!(decoded_sub_ron.category, SubmoduleCategory::Weapon);
    assert_eq!(decoded_sub_ron.ship_id, PersistentId(101));
    assert_eq!(decoded_sub_ron.grid_pos, GridPos(3, 2));
    assert_eq!(
        decoded_sub_ron.footprint,
        GridSize {
            width: 1,
            height: 1
        }
    );
    assert_eq!(decoded_sub_ron.power_draw_mw, 4.5);
    assert_eq!(decoded_sub_ron.gas_generation.get("oxygen"), Some(&0.5));
    assert_eq!(
        decoded_sub_ron.gas_scrubbing.get("carbon_dioxide"),
        Some(&0.25)
    );
    assert!(decoded_sub_ron.supports_automation);
    assert_eq!(
        decoded_sub_ron.hardpoint_id,
        Some("hp_dorsal_turret".to_string())
    );
    assert!(decoded_sub_ron.active);
    assert_eq!(decoded_sub_ron.health, 95.0);

    let sub_bin = bincode::serde::encode_to_vec(&submodule, bincode::config::standard())
        .expect("serialize Submodule to bincode");
    let (decoded_sub_bin, _): (Submodule, usize) =
        bincode::serde::decode_from_slice(&sub_bin, bincode::config::standard())
            .expect("deserialize Submodule from bincode");
    assert_eq!(decoded_sub_bin.def_id, "helios_autocannon_m");
    assert_eq!(decoded_sub_bin.ship_id, PersistentId(101));
    assert!(decoded_sub_bin.supports_automation);
    assert_eq!(
        decoded_sub_bin.hardpoint_id,
        Some("hp_dorsal_turret".to_string())
    );
    assert_eq!(decoded_sub_bin.health, 95.0);

    let legacy_sub_ron = r#"(
        def_id: "aegis_reactor_s1",
        display_name: "Aegis S1 Reactor",
        manufacturer_id: "aegis_shipworks",
        category: Reactor,
        ship_id: (1),
        grid_pos: (1, 1),
        footprint: (width: 2, height: 2),
        power_output_mw: 20.0,
        power_draw_mw: 0.0,
        gas_generation: {},
        gas_scrubbing: {},
        active: true,
        health: 100.0,
    )"#;
    let legacy_sub: Submodule =
        ron::from_str(legacy_sub_ron).expect("legacy Submodule RON without Phase 2 fields");
    assert_eq!(legacy_sub.def_id, "aegis_reactor_s1");
    assert_eq!(legacy_sub.category, SubmoduleCategory::Reactor);
    assert!(!legacy_sub.supports_automation);
    assert!(legacy_sub.hardpoint_id.is_none());
}

#[test]
fn catalog_accepts_valid_manufacturer_hull_and_submodules() {
    let registry = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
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
    let human = registry.species("human").expect("human species present");
    assert_eq!(human.silhouette_id, "humanoid_standard");
    assert_eq!(
        human.breathable_gas,
        Some(BreathableGasSpec {
            gas_id: "oxygen".to_string(),
            min_safe_pct: 20.0,
        })
    );
    assert_eq!(
        human.toxic_gases,
        vec![ToxicGasSpec {
            gas_id: "carbon_dioxide".to_string(),
            max_safe_pct: 10.0,
            damage_per_sec: 8.0,
        }]
    );
    assert_eq!(human.respiratory_byproduct, None);
    assert_eq!(human.modifiers, CrewStatModifiers::default());
}

#[test]
fn catalog_rejects_unknown_manufacturer_on_hull_and_submodule() {
    let bad_hull_ron = VALID_HULLS_RON.replace("aegis_vanguard", "mystery_corp");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        &bad_hull_ron,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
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
        VALID_SPECIES_RON,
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
        VALID_SPECIES_RON,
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
        VALID_SPECIES_RON,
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
        r#"[ (id: "human", display_name: "Human", silhouette_id: "humanoid_standard") ]"#,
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
        r#"[ (id: "human", display_name: "Human", silhouette_id: "humanoid_standard") ]"#,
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
        r#"[ (id: "human", display_name: "Human", silhouette_id: "humanoid_standard") ]"#,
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
        VALID_SPECIES_RON,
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
        VALID_SPECIES_RON,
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
        VALID_SPECIES_RON,
    )
    .expect_err("negative gas_generation rate should fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidSubmoduleDefinition { .. }
    ));
}

#[test]
fn catalog_validates_species_gas_references_duplicates_and_modifier_bounds() {
    let dup_species = r#"[
        (id: "human", display_name: "Human", silhouette_id: "humanoid_standard"),
        (id: "human", display_name: "Human 2", silhouette_id: "humanoid_standard"),
    ]"#;
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        dup_species,
    )
    .expect_err("duplicate species id should fail");
    assert!(matches!(
        err,
        DataLoadError::DuplicateId {
            kind: "species",
            ..
        }
    ));

    let unknown_breathable = VALID_SPECIES_RON.replace(r#"gas_id: "oxygen""#, r#"gas_id: "argon""#);
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        &unknown_breathable,
    )
    .expect_err("unknown breathable gas should fail");
    assert!(matches!(
        err,
        DataLoadError::UnknownGas {
            item_kind: "species",
            ..
        }
    ));

    let unknown_toxic =
        VALID_SPECIES_RON.replace(r#"gas_id: "carbon_dioxide""#, r#"gas_id: "chlorine""#);
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        &unknown_toxic,
    )
    .expect_err("unknown toxic gas should fail");
    assert!(matches!(
        err,
        DataLoadError::UnknownGas {
            item_kind: "species",
            ..
        }
    ));

    let unknown_byproduct = VALID_SPECIES_RON.replace(
        "respiratory_byproduct: None,",
        r#"respiratory_byproduct: Some((gas_id: "methane", emission_rate_per_sec: 1.0)),"#,
    );
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        &unknown_byproduct,
    )
    .expect_err("unknown byproduct gas should fail");
    assert!(matches!(
        err,
        DataLoadError::UnknownGas {
            item_kind: "species",
            ..
        }
    ));

    let bad_move_mod = VALID_SPECIES_RON.replace("move_speed_mult: 1.0", "move_speed_mult: 0.0");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        &bad_move_mod,
    )
    .expect_err("zero move_speed_mult should fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidSpeciesDefinition { .. }
    ));

    let below_min_pos_mod =
        VALID_SPECIES_RON.replace("work_rate_mult: 1.0", "work_rate_mult: 0.01");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        &below_min_pos_mod,
    )
    .expect_err("positive modifier below MIN_CREW_POSITIVE_MULT (0.05) should fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidSpeciesDefinition { .. }
    ));

    let above_max_mod = VALID_SPECIES_RON.replace("max_health_mult: 1.0", "max_health_mult: 12.0");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        &above_max_mod,
    )
    .expect_err("modifier above MAX_CREW_STAT_MULT should fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidSpeciesDefinition { .. }
    ));

    let boundary_pos_mod = VALID_SPECIES_RON.replace("work_rate_mult: 1.0", "work_rate_mult: 0.05");
    DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        &boundary_pos_mod,
    )
    .expect("exact MIN_CREW_POSITIVE_MULT (0.05) should be valid");

    let bad_hazard_mod =
        VALID_SPECIES_RON.replace("hazard_damage_mult: 1.0", "hazard_damage_mult: -0.1");
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        &bad_hazard_mod,
    )
    .expect_err("negative hazard_damage_mult should fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidSpeciesDefinition { .. }
    ));

    let bad_byproduct_rate = VALID_SPECIES_RON.replace(
        "respiratory_byproduct: None,",
        r#"respiratory_byproduct: Some((gas_id: "carbon_dioxide", emission_rate_per_sec: -2.0)),"#,
    );
    let err = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        &bad_byproduct_rate,
    )
    .expect_err("negative byproduct emission rate should fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidSpeciesDefinition { .. }
    ));

    let valid_byproduct = SpeciesDef {
        id: "florakin".to_string(),
        display_name: "Florakin".to_string(),
        silhouette_id: "botanical_biped".to_string(),
        breathable_gas: None,
        toxic_gases: Vec::new(),
        respiratory_byproduct: Some(GasByproductSpec {
            gas_id: "oxygen".to_string(),
            emission_rate_per_sec: 2.0,
        }),
        modifiers: CrewStatModifiers::default(),
        default_traits: Vec::new(),
        sprite_path: None,
        portrait_path: None,
    };
    assert_eq!(valid_byproduct.id, "florakin");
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
        VALID_SPECIES_RON,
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
        VALID_SPECIES_RON,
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
        VALID_SPECIES_RON,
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
    assert_eq!(mule.hardpoints.len(), 5);
    assert_eq!(mule.factory_loadout.len(), 11);

    assert!(registry.submodule("aegis_reactor_s1").is_some());
    let ls = registry
        .submodule("aegis_lifesupport_s1")
        .expect("aegis_lifesupport_s1");
    assert_eq!(ls.gas_generation.get("oxygen").copied(), Some(12.0));
    assert!(registry.submodule("med_autodoc_basic").is_some());
    assert!(registry.submodule("cargo_rack_standard").is_some());
    assert!(registry.submodule("helios_reactor_m2").is_some());
    assert!(registry.submodule("bus_adapter_universal").is_some());

    let human = registry.species("human").expect("human in species.ron");
    assert_eq!(human.silhouette_id, "humanoid_standard");
    assert_eq!(
        human.breathable_gas.as_ref().map(|b| b.gas_id.as_str()),
        Some("oxygen")
    );
    assert_eq!(
        human.breathable_gas.as_ref().map(|b| b.min_safe_pct),
        Some(20.0)
    );
    assert!(
        human
            .toxic_gases
            .iter()
            .any(|t| t.gas_id == "carbon_dioxide")
    );
    assert!(human.respiratory_byproduct.is_none());
    assert_eq!(human.modifiers, CrewStatModifiers::default());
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
    std::fs::write(temp_dir.join("species.ron"), VALID_SPECIES_RON).expect("write species.ron");
    std::fs::write(temp_dir.join("Gases.ron"), VALID_GASES_RON).expect("write Gases.ron");

    let err = DataRegistry::load_from_dir_unvalidated_root(&temp_dir)
        .expect_err("exact filename casing mismatch on Gases.ron must fail");
    let _ = std::fs::remove_dir_all(&temp_dir);
    assert!(matches!(err, DataLoadError::IoError { .. }));

    let temp_dir_species = std::env::temp_dir().join(format!("horizon_species_casing_{unique}"));
    std::fs::create_dir_all(&temp_dir_species).expect("create temp test dir");
    std::fs::write(
        temp_dir_species.join("manufacturers.ron"),
        VALID_MANUFACTURERS_RON,
    )
    .expect("write manufacturers.ron");
    std::fs::write(temp_dir_species.join("hulls.ron"), VALID_HULLS_RON).expect("write hulls.ron");
    std::fs::write(
        temp_dir_species.join("submodules.ron"),
        VALID_SUBMODULES_RON,
    )
    .expect("write submodules.ron");
    std::fs::write(temp_dir_species.join("gases.ron"), VALID_GASES_RON).expect("write gases.ron");
    std::fs::write(temp_dir_species.join("Species.ron"), VALID_SPECIES_RON)
        .expect("write Species.ron");

    let err = DataRegistry::load_from_dir_unvalidated_root(&temp_dir_species)
        .expect_err("exact filename casing mismatch on Species.ron must fail");
    let _ = std::fs::remove_dir_all(&temp_dir_species);
    assert!(matches!(err, DataLoadError::IoError { .. }));

    let temp_dir_drones = std::env::temp_dir().join(format!("horizon_drones_casing_{unique}"));
    std::fs::create_dir_all(&temp_dir_drones).expect("create temp test dir");
    std::fs::write(
        temp_dir_drones.join("manufacturers.ron"),
        VALID_MANUFACTURERS_RON,
    )
    .expect("write manufacturers.ron");
    std::fs::write(temp_dir_drones.join("hulls.ron"), VALID_HULLS_RON).expect("write hulls.ron");
    std::fs::write(temp_dir_drones.join("submodules.ron"), VALID_SUBMODULES_RON)
        .expect("write submodules.ron");
    std::fs::write(temp_dir_drones.join("gases.ron"), VALID_GASES_RON).expect("write gases.ron");
    std::fs::write(temp_dir_drones.join("species.ron"), VALID_SPECIES_RON)
        .expect("write species.ron");
    std::fs::write(temp_dir_drones.join("Drones.ron"), "[]").expect("write Drones.ron");

    let err = DataRegistry::load_from_dir_unvalidated_root(&temp_dir_drones)
        .expect_err("exact filename casing mismatch on Drones.ron must fail");
    let _ = std::fs::remove_dir_all(&temp_dir_drones);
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
    assert_eq!(hull.hardpoints.len(), 5);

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
        5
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
    assert_eq!(spawned_subs.len(), 11);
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
    assert_eq!(sub_query.iter(app.world()).count(), 11);
}

#[test]
fn catalog_loads_and_validates_drones_with_three_distinct_behaviors() {
    let registry = DataRegistry::load_default().expect("starter assets/data/*.ron should load");

    assert_eq!(registry.drones.len(), 3);
    let target = registry
        .drone("drone_stationary_target")
        .expect("drone_stationary_target");
    assert_eq!(target.behavior, DroneBehavior::StationaryTarget);
    assert!(target.hull_hp > 0.0);
    assert!(target.radius > 0.0);
    assert_eq!(target.max_speed, 0.0);
    assert_eq!(
        target.sprite_path.as_deref(),
        Some("assets/sprites/drones/drone_stationary_target.png")
    );

    let patrol = registry
        .drone("drone_patrol_turret")
        .expect("drone_patrol_turret");
    assert_eq!(patrol.behavior, DroneBehavior::PatrolTurret);
    assert!(patrol.max_speed > 0.0);
    assert!(!patrol.weapons.is_empty());
    assert!(
        patrol
            .weapons
            .iter()
            .any(|w| w.mount_kind == MountKind::Turret)
    );

    let gunship = registry
        .drone("drone_hostile_gunship")
        .expect("drone_hostile_gunship");
    assert_eq!(gunship.behavior, DroneBehavior::HostileGunship);
    assert!(gunship.max_speed > 0.0);
    assert!(
        gunship
            .weapons
            .iter()
            .any(|w| w.mount_kind == MountKind::Fixed)
    );
    assert!(
        gunship
            .weapons
            .iter()
            .any(|w| w.mount_kind == MountKind::Turret)
    );

    // Reject duplicate drone IDs
    let dup_drones = r#"[
        (
            id: "dup_drone",
            display_name: "Dup A",
            behavior: StationaryTarget,
            hull_hp: 100.0,
            radius: 20.0,
            max_speed: 0.0,
        ),
        (
            id: "dup_drone",
            display_name: "Dup B",
            behavior: StationaryTarget,
            hull_hp: 100.0,
            radius: 20.0,
            max_speed: 0.0,
        ),
    ]"#;
    let err = DataRegistry::from_ron_strs_with_drones(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
        dup_drones,
    )
    .expect_err("duplicate drone id must fail");
    assert!(matches!(
        err,
        DataLoadError::DuplicateId { kind: "drone", .. }
    ));

    // Reject non-positive hull_hp and bad sprite_path
    let bad_hp_drone = r#"[
        (
            id: "bad_drone",
            display_name: "Bad HP",
            behavior: StationaryTarget,
            hull_hp: 0.0,
            radius: 20.0,
            max_speed: 0.0,
        ),
    ]"#;
    let err = DataRegistry::from_ron_strs_with_drones(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
        bad_hp_drone,
    )
    .expect_err("zero hull_hp drone must fail");
    assert!(matches!(err, DataLoadError::InvalidDroneDefinition { .. }));

    let bad_sprite_drone = r#"[
        (
            id: "bad_sprite_drone",
            display_name: "Bad Sprite",
            behavior: StationaryTarget,
            hull_hp: 120.0,
            radius: 20.0,
            max_speed: 0.0,
            sprite_path: Some("assets/data/wrong_dir.png"),
        ),
    ]"#;
    let err = DataRegistry::from_ron_strs_with_drones(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
        bad_sprite_drone,
    )
    .expect_err("drone sprite outside assets/sprites/ must fail");
    assert!(matches!(err, DataLoadError::InvalidAssetPath { .. }));
}

#[test]
fn catalog_validates_drone_weapon_heat_per_shot_and_defaults_legacy_ron() {
    let drone_ron = |heat_field: &str| {
        format!(
            r#"[
        (
            id: "thermal_test_drone",
            display_name: "Thermal Test Drone",
            behavior: PatrolTurret,
            hull_hp: 200.0,
            radius: 24.0,
            max_speed: 60.0,
            weapons: [
                (
                    id: "w_test",
                    mount_kind: Turret,
                    weapon_role: AllPurpose,
                    mount_facing_deg: 0.0,
                    swivel_arc_deg: 360.0,
                    slew_rate_deg_per_sec: 90.0,
                    alignment_tolerance_deg: 8.0,
                    damage_profile: Thermal,
                    range: 500.0,
                    projectile_speed: 500.0,
                    cooldown_secs: 1.0,
                    damage: 10.0,
                    armor_penetration: 0.2,
                    scar_impulse: 0.1,
                    shield_penetration_mult: 0.2,
                    shield_drain_mult: 1.0,
                    {heat_field}
                ),
            ],
        ),
    ]"#
        )
    };

    // Omitted legacy RON defaults heat_per_shot to 0.0.
    let legacy = DataRegistry::from_ron_strs_with_drones(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
        &drone_ron(""),
    )
    .expect("legacy drone weapon omitting heat_per_shot should load");
    assert_eq!(
        legacy.drone("thermal_test_drone").unwrap().weapons[0].heat_per_shot,
        0.0
    );

    // Explicit 0.0 and positive finite values accepted.
    for (field, expected) in [
        ("heat_per_shot: 0.0,", 0.0_f32),
        ("heat_per_shot: 12.5,", 12.5_f32),
    ] {
        let reg = DataRegistry::from_ron_strs_with_drones(
            VALID_MANUFACTURERS_RON,
            VALID_HULLS_RON,
            VALID_SUBMODULES_RON,
            VALID_GASES_RON,
            VALID_SPECIES_RON,
            &drone_ron(field),
        )
        .unwrap_or_else(|e| panic!("expected valid `{field}`, got {e}"));
        assert_eq!(
            reg.drone("thermal_test_drone").unwrap().weapons[0].heat_per_shot,
            expected
        );
    }

    // Reject negative, NaN, and +/-Inf.
    for bad_field in [
        "heat_per_shot: -0.1,",
        "heat_per_shot: NaN,",
        "heat_per_shot: inf,",
        "heat_per_shot: -inf,",
    ] {
        let err = DataRegistry::from_ron_strs_with_drones(
            VALID_MANUFACTURERS_RON,
            VALID_HULLS_RON,
            VALID_SUBMODULES_RON,
            VALID_GASES_RON,
            VALID_SPECIES_RON,
            &drone_ron(bad_field),
        )
        .expect_err(&format!("expected `{bad_field}` to fail validation"));
        assert!(
            matches!(err, DataLoadError::InvalidDroneDefinition { .. }),
            "expected InvalidDroneDefinition for `{bad_field}`, got {err:?}"
        );
    }
}

#[test]
fn catalog_rejects_hardpoint_mount_and_slot_mismatches_and_phase2_automation() {
    let mfgs = r#"[
        (
            id: "helios_dynamics",
            display_name: "Helios Dynamics",
            supported_hull_classes: [Gunship],
            supported_categories: [Reactor, Helm, FireControl, Thruster, Shield, Weapon],
            cross_brand_penalty_exempt: false,
        ),
    ]"#;

    // 1. Phase 2 no-automation guard (`supports_automation: true` rejected).
    let automated_sub = r#"[
        (
            id: "auto_helm",
            display_name: "Auto Helm",
            manufacturer_id: "helios_dynamics",
            category: Helm,
            footprint: (width: 1, height: 1),
            power_draw_mw: 1.0,
            supports_automation: true,
        ),
    ]"#;
    let err = DataRegistry::from_ron_strs(
        mfgs,
        "[]",
        automated_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("supports_automation: true must fail Phase 2 validation");
    assert!(matches!(
        err,
        DataLoadError::InvalidSubmoduleDefinition { .. }
    ));

    // 2. Hardpoint allowed_mounts mismatch: Turret weapon in Fixed-only hardpoint.
    let turret_weapon_sub = r#"[
        (
            id: "test_turret",
            display_name: "Test Turret",
            manufacturer_id: "helios_dynamics",
            category: Weapon,
            footprint: (width: 1, height: 1),
            power_draw_mw: 3.0,
            weapon_spec: Some((
                slot_type: SmallWeapon,
                mount_kind: Turret,
                weapon_role: AllPurpose,
                swivel_arc_deg: 180.0,
                slew_rate_deg_per_sec: 90.0,
                alignment_tolerance_deg: 8.0,
                damage_profile: Kinetic,
                range: 700.0,
                projectile_speed: 600.0,
                cooldown_secs: 0.8,
                damage: 15.0,
                armor_penetration: 0.4,
                scar_impulse: 0.25,
                shield_penetration_mult: 0.2,
                shield_drain_mult: 1.0,
                heat_per_shot: 2.0,
            )),
        ),
    ]"#;
    let fixed_only_hull = r######"[
        (
            id: "test_gunship",
            display_name: "Test Gunship",
            manufacturer_id: "helios_dynamics",
            hull_class: Gunship,
            recommended_crew: (min: 2, optimal: 4, max_life_support_rating: 6),
            base_hull_hp: 500.0,
            mass_tons: 250.0,
            grid_size: (width: 4, height: 3),
            layout: [
                "####",
                "#..H",
                "####",
            ],
            hardpoints: [
                (
                    id: "hp_nose",
                    slot_type: SmallWeapon,
                    grid_pos: (3, 1),
                    mount_facing_deg: 0.0,
                    max_swivel_arc_deg: 10.0,
                    allowed_mounts: Fixed,
                ),
            ],
            factory_loadout: [
                (submodule_id: "test_turret", grid_pos: (2, 1), hardpoint_id: Some("hp_nose")),
            ],
        ),
    ]"######;
    let err = DataRegistry::from_ron_strs(
        mfgs,
        fixed_only_hull,
        turret_weapon_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("Turret weapon in Fixed-only hardpoint must fail");
    assert!(matches!(err, DataLoadError::InvalidHullDefinition { .. }));

    // 3. Slot type mismatch: MediumWeapon installed on SmallWeapon hardpoint.
    let medium_fixed_sub = turret_weapon_sub
        .replace("slot_type: SmallWeapon", "slot_type: MediumWeapon")
        .replace("mount_kind: Turret", "mount_kind: Fixed")
        .replace("swivel_arc_deg: 180.0", "swivel_arc_deg: 10.0");
    let err = DataRegistry::from_ron_strs(
        mfgs,
        fixed_only_hull,
        &medium_fixed_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("MediumWeapon in SmallWeapon hardpoint must fail");
    assert!(matches!(err, DataLoadError::InvalidHullDefinition { .. }));

    // 4. Fixed weapon in Turret-only hardpoint must fail.
    let turret_only_hull = fixed_only_hull
        .replace("allowed_mounts: Fixed", "allowed_mounts: Turret")
        .replace(
            r#"submodule_id: "test_turret""#,
            r#"submodule_id: "test_fixed_s""#,
        );
    let small_fixed_sub = medium_fixed_sub
        .replace("test_turret", "test_fixed_s")
        .replace("slot_type: MediumWeapon", "slot_type: SmallWeapon");
    let err = DataRegistry::from_ron_strs(
        mfgs,
        &turret_only_hull,
        &small_fixed_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("Fixed weapon in Turret-only hardpoint must fail");
    assert!(matches!(err, DataLoadError::InvalidHullDefinition { .. }));

    // 5a. Weapon without hardpoint_id must fail.
    let missing_hp_hull = fixed_only_hull.replace(
        r#"(submodule_id: "test_turret", grid_pos: (2, 1), hardpoint_id: Some("hp_nose")),"#,
        r#"(submodule_id: "test_fixed_s", grid_pos: (2, 1)),"#,
    );
    let err = DataRegistry::from_ron_strs(
        mfgs,
        &missing_hp_hull,
        &small_fixed_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("Weapon factory_loadout without hardpoint_id must fail");
    assert!(matches!(err, DataLoadError::InvalidHullDefinition { .. }));

    // 5b. Weapon referencing an unknown hardpoint_id must fail.
    let unknown_hp_hull = fixed_only_hull.replace(
        r#"(submodule_id: "test_turret", grid_pos: (2, 1), hardpoint_id: Some("hp_nose")),"#,
        r#"(submodule_id: "test_fixed_s", grid_pos: (2, 1), hardpoint_id: Some("hp_missing")),"#,
    );
    let err = DataRegistry::from_ron_strs(
        mfgs,
        &unknown_hp_hull,
        &small_fixed_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("Weapon referencing unknown hardpoint_id must fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidHullDefinition { ref reason, .. }
            if reason.contains("unknown hardpoint")
    ));

    // 5c. Duplicate hardpoint_id linking (two Weapons bound to the same hardpoint_id) must fail.
    let duplicate_hp_hull = fixed_only_hull.replace(
        r#"(submodule_id: "test_turret", grid_pos: (2, 1), hardpoint_id: Some("hp_nose")),"#,
        r#"(submodule_id: "test_fixed_s", grid_pos: (1, 1), hardpoint_id: Some("hp_nose")),
                (submodule_id: "test_fixed_s", grid_pos: (2, 1), hardpoint_id: Some("hp_nose")),"#,
    );
    let err = DataRegistry::from_ron_strs(
        mfgs,
        &duplicate_hp_hull,
        &small_fixed_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("duplicate hardpoint_id linking must fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidHullDefinition { ref reason, .. }
            if reason.contains("linked by multiple submodules")
    ));

    // 5d. Non-Weapon submodule specifying a hardpoint_id must fail.
    let helm_sub = r#"[
        (
            id: "test_helm",
            display_name: "Test Helm",
            manufacturer_id: "helios_dynamics",
            category: Helm,
            footprint: (width: 1, height: 1),
            power_draw_mw: 1.0,
        ),
    ]"#;
    let non_weapon_hp_hull = fixed_only_hull.replace(
        r#"(submodule_id: "test_turret", grid_pos: (2, 1), hardpoint_id: Some("hp_nose")),"#,
        r#"(submodule_id: "test_helm", grid_pos: (2, 1), hardpoint_id: Some("hp_nose")),"#,
    );
    let err = DataRegistry::from_ron_strs(
        mfgs,
        &non_weapon_hp_hull,
        helm_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("non-Weapon submodule specifying hardpoint_id must fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidHullDefinition { ref reason, .. }
            if reason.contains("non-Weapon factory_loadout")
    ));

    // 5e. Weapon linked to a non-weapon hardpoint (MainThruster) must fail.
    let thruster_hp_hull = fixed_only_hull
        .replace("slot_type: SmallWeapon", "slot_type: MainThruster")
        .replace("allowed_mounts: Fixed", "allowed_mounts: Any")
        .replace(
            r#"submodule_id: "test_turret""#,
            r#"submodule_id: "test_fixed_s""#,
        );
    let err = DataRegistry::from_ron_strs(
        mfgs,
        &thruster_hp_hull,
        &small_fixed_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("Weapon linked to MainThruster hardpoint must fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidHullDefinition { ref reason, .. }
            if reason.contains("non-weapon hardpoint")
    ));

    // 6. Negative or > 360 swivel_arc_deg must fail.
    let bad_swivel_sub =
        turret_weapon_sub.replace("swivel_arc_deg: 180.0", "swivel_arc_deg: 400.0");
    let err = DataRegistry::from_ron_strs(
        mfgs,
        "[]",
        &bad_swivel_sub,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect_err("swivel_arc_deg > 360 must fail");
    assert!(matches!(
        err,
        DataLoadError::InvalidSubmoduleDefinition { .. }
    ));

    // 7. LargeWeapon / SpinalWeapon slot sizing compatibility check.
    assert!(HardpointSlotType::LargeWeapon.accepts_weapon_slot(HardpointSlotType::MediumWeapon));
    assert!(!HardpointSlotType::LargeWeapon.accepts_weapon_slot(HardpointSlotType::SpinalWeapon));
    assert!(HardpointSlotType::SpinalWeapon.accepts_weapon_slot(HardpointSlotType::SpinalWeapon));
    assert!(!HardpointSlotType::SpinalWeapon.accepts_weapon_slot(HardpointSlotType::LargeWeapon));
}

#[test]
fn aegis_mule_mk1_and_helios_gladius_mk1_spawn_with_phase2_loadouts_and_ui_renders_cleanly() {
    let registry = DataRegistry::load_default().expect("load starter catalog");
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, UiPlugin));

    let (mule_entity, gladius_entity) = {
        let mut id_gen = PersistentIdGenerator::default();
        let world = app.world_mut();
        let mut queue = bevy::ecs::world::CommandQueue::default();
        let (mule, gladius) = {
            let mut commands = Commands::new(&mut queue, world);
            let mule = spawn_ship(&mut commands, &registry, "aegis_mule_mk1", &mut id_gen)
                .expect("aegis_mule_mk1 spawns");
            let gladius = spawn_ship(&mut commands, &registry, "helios_gladius_mk1", &mut id_gen)
                .expect("helios_gladius_mk1 spawns");
            (mule, gladius)
        };
        queue.apply(world);
        (mule, gladius)
    };

    // Exercise UiPlugin rendering of both hulls (including Helm, FireControl, and Large/Medium/Small hardpoints).
    app.update();

    let mule_pid = *app.world().get::<PersistentId>(mule_entity).unwrap();
    let gladius_pid = *app.world().get::<PersistentId>(gladius_entity).unwrap();

    let mule_hull = app.world().get::<ShipHull>(mule_entity).unwrap();
    assert_eq!(mule_hull.hull_class, HullClass::LightCourier);
    assert!(
        mule_hull
            .hardpoints
            .iter()
            .any(|hp| hp.id == "hp_port_cannon" && hp.allowed_mounts == AllowedMountKind::Fixed)
    );
    assert!(
        mule_hull.hardpoints.iter().any(
            |hp| hp.id == "hp_starboard_cannon" && hp.allowed_mounts == AllowedMountKind::Fixed
        )
    );
    assert!(
        mule_hull
            .hardpoints
            .iter()
            .any(|hp| hp.id == "hp_dorsal_turret"
                && hp.allowed_mounts == AllowedMountKind::Turret
                && (hp.max_swivel_arc_deg - 360.0).abs() < f32::EPSILON)
    );

    let gladius_hull = app.world().get::<ShipHull>(gladius_entity).unwrap();
    assert_eq!(gladius_hull.hull_class, HullClass::Gunship);
    assert!(gladius_hull.mass_tons > mule_hull.mass_tons);

    let mut sub_query = app.world_mut().query::<&Submodule>();
    let all_subs: Vec<&Submodule> = sub_query.iter(app.world()).collect();
    assert!(all_subs.iter().all(|s| !s.supports_automation));

    let mule_subs: Vec<&Submodule> = all_subs
        .iter()
        .copied()
        .filter(|s| s.ship_id == mule_pid)
        .collect();
    assert!(
        mule_subs
            .iter()
            .any(|s| s.category == SubmoduleCategory::Helm)
    );
    assert!(
        mule_subs
            .iter()
            .any(|s| s.category == SubmoduleCategory::FireControl)
    );
    assert!(
        mule_subs
            .iter()
            .any(|s| s.category == SubmoduleCategory::Thruster)
    );
    assert!(
        mule_subs
            .iter()
            .any(|s| s.category == SubmoduleCategory::Shield)
    );
    let mule_weapons: Vec<&Submodule> = mule_subs
        .iter()
        .copied()
        .filter(|s| s.category == SubmoduleCategory::Weapon)
        .collect();
    assert_eq!(mule_weapons.len(), 3);
    assert!(mule_weapons.iter().all(|w| w.hardpoint_id.is_some()));

    let gladius_subs: Vec<&Submodule> = all_subs
        .iter()
        .copied()
        .filter(|s| s.ship_id == gladius_pid)
        .collect();
    assert!(
        gladius_subs
            .iter()
            .any(|s| s.category == SubmoduleCategory::Helm)
    );
    assert!(
        gladius_subs
            .iter()
            .any(|s| s.category == SubmoduleCategory::FireControl)
    );
    let gladius_weapons: Vec<&Submodule> = gladius_subs
        .iter()
        .copied()
        .filter(|s| s.category == SubmoduleCategory::Weapon)
        .collect();
    assert_eq!(gladius_weapons.len(), 4);
    assert!(gladius_weapons.iter().any(|w| {
        registry
            .submodule(&w.def_id)
            .and_then(|d| d.weapon_spec.as_ref())
            .is_some_and(|spec| {
                spec.mount_kind == MountKind::Fixed && spec.damage_profile == DamageProfile::Thermal
            })
    }));
    assert!(gladius_weapons.iter().any(|w| {
        registry
            .submodule(&w.def_id)
            .and_then(|d| d.weapon_spec.as_ref())
            .is_some_and(|spec| spec.weapon_role == WeaponRole::PointDefense)
    }));
    let _ = (
        HardpointSlotType::LargeWeapon,
        HardpointSlotType::SpinalWeapon,
    );
}

#[test]
fn phase2_placeholder_sprites_exist_with_rgba_alpha_and_snake_case_paths() {
    use bevy::asset::RenderAssetUsages;
    use bevy::image::{CompressedImageFormats, ImageSampler, ImageType};

    const EXPECTED_SPRITES: &[&str] = &[
        "assets/sprites/ships/aegis_mule_mk1.png",
        "assets/sprites/ships/helios_gladius_mk1.png",
        "assets/sprites/drones/drone_stationary_target.png",
        "assets/sprites/drones/drone_patrol_turret.png",
        "assets/sprites/drones/drone_hostile_gunship.png",
    ];

    for rel_path in EXPECTED_SPRITES {
        validate_asset_path(rel_path).unwrap_or_else(|e| {
            panic!("sprite path `{rel_path}` must be valid lowercase snake_case: {e}")
        });

        let path = std::path::Path::new(rel_path);
        assert!(
            path.is_file(),
            "expected placeholder sprite `{rel_path}` on disk"
        );

        // Verify exact case-sensitive directory entry matching on Windows/macOS/Linux.
        let parent = path.parent().expect("sprite parent dir");
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .expect("UTF-8 sprite filename");
        let exact_entry_present = std::fs::read_dir(parent)
            .unwrap_or_else(|e| panic!("read_dir `{}`: {e}", parent.display()))
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_str() == Some(file_name));
        assert!(
            exact_entry_present,
            "directory `{}` must contain exact case-sensitive filename `{file_name}`",
            parent.display()
        );

        let bytes =
            std::fs::read(path).unwrap_or_else(|e| panic!("failed to read `{rel_path}`: {e}"));
        assert!(
            bytes.len() >= 33 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n",
            "`{rel_path}` must have a valid 8-byte PNG signature"
        );
        assert_eq!(
            &bytes[12..16],
            b"IHDR",
            "`{rel_path}` must start with an IHDR chunk"
        );
        let ihdr_width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let ihdr_height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        let bit_depth = bytes[24];
        let color_type = bytes[25];
        assert!(
            ihdr_width > 0 && ihdr_height > 0,
            "`{rel_path}` dimensions must be positive"
        );
        assert_eq!(bit_depth, 8, "`{rel_path}` must be 8-bit PNG");
        assert_eq!(
            color_type, 6,
            "`{rel_path}` must use RGBA color type 6 for transparent background"
        );

        let decoded = Image::from_buffer(
            &bytes,
            ImageType::Extension("png"),
            CompressedImageFormats::NONE,
            true,
            ImageSampler::Default,
            RenderAssetUsages::default(),
        )
        .unwrap_or_else(|e| panic!("Bevy Image::from_buffer failed for `{rel_path}`: {e}"));
        assert_eq!(decoded.width(), ihdr_width);
        assert_eq!(decoded.height(), ihdr_height);

        let rgba = decoded
            .data
            .as_ref()
            .unwrap_or_else(|| panic!("decoded `{rel_path}` has no pixel buffer"));
        let expected_len = (ihdr_width as usize) * (ihdr_height as usize) * 4;
        assert_eq!(rgba.len(), expected_len);

        let alpha_at = |x: u32, y: u32| -> u8 {
            let idx = ((y as usize) * (ihdr_width as usize) + (x as usize)) * 4 + 3;
            rgba[idx]
        };
        for (label, x, y) in [
            ("top-left", 0, 0),
            ("top-right", ihdr_width - 1, 0),
            ("bottom-left", 0, ihdr_height - 1),
            ("bottom-right", ihdr_width - 1, ihdr_height - 1),
        ] {
            assert_eq!(
                alpha_at(x, y),
                0,
                "`{rel_path}` {label} corner must be transparent"
            );
        }

        let (pixels, remainder) = rgba.as_chunks::<4>();
        assert!(remainder.is_empty());
        let has_transparent = pixels.iter().any(|px| px[3] == 0);
        let has_opaque = pixels.iter().any(|px| px[3] == 255);
        assert!(
            has_transparent && has_opaque,
            "`{rel_path}` must contain both transparent background and opaque sprite pixels"
        );
    }
}

#[test]
fn flight_control_config_loads_from_default_catalog_and_round_trips() {
    let registry = DataRegistry::load_default().expect("load default DataRegistry");
    let fc = registry.flight_controls();
    assert!(validate_flight_control_config(fc).is_ok());
    assert_eq!(*fc, FlightControlConfig::default());

    let ron_str = ron::to_string(fc).expect("serialize FlightControlConfig to RON");
    let decoded_ron: FlightControlConfig =
        ron::from_str(&ron_str).expect("deserialize FlightControlConfig from RON");
    assert_eq!(decoded_ron, *fc);

    let bytes = bincode::serde::encode_to_vec(fc, bincode::config::standard())
        .expect("serialize FlightControlConfig to bincode");
    let (decoded_bin, _): (FlightControlConfig, usize) =
        bincode::serde::decode_from_slice(&bytes, bincode::config::standard())
            .expect("deserialize FlightControlConfig from bincode");
    assert_eq!(decoded_bin, *fc);
}

#[test]
fn flight_control_config_validation_accepts_healthy_boundaries_and_rejects_invalid_bounds() {
    let boundary = FlightControlConfig {
        drag_distance_to_speed_scale: 0.0,
        drag_deadzone: 0.0,
        handle_length_scale: f32::MIN_POSITIVE,
        min_speed: 0.0,
        max_speed: 0.0,
        ..FlightControlConfig::default()
    };
    assert!(validate_flight_control_config(&boundary).is_ok());

    let invalid_cases = [
        (
            "nan drag_distance_to_speed_scale",
            FlightControlConfig {
                drag_distance_to_speed_scale: f32::NAN,
                ..FlightControlConfig::default()
            },
        ),
        (
            "inf drag_distance_to_speed_scale",
            FlightControlConfig {
                drag_distance_to_speed_scale: f32::INFINITY,
                ..FlightControlConfig::default()
            },
        ),
        (
            "negative drag_distance_to_speed_scale",
            FlightControlConfig {
                drag_distance_to_speed_scale: -0.1,
                ..FlightControlConfig::default()
            },
        ),
        (
            "nan drag_deadzone",
            FlightControlConfig {
                drag_deadzone: f32::NAN,
                ..FlightControlConfig::default()
            },
        ),
        (
            "negative drag_deadzone",
            FlightControlConfig {
                drag_deadzone: -1.0,
                ..FlightControlConfig::default()
            },
        ),
        (
            "zero handle_length_scale",
            FlightControlConfig {
                handle_length_scale: 0.0,
                ..FlightControlConfig::default()
            },
        ),
        (
            "negative handle_length_scale",
            FlightControlConfig {
                handle_length_scale: -1.0,
                ..FlightControlConfig::default()
            },
        ),
        (
            "inf handle_length_scale",
            FlightControlConfig {
                handle_length_scale: f32::INFINITY,
                ..FlightControlConfig::default()
            },
        ),
        (
            "nan handle_length_scale",
            FlightControlConfig {
                handle_length_scale: f32::NAN,
                ..FlightControlConfig::default()
            },
        ),
        (
            "negative min_speed",
            FlightControlConfig {
                min_speed: -5.0,
                ..FlightControlConfig::default()
            },
        ),
        (
            "nan min_speed",
            FlightControlConfig {
                min_speed: f32::NAN,
                ..FlightControlConfig::default()
            },
        ),
        (
            "negative max_speed",
            FlightControlConfig {
                max_speed: -5.0,
                ..FlightControlConfig::default()
            },
        ),
        (
            "inf max_speed",
            FlightControlConfig {
                max_speed: f32::INFINITY,
                ..FlightControlConfig::default()
            },
        ),
        (
            "min_speed greater than max_speed",
            FlightControlConfig {
                min_speed: 200.0,
                max_speed: 100.0,
                ..FlightControlConfig::default()
            },
        ),
    ];

    for (label, cfg) in invalid_cases {
        let err = validate_flight_control_config(&cfg)
            .expect_err(&format!("expected `{label}` to fail validation"));
        assert!(
            matches!(err, DataLoadError::InvalidFlightControlConfig { .. }),
            "expected InvalidFlightControlConfig for `{label}`, got {err:?}"
        );
    }

    let err = DataRegistry::from_ron_strs_with_flight_controls(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
        "[]",
        "(drag_distance_to_speed_scale: 1.0, drag_deadzone: 12.0, handle_length_scale: 0.0, min_speed: 0.0, max_speed: 420.0)",
    )
    .expect_err("zero handle_length_scale must fail catalog load");
    assert!(matches!(
        err,
        DataLoadError::InvalidFlightControlConfig { .. }
    ));

    let err = DataRegistry::from_ron_strs_with_flight_controls(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
        "[]",
        "(not valid ron",
    )
    .expect_err("malformed flight_controls.ron must return ParseError");
    assert!(matches!(err, DataLoadError::ParseError { file, .. } if file == "flight_controls.ron"));
}

#[test]
fn missing_or_miscased_flight_controls_ron_fails_without_panicking() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let temp_dir = std::env::temp_dir().join(format!("horizon_fc_missing_{unique}"));
    std::fs::create_dir_all(&temp_dir).expect("create temp dir");
    std::fs::write(temp_dir.join("manufacturers.ron"), VALID_MANUFACTURERS_RON)
        .expect("write manufacturers.ron");
    std::fs::write(temp_dir.join("hulls.ron"), VALID_HULLS_RON).expect("write hulls.ron");
    std::fs::write(temp_dir.join("submodules.ron"), VALID_SUBMODULES_RON)
        .expect("write submodules.ron");
    std::fs::write(temp_dir.join("gases.ron"), VALID_GASES_RON).expect("write gases.ron");
    std::fs::write(temp_dir.join("species.ron"), VALID_SPECIES_RON).expect("write species.ron");
    std::fs::write(temp_dir.join("drones.ron"), "[]").expect("write drones.ron");

    let err = DataRegistry::load_from_dir_unvalidated_root(&temp_dir)
        .expect_err("missing flight_controls.ron must return IoError");
    assert!(matches!(err, DataLoadError::IoError { .. }));

    std::fs::write(
        temp_dir.join("Flight_Controls.ron"),
        "(drag_distance_to_speed_scale: 1.0, drag_deadzone: 12.0, handle_length_scale: 1.0, min_speed: 0.0, max_speed: 420.0)",
    )
    .expect("write Flight_Controls.ron");
    let err = DataRegistry::load_from_dir_unvalidated_root(&temp_dir)
        .expect_err("miscased Flight_Controls.ron must return IoError");
    let _ = std::fs::remove_dir_all(&temp_dir);
    assert!(matches!(err, DataLoadError::IoError { .. }));
}

#[test]
fn headless_sim_plugin_loads_valid_flight_control_config() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).add_plugins(SimPlugin);
    app.update();

    let registry = app
        .world()
        .get_resource::<DataRegistry>()
        .expect("SimPlugin startup must load DataRegistry");
    assert!(validate_flight_control_config(registry.flight_controls()).is_ok());
    assert!(registry.flight_controls().max_speed >= registry.flight_controls().min_speed);
    assert!(registry.flight_controls().handle_length_scale > 0.0);
}

struct TempDirGuard(std::path::PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn create_temp_root(label: &str) -> TempDirGuard {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("horizon_{label}_{unique}"));
    std::fs::create_dir_all(&dir).expect("create temp root");
    TempDirGuard(dir)
}

fn write_temp_file(root: &std::path::Path, rel_path: &str, contents: &str) {
    let full = root.join(rel_path);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent).expect("create parent dirs");
    }
    std::fs::write(&full, contents).expect("write temp file");
}

#[test]
fn tile_set_paths_and_species_sprite_fields_default_and_round_trip() {
    let empty: TileSetPaths = ron::from_str("()").expect("empty TileSetPaths should deserialize");
    assert_eq!(empty, TileSetPaths::default());
    assert_eq!(empty.populated_paths().count(), 0);

    let partial: TileSetPaths = ron::from_str(
        r#"(
            floor: Some("assets/sprites/tiles/aegis_floor.png"),
            bulkhead_door_closed: Some("assets/sprites/tiles/aegis_door_closed.png"),
        )"#,
    )
    .expect("partial TileSetPaths should deserialize");
    assert_eq!(
        partial.floor.as_deref(),
        Some("assets/sprites/tiles/aegis_floor.png")
    );
    assert!(partial.corridor.is_none());
    assert!(partial.hull_wall.is_none());
    assert!(partial.bulkhead_door_open.is_none());
    assert_eq!(
        partial.bulkhead_door_closed.as_deref(),
        Some("assets/sprites/tiles/aegis_door_closed.png")
    );
    assert!(partial.airlock.is_none());
    assert!(partial.hardpoint.is_none());
    let pairs: Vec<_> = partial.populated_paths().collect();
    assert_eq!(
        pairs,
        vec![
            ("floor", "assets/sprites/tiles/aegis_floor.png"),
            (
                "bulkhead_door_closed",
                "assets/sprites/tiles/aegis_door_closed.png"
            ),
        ]
    );

    let legacy_registry = DataRegistry::from_ron_strs(
        VALID_MANUFACTURERS_RON,
        VALID_HULLS_RON,
        VALID_SUBMODULES_RON,
        VALID_GASES_RON,
        VALID_SPECIES_RON,
    )
    .expect("legacy RON omitting Phase 5 sprite fields should deserialize");
    assert!(
        legacy_registry
            .manufacturer("aegis_vanguard")
            .expect("aegis_vanguard")
            .tile_set
            .is_none()
    );
    assert!(
        legacy_registry
            .hull("test_courier")
            .expect("test_courier")
            .tile_set
            .is_none()
    );
    assert!(
        legacy_registry
            .submodule("aegis_reactor_s1")
            .expect("aegis_reactor_s1")
            .sprite_path
            .is_none()
    );
    let human = legacy_registry.species("human").expect("human");
    assert!(human.sprite_path.is_none());
    assert!(human.portrait_path.is_none());

    let full_tiles = TileSetPaths {
        floor: Some("assets/sprites/tiles/aegis_floor.png".to_string()),
        corridor: Some("assets/sprites/tiles/aegis_corridor.png".to_string()),
        hull_wall: Some("assets/sprites/tiles/aegis_hull_wall.png".to_string()),
        bulkhead_door_open: Some("assets/sprites/tiles/aegis_door_open.png".to_string()),
        bulkhead_door_closed: Some("assets/sprites/tiles/aegis_door_closed.png".to_string()),
        airlock: Some("assets/sprites/tiles/aegis_airlock.png".to_string()),
        hardpoint: Some("assets/sprites/tiles/aegis_hardpoint.png".to_string()),
    };
    let mut mfg = legacy_registry
        .manufacturer("aegis_vanguard")
        .expect("aegis_vanguard")
        .clone();
    mfg.tile_set = Some(full_tiles.clone());
    let mut hull = legacy_registry
        .hull("test_courier")
        .expect("test_courier")
        .clone();
    hull.tile_set = Some(partial.clone());
    let mut sub = legacy_registry
        .submodule("aegis_reactor_s1")
        .expect("aegis_reactor_s1")
        .clone();
    sub.sprite_path = Some("assets/sprites/submodules/aegis_reactor_s1.png".to_string());
    let mut species = human.clone();
    species.sprite_path = Some("assets/sprites/crew/human_token.png".to_string());
    species.portrait_path = Some("assets/sprites/crew/human_portrait.png".to_string());

    fn assert_bincode_round_trip<T>(label: &str, value: &T)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let cfg = bincode::config::standard();
        let encoded = bincode::serde::encode_to_vec(value, cfg)
            .unwrap_or_else(|e| panic!("encode {label}: {e}"));
        assert!(
            !encoded.is_empty(),
            "{label} encoded buffer should not be empty"
        );
        let (decoded, consumed): (T, usize) = bincode::serde::decode_from_slice(&encoded, cfg)
            .unwrap_or_else(|e| panic!("decode {label}: {e}"));
        assert_eq!(decoded, *value, "{label} round-trip mismatch");
        assert_eq!(
            consumed,
            encoded.len(),
            "{label} decode should consume full buffer"
        );
    }

    assert_bincode_round_trip("TileSetPaths", &full_tiles);
    assert_bincode_round_trip("ManufacturerDef", &mfg);
    assert_bincode_round_trip("HullDef", &hull);
    assert_bincode_round_trip("SubmoduleDef", &sub);
    assert_bincode_round_trip("SpeciesDef", &species);
}

#[test]
fn catalog_validates_syntax_for_tile_set_submodule_and_species_sprite_paths() {
    let mfg_with_tiles = VALID_MANUFACTURERS_RON.replacen(
        "cross_brand_penalty_exempt: true,",
        r#"cross_brand_penalty_exempt: true,
        tile_set: Some((
            floor: Some("assets/sprites/tiles/aegis_floor.png"),
            corridor: Some("assets/sprites/tiles/aegis_corridor.png"),
            hull_wall: Some("assets/sprites/tiles/aegis_hull_wall.png"),
            bulkhead_door_open: Some("assets/sprites/tiles/aegis_door_open.png"),
            bulkhead_door_closed: Some("assets/sprites/tiles/aegis_door_closed.png"),
            airlock: Some("assets/sprites/tiles/aegis_airlock.png"),
            hardpoint: Some("assets/sprites/tiles/aegis_hardpoint.png"),
        )),"#,
        1,
    );
    let hull_with_tiles = VALID_HULLS_RON.replacen(
        "sprite_path: Some(\"assets/sprites/test_courier.png\"),",
        r#"sprite_path: Some("assets/sprites/test_courier.png"),
        tile_set: Some((
            floor: Some("assets/sprites/tiles/courier_floor.png"),
            hardpoint: Some("assets/sprites/tiles/courier_hardpoint.png"),
        )),"#,
        1,
    );
    let sub_with_sprite = VALID_SUBMODULES_RON.replacen(
        "power_output_mw: 15.0,",
        r#"power_output_mw: 15.0,
        sprite_path: Some("assets/sprites/submodules/aegis_reactor_s1.png"),"#,
        1,
    );
    let species_with_sprites = VALID_SPECIES_RON.replacen(
        "default_traits: [],",
        r#"default_traits: [],
        sprite_path: Some("assets/sprites/crew/human_token.png"),
        portrait_path: Some("assets/sprites/crew/human_portrait.png"),"#,
        1,
    );

    let registry = DataRegistry::from_ron_strs(
        &mfg_with_tiles,
        &hull_with_tiles,
        &sub_with_sprite,
        VALID_GASES_RON,
        &species_with_sprites,
    )
    .expect("valid lowercase snake_case Phase 5 sprite paths should pass");
    assert_eq!(
        registry
            .manufacturer("aegis_vanguard")
            .unwrap()
            .tile_set
            .as_ref()
            .unwrap()
            .populated_paths()
            .count(),
        7
    );
    assert_eq!(
        registry
            .hull("test_courier")
            .unwrap()
            .tile_set
            .as_ref()
            .unwrap()
            .populated_paths()
            .count(),
        2
    );
    assert_eq!(
        registry
            .submodule("aegis_reactor_s1")
            .unwrap()
            .sprite_path
            .as_deref(),
        Some("assets/sprites/submodules/aegis_reactor_s1.png")
    );
    let human = registry.species("human").unwrap();
    assert_eq!(
        human.sprite_path.as_deref(),
        Some("assets/sprites/crew/human_token.png")
    );
    assert_eq!(
        human.portrait_path.as_deref(),
        Some("assets/sprites/crew/human_portrait.png")
    );

    let invalid_paths = [
        "",
        "assets/sprites/tiles/Aegis_Floor.png",
        "assets\\\\sprites\\\\tiles\\\\aegis_floor.png",
        "assets/data/aegis_floor.png",
        "assets/sprites/tiles/../aegis_floor.png",
        "assets/sprites/tiles//aegis_floor.png",
        "assets/sprites/tiles/aegis-floor.png",
    ];
    for bad in invalid_paths {
        let bad_mfg = mfg_with_tiles.replace("assets/sprites/tiles/aegis_floor.png", bad);
        let err = DataRegistry::from_ron_strs(
            &bad_mfg,
            VALID_HULLS_RON,
            VALID_SUBMODULES_RON,
            VALID_GASES_RON,
            VALID_SPECIES_RON,
        )
        .expect_err(&format!("manufacturer tile_set path `{bad}` must fail"));
        assert!(
            matches!(err, DataLoadError::InvalidAssetPath { .. }),
            "expected InvalidAssetPath for manufacturer tile_set `{bad}`, got {err:?}"
        );

        let bad_hull = hull_with_tiles.replace("assets/sprites/tiles/courier_floor.png", bad);
        let err = DataRegistry::from_ron_strs(
            VALID_MANUFACTURERS_RON,
            &bad_hull,
            VALID_SUBMODULES_RON,
            VALID_GASES_RON,
            VALID_SPECIES_RON,
        )
        .expect_err(&format!("hull tile_set path `{bad}` must fail"));
        assert!(
            matches!(err, DataLoadError::InvalidAssetPath { .. }),
            "expected InvalidAssetPath for hull tile_set `{bad}`, got {err:?}"
        );

        let bad_sub =
            sub_with_sprite.replace("assets/sprites/submodules/aegis_reactor_s1.png", bad);
        let err = DataRegistry::from_ron_strs(
            VALID_MANUFACTURERS_RON,
            VALID_HULLS_RON,
            &bad_sub,
            VALID_GASES_RON,
            VALID_SPECIES_RON,
        )
        .expect_err(&format!("submodule sprite_path `{bad}` must fail"));
        assert!(
            matches!(err, DataLoadError::InvalidAssetPath { .. }),
            "expected InvalidAssetPath for submodule sprite_path `{bad}`, got {err:?}"
        );

        let bad_species = species_with_sprites.replace("assets/sprites/crew/human_token.png", bad);
        let err = DataRegistry::from_ron_strs(
            VALID_MANUFACTURERS_RON,
            VALID_HULLS_RON,
            VALID_SUBMODULES_RON,
            VALID_GASES_RON,
            &bad_species,
        )
        .expect_err(&format!("species sprite_path `{bad}` must fail"));
        assert!(
            matches!(err, DataLoadError::InvalidAssetPath { .. }),
            "expected InvalidAssetPath for species sprite_path `{bad}`, got {err:?}"
        );

        let bad_portrait =
            species_with_sprites.replace("assets/sprites/crew/human_portrait.png", bad);
        let err = DataRegistry::from_ron_strs(
            VALID_MANUFACTURERS_RON,
            VALID_HULLS_RON,
            VALID_SUBMODULES_RON,
            VALID_GASES_RON,
            &bad_portrait,
        )
        .expect_err(&format!("species portrait_path `{bad}` must fail"));
        assert!(
            matches!(err, DataLoadError::InvalidAssetPath { .. }),
            "expected InvalidAssetPath for species portrait_path `{bad}`, got {err:?}"
        );
    }
}

#[test]
fn verify_sprite_paths_under_enforces_exact_on_disk_casing_and_file_existence() {
    let mfg_ron = VALID_MANUFACTURERS_RON.replacen(
        "cross_brand_penalty_exempt: true,",
        r#"cross_brand_penalty_exempt: true,
        tile_set: Some((
            floor: Some("assets/sprites/tiles/aegis_floor.png"),
            corridor: Some("assets/sprites/tiles/aegis_corridor.png"),
            hull_wall: Some("assets/sprites/tiles/aegis_hull_wall.png"),
            bulkhead_door_open: Some("assets/sprites/tiles/aegis_door_open.png"),
            bulkhead_door_closed: Some("assets/sprites/tiles/aegis_door_closed.png"),
            airlock: Some("assets/sprites/tiles/aegis_airlock.png"),
            hardpoint: Some("assets/sprites/tiles/aegis_hardpoint.png"),
        )),"#,
        1,
    );
    let hull_ron = VALID_HULLS_RON.replacen(
        "sprite_path: Some(\"assets/sprites/test_courier.png\"),",
        r#"sprite_path: Some("assets/sprites/ships/test_courier.png"),
        tile_set: Some((
            floor: Some("assets/sprites/tiles/courier_floor.png"),
        )),"#,
        1,
    );
    let sub_ron = VALID_SUBMODULES_RON.replacen(
        "power_output_mw: 15.0,",
        r#"power_output_mw: 15.0,
        sprite_path: Some("assets/sprites/submodules/aegis_reactor_s1.png"),"#,
        1,
    );
    let species_ron = VALID_SPECIES_RON.replacen(
        "default_traits: [],",
        r#"default_traits: [],
        sprite_path: Some("assets/sprites/crew/human_token.png"),
        portrait_path: Some("assets/sprites/crew/human_portrait.png"),"#,
        1,
    );

    let registry =
        DataRegistry::from_ron_strs(&mfg_ron, &hull_ron, &sub_ron, VALID_GASES_RON, &species_ron)
            .expect("registry with sprite paths parses");

    // 1. All files present with exact lowercase casing passes.
    let valid_root = create_temp_root("sprite_valid");
    let expected_files = [
        "assets/sprites/tiles/aegis_floor.png",
        "assets/sprites/tiles/aegis_corridor.png",
        "assets/sprites/tiles/aegis_hull_wall.png",
        "assets/sprites/tiles/aegis_door_open.png",
        "assets/sprites/tiles/aegis_door_closed.png",
        "assets/sprites/tiles/aegis_airlock.png",
        "assets/sprites/tiles/aegis_hardpoint.png",
        "assets/sprites/tiles/courier_floor.png",
        "assets/sprites/ships/test_courier.png",
        "assets/sprites/submodules/aegis_reactor_s1.png",
        "assets/sprites/crew/human_token.png",
        "assets/sprites/crew/human_portrait.png",
    ];
    for rel in expected_files {
        write_temp_file(&valid_root.0, rel, "stub");
    }
    registry
        .verify_sprite_paths_under(&valid_root.0)
        .expect("exact lowercase files on disk must pass");

    // 2. Wrong filename casing fails.
    let bad_file_case_root = create_temp_root("sprite_file_case");
    for rel in expected_files {
        if rel == "assets/sprites/tiles/aegis_floor.png" {
            write_temp_file(
                &bad_file_case_root.0,
                "assets/sprites/tiles/Aegis_Floor.png",
                "stub",
            );
        } else {
            write_temp_file(&bad_file_case_root.0, rel, "stub");
        }
    }
    let err = registry
        .verify_sprite_paths_under(&bad_file_case_root.0)
        .expect_err("wrong filename casing must fail");
    assert!(matches!(err, DataLoadError::IoError { .. }), "got {err:?}");

    // 3. Wrong directory casing fails.
    let bad_dir_case_root = create_temp_root("sprite_dir_case");
    for rel in expected_files {
        let adjusted = rel.replace("assets/sprites/crew/", "assets/sprites/Crew/");
        write_temp_file(&bad_dir_case_root.0, &adjusted, "stub");
    }
    let err = registry
        .verify_sprite_paths_under(&bad_dir_case_root.0)
        .expect_err("wrong directory casing must fail");
    assert!(matches!(err, DataLoadError::IoError { .. }), "got {err:?}");

    // 4. Missing file fails.
    let missing_root = create_temp_root("sprite_missing");
    for rel in expected_files {
        if rel != "assets/sprites/crew/human_portrait.png" {
            write_temp_file(&missing_root.0, rel, "stub");
        }
    }
    let err = registry
        .verify_sprite_paths_under(&missing_root.0)
        .expect_err("missing sprite file must fail");
    assert!(matches!(err, DataLoadError::IoError { .. }), "got {err:?}");

    // 5. Directory where a sprite file is expected fails.
    let dir_instead_of_file_root = create_temp_root("sprite_is_dir");
    for rel in expected_files {
        if rel == "assets/sprites/submodules/aegis_reactor_s1.png" {
            std::fs::create_dir_all(dir_instead_of_file_root.0.join(rel)).expect("mkdir");
        } else {
            write_temp_file(&dir_instead_of_file_root.0, rel, "stub");
        }
    }
    let err = registry
        .verify_sprite_paths_under(&dir_instead_of_file_root.0)
        .expect_err("directory at sprite path must fail");
    assert!(matches!(err, DataLoadError::IoError { .. }), "got {err:?}");

    // 6. Syntax error on a directly mutated registry fails before disk access.
    let mut mutated = registry.clone();
    mutated.species.get_mut("human").unwrap().portrait_path =
        Some("assets/sprites/crew/BadCase.png".to_string());
    let err = mutated
        .verify_sprite_paths_under(&valid_root.0)
        .expect_err("mutated uppercase portrait_path must fail syntax check");
    assert!(
        matches!(err, DataLoadError::InvalidAssetPath { .. }),
        "got {err:?}"
    );
}

#[test]
fn starter_ron_catalog_keeps_phase5_sprite_fields_none() {
    let registry = DataRegistry::load_default().expect("starter assets/data/*.ron should load");
    for mfg in registry.manufacturers.values() {
        assert!(
            mfg.tile_set.is_none(),
            "manufacturer `{}` tile_set must remain None until Phase 5 art lands",
            mfg.id
        );
    }
    for hull in registry.hulls.values() {
        assert!(
            hull.tile_set.is_none(),
            "hull `{}` tile_set must remain None until Phase 5 art lands",
            hull.id
        );
    }
    for sub in registry.submodules.values() {
        assert!(
            sub.sprite_path.is_none(),
            "submodule `{}` sprite_path must remain None until Phase 5 art lands",
            sub.id
        );
    }
    for species in registry.species.values() {
        assert!(
            species.sprite_path.is_none(),
            "species `{}` sprite_path must remain None until Phase 5 art lands",
            species.id
        );
        assert!(
            species.portrait_path.is_none(),
            "species `{}` portrait_path must remain None until Phase 5 art lands",
            species.id
        );
    }
}
