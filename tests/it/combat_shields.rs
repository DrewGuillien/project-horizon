use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    CombatTargetState, CrewMember, CrewOrder, DamageProfile, Department, DroneBehavior, FacingMode,
    GridPos, GridSize, PersistentId, Projectile, ShieldArc, ShieldArcKind, ShieldArcs, ShipHull,
    ShipInteriorGrid, ShipTile, SkillType, SpaceTransform, Submodule, SubmoduleCategory,
    TargetDrone, ThermalState, TileKind, WeaponFiringMode, WeaponHardpointState, WeaponRole,
    WeaponStatusFlags,
};
use project_horizon::resources::{
    DataRegistry, FactoryLoadoutEntry, GasDef, PersistentIdGenerator, SimClock,
};
use project_horizon::systems::{
    AssignCrewOrder, AtmosphereFireConfig, BezierWaypoint, SelectCombatTarget, SetBezierFlightPlan,
    SetSimClock, SetWeaponFiringMode, SimPlugin, apply_shield_and_hull_damage,
    effective_weapon_swivel_arc_deg, gunnery_reload_multiplier, gunnery_slew_multiplier,
    recompute_ship_power, slew_turret_angle_deg, spawn_drone, spawn_ship, spawn_ship_at_pose,
    step_shield_arcs, step_submodule_thermal, submodule_thermal_multipliers,
};
#[cfg(feature = "dev-tools")]
use project_horizon::systems::{
    DevClearDronesCommand, DevSpawnDroneCommand, DevSwitchShipHullCommand,
};
#[cfg(feature = "dev-tools")]
use project_horizon::ui::UiPlugin;
use std::collections::HashMap;
use std::f32::consts::PI;
use std::time::Duration;

const FIXED_STEP_SECS: f64 = 1.0 / 64.0;

fn setup_sim_app(paused: bool, speed_multiplier: u8) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        FIXED_STEP_SECS,
    )));
    app.insert_resource(SimClock {
        paused,
        speed_multiplier,
        total_elapsed_seconds: 0.0,
    });
    app.update();
    app
}

fn starter_ship(app: &mut App) -> (Entity, PersistentId) {
    let mut q = app
        .world_mut()
        .query_filtered::<(Entity, &PersistentId), With<ShipHull>>();
    let (e, pid) = q.single(app.world()).expect("single starter ship");
    (e, *pid)
}

fn ship_weapons(app: &mut App, ship_pid: PersistentId) -> Vec<(Entity, PersistentId, Submodule)> {
    let mut q = app
        .world_mut()
        .query::<(Entity, &PersistentId, &Submodule)>();
    let mut out: Vec<_> = q
        .iter(app.world())
        .filter(|(_, _, s)| s.ship_id == ship_pid && s.category == SubmoduleCategory::Weapon)
        .map(|(e, pid, s)| (e, *pid, s.clone()))
        .collect();
    out.sort_by_key(|(_, pid, _)| pid.0);
    out
}

fn find_crew_by_dept(app: &mut App, dept: Department) -> (Entity, PersistentId) {
    let mut q = app
        .world_mut()
        .query::<(Entity, &PersistentId, &CrewMember)>();
    q.iter(app.world())
        .find(|(_, _, m)| m.department == dept)
        .map(|(e, pid, _)| (e, *pid))
        .expect("crew in department")
}

fn spawn_test_drone(
    app: &mut App,
    drone_id: &str,
    position: [f64; 2],
    rotation: f32,
) -> (Entity, PersistentId) {
    let registry = app.world().resource::<DataRegistry>().clone();
    let mut id_gen = app.world().resource::<PersistentIdGenerator>().clone();
    let entity = {
        let mut cmds = app.world_mut().commands();
        spawn_drone(
            &mut cmds,
            &registry,
            drone_id,
            position,
            rotation,
            &mut id_gen,
        )
        .expect("spawn test drone")
    };
    app.world_mut().insert_resource(id_gen);
    app.world_mut().flush();
    let pid = *app.world().get::<PersistentId>(entity).expect("drone pid");
    (entity, pid)
}

#[test]
fn combat_components_ron_bincode_round_trip_and_legacy_defaults() {
    let shields = ShieldArcs {
        fore: ShieldArc {
            current: 90.0,
            max: 120.0,
            recharge_delay_remaining: 1.5,
        },
        aft: ShieldArc {
            current: 120.0,
            max: 120.0,
            recharge_delay_remaining: 0.0,
        },
        port: ShieldArc {
            current: 45.0,
            max: 120.0,
            recharge_delay_remaining: 2.0,
        },
        starboard: ShieldArc {
            current: 110.0,
            max: 120.0,
            recharge_delay_remaining: 0.25,
        },
        recharge_per_sec: 8.5,
        recharge_delay_secs: 3.0,
    };
    let target_state = CombatTargetState {
        selected_target: Some(PersistentId(77)),
    };
    let weapon_state = WeaponHardpointState {
        hardpoint_id: "hp_dorsal_turret".to_string(),
        submodule_id: PersistentId(15),
        current_turret_angle_deg: 135.5,
        cooldown_remaining: 0.42,
        firing_mode: WeaponFiringMode::FocusTarget,
        status_flags: WeaponStatusFlags::SLEWING | WeaponStatusFlags::OVERHEATED,
        shots_fired: 19,
    };
    let proj = Projectile {
        owner_id: PersistentId(1),
        source_weapon_id: PersistentId(15),
        target_id: Some(PersistentId(77)),
        damage_profile: DamageProfile::Thermal,
        weapon_role: WeaponRole::AntiLargeCraft,
        x: 250.5,
        y: -140.25,
        vx: 700.0,
        vy: -120.0,
        damage: 58.0,
        armor_penetration: 0.8,
        scar_impulse: 0.75,
        shield_penetration_mult: 0.1,
        shield_drain_mult: 1.65,
        heat_impulse: 26.1,
        remaining_range: 840.0,
        is_guided_ordnance: true,
        ordnance_hp: 12.0,
    };
    let drone = TargetDrone {
        drone_def_id: "drone_hostile_gunship".to_string(),
        display_name: "Corsair Raider".to_string(),
        behavior: DroneBehavior::HostileGunship,
        hull_hp: 410.0,
        max_hull_hp: 520.0,
        radius: 36.0,
        max_speed: 145.0,
        turn_rate_deg_per_sec: 85.0,
        patrol_anchor: [100.0, -50.0],
        patrol_phase_rad: 1.2,
        thermal_heat: 18.5,
        thermal_overheated: true,
        weapon_states: vec![weapon_state.clone()],
    };
    let thermal = ThermalState {
        heat: 62.5,
        max_heat: 100.0,
        overheated: false,
    };

    assert_eq!(
        ron::from_str::<ShieldArcs>(&ron::to_string(&shields).unwrap()).unwrap(),
        shields
    );
    assert_eq!(
        ron::from_str::<CombatTargetState>(&ron::to_string(&target_state).unwrap()).unwrap(),
        target_state
    );
    assert_eq!(
        ron::from_str::<WeaponHardpointState>(&ron::to_string(&weapon_state).unwrap()).unwrap(),
        weapon_state
    );
    assert_eq!(
        ron::from_str::<Projectile>(&ron::to_string(&proj).unwrap()).unwrap(),
        proj
    );
    assert_eq!(
        ron::from_str::<TargetDrone>(&ron::to_string(&drone).unwrap()).unwrap(),
        drone
    );
    assert_eq!(
        ron::from_str::<ThermalState>(&ron::to_string(&thermal).unwrap()).unwrap(),
        thermal
    );

    let bin_cfg = bincode::config::standard();
    let (shields_dec, _): (ShieldArcs, usize) = bincode::serde::decode_from_slice(
        &bincode::serde::encode_to_vec(&shields, bin_cfg).unwrap(),
        bin_cfg,
    )
    .unwrap();
    assert_eq!(shields_dec, shields);

    let (ws_dec, _): (WeaponHardpointState, usize) = bincode::serde::decode_from_slice(
        &bincode::serde::encode_to_vec(&weapon_state, bin_cfg).unwrap(),
        bin_cfg,
    )
    .unwrap();
    assert_eq!(ws_dec, weapon_state);

    let (proj_dec, _): (Projectile, usize) = bincode::serde::decode_from_slice(
        &bincode::serde::encode_to_vec(&proj, bin_cfg).unwrap(),
        bin_cfg,
    )
    .unwrap();
    assert_eq!(proj_dec, proj);

    let (drone_dec, _): (TargetDrone, usize) = bincode::serde::decode_from_slice(
        &bincode::serde::encode_to_vec(&drone, bin_cfg).unwrap(),
        bin_cfg,
    )
    .unwrap();
    assert_eq!(drone_dec, drone);

    // Legacy Submodule RON without `thermal` uses #[serde(default)] cleanly.
    let legacy_sub_ron = r#"(
        def_id: "aegis_reactor_s2",
        display_name: "Legacy Reactor",
        manufacturer_id: "aegis_vanguard",
        category: Reactor,
        ship_id: (1),
        grid_pos: (2, 2),
        footprint: (width: 1, height: 1),
        power_output_mw: 30.0,
        power_draw_mw: 0.0,
        active: true,
    )"#;
    let decoded_sub: Submodule = ron::from_str(legacy_sub_ron).expect("legacy Submodule RON");
    assert_eq!(decoded_sub.thermal, ThermalState::default());
    assert_eq!(decoded_sub.thermal.max_heat, 100.0);
    assert!(!decoded_sub.thermal.overheated);

    // Legacy TargetDrone RON without `thermal_overheated` uses #[serde(default)] cleanly.
    let legacy_drone_ron = r#"(
        drone_def_id: "drone_patrol_turret",
        display_name: "Legacy Drone",
        behavior: PatrolTurret,
        hull_hp: 200.0,
        max_hull_hp: 320.0,
        radius: 28.0,
        max_speed: 95.0,
        turn_rate_deg_per_sec: 65.0,
        patrol_anchor: (10.0, 20.0),
        patrol_phase_rad: 0.5,
        thermal_heat: 42.0,
        weapon_states: [],
    )"#;
    let decoded_drone: TargetDrone =
        ron::from_str(legacy_drone_ron).expect("legacy TargetDrone RON");
    assert_eq!(decoded_drone.thermal_heat, 42.0);
    assert!(!decoded_drone.thermal_overheated);
}

