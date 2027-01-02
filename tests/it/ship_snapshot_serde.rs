//! Integrated multi-component ship-snapshot RON & `bincode` round-trip tests.
//!
//! Test-only harness verifying cross-entity `PersistentId` linkage and
//! `PersistentIdGenerator` monotonicity across save/load ahead of Phase 5
//! persistence work. Intentionally lives in `tests/` with no production
//! save-format lock-in.

use project_horizon::components::{
    AllowedMountKind, CrewLocation, CrewMember, CrewOrder, CrewRank, Department, GridPos, GridSize,
    HardpointMount, HardpointSlotType, HullClass, PersistentId, PowerPolicyPreset,
    PowerPriorityOverride, ShipHull, ShipInteriorGrid, ShipPowerPolicy, ShipTile, SkillType,
    Submodule, SubmoduleCategory, ThermalState, TileKind,
};
use project_horizon::resources::{PersistentIdGenerator, SimClock};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Deserialize, Debug, Clone)]
struct ShipSnapshot {
    clock: SimClock,
    id_gen: PersistentIdGenerator,
    ship_id: PersistentId,
    hull: ShipHull,
    #[serde(default)]
    power_policy: ShipPowerPolicy,
    grid: ShipInteriorGrid,
    submodules: Vec<(PersistentId, Submodule)>,
    crew: Vec<(PersistentId, CrewMember, CrewLocation)>,
}