#[test]
fn shield_arcs_resolve_impact_directions_and_regenerate_from_powered_shields() {
    assert_eq!(ShieldArcs::resolve_impact_arc(0.0), ShieldArcKind::Fore);
    assert_eq!(
        ShieldArcs::resolve_impact_arc(PI * 0.5),
        ShieldArcKind::Port
    );
    assert_eq!(
        ShieldArcs::resolve_impact_arc(-PI * 0.5),
        ShieldArcKind::Starboard
    );
    assert_eq!(ShieldArcs::resolve_impact_arc(PI), ShieldArcKind::Aft);
    assert_eq!(ShieldArcs::resolve_impact_arc(-PI), ShieldArcKind::Aft);

    // Direct shield drain & bleed-through isolation per arc.
    let mut shields = ShieldArcs::uniform(100.0, 10.0, 2.0);
    let mut hull_hp = 400.0;
    let (arc, hull_dmg) =
        apply_shield_and_hull_damage(&mut shields, &mut hull_hp, PI * 0.5, 40.0, 0.25, 1.0);
    assert_eq!(arc, ShieldArcKind::Port);
    assert!((hull_dmg - 10.0).abs() < 1e-4);
    assert!((shields.port.current - 70.0).abs() < 1e-4);
    assert_eq!(shields.fore.current, 100.0);
    assert_eq!(shields.aft.current, 100.0);
    assert_eq!(shields.starboard.current, 100.0);
    assert_eq!(shields.port.recharge_delay_remaining, 2.0);

    // Recharge delay blocks regen until elapsed, then regenerates Port arc.
    step_shield_arcs(&mut shields, 1.5);
    assert!((shields.port.current - 70.0).abs() < 1e-4);
    step_shield_arcs(&mut shields, 1.5); // 0.5s remaining delay + 1.0s regen -> +10.0 shield
    assert!((shields.port.current - 80.0).abs() < 1e-4);

    // Live ship integration: powered Shield regenerates, unpowered Shield stops & drops max to 0.
    let mut app = setup_sim_app(false, 1);
    let (ship_ent, ship_pid) = starter_ship(&mut app);

    {
        let mut s = app.world_mut().get_mut::<ShieldArcs>(ship_ent).unwrap();
        assert_eq!(s.fore.max, 120.0);
        s.fore.current = 60.0;
        s.fore.recharge_delay_remaining = 0.0;
    }
    for _ in 0..32 {
        app.update();
    }
    let recharged = app
        .world()
        .get::<ShieldArcs>(ship_ent)
        .unwrap()
        .fore
        .current;
    assert!(
        recharged > 63.0,
        "powered Shield should recharge fore arc, got {recharged}"
    );

    // Sever conduit under Shield submodule -> capacity drops to 0 and recharge halts.
    let shield_sub = {
        let mut q = app.world_mut().query::<&Submodule>();
        q.iter(app.world())
            .find(|s| s.ship_id == ship_pid && s.category == SubmoduleCategory::Shield)
            .unwrap()
            .clone()
    };
    app.world_mut()
        .get_mut::<ShipInteriorGrid>(ship_ent)
        .unwrap()
        .get_mut(shield_sub.grid_pos.x(), shield_sub.grid_pos.y())
        .unwrap()
        .conduit_intact = false;
    app.update();
    let offline_shields = app.world().get::<ShieldArcs>(ship_ent).unwrap();
    assert_eq!(offline_shields.fore.max, 0.0);
    assert_eq!(offline_shields.fore.current, 0.0);

    // Helios Gladius receives +15% shield recharge synergy (12.0 * 1.15 = 13.8/s).
    let registry = app.world().resource::<DataRegistry>().clone();
    let mut id_gen = app.world().resource::<PersistentIdGenerator>().clone();
    let gladius = {
        let mut cmds = app.world_mut().commands();
        spawn_ship(&mut cmds, &registry, "helios_gladius_mk1", &mut id_gen).unwrap()
    };
    app.world_mut().insert_resource(id_gen);
    app.world_mut().flush();
    app.update();
    let gladius_shields = app.world().get::<ShieldArcs>(gladius).unwrap();
    assert!(
        (gladius_shields.recharge_per_sec - 12.0 * 1.15).abs() < 1e-2,
        "expected Helios +15% shield recharge (13.8), got {}",
        gladius_shields.recharge_per_sec
    );
}

#[test]
fn fixed_weapons_operate_from_bridge_fire_control_and_require_ship_turning() {
    let mut app = setup_sim_app(false, 1);
    let (ship_ent, ship_pid) = starter_ship(&mut app);

    // Spawn a stationary target buoy directly 90 deg Port (+Y), outside Fixed nose cones (0 deg +/- 5 deg).
    let (_drone_ent, drone_pid) =
        spawn_test_drone(&mut app, "drone_stationary_target", [0.0, 420.0], 0.0);

    // Set turret to HoldFire so only Fixed cannons are evaluated.
    for (_, sub_pid, sub) in ship_weapons(&mut app, ship_pid) {
        if sub.hardpoint_id.as_deref() == Some("hp_dorsal_turret") {
            app.world_mut().write_message(SetWeaponFiringMode {
                submodule_id: sub_pid,
                firing_mode: WeaponFiringMode::HoldFire,
            });
        }
    }
    app.world_mut().write_message(SelectCombatTarget {
        ship_entity: ship_ent,
        target_id: Some(drone_pid),
    });

    for _ in 0..16 {
        app.update();
    }

    // Both Fixed cannons are manned via Bridge FireControl Co-Pilot, but target is OutOfArc.
    {
        let mut q = app
            .world_mut()
            .query::<(&Submodule, &WeaponHardpointState)>();
        let mut fixed_count = 0;
        for (sub, ws) in q.iter(app.world()) {
            if sub.ship_id == ship_pid && sub.hardpoint_id.as_deref() != Some("hp_dorsal_turret") {
                fixed_count += 1;
                assert!(ws.status_flags.contains(WeaponStatusFlags::OUT_OF_ARC));
                assert!(!ws.status_flags.contains(WeaponStatusFlags::UNMANNED));
                assert_eq!(ws.shots_fired, 0);
            }
        }
        assert_eq!(fixed_count, 2);
    }

    // Turn the ship toward the target using BezierFlightPlan + LockTargetBearing.
    app.world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            ship_ent,
            vec![BezierWaypoint {
                pos: [120.0, 0.0],
                target_speed: 20.0,
            }],
            FacingMode::LockTargetBearing(Some(drone_pid)),
        ));

    for _ in 0..160 {
        app.update();
    }

    // Both Fixed cannons must fire simultaneously once ship turns to face target!
    {
        let mut q = app
            .world_mut()
            .query::<(&Submodule, &WeaponHardpointState)>();
        for (sub, ws) in q.iter(app.world()) {
            if sub.ship_id == ship_pid && sub.hardpoint_id.as_deref() != Some("hp_dorsal_turret") {
                assert!(
                    ws.shots_fired > 0,
                    "Fixed weapon `{}` should fire once ship turns to align",
                    ws.hardpoint_id
                );
            }
        }
    }

    // Pull Co-Pilot off FireControl -> both Fixed cannons immediately report UNMANNED and stop firing.
    let (gunner_ent, _) = find_crew_by_dept(&mut app, Department::Gunnery);
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: gunner_ent,
        order: CrewOrder::MoveToTile { x: 1, y: 1 },
    });
    for _ in 0..4 {
        app.update();
    }
    let shots_before: u64 = {
        let mut q = app
            .world_mut()
            .query::<(&Submodule, &WeaponHardpointState)>();
        q.iter(app.world())
            .filter(|(s, _)| {
                s.ship_id == ship_pid && s.hardpoint_id.as_deref() != Some("hp_dorsal_turret")
            })
            .map(|(_, ws)| {
                assert!(ws.status_flags.contains(WeaponStatusFlags::UNMANNED));
                ws.shots_fired
            })
            .sum()
    };
    for _ in 0..64 {
        app.update();
    }
    let shots_after: u64 = {
        let mut q = app
            .world_mut()
            .query::<(&Submodule, &WeaponHardpointState)>();
        q.iter(app.world())
            .filter(|(s, _)| {
                s.ship_id == ship_pid && s.hardpoint_id.as_deref() != Some("hp_dorsal_turret")
            })
            .map(|(_, ws)| ws.shots_fired)
            .sum()
    };
    assert_eq!(
        shots_before, shots_after,
        "unmanned FireControl must halt all Fixed cannons"
    );

    // Verify Gunnery skill scales reload rate & slew speed monotonically.
    assert!(gunnery_reload_multiplier(5.0) > gunnery_reload_multiplier(1.0));
    assert!(gunnery_slew_multiplier(5.0) > gunnery_slew_multiplier(1.0));
}

#[test]
fn turret_weapons_require_independent_manning_and_slew_within_effective_arc() {
    let mut app = setup_sim_app(false, 1);
    let (_ship_ent, ship_pid) = starter_ship(&mut app);

    // Spawn target buoy directly Port (+Y) -> outside Fixed cannons, inside 360-deg dorsal turret arc.
    let (_drone_ent, drone_pid) =
        spawn_test_drone(&mut app, "drone_stationary_target", [0.0, 320.0], 0.0);

    let (_, turret_pid, _) = ship_weapons(&mut app, ship_pid)
        .into_iter()
        .find(|(_, _, s)| s.hardpoint_id.as_deref() == Some("hp_dorsal_turret"))
        .expect("dorsal turret");

    // Initially dorsal turret has no gunner stationed on its tile (6, 4).
    app.update();
    {
        let mut q = app
            .world_mut()
            .query::<(&PersistentId, &WeaponHardpointState)>();
        let (_, ws) = q
            .iter(app.world())
            .find(|(p, _)| **p == turret_pid)
            .unwrap();
        assert!(ws.status_flags.contains(WeaponStatusFlags::UNMANNED));
        assert_eq!(ws.shots_fired, 0);
    }

    // Order Logistics crew member to ManStation(turret_pid) -> walks to (6, 4), slews turret to ~90 deg, and fires!
    let (crew_ent, _) = find_crew_by_dept(&mut app, Department::Logistics);
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: crew_ent,
        order: CrewOrder::ManStation(turret_pid),
    });

    for _ in 0..240 {
        app.update();
    }

    let (turret_angle, shots_fired) = {
        let mut q = app
            .world_mut()
            .query::<(&PersistentId, &WeaponHardpointState)>();
        let (_, ws) = q
            .iter(app.world())
            .find(|(p, _)| **p == turret_pid)
            .unwrap();
        (ws.current_turret_angle_deg, ws.shots_fired)
    };
    assert!(
        (turret_angle - 90.0).abs() < 15.0,
        "dorsal turret should slew toward 90 deg Port target, got {turret_angle}"
    );
    assert!(shots_fired > 0, "manned dorsal turret should fire");

    // Check drone took damage from turret shots.
    let drone_ent = app
        .world_mut()
        .query::<(Entity, &PersistentId)>()
        .iter(app.world())
        .find(|(_, p)| **p == drone_pid)
        .unwrap()
        .0;
    let drone_shield = app
        .world()
        .get::<ShieldArcs>(drone_ent)
        .unwrap()
        .total_current();
    assert!(
        drone_shield < 240.0,
        "target drone shields should be depleted/damaged"
    );

    // Verify 240-deg arc turret never swings through dead-zone (180..300 deg for facing=60, arc=240).
    let (next_deg, out_of_arc) = slew_turret_angle_deg(0.0, 240.0, 60.0, 240.0, 90.0);
    assert!(out_of_arc);
    assert!(
        next_deg <= 180.1 || next_deg >= 299.9,
        "turret slewed illegally into dead-zone: {next_deg}"
    );
    let _ = effective_weapon_swivel_arc_deg;
}

#[test]
fn point_defense_prioritizes_guided_ordnance_and_anti_large_cannot_track_fast_close_craft() {
    let mut app = setup_sim_app(false, 1);
    let registry = app.world().resource::<DataRegistry>().clone();

    // Switch to helios_gladius_mk1 or spawn a clean Gladius for PD + slow AntiLargeCraft test.
    let mut id_gen = app.world().resource::<PersistentIdGenerator>().clone();
    let gladius = {
        let mut cmds = app.world_mut().commands();
        spawn_ship_at_pose(
            &mut cmds,
            &registry,
            "helios_gladius_mk1",
            SpaceTransform::default(),
            &mut id_gen,
        )
        .unwrap()
    };
    app.world_mut().insert_resource(id_gen);
    app.world_mut().flush();

    let gladius_pid = *app.world().get::<PersistentId>(gladius).unwrap();

    // Despawn starter mule ship to isolate Gladius.
    let mule_ents: Vec<Entity> = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PersistentId, &ShipHull)>();
        q.iter(app.world())
            .filter(|(_, p, _)| **p != gladius_pid)
            .map(|(e, _, _)| e)
            .collect()
    };
    for e in mule_ents {
        app.world_mut().entity_mut(e).despawn();
    }

    // Power Gladius grid & place a gunner on PD turret (7, 1) and on Starboard turret (6, 5).
    let (pd_pid, sb_turret_pid) = {
        let mut q = app.world_mut().query::<(&PersistentId, &Submodule)>();
        let pd = q
            .iter(app.world())
            .find(|(_, s)| {
                s.ship_id == gladius_pid && s.hardpoint_id.as_deref() == Some("hp_pd_turret")
            })
            .unwrap()
            .0;
        let sb = q
            .iter(app.world())
            .find(|(_, s)| {
                s.ship_id == gladius_pid && s.hardpoint_id.as_deref() == Some("hp_starboard_turret")
            })
            .unwrap()
            .0;
        (*pd, *sb)
    };

    // Spawn 2 gunners directly on PD turret (7, 1) and Starboard turret (6, 5).
    let mut skills = HashMap::new();
    skills.insert(SkillType::Gunnery, 2.0);
    app.world_mut().spawn((
        PersistentId(9001),
        CrewMember {
            name: "PD Gunner".into(),
            species_id: "human".into(),
            department: Department::Gunnery,
            rank: project_horizon::components::CrewRank::Specialist,
            mentor_id: None,
            skills: skills.clone(),
            traits: Vec::new(),
            health: 100.0,
            max_health: 100.0,
            morale: 90.0,
            fatigue: 0.0,
            current_order: CrewOrder::ManStation(pd_pid),
        },
        project_horizon::components::CrewLocation {
            ship_id: gladius_pid,
            tile: GridPos(7, 1),
            move_progress: 0.0,
            path: Vec::new(),
            work_progress: 0.0,
        },
        project_horizon::components::CrewExertion::Idle,
    ));
    app.world_mut().spawn((
        PersistentId(9002),
        CrewMember {
            name: "Heavy Gunner".into(),
            species_id: "human".into(),
            department: Department::Gunnery,
            rank: project_horizon::components::CrewRank::Specialist,
            mentor_id: None,
            skills,
            traits: Vec::new(),
            health: 100.0,
            max_health: 100.0,
            morale: 90.0,
            fatigue: 0.0,
            current_order: CrewOrder::ManStation(sb_turret_pid),
        },
        project_horizon::components::CrewLocation {
            ship_id: gladius_pid,
            tile: GridPos(6, 5),
            move_progress: 0.0,
            path: Vec::new(),
            work_progress: 0.0,
        },
        project_horizon::components::CrewExertion::Idle,
    ));

    // Spawn a close-range drone AND an incoming Guided Ordnance projectile at (300, 180).
    let (_drone_ent, _) =
        spawn_test_drone(&mut app, "drone_stationary_target", [240.0, 260.0], 0.0);
    let ord_ent = app
        .world_mut()
        .spawn((
            PersistentId(9500),
            Projectile {
                owner_id: PersistentId(8888),
                source_weapon_id: PersistentId(8889),
                target_id: Some(gladius_pid),
                damage_profile: DamageProfile::Kinetic,
                weapon_role: WeaponRole::AntiLargeCraft,
                x: 240.0,
                y: 80.0,
                vx: -20.0,
                vy: 0.0,
                damage: 40.0,
                armor_penetration: 0.5,
                scar_impulse: 0.5,
                shield_penetration_mult: 0.2,
                shield_drain_mult: 1.0,
                heat_impulse: 0.0,
                remaining_range: 600.0,
                is_guided_ordnance: true,
                ordnance_hp: 10.0,
            },
        ))
        .id();

    for _ in 0..48 {
        app.update();
    }

    // PointDefense under FireAtWill must prioritize and intercept the Guided Ordnance!
    assert!(
        app.world().get::<Projectile>(ord_ent).is_none(),
        "PointDefense turret must prioritize and intercept Guided Ordnance"
    );

    // Next, test slow AntiLargeCraft turret vs high-angular-velocity close-range orbiting craft.
    // Use pure unit test of slew_turret_angle_deg + WeaponSpec to verify physical angular-velocity tracking failure.
    let slow_heavy_slew_deg_per_sec = 18.0_f32;
    let tolerance_deg = 4.0_f32;
    let mut turret_deg = 0.0_f32;
    // Target orbits at radius 100 units at 145 u/s -> angular velocity = 83.08 deg/s >> 18 deg/s!
    let target_omega_deg_per_sec = (145.0_f32 / 100.0).to_degrees();
    let mut target_deg = 0.0_f32;
    let dt = 1.0 / 64.0;
    let mut aligned_after_warmup = false;
    for step in 0..128 {
        target_deg += target_omega_deg_per_sec * dt;
        let (next, _) = slew_turret_angle_deg(
            turret_deg,
            target_deg,
            0.0,
            360.0,
            slow_heavy_slew_deg_per_sec * dt,
        );
        turret_deg = next;
        if step > 16 {
            let err = ((target_deg - turret_deg + 540.0) % 360.0) - 180.0;
            if err.abs() <= tolerance_deg {
                aligned_after_warmup = true;
            }
        }
    }
    assert!(
        !aligned_after_warmup,
        "slow AntiLargeCraft turret must physically fail to track fast close-range orbiting craft"
    );
}