fn build_sample_ship_snapshot() -> ShipSnapshot {
    let mut id_gen = PersistentIdGenerator::default();
    let ship_id = id_gen.allocate();
    let reactor_id = id_gen.allocate();
    let life_support_id = id_gen.allocate();
    let senior_crew_id = id_gen.allocate();
    let junior_crew_id = id_gen.allocate();

    let clock = SimClock {
        paused: true,
        speed_multiplier: 4,
        total_elapsed_seconds: 1234.5,
    };

    let hull = ShipHull {
        hull_id: "aegis_mule_mk1".to_string(),
        display_name: "Aegis Mule Mk.I".to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        hull_class: HullClass::MediumFreighter,
        base_hull_hp: 400.0,
        current_hull_hp: 342.5,
        mass_tons: 185.0,
        hardpoints: vec![HardpointMount {
            id: "port_s1".to_string(),
            slot_type: HardpointSlotType::SmallWeapon,
            grid_pos: GridPos(0, 1),
            mount_facing_deg: 90.0,
            max_swivel_arc_deg: 120.0,
            allowed_mounts: AllowedMountKind::Turret,
        }],
    };

    let width = 3_u16;
    let height = 2_u16;
    let mut tiles = vec![
        ShipTile {
            kind: TileKind::HullWall,
            door_open: false,
            gases: HashMap::new(),
            fire_intensity: 0.0,
            power_connected: false,
            conduit_intact: false,
            breach_severity: 0.0,
            deep_scar_level: 0,
            submodule_id: None,
            integrity: 120.0,
            max_integrity: 120.0,
            armor: 25.0,
            scar_stress: 0.0,
        };
        usize::from(width) * usize::from(height)
    ];

    // (0, 0): HullWall with a deep structural scar and active breach.
    tiles[0].breach_severity = 0.35;
    tiles[0].deep_scar_level = 2;
    tiles[0].integrity = 72.5;

    // (1, 0): Pressurized Floor hosting the reactor with mixed gases and active fire.
    let mut reactor_tile = ShipTile {
        kind: TileKind::Floor,
        door_open: false,
        gases: HashMap::new(),
        fire_intensity: 0.45,
        power_connected: true,
        conduit_intact: true,
        breach_severity: 0.0,
        deep_scar_level: 1,
        submodule_id: Some(reactor_id),
        integrity: 48.0,
        max_integrity: 60.0,
        armor: 0.0,
        scar_stress: 0.45,
    };
    reactor_tile.set_gas_pct("oxygen", 19.5);
    reactor_tile.set_gas_pct("nitrogen", 76.0);
    reactor_tile.set_gas_pct("carbon_dioxide", 4.5);
    tiles[1] = reactor_tile;

    // (2, 0): Open BulkheadDoor linking forward and aft compartments.
    let mut door_tile = ShipTile {
        kind: TileKind::BulkheadDoor,
        door_open: true,
        gases: HashMap::new(),
        fire_intensity: 0.0,
        power_connected: true,
        conduit_intact: true,
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: None,
        integrity: 80.0,
        max_integrity: 80.0,
        armor: 5.0,
        scar_stress: 0.0,
    };
    door_tile.set_gas_pct("oxygen", 20.5);
    door_tile.set_gas_pct("nitrogen", 78.0);
    door_tile.set_gas_pct("carbon_dioxide", 1.5);
    tiles[2] = door_tile;

    // (0, 1): Hardpoint tile with partial breach and severed conduit.
    tiles[3] = ShipTile {
        kind: TileKind::Hardpoint,
        door_open: false,
        gases: HashMap::new(),
        fire_intensity: 0.0,
        power_connected: false,
        conduit_intact: false,
        breach_severity: 0.75,
        deep_scar_level: 3,
        submodule_id: None,
        integrity: 95.0,
        max_integrity: 140.0,
        armor: 30.0,
        scar_stress: 0.0,
    };

    // (1, 1): Corridor tile with lingering smoke/CO2.
    let mut corridor_tile = ShipTile {
        kind: TileKind::Corridor,
        door_open: false,
        gases: HashMap::new(),
        fire_intensity: 0.0,
        power_connected: true,
        conduit_intact: true,
        breach_severity: 0.1,
        deep_scar_level: 0,
        submodule_id: None,
        integrity: 52.0,
        max_integrity: 60.0,
        armor: 0.0,
        scar_stress: 0.0,
    };
    corridor_tile.set_gas_pct("oxygen", 18.0);
    corridor_tile.set_gas_pct("nitrogen", 74.0);
    corridor_tile.set_gas_pct("carbon_dioxide", 8.0);
    tiles[4] = corridor_tile;

    // (2, 1): Floor tile hosting the life support submodule.
    let mut life_support_tile = ShipTile {
        kind: TileKind::Floor,
        door_open: false,
        gases: HashMap::new(),
        fire_intensity: 0.0,
        power_connected: true,
        conduit_intact: true,
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: Some(life_support_id),
        integrity: 60.0,
        max_integrity: 60.0,
        armor: 0.0,
        scar_stress: 0.0,
    };
    life_support_tile.set_gas_pct("oxygen", 21.0);
    life_support_tile.set_gas_pct("nitrogen", 78.5);
    life_support_tile.set_gas_pct("carbon_dioxide", 0.5);
    tiles[5] = life_support_tile;

    let grid = ShipInteriorGrid {
        width,
        height,
        tiles,
    };

    let reactor = Submodule {
        def_id: "aegis_reactor_s2".to_string(),
        display_name: "Aegis Core S2".to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        category: SubmoduleCategory::Reactor,
        ship_id,
        grid_pos: GridPos(1, 0),
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: 30.0,
        power_draw_mw: 0.0,
        gas_generation: HashMap::from([("carbon_dioxide".to_string(), 0.25)]),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: None,
        active: true,
        power_shed: false,
        health: 88.5,
        thermal: ThermalState {
            heat: 62.5,
            max_heat: 100.0,
            overheated: false,
        },
    };

    let life_support = Submodule {
        def_id: "kestrel_scrubber_mk1".to_string(),
        display_name: "Kestrel O2 Scrubber".to_string(),
        manufacturer_id: "kestrel_biotech".to_string(),
        category: SubmoduleCategory::LifeSupport,
        ship_id,
        grid_pos: GridPos(2, 1),
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: 0.0,
        power_draw_mw: 6.5,
        gas_generation: HashMap::from([("oxygen".to_string(), 1.5)]),
        gas_scrubbing: HashMap::from([("carbon_dioxide".to_string(), 2.0)]),
        supports_automation: true,
        hardpoint_id: None,
        active: true,
        power_shed: true,
        health: 95.0,
        thermal: ThermalState {
            heat: 18.0,
            max_heat: 90.0,
            overheated: false,
        },
    };

    let senior_engineer = CrewMember {
        name: "Maya Vance".to_string(),
        species_id: "human".to_string(),
        department: Department::Engineering,
        rank: CrewRank::SeniorOfficer,
        mentor_id: None,
        skills: HashMap::from([(SkillType::Engineering, 4.5), (SkillType::Piloting, 1.5)]),
        traits: vec!["cool_under_pressure".to_string()],
        health: 94.0,
        max_health: 100.0,
        morale: 82.0,
        fatigue: 15.5,
        current_order: CrewOrder::ManStation(reactor_id),
    };
    let senior_loc = CrewLocation {
        ship_id,
        tile: GridPos(1, 0),
        move_progress: 0.0,
        path: Vec::new(),
        work_progress: 0.4,
    };

    let junior_engineer = CrewMember {
        name: "Tariq Solis".to_string(),
        species_id: "human".to_string(),
        department: Department::Engineering,
        rank: CrewRank::Junior,
        mentor_id: Some(senior_crew_id),
        skills: HashMap::from([(SkillType::Engineering, 1.25), (SkillType::Medicine, 0.75)]),
        traits: vec!["fast_learner".to_string()],
        health: 78.0,
        max_health: 100.0,
        morale: 74.0,
        fatigue: 32.0,
        current_order: CrewOrder::RepairTile { x: 0, y: 1 },
    };
    let junior_loc = CrewLocation {
        ship_id,
        tile: GridPos(1, 1),
        move_progress: 0.625,
        path: vec![GridPos(0, 1)],
        work_progress: 0.0,
    };

    let mut power_policy = ShipPowerPolicy::from_preset(PowerPolicyPreset::Combat);
    power_policy.set_override(life_support_id, Some(PowerPriorityOverride::Critical));

    ShipSnapshot {
        clock,
        id_gen,
        ship_id,
        hull,
        power_policy,
        grid,
        submodules: vec![(reactor_id, reactor), (life_support_id, life_support)],
        crew: vec![
            (senior_crew_id, senior_engineer, senior_loc),
            (junior_crew_id, junior_engineer, junior_loc),
        ],
    }
}