#[test]
fn firing_modes_hold_fire_fire_at_will_and_focus_target_with_commands() {
    let mut app = setup_sim_app(false, 1);
    let (ship_ent, ship_pid) = starter_ship(&mut app);

    let (_, drone_near_pid) =
        spawn_test_drone(&mut app, "drone_stationary_target", [0.0, 260.0], 0.0);
    let (_, drone_far_pid) =
        spawn_test_drone(&mut app, "drone_stationary_target", [0.0, -320.0], 0.0);

    let (_, turret_pid, _) = ship_weapons(&mut app, ship_pid)
        .into_iter()
        .find(|(_, _, s)| s.hardpoint_id.as_deref() == Some("hp_dorsal_turret"))
        .unwrap();

    // Station gunner directly on turret tile (6, 4).
    let (crew_ent, _) = find_crew_by_dept(&mut app, Department::Logistics);
    app.world_mut()
        .get_mut::<project_horizon::components::CrewLocation>(crew_ent)
        .unwrap()
        .tile = GridPos(6, 4);
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: crew_ent,
        order: CrewOrder::ManStation(turret_pid),
    });

    // 1. HoldFire: never shoots.
    app.world_mut().write_message(SetWeaponFiringMode {
        submodule_id: turret_pid,
        firing_mode: WeaponFiringMode::HoldFire,
    });
    for _ in 0..48 {
        app.update();
    }
    let shots_hold = app
        .world_mut()
        .query::<(&PersistentId, &WeaponHardpointState)>()
        .iter(app.world())
        .find(|(p, _)| **p == turret_pid)
        .unwrap()
        .1
        .shots_fired;
    assert_eq!(shots_hold, 0, "HoldFire must never fire");

    // 2. FocusTarget on drone_far_pid (-Y, 270 deg): ignores closer drone_near_pid (+Y, 90 deg).
    app.world_mut().write_message(SelectCombatTarget {
        ship_entity: ship_ent,
        target_id: Some(drone_far_pid),
    });
    app.world_mut().write_message(SetWeaponFiringMode {
        submodule_id: turret_pid,
        firing_mode: WeaponFiringMode::FocusTarget,
    });
    for _ in 0..192 {
        app.update();
    }
    let turret_angle = app
        .world_mut()
        .query::<(&PersistentId, &WeaponHardpointState)>()
        .iter(app.world())
        .find(|(p, _)| **p == turret_pid)
        .unwrap()
        .1
        .current_turret_angle_deg;
    assert!(
        (turret_angle - 270.0).abs() < 15.0,
        "FocusTarget must slew toward selected far drone at 270 deg, got {turret_angle}"
    );

    // Near drone shields remain full; far drone took hits.
    let near_shield = app
        .world_mut()
        .query::<(&PersistentId, &ShieldArcs)>()
        .iter(app.world())
        .find(|(p, _)| **p == drone_near_pid)
        .unwrap()
        .1
        .total_current();
    let far_shield = app
        .world_mut()
        .query::<(&PersistentId, &ShieldArcs)>()
        .iter(app.world())
        .find(|(p, _)| **p == drone_far_pid)
        .unwrap()
        .1
        .total_current();
    assert_eq!(
        near_shield, 240.0,
        "FocusTarget must ignore unselected drone"
    );
    assert!(far_shield < 240.0, "FocusTarget must damage selected drone");
}

#[test]
fn thermal_load_applies_mismatch_penalty_bus_adapter_mitigation_synergy_and_tile_fire() {
    let registry = DataRegistry::load_default().unwrap();
    let helios_reactor_def = registry.submodule("helios_reactor_m2").unwrap();
    let bus_adapter_def = registry.submodule("bus_adapter_universal").unwrap();

    let aegis_hull = ShipHull {
        hull_id: "aegis_mule_mk1".into(),
        display_name: "Aegis".into(),
        manufacturer_id: "aegis_vanguard".into(),
        hull_class: project_horizon::components::HullClass::LightCourier,
        base_hull_hp: 450.0,
        current_hull_hp: 450.0,
        mass_tons: 180.0,
        hardpoints: Vec::new(),
    };
    let helios_hull = ShipHull {
        hull_id: "helios_gladius_mk1".into(),
        display_name: "Gladius".into(),
        manufacturer_id: "helios_dynamics".into(),
        hull_class: project_horizon::components::HullClass::Gunship,
        base_hull_hp: 720.0,
        current_hull_hp: 720.0,
        mass_tons: 340.0,
        hardpoints: Vec::new(),
    };

    let make_grid = |w: u16, h: u16| {
        let mut gases = HashMap::new();
        gases.insert("oxygen".to_string(), 100.0);
        let tile = ShipTile {
            kind: TileKind::Floor,
            door_open: false,
            gases,
            fire_intensity: 0.0,
            power_connected: true,
            conduit_intact: true,
            breach_severity: 0.0,
            deep_scar_level: 0,
            submodule_id: None,
            integrity: TileKind::Floor.default_max_integrity(),
            max_integrity: TileKind::Floor.default_max_integrity(),
            armor: TileKind::Floor.default_armor(),
            scar_stress: 0.0,
        };
        ShipInteriorGrid {
            width: w,
            height: h,
            tiles: vec![tile; usize::from(w) * usize::from(h)],
        }
    };

    let ship_pid = PersistentId(1);
    let mut reactor = Submodule {
        def_id: helios_reactor_def.id.clone(),
        display_name: helios_reactor_def.display_name.clone(),
        manufacturer_id: helios_reactor_def.manufacturer_id.clone(),
        category: SubmoduleCategory::Reactor,
        ship_id: ship_pid,
        grid_pos: GridPos(1, 1),
        footprint: helios_reactor_def.footprint,
        power_output_mw: helios_reactor_def.power_output_mw,
        power_draw_mw: 0.0,
        gas_generation: HashMap::new(),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: None,
        active: true,
        power_shed: false,
        health: 100.0,
        thermal: ThermalState::default(),
    };
    let adapter = Submodule {
        def_id: bus_adapter_def.id.clone(),
        display_name: bus_adapter_def.display_name.clone(),
        manufacturer_id: bus_adapter_def.manufacturer_id.clone(),
        category: SubmoduleCategory::BusAdapter,
        ship_id: ship_pid,
        grid_pos: GridPos(3, 1),
        footprint: bus_adapter_def.footprint,
        power_output_mw: 0.0,
        power_draw_mw: bus_adapter_def.power_draw_mw,
        gas_generation: HashMap::new(),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: None,
        active: true,
        power_shed: false,
        health: 100.0,
        thermal: ThermalState::default(),
    };

    let mut grid = make_grid(6, 4);
    recompute_ship_power(&mut grid, Some(ship_pid), &[&reactor, &adapter]);

    // 1. Without BusAdapter on Aegis hull: 1.20x extra_heat_multiplier!
    let (mismatch_heat_mult, _) = submodule_thermal_multipliers(
        Some(&aegis_hull),
        &reactor,
        Some(helios_reactor_def),
        &grid,
        &[&reactor],
        Some(&registry),
    );
    assert!((mismatch_heat_mult - 1.20).abs() < 1e-4);

    // 2. With powered BusAdapter on Aegis hull: 1.20x mismatch penalty removed!
    let (adapted_heat_mult, _) = submodule_thermal_multipliers(
        Some(&aegis_hull),
        &reactor,
        Some(helios_reactor_def),
        &grid,
        &[&reactor, &adapter],
        Some(&registry),
    );
    assert!((adapted_heat_mult - 1.0).abs() < 1e-4);

    // 3. Matching Helios hull: +15% thermal efficiency (1.0 / 1.15 heat, 1.15x output).
    let (synergy_heat_mult, synergy_out_mult) = submodule_thermal_multipliers(
        Some(&helios_hull),
        &reactor,
        Some(helios_reactor_def),
        &grid,
        &[&reactor],
        Some(&registry),
    );
    assert!((synergy_heat_mult - (1.0 / 1.15)).abs() < 1e-4);
    assert!((synergy_out_mult - 1.15).abs() < 1e-4);

    // 4. Unadapted Helios reactor on Aegis hull climbs to overheat and ignites occupied tile fire!
    let atmo_cfg = AtmosphereFireConfig::default();
    let mut ever_overheated = false;
    for _ in 0..1600 {
        step_submodule_thermal(
            &mut reactor,
            &mut grid,
            helios_reactor_def.heat_generation,
            mismatch_heat_mult,
            true,
            1.0 / 32.0,
            &atmo_cfg,
            Some(&registry.gases),
        );
        if reactor.thermal.overheated {
            ever_overheated = true;
        }
    }
    assert!(ever_overheated, "unadapted Helios reactor should overheat");
    assert!(
        grid.get(1, 1).unwrap().fire_intensity > 0.0,
        "overheated submodule must ignite tile fire"
    );

    // 5. Same reactor on Helios hull with +15% synergy stays below overheat threshold.
    let mut helios_reactor = reactor.clone();
    helios_reactor.thermal = ThermalState::default();
    let mut helios_grid = make_grid(6, 4);
    for _ in 0..1600 {
        step_submodule_thermal(
            &mut helios_reactor,
            &mut helios_grid,
            helios_reactor_def.heat_generation,
            synergy_heat_mult,
            true,
            1.0 / 32.0,
            &atmo_cfg,
            Some(&registry.gases),
        );
    }
    assert!(
        !helios_reactor.thermal.overheated,
        "synergized Helios reactor should remain stable without overheating"
    );

    // 6. Boundary test: u16::MAX footprint on overheated submodule clamps safely without panicking.
    let mut huge_sub = reactor;
    huge_sub.grid_pos = GridPos(u16::MAX - 1, u16::MAX - 1);
    huge_sub.footprint = GridSize {
        width: u16::MAX,
        height: u16::MAX,
    };
    huge_sub.thermal.overheated = true;
    step_submodule_thermal(
        &mut huge_sub,
        &mut grid,
        10.0,
        1.0,
        true,
        0.1,
        &atmo_cfg,
        Some(&registry.gases),
    );
}

#[test]
fn thermal_vs_kinetic_damage_profiles_and_drones_combat_ai() {
    // 1. Kinetic has higher shield bleed-through; Thermal drains shields faster.
    let mut shields_k = ShieldArcs::uniform(200.0, 0.0, 2.0);
    let mut hp_k = 300.0;
    let (_, hull_k) =
        apply_shield_and_hull_damage(&mut shields_k, &mut hp_k, 0.0, 40.0, 0.25, 0.85);

    let mut shields_t = ShieldArcs::uniform(200.0, 0.0, 2.0);
    let mut hp_t = 300.0;
    let (_, hull_t) =
        apply_shield_and_hull_damage(&mut shields_t, &mut hp_t, 0.0, 40.0, 0.10, 1.65);

    assert!(
        hull_k > hull_t,
        "Kinetic should bleed more hull damage through shields"
    );
    assert!(
        shields_t.fore.current < shields_k.fore.current,
        "Thermal should drain shields faster than Kinetic"
    );

    // 2. Drone AI behaviors: StationaryTarget stays put; PatrolTurret orbits and fires; HostileGunship chases/strafes and fires.
    let mut app = setup_sim_app(false, 1);
    let (ship_ent, _) = starter_ship(&mut app);

    let (stat_ent, _) = spawn_test_drone(&mut app, "drone_stationary_target", [600.0, 0.0], 0.0);
    let (patrol_ent, _) = spawn_test_drone(&mut app, "drone_patrol_turret", [0.0, 450.0], 0.0);
    let (gunship_ent, _) = spawn_test_drone(&mut app, "drone_hostile_gunship", [750.0, -300.0], PI);

    for _ in 0..160 {
        app.update();
    }

    let stat_tf = *app.world().get::<SpaceTransform>(stat_ent).unwrap();
    assert_eq!(stat_tf.x, 600.0);
    assert_eq!(stat_tf.y, 0.0);

    let patrol_tf = *app.world().get::<SpaceTransform>(patrol_ent).unwrap();
    assert!(
        (patrol_tf.x - 0.0).abs() > 5.0 || (patrol_tf.y - 450.0).abs() > 5.0,
        "PatrolTurret drone must patrol away from spawn point"
    );
    let patrol_drone = app.world().get::<TargetDrone>(patrol_ent).unwrap();
    assert!(
        patrol_drone.weapon_states[0].shots_fired > 0,
        "PatrolTurret drone should fire at player ship"
    );

    let gunship_tf = *app.world().get::<SpaceTransform>(gunship_ent).unwrap();
    assert!(
        gunship_tf.x < 740.0,
        "HostileGunship should close toward player ship from 750.0, got {}",
        gunship_tf.x
    );
    let gunship_drone = app.world().get::<TargetDrone>(gunship_ent).unwrap();
    let total_gunship_shots: u64 = gunship_drone
        .weapon_states
        .iter()
        .map(|w| w.shots_fired)
        .sum();
    assert!(
        total_gunship_shots > 0,
        "HostileGunship should engage and fire weapons"
    );
    let ship_shields = app.world().get::<ShieldArcs>(ship_ent).unwrap();
    let ship_hull = app.world().get::<ShipHull>(ship_ent).unwrap();
    assert!(
        ship_shields.total_current() < ship_shields.total_max()
            || ship_hull.current_hull_hp < ship_hull.base_hull_hp,
        "player ship should take shield or hull impact from hostile drones"
    );
}

#[derive(Debug, PartialEq)]
struct CombatSnapshot {
    ship_pos: [f64; 2],
    ship_rot: f32,
    ship_shields: [f32; 4],
    ship_hp: f32,
    turret_angles: Vec<f32>,
    turret_shots: Vec<u64>,
    drone_pos: [f64; 2],
    drone_rot: f32,
    drone_shields: [f32; 4],
    drone_hp: f32,
    drone_heat: f32,
}

fn run_combat_determinism_scenario(speed_multiplier: u8, ticks: usize) -> CombatSnapshot {
    let mut app = setup_sim_app(true, 1);
    let (ship_ent, ship_pid) = starter_ship(&mut app);
    let (drone_ent, drone_pid) =
        spawn_test_drone(&mut app, "drone_patrol_turret", [380.0, 220.0], 0.5);

    // Station Logistics crew on dorsal turret (6, 4) immediately.
    let (_, turret_pid, _) = ship_weapons(&mut app, ship_pid)
        .into_iter()
        .find(|(_, _, s)| s.hardpoint_id.as_deref() == Some("hp_dorsal_turret"))
        .unwrap();
    let (crew_ent, _) = find_crew_by_dept(&mut app, Department::Logistics);
    app.world_mut()
        .get_mut::<project_horizon::components::CrewLocation>(crew_ent)
        .unwrap()
        .tile = GridPos(6, 4);
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: crew_ent,
        order: CrewOrder::ManStation(turret_pid),
    });

    app.world_mut().write_message(SelectCombatTarget {
        ship_entity: ship_ent,
        target_id: Some(drone_pid),
    });
    app.world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            ship_ent,
            vec![BezierWaypoint {
                pos: [240.0, 120.0],
                target_speed: 85.0,
            }],
            FacingMode::LockTargetBearing(Some(drone_pid)),
        ));
    app.update();
    app.world_mut().write_message(SetSimClock::SetSpeed {
        multiplier: speed_multiplier,
        unpause: true,
    });
    app.update();

    for _ in 0..ticks {
        app.update();
    }

    let tf = *app.world().get::<SpaceTransform>(ship_ent).unwrap();
    let shields = app.world().get::<ShieldArcs>(ship_ent).unwrap().clone();
    let ship_hp = app
        .world()
        .get::<ShipHull>(ship_ent)
        .unwrap()
        .current_hull_hp;
    let mut weapons: Vec<_> = app
        .world_mut()
        .query::<(&PersistentId, &Submodule, &WeaponHardpointState)>()
        .iter(app.world())
        .filter(|(_, s, _)| s.ship_id == ship_pid)
        .map(|(p, _, ws)| (*p, ws.current_turret_angle_deg, ws.shots_fired))
        .collect();
    weapons.sort_by_key(|(p, _, _)| p.0);

    let d_tf = *app.world().get::<SpaceTransform>(drone_ent).unwrap();
    let d_shields = app.world().get::<ShieldArcs>(drone_ent).unwrap();
    let d = app.world().get::<TargetDrone>(drone_ent).unwrap();

    CombatSnapshot {
        ship_pos: [tf.x, tf.y],
        ship_rot: tf.rotation,
        ship_shields: [
            shields.fore.current,
            shields.aft.current,
            shields.port.current,
            shields.starboard.current,
        ],
        ship_hp,
        turret_angles: weapons.iter().map(|w| w.1).collect(),
        turret_shots: weapons.iter().map(|w| w.2).collect(),
        drone_pos: [d_tf.x, d_tf.y],
        drone_rot: d_tf.rotation,
        drone_shields: [
            d_shields.fore.current,
            d_shields.aft.current,
            d_shields.port.current,
            d_shields.starboard.current,
        ],
        drone_hp: d.hull_hp,
        drone_heat: d.thermal_heat,
    }
}