fn assert_tile_eq(actual: &ShipTile, expected: &ShipTile, coord: GridPos) {
    assert_eq!(actual.kind, expected.kind, "tile {coord:?} kind");
    assert_eq!(
        actual.door_open, expected.door_open,
        "tile {coord:?} door_open"
    );
    assert_eq!(actual.gases, expected.gases, "tile {coord:?} gases");
    assert_eq!(
        actual.fire_intensity, expected.fire_intensity,
        "tile {coord:?} fire_intensity"
    );
    assert_eq!(
        actual.power_connected, expected.power_connected,
        "tile {coord:?} power_connected"
    );
    assert_eq!(
        actual.conduit_intact, expected.conduit_intact,
        "tile {coord:?} conduit_intact"
    );
    assert_eq!(
        actual.breach_severity, expected.breach_severity,
        "tile {coord:?} breach_severity"
    );
    assert_eq!(
        actual.deep_scar_level, expected.deep_scar_level,
        "tile {coord:?} deep_scar_level"
    );
    assert_eq!(
        actual.submodule_id, expected.submodule_id,
        "tile {coord:?} submodule_id"
    );
    assert_eq!(
        actual.integrity, expected.integrity,
        "tile {coord:?} integrity"
    );
    assert_eq!(
        actual.max_integrity, expected.max_integrity,
        "tile {coord:?} max_integrity"
    );
    assert_eq!(actual.armor, expected.armor, "tile {coord:?} armor");
    assert_eq!(
        actual.scar_stress, expected.scar_stress,
        "tile {coord:?} scar_stress"
    );
}