#[test]
fn multi_entity_combat_and_lock_target_bearing_deterministic_across_1x_4x_16x_and_paused() {
    let s1 = run_combat_determinism_scenario(1, 64);
    let s4 = run_combat_determinism_scenario(4, 16);
    let s16 = run_combat_determinism_scenario(16, 4);

    assert!(
        (s1.ship_pos[0] - s4.ship_pos[0]).abs() < 1e-4,
        "ship_pos[0] mismatch: s1={:?}, s4={:?}, s16={:?}",
        s1,
        s4,
        s16
    );
    assert!((s1.ship_pos[1] - s4.ship_pos[1]).abs() < 1e-4);
    assert!((s1.ship_pos[0] - s16.ship_pos[0]).abs() < 1e-4);
    assert!((s1.ship_pos[1] - s16.ship_pos[1]).abs() < 1e-4);
    assert!((s1.ship_rot - s4.ship_rot).abs() < 1e-4);
    assert!((s1.ship_rot - s16.ship_rot).abs() < 1e-4);

    assert!((s1.drone_pos[0] - s4.drone_pos[0]).abs() < 1e-4);
    assert!((s1.drone_pos[0] - s16.drone_pos[0]).abs() < 1e-4);
    assert!((s1.drone_hp - s4.drone_hp).abs() < 1e-3);
    assert!((s1.drone_hp - s16.drone_hp).abs() < 1e-3);
    assert_eq!(s1.turret_shots, s4.turret_shots);
    assert_eq!(s1.turret_shots, s16.turret_shots);
    for ((a1, a4), a16) in s1
        .turret_angles
        .iter()
        .zip(&s4.turret_angles)
        .zip(&s16.turret_angles)
    {
        assert!((a1 - a4).abs() < 1e-3);
        assert!((a1 - a16).abs() < 1e-3);
    }

    // Pause freezes everything cleanly.
    let mut paused_app = setup_sim_app(false, 1);
    let (ship_ent, _) = starter_ship(&mut paused_app);
    let (drone_ent, _) =
        spawn_test_drone(&mut paused_app, "drone_patrol_turret", [320.0, 0.0], 0.0);
    paused_app.update();
    paused_app
        .world_mut()
        .write_message(SetSimClock::SetPaused(true));
    paused_app.update();
    let d_before = *paused_app.world().get::<SpaceTransform>(drone_ent).unwrap();
    let s_before = *paused_app.world().get::<SpaceTransform>(ship_ent).unwrap();
    for _ in 0..32 {
        paused_app.update();
    }
    let d_after = *paused_app.world().get::<SpaceTransform>(drone_ent).unwrap();
    let s_after = *paused_app.world().get::<SpaceTransform>(ship_ent).unwrap();
    assert_eq!(d_before, d_after);
    assert_eq!(s_before, s_after);
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_tools_drone_spawn_clear_and_hull_switch_between_mule_and_gladius() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        FIXED_STEP_SECS,
    )));
    app.update();

    // 1. Spawn drones via DevSpawnDroneCommand and clear via DevClearDronesCommand.
    app.world_mut().write_message(DevSpawnDroneCommand {
        drone_def_id: "drone_stationary_target".to_string(),
        position: [300.0, 50.0],
        rotation: 0.0,
    });
    app.world_mut().write_message(DevSpawnDroneCommand {
        drone_def_id: "drone_patrol_turret".to_string(),
        position: [-250.0, 120.0],
        rotation: 1.0,
    });
    app.update();
    assert_eq!(
        app.world_mut()
            .query::<&TargetDrone>()
            .iter(app.world())
            .count(),
        2
    );

    app.world_mut().write_message(DevClearDronesCommand);
    app.update();
    assert_eq!(
        app.world_mut()
            .query::<&TargetDrone>()
            .iter(app.world())
            .count(),
        0
    );

    // 2. Switch hull from aegis_mule_mk1 -> helios_gladius_mk1 cleanly.
    app.world_mut().write_message(DevSwitchShipHullCommand {
        hull_id: "helios_gladius_mk1".to_string(),
    });
    app.update();
    app.update();

    let (gladius_ent, gladius_pid, gladius_hull) = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PersistentId, &ShipHull)>();
        let items: Vec<_> = q
            .iter(app.world())
            .map(|(e, p, h)| (e, *p, h.clone()))
            .collect();
        assert_eq!(items.len(), 1);
        items.into_iter().next().unwrap()
    };
    assert_eq!(gladius_hull.hull_id, "helios_gladius_mk1");
    assert_eq!(
        app.world().get::<ShieldArcs>(gladius_ent).unwrap().fore.max,
        200.0
    );
    assert_eq!(
        app.world_mut()
            .query::<&WeaponHardpointState>()
            .iter(app.world())
            .count(),
        4
    );

    // Verify Helm and FireControl are manned on the switched Gladius!
    let subs: Vec<(PersistentId, Submodule)> = app
        .world_mut()
        .query::<(&PersistentId, &Submodule)>()
        .iter(app.world())
        .map(|(p, s)| (*p, s.clone()))
        .collect();
    let crew: Vec<(CrewMember, project_horizon::components::CrewLocation)> = app
        .world_mut()
        .query::<(&CrewMember, &project_horizon::components::CrewLocation)>()
        .iter(app.world())
        .map(|(m, l)| (m.clone(), l.clone()))
        .collect();
    let sub_refs: Vec<(&PersistentId, &Submodule)> = subs.iter().map(|(p, s)| (p, s)).collect();
    let crew_refs: Vec<(&CrewMember, &project_horizon::components::CrewLocation)> =
        crew.iter().map(|(m, l)| (m, l)).collect();
    let grid = app.world().get::<ShipInteriorGrid>(gladius_ent).unwrap();
    let manning =
        project_horizon::systems::resolve_station_manning(gladius_pid, grid, &sub_refs, &crew_refs);
    assert!(manning.helm_operational);
    assert!(manning.fire_control_operational);

    // 3. Unknown hull switch is safely ignored.
    app.world_mut().write_message(DevSwitchShipHullCommand {
        hull_id: "nonexistent_hull".to_string(),
    });
    app.update();
    assert_eq!(
        app.world().get::<ShipHull>(gladius_ent).unwrap().hull_id,
        "helios_gladius_mk1"
    );
}

#[test]
fn overheat_ignition_uses_supports_combustion_and_config_threshold() {
    let mut app = setup_sim_app(false, 1);

    // Register a custom combustible gas and raise the combustion threshold above 15%.
    let mut registry = app.world().resource::<DataRegistry>().clone();
    registry.gases.insert(
        "chlorine_oxidizer".to_string(),
        GasDef {
            id: "chlorine_oxidizer".to_string(),
            display_name: "Chlorine Oxidizer".to_string(),
            supports_combustion: true,
            diffusion_rate_mult: 1.0,
        },
    );
    app.insert_resource(registry);
    app.insert_resource(AtmosphereFireConfig {
        fire_combustion_min_o2_pct: 30.0,
        ..AtmosphereFireConfig::default()
    });

    let (ship_ent, ship_pid) = starter_ship(&mut app);

    // Place an already-overheated reactor on tile (2, 2) with 100% custom combustible gas (no oxygen).
    let target_tile = GridPos(2, 2);
    {
        let mut q = app.world_mut().query::<&mut Submodule>();
        for mut sub in q.iter_mut(app.world_mut()) {
            if sub.ship_id == ship_pid && sub.category == SubmoduleCategory::Reactor {
                sub.grid_pos = target_tile;
                sub.thermal.heat = sub.thermal.max_heat;
                sub.thermal.overheated = true;
            }
        }
    }
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_ent)
            .unwrap();
        for tile in &mut grid.tiles {
            tile.gases.clear();
            tile.fire_intensity = 0.0;
        }
        grid.get_mut(target_tile.x(), target_tile.y())
            .unwrap()
            .set_gas_pct("chlorine_oxidizer", 100.0);
    }

    // Run one fixed tick: custom combustible gas should ignite fire.
    app.update();
    let fire_with_custom = app
        .world()
        .get::<ShipInteriorGrid>(ship_ent)
        .unwrap()
        .get(target_tile.x(), target_tile.y())
        .unwrap()
        .fire_intensity;
    assert!(
        fire_with_custom > 0.0,
        "overheated submodule must ignite tile with custom supports_combustion gas"
    );

    // Repeat with 20% oxygen (above legacy 15%, below configured 30%): must NOT ignite.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_ent)
            .unwrap();
        for tile in &mut grid.tiles {
            tile.gases.clear();
            tile.fire_intensity = 0.0;
        }
        grid.get_mut(target_tile.x(), target_tile.y())
            .unwrap()
            .set_gas_pct("oxygen", 20.0);
    }
    {
        let mut q = app.world_mut().query::<&mut Submodule>();
        for mut sub in q.iter_mut(app.world_mut()) {
            if sub.ship_id == ship_pid && sub.category == SubmoduleCategory::Reactor {
                sub.thermal.heat = sub.thermal.max_heat;
                sub.thermal.overheated = true;
            }
        }
    }
    app.update();
    let fire_below_cfg_threshold = app
        .world()
        .get::<ShipInteriorGrid>(ship_ent)
        .unwrap()
        .get(target_tile.x(), target_tile.y())
        .unwrap()
        .fire_intensity;
    assert_eq!(
        fire_below_cfg_threshold, 0.0,
        "overheated submodule must not ignite below AtmosphereFireConfig::fire_combustion_min_o2_pct"
    );

    // Direct unit checks on step_submodule_thermal for non-combustible atmosphere,
    // combined combustible gases, and `gas_defs: None` fallback.
    let mut gas_defs = DataRegistry::load_default().unwrap().gases;
    gas_defs.insert(
        "fluorine".to_string(),
        GasDef {
            id: "fluorine".to_string(),
            display_name: "Fluorine".to_string(),
            supports_combustion: true,
            diffusion_rate_mult: 1.0,
        },
    );
    let make_overheated_sub = || Submodule {
        def_id: "helios_reactor_m2".to_string(),
        display_name: "Test Reactor".to_string(),
        manufacturer_id: "helios_dynamics".to_string(),
        category: SubmoduleCategory::Reactor,
        ship_id: ship_pid,
        grid_pos: GridPos(0, 0),
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: 10.0,
        power_draw_mw: 0.0,
        gas_generation: HashMap::new(),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: None,
        active: true,
        power_shed: false,
        health: 100.0,
        thermal: ThermalState {
            heat: 100.0,
            max_heat: 100.0,
            overheated: true,
        },
    };
    let make_single_tile_grid = |gases: &[(&str, f32)]| {
        let mut tile = ShipTile {
            kind: TileKind::Floor,
            door_open: true,
            gases: HashMap::new(),
            fire_intensity: 0.0,
            power_connected: true,
            conduit_intact: true,
            breach_severity: 0.0,
            deep_scar_level: 0,
            submodule_id: None,
            integrity: TileKind::Floor.default_max_integrity(),
            max_integrity: TileKind::Floor.default_max_integrity(),
            armor: TileKind::Floor.default_armor(),
            scar_stress: 0.0,
        };
        for &(id, pct) in gases {
            tile.set_gas_pct(id, pct);
        }
        ShipInteriorGrid {
            width: 1,
            height: 1,
            tiles: vec![tile],
        }
    };
    let cfg_15 = AtmosphereFireConfig {
        fire_combustion_min_o2_pct: 15.0,
        ..AtmosphereFireConfig::default()
    };

    // Non-combustible atmosphere (100% nitrogen) must NOT ignite.
    let mut n2_grid = make_single_tile_grid(&[("nitrogen", 100.0)]);
    let mut sub = make_overheated_sub();
    step_submodule_thermal(
        &mut sub,
        &mut n2_grid,
        0.0,
        1.0,
        false,
        0.1,
        &cfg_15,
        Some(&gas_defs),
    );
    assert_eq!(n2_grid.get(0, 0).unwrap().fire_intensity, 0.0);

    // Combined combustible gases (8% oxygen + 8% fluorine = 16% >= 15%) must ignite.
    let mut mix_grid = make_single_tile_grid(&[("oxygen", 8.0), ("fluorine", 8.0)]);
    let mut sub = make_overheated_sub();
    step_submodule_thermal(
        &mut sub,
        &mut mix_grid,
        0.0,
        1.0,
        false,
        0.1,
        &cfg_15,
        Some(&gas_defs),
    );
    assert!(mix_grid.get(0, 0).unwrap().fire_intensity > 0.0);

    // `gas_defs: None` falls back to `"oxygen"` against config threshold.
    let mut fallback_custom_grid = make_single_tile_grid(&[("fluorine", 100.0)]);
    let mut sub = make_overheated_sub();
    step_submodule_thermal(
        &mut sub,
        &mut fallback_custom_grid,
        0.0,
        1.0,
        false,
        0.1,
        &cfg_15,
        None,
    );
    assert_eq!(fallback_custom_grid.get(0, 0).unwrap().fire_intensity, 0.0);

    let mut fallback_o2_grid = make_single_tile_grid(&[("oxygen", 20.0)]);
    let mut sub = make_overheated_sub();
    step_submodule_thermal(
        &mut sub,
        &mut fallback_o2_grid,
        0.0,
        1.0,
        false,
        0.1,
        &cfg_15,
        None,
    );
    assert!(fallback_o2_grid.get(0, 0).unwrap().fire_intensity > 0.0);
}

#[test]
fn spawn_ship_shield_synergy_matches_non_hull_reactor() {
    let mut registry = DataRegistry::load_default().unwrap();
    let mut hybrid_hull = registry.hull("aegis_mule_mk1").unwrap().clone();
    hybrid_hull.id = "test_aegis_hybrid_helios".to_string();
    hybrid_hull.manufacturer_id = "aegis_vanguard".to_string();
    hybrid_hull.grid_size = GridSize {
        width: 6,
        height: 5,
    };
    hybrid_hull.layout = vec![
        "######".to_string(),
        "#....#".to_string(),
        "#....#".to_string(),
        "#....#".to_string(),
        "######".to_string(),
    ];
    hybrid_hull.hardpoints.clear();
    // List helios_shield_m1 BEFORE helios_reactor_m2 so spawn synergy must consider all
    // spawned submodules, not just previously processed entries. Include bus_adapter_universal
    // so FixedUpdate sync also applies the full Helios brand synergy.
    hybrid_hull.factory_loadout = vec![
        FactoryLoadoutEntry {
            submodule_id: "helios_shield_m1".to_string(),
            grid_pos: GridPos(1, 1),
            hardpoint_id: None,
        },
        FactoryLoadoutEntry {
            submodule_id: "bus_adapter_universal".to_string(),
            grid_pos: GridPos(2, 1),
            hardpoint_id: None,
        },
        FactoryLoadoutEntry {
            submodule_id: "helios_reactor_m2".to_string(),
            grid_pos: GridPos(3, 1),
            hardpoint_id: None,
        },
    ];
    registry.hulls.insert(hybrid_hull.id.clone(), hybrid_hull);

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        FIXED_STEP_SECS,
    )));
    app.insert_resource(SimClock {
        paused: false,
        speed_multiplier: 1,
        total_elapsed_seconds: 0.0,
    });
    app.insert_resource(registry.clone());

    let mut id_gen = PersistentIdGenerator::default();
    let ship_ent = spawn_ship(
        &mut app.world_mut().commands(),
        &registry,
        "test_aegis_hybrid_helios",
        &mut id_gen,
    )
    .expect("hybrid hull spawns cleanly");
    app.insert_resource(id_gen);
    app.world_mut().flush();

    let expected_recharge = 12.0 * 1.15;
    let spawn_shields = app.world().get::<ShieldArcs>(ship_ent).unwrap().clone();
    assert!(
        (spawn_shields.recharge_per_sec - expected_recharge).abs() < 1e-4,
        "expected spawn-time recharge {expected_recharge}, got {}",
        spawn_shields.recharge_per_sec
    );

    // After the first FixedUpdate sync, recharge_per_sec must remain identical.
    app.update();
    let synced_shields = app.world().get::<ShieldArcs>(ship_ent).unwrap().clone();
    assert!(
        (synced_shields.recharge_per_sec - expected_recharge).abs() < 1e-4,
        "expected synced recharge {expected_recharge}, got {}",
        synced_shields.recharge_per_sec
    );
}