fn assert_snapshot_eq(actual: &ShipSnapshot, expected: &ShipSnapshot) {
    assert_eq!(actual.clock.paused, expected.clock.paused);
    assert_eq!(
        actual.clock.speed_multiplier,
        expected.clock.speed_multiplier
    );
    assert_eq!(
        actual.clock.total_elapsed_seconds,
        expected.clock.total_elapsed_seconds
    );

    assert_eq!(actual.id_gen.next_id, expected.id_gen.next_id);
    assert_eq!(actual.ship_id, expected.ship_id);

    assert_eq!(actual.hull.hull_id, expected.hull.hull_id);
    assert_eq!(actual.hull.display_name, expected.hull.display_name);
    assert_eq!(actual.hull.manufacturer_id, expected.hull.manufacturer_id);
    assert_eq!(actual.hull.hull_class, expected.hull.hull_class);
    assert_eq!(actual.hull.base_hull_hp, expected.hull.base_hull_hp);
    assert_eq!(actual.hull.current_hull_hp, expected.hull.current_hull_hp);
    assert_eq!(actual.hull.mass_tons, expected.hull.mass_tons);
    assert_eq!(actual.hull.hardpoints, expected.hull.hardpoints);
    assert_eq!(actual.power_policy, expected.power_policy);

    assert_eq!(actual.grid.width, expected.grid.width);
    assert_eq!(actual.grid.height, expected.grid.height);
    assert_eq!(actual.grid.tiles.len(), expected.grid.tiles.len());
    for y in 0..expected.grid.height {
        for x in 0..expected.grid.width {
            let actual_tile = actual.grid.get(x, y).expect("actual tile in bounds");
            let expected_tile = expected.grid.get(x, y).expect("expected tile in bounds");
            assert_tile_eq(actual_tile, expected_tile, GridPos(x, y));
        }
    }

    assert_eq!(actual.submodules.len(), expected.submodules.len());
    for ((act_id, act_sub), (exp_id, exp_sub)) in
        actual.submodules.iter().zip(expected.submodules.iter())
    {
        assert_eq!(act_id, exp_id);
        assert_eq!(act_sub.def_id, exp_sub.def_id);
        assert_eq!(act_sub.display_name, exp_sub.display_name);
        assert_eq!(act_sub.manufacturer_id, exp_sub.manufacturer_id);
        assert_eq!(act_sub.category, exp_sub.category);
        assert_eq!(act_sub.ship_id, exp_sub.ship_id);
        assert_eq!(act_sub.grid_pos, exp_sub.grid_pos);
        assert_eq!(act_sub.footprint, exp_sub.footprint);
        assert_eq!(act_sub.power_output_mw, exp_sub.power_output_mw);
        assert_eq!(act_sub.power_draw_mw, exp_sub.power_draw_mw);
        assert_eq!(act_sub.gas_generation, exp_sub.gas_generation);
        assert_eq!(act_sub.gas_scrubbing, exp_sub.gas_scrubbing);
        assert_eq!(act_sub.supports_automation, exp_sub.supports_automation);
        assert_eq!(act_sub.hardpoint_id, exp_sub.hardpoint_id);
        assert_eq!(act_sub.active, exp_sub.active);
        assert_eq!(act_sub.power_shed, exp_sub.power_shed);
        assert_eq!(act_sub.health, exp_sub.health);
        assert_eq!(act_sub.thermal, exp_sub.thermal);
    }

    assert_eq!(actual.crew.len(), expected.crew.len());
    for ((act_id, act_member, act_loc), (exp_id, exp_member, exp_loc)) in
        actual.crew.iter().zip(expected.crew.iter())
    {
        assert_eq!(act_id, exp_id);
        assert_eq!(act_member.name, exp_member.name);
        assert_eq!(act_member.species_id, exp_member.species_id);
        assert_eq!(act_member.department, exp_member.department);
        assert_eq!(act_member.rank, exp_member.rank);
        assert_eq!(act_member.mentor_id, exp_member.mentor_id);
        assert_eq!(act_member.skills, exp_member.skills);
        assert_eq!(act_member.traits, exp_member.traits);
        assert_eq!(act_member.health, exp_member.health);
        assert_eq!(act_member.max_health, exp_member.max_health);
        assert_eq!(act_member.morale, exp_member.morale);
        assert_eq!(act_member.fatigue, exp_member.fatigue);
        assert_eq!(act_member.current_order, exp_member.current_order);
        assert_eq!(act_loc, exp_loc);
    }
}