#[test]
fn drone_passive_cooling_hysteresis_sanitization_and_pause_safety() {
    let mut app = setup_sim_app(false, 1);
    let (drone_ent, _) = spawn_test_drone(&mut app, "drone_stationary_target", [400.0, 0.0], 0.0);
    let (cool_ent, _) = spawn_test_drone(&mut app, "drone_stationary_target", [700.0, 0.0], 0.0);

    // 1. Over-capacity heat triggers overheat and clamps to max_heat (100.0) while cooling passively.
    {
        let mut drone = app.world_mut().get_mut::<TargetDrone>(drone_ent).unwrap();
        drone.thermal_heat = 100.0;
        drone.thermal_overheated = false;
    }
    app.update();
    let d_after_1 = app.world().get::<TargetDrone>(drone_ent).unwrap();
    // One 1/64s substep at heat=100.0 cools by (3.5 + 0.11 * 100.0) / 64 = 14.5 / 64 = 0.2265625.
    assert!(
        (d_after_1.thermal_heat - 99.773_44).abs() < 1e-3,
        "expected heat ~99.77344 after 1 substep, got {}",
        d_after_1.thermal_heat
    );
    assert!(
        d_after_1.thermal_overheated,
        "drone at max_heat must enter overheat state"
    );

    // 2. Excess heat (> 100.0) clamps to <= 100.0 and triggers overheat.
    {
        let mut drone = app.world_mut().get_mut::<TargetDrone>(drone_ent).unwrap();
        drone.thermal_heat = 180.0;
        drone.thermal_overheated = false;
    }
    app.update();
    let d_clamped = app.world().get::<TargetDrone>(drone_ent).unwrap();
    assert!(d_clamped.thermal_heat <= 100.0);
    assert!(d_clamped.thermal_overheated);

    // 3. Hysteresis: stays overheated above 65.0, clears once <= 65.0.
    {
        let mut drone = app.world_mut().get_mut::<TargetDrone>(drone_ent).unwrap();
        drone.thermal_heat = 66.0;
        drone.thermal_overheated = true;
    }
    app.update();
    let d_still_hot = app.world().get::<TargetDrone>(drone_ent).unwrap();
    assert!(
        d_still_hot.thermal_heat > 65.0,
        "expected heat still > 65.0 after 1 substep from 66.0, got {}",
        d_still_hot.thermal_heat
    );
    assert!(
        d_still_hot.thermal_overheated,
        "overheat must remain latched above 65% hysteresis threshold"
    );
    for _ in 0..16 {
        app.update();
    }
    let d_cooled = app.world().get::<TargetDrone>(drone_ent).unwrap();
    assert!(
        d_cooled.thermal_heat <= 65.0,
        "expected drone to cool <= 65.0, got {}",
        d_cooled.thermal_heat
    );
    assert!(
        !d_cooled.thermal_overheated,
        "overheat must clear at or below 65% hysteresis threshold"
    );

    // 4. Non-finite and negative heat values sanitize cleanly to 0.0 and clear overheat.
    for bad_heat in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -15.0] {
        {
            let mut drone = app.world_mut().get_mut::<TargetDrone>(cool_ent).unwrap();
            drone.thermal_heat = bad_heat;
            drone.thermal_overheated = true;
        }
        app.update();
        let d = app.world().get::<TargetDrone>(cool_ent).unwrap();
        assert_eq!(
            d.thermal_heat, 0.0,
            "bad_heat={bad_heat} must sanitize to 0.0"
        );
        assert!(
            !d.thermal_overheated,
            "overheat must clear after sanitizing bad_heat={bad_heat}"
        );
    }

    // 5. Pause (0x) freezes drone thermal_heat and thermal_overheated completely.
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();
    {
        let mut drone = app.world_mut().get_mut::<TargetDrone>(drone_ent).unwrap();
        drone.thermal_heat = 88.0;
        drone.thermal_overheated = true;
    }
    for _ in 0..32 {
        app.update();
    }
    let d_paused = app.world().get::<TargetDrone>(drone_ent).unwrap();
    assert_eq!(d_paused.thermal_heat, 88.0);
    assert!(d_paused.thermal_overheated);
}

#[test]
fn drone_overheat_throttles_weapon_cooldown_and_flags_status_and_thermal_hits_clamp() {
    let mut app = setup_sim_app(false, 1);
    let (normal_ent, _) = spawn_test_drone(&mut app, "drone_patrol_turret", [1000.0, 0.0], 0.0);
    let (hot_ent, _) = spawn_test_drone(&mut app, "drone_patrol_turret", [1000.0, 400.0], 0.0);

    // Seed identical cooldown on both drones; only `hot_ent` starts overheated.
    {
        let mut normal = app.world_mut().get_mut::<TargetDrone>(normal_ent).unwrap();
        normal.weapon_states[0].cooldown_remaining = 0.80;
        normal.thermal_heat = 0.0;
        normal.thermal_overheated = false;
    }
    {
        let mut hot = app.world_mut().get_mut::<TargetDrone>(hot_ent).unwrap();
        hot.weapon_states[0].cooldown_remaining = 0.80;
        hot.thermal_heat = 95.0;
        hot.thermal_overheated = true;
    }

    // Run 16 substeps (0.25s) at gunnery_skill=1.0 (reload mult = 1.08):
    // normal decays by 0.25 * 1.08 = 0.27 -> 0.53; overheated decays at 0.5x -> 0.665.
    for _ in 0..16 {
        app.update();
    }
    let normal = app.world().get::<TargetDrone>(normal_ent).unwrap();
    let hot = app.world().get::<TargetDrone>(hot_ent).unwrap();
    assert!(
        (normal.weapon_states[0].cooldown_remaining - 0.53).abs() < 1e-3,
        "expected normal cooldown ~0.53, got {}",
        normal.weapon_states[0].cooldown_remaining
    );
    assert!(
        (hot.weapon_states[0].cooldown_remaining - 0.665).abs() < 1e-3,
        "expected throttled cooldown ~0.665, got {}",
        hot.weapon_states[0].cooldown_remaining
    );
    assert!(
        !normal.weapon_states[0]
            .status_flags
            .contains(WeaponStatusFlags::OVERHEATED)
    );
    assert!(
        hot.weapon_states[0]
            .status_flags
            .contains(WeaponStatusFlags::OVERHEATED)
    );

    // Thermal projectile impact clamps heat to 100.0 and triggers overheat (with non-finite ignored).
    let target_tf = *app.world().get::<SpaceTransform>(normal_ent).unwrap();
    {
        let mut id_gen = app.world_mut().resource_mut::<PersistentIdGenerator>();
        let bad_pid = id_gen.allocate();
        let hot_pid = id_gen.allocate();
        app.world_mut().spawn((
            bad_pid,
            Projectile {
                owner_id: PersistentId(999_999),
                x: target_tf.x - 10.0,
                y: target_tf.y,
                vx: 600.0,
                vy: 0.0,
                damage: 1.0,
                heat_impulse: f32::NAN,
                remaining_range: 100.0,
                ..Default::default()
            },
        ));
        app.world_mut().spawn((
            hot_pid,
            Projectile {
                owner_id: PersistentId(999_998),
                x: target_tf.x - 12.0,
                y: target_tf.y,
                vx: 600.0,
                vy: 0.0,
                damage: 1.0,
                heat_impulse: 140.0,
                remaining_range: 100.0,
                ..Default::default()
            },
        ));
    }
    app.update();
    let hit_drone = app.world().get::<TargetDrone>(normal_ent).unwrap();
    assert!(hit_drone.thermal_heat.is_finite());
    assert!(hit_drone.thermal_heat <= 100.0);
    assert!(hit_drone.thermal_heat > 95.0);
    assert!(hit_drone.thermal_overheated);

    // Verify 0x pause also freezes weapon cooldown decay while overheated.
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();
    let after_flush = app.world().get::<TargetDrone>(normal_ent).unwrap();
    let frozen_cd = after_flush.weapon_states[0].cooldown_remaining;
    let frozen_heat = after_flush.thermal_heat;
    for _ in 0..16 {
        app.update();
    }
    let after_pause = app.world().get::<TargetDrone>(normal_ent).unwrap();
    assert_eq!(after_pause.weapon_states[0].cooldown_remaining, frozen_cd);
    assert_eq!(after_pause.thermal_heat, frozen_heat);
}

#[test]
fn drone_weapon_heat_per_shot_accumulates_triggers_overheat_and_is_deterministic_1x_4x_16x() {
    fn run_scenario(speed_multiplier: u8, ticks: usize) -> (f32, bool, u64, f32, bool) {
        let mut app = setup_sim_app(false, speed_multiplier);
        // Customize patrol drone weapon with high heat_per_shot so firing heats and overheats it.
        {
            let mut reg = app.world_mut().resource_mut::<DataRegistry>();
            let patrol = reg.drones.get_mut("drone_patrol_turret").unwrap();
            patrol.weapons[0].heat_per_shot = 60.0;
            patrol.weapons[0].cooldown_secs = 0.25;
            patrol.weapons[0].slew_rate_deg_per_sec = 720.0;
        }
        let (_ship_ent, _) = starter_ship(&mut app);
        let (drone_ent, _) = spawn_test_drone(&mut app, "drone_patrol_turret", [320.0, 0.0], PI);

        for _ in 0..ticks {
            app.update();
        }
        let d = app.world().get::<TargetDrone>(drone_ent).unwrap();
        (
            d.thermal_heat,
            d.thermal_overheated,
            d.weapon_states[0].shots_fired,
            d.weapon_states[0].cooldown_remaining,
            d.weapon_states[0]
                .status_flags
                .contains(WeaponStatusFlags::OVERHEATED),
        )
    }

    let r1 = run_scenario(1, 64);
    let r4 = run_scenario(4, 16);
    let r16 = run_scenario(16, 4);

    assert!(
        r1.2 >= 2,
        "expected drone to fire at least 2 shots in 1s, got {r1:?}"
    );
    assert!(
        r1.0 > 50.0,
        "expected heat_per_shot to accumulate and remain elevated, got {r1:?}"
    );
    assert!(
        r1.1 && r1.4,
        "expected 2x heat_per_shot (60.0) to trigger overheat and OVERHEATED flag, got {r1:?}"
    );
    // Exact deterministic equivalence across 1x, 4x, and 16x.
    assert!((r1.0 - r4.0).abs() < 1e-4, "r1={r1:?}, r4={r4:?}");
    assert!((r1.0 - r16.0).abs() < 1e-4, "r1={r1:?}, r16={r16:?}");
    assert_eq!(r1.1, r4.1);
    assert_eq!(r1.1, r16.1);
    assert_eq!(r1.2, r4.2);
    assert_eq!(r1.2, r16.2);
    assert!((r1.3 - r4.3).abs() < 1e-4, "r1={r1:?}, r4={r4:?}");
    assert!((r1.3 - r16.3).abs() < 1e-4, "r1={r1:?}, r16={r16:?}");
    assert_eq!(r1.4, r4.4);
    assert_eq!(r1.4, r16.4);
}