fn assert_persistent_id_links_and_monotonic_gen(snapshot: &mut ShipSnapshot) {
    let mut existing_ids: HashSet<PersistentId> = HashSet::new();
    assert!(existing_ids.insert(snapshot.ship_id));

    let submodule_ids: HashSet<PersistentId> = snapshot
        .submodules
        .iter()
        .map(|(id, sub)| {
            assert!(existing_ids.insert(*id), "duplicate submodule id {id:?}");
            assert_eq!(
                sub.ship_id, snapshot.ship_id,
                "submodule {id:?} must reference ship"
            );
            let tile = snapshot
                .grid
                .get(sub.grid_pos.x(), sub.grid_pos.y())
                .expect("submodule grid_pos must stay within grid bounds");
            assert_eq!(
                tile.submodule_id,
                Some(*id),
                "tile at {:?} must back-reference submodule {id:?}",
                sub.grid_pos
            );
            *id
        })
        .collect();

    for y in 0..snapshot.grid.height {
        for x in 0..snapshot.grid.width {
            if let Some(sub_id) = snapshot.grid.get(x, y).and_then(|t| t.submodule_id) {
                assert!(
                    submodule_ids.contains(&sub_id),
                    "tile ({x}, {y}) references missing submodule {sub_id:?}"
                );
            }
        }
    }

    let crew_ids: HashSet<PersistentId> = snapshot
        .crew
        .iter()
        .map(|(id, _, _)| {
            assert!(existing_ids.insert(*id), "duplicate crew id {id:?}");
            *id
        })
        .collect();

    let mut verified_mentor_link = false;
    let mut verified_man_station_link = false;
    for (id, member, loc) in &snapshot.crew {
        assert_eq!(
            loc.ship_id, snapshot.ship_id,
            "crew {id:?} location must reference ship"
        );
        assert!(
            snapshot.grid.get(loc.tile.x(), loc.tile.y()).is_some(),
            "crew {id:?} tile {:?} must be in bounds",
            loc.tile
        );

        if let Some(mentor_id) = member.mentor_id {
            assert!(
                crew_ids.contains(&mentor_id),
                "crew {id:?} mentor_id {mentor_id:?} must resolve to a crew entry"
            );
            assert_ne!(mentor_id, *id, "crew {id:?} must not mentor themselves");
            verified_mentor_link = true;
        }

        match member.current_order {
            CrewOrder::ManStation(sub_id) => {
                assert!(
                    submodule_ids.contains(&sub_id),
                    "crew {id:?} ManStation({sub_id:?}) must resolve to a submodule"
                );
                verified_man_station_link = true;
            }
            CrewOrder::TreatPatient(patient_id) => {
                assert!(
                    crew_ids.contains(&patient_id),
                    "crew {id:?} TreatPatient({patient_id:?}) must resolve to a crew member"
                );
            }
            CrewOrder::FollowDepartmentStance
            | CrewOrder::MoveToTile { .. }
            | CrewOrder::RepairTile { .. }
            | CrewOrder::FightFire { .. } => {}
        }
    }
    assert!(
        verified_mentor_link,
        "snapshot should exercise a mentor_id cross-reference"
    );
    assert!(
        verified_man_station_link,
        "snapshot should exercise a ManStation submodule_id cross-reference"
    );

    let max_existing = existing_ids.iter().map(|id| id.0).max().unwrap_or(0);
    assert!(
        snapshot.id_gen.next_id > max_existing,
        "restored PersistentIdGenerator next_id ({}) must exceed max existing ID ({max_existing})",
        snapshot.id_gen.next_id
    );

    let first_new = snapshot.id_gen.allocate();
    let second_new = snapshot.id_gen.allocate();
    assert!(!existing_ids.contains(&first_new));
    assert!(!existing_ids.contains(&second_new));
    assert_eq!(second_new.0, first_new.0 + 1);
}

#[test]
fn ship_snapshot_ron_round_trip_preserves_state_and_persistent_id_links() {
    let original = build_sample_ship_snapshot();

    let encoded = ron::to_string(&original).expect("serialize ShipSnapshot to RON");
    let mut restored: ShipSnapshot =
        ron::from_str(&encoded).expect("deserialize ShipSnapshot from RON");

    assert_snapshot_eq(&restored, &original);
    assert_persistent_id_links_and_monotonic_gen(&mut restored);
}

#[test]
fn ship_snapshot_bincode_round_trip_preserves_state_and_persistent_id_links() {
    let original = build_sample_ship_snapshot();
    let cfg = bincode::config::standard();

    let encoded =
        bincode::serde::encode_to_vec(&original, cfg).expect("serialize ShipSnapshot to bincode");
    let (mut restored, bytes_read): (ShipSnapshot, usize) =
        bincode::serde::decode_from_slice(&encoded, cfg)
            .expect("deserialize ShipSnapshot from bincode");

    assert_eq!(
        bytes_read,
        encoded.len(),
        "bincode decode should consume the entire snapshot buffer"
    );
    assert_snapshot_eq(&restored, &original);
    assert_persistent_id_links_and_monotonic_gen(&mut restored);
}

#[test]
fn legacy_ship_tile_ron_omitting_integrity_and_armor_defaults_cleanly() {
    let legacy_ron = r#"(
        kind: HullWall,
        door_open: false,
        gases: {},
        fire_intensity: 0.0,
        power_connected: false,
        conduit_intact: false,
        breach_severity: 0.0,
        deep_scar_level: 1,
        submodule_id: None,
    )"#;

    let decoded: ShipTile =
        ron::from_str(legacy_ron).expect("deserialize legacy ShipTile without integrity/armor");
    assert_eq!(decoded.kind, TileKind::HullWall);
    assert_eq!(decoded.deep_scar_level, 1);
    assert_eq!(decoded.integrity, 100.0);
    assert_eq!(decoded.max_integrity, 100.0);
    assert_eq!(decoded.armor, 0.0);
}

#[test]
fn legacy_ship_power_policy_and_submodule_power_shed_ron_default_cleanly() {
    let empty_policy: ShipPowerPolicy =
        ron::from_str("()").expect("deserialize empty ShipPowerPolicy RON");
    assert_eq!(empty_policy, ShipPowerPolicy::default());

    let preset_only: ShipPowerPolicy =
        ron::from_str("(preset: Combat,)").expect("deserialize preset-only ShipPowerPolicy RON");
    assert_eq!(preset_only.preset, PowerPolicyPreset::Combat);
    assert_eq!(
        preset_only.category_order,
        ShipPowerPolicy::default().category_order
    );
    assert!(preset_only.submodule_overrides.is_empty());

    let legacy_sub_ron = r#"(
        def_id: "aegis_lifesupport_s1",
        display_name: "Legacy Scrubber",
        manufacturer_id: "aegis_vanguard",
        category: LifeSupport,
        ship_id: (1),
        grid_pos: (4, 1),
        footprint: (width: 1, height: 1),
        power_output_mw: 0.0,
        power_draw_mw: 3.5,
        active: true,
    )"#;
    let decoded_sub: Submodule =
        ron::from_str(legacy_sub_ron).expect("deserialize legacy Submodule without power_shed");
    assert!(!decoded_sub.power_shed);
    assert!(decoded_sub.active);
}
