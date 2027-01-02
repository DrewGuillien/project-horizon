//! Integration tests for continuous `ShipDeckplan` weapon raycast penetration,
//! conduit severing, `BreachNode`/`FireNode`/`ScarNode` creation, 4-arc shields,
//! thermal coupling, `1x`/`4x`/`16x` determinism, and starter hulls (`ADR-007`, `ADR-013`, #126).

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    BezierFlightPlan, ConduitNode, ConduitSegment, DEEP_SCAR_CONDUIT_RELIABILITY_MULTS,
    DEEP_SCAR_INTEGRITY_CAP_MULTS, DamageProfile, DeckplanFootprint, DeckplanSubmodulePose,
    GridPos, GridSize, HullClass, MAX_DEEP_SCAR_LEVEL, PersistentId, Projectile, Ray2D, Room,
    RoomKind, ScarNode, ShieldArcs, ShipDeckplan, ShipHull, ShipPowerPolicy, SpaceTransform,
    SpaceVelocity, Submodule, SubmoduleCategory, ThermalState, WallSegment, WeaponRole,
};
use project_horizon::resources::{
    DataRegistry, DeckplanSubmoduleDef, FootprintShapeDef, PersistentIdGenerator, ShipDeckplanDef,
    SimClock,
};
use project_horizon::systems::{
    DeckplanHitKind, DeckplanPowerState, SetSimClock, SimPlugin, SpaceFlightConfig,
    SubmodulePowerState, apply_projectile_deckplan_raycast,
    apply_projectile_deckplan_raycast_with_ids, collect_deckplan_ray_hits,
    deckplan_submodule_power_state, ray_circle_intersect, segment_intersects_hull_polygon,
    space_flight_system, world_to_deckplan_ray,
};
use std::collections::HashMap;
use std::f32::consts::FRAC_PI_2;
use std::time::Duration;

fn assert_approx(actual: f32, expected: f32, eps: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= eps,
        "{label}: expected {expected}, got {actual} (eps {eps})"
    );
}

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

fn make_node(
    id: u64,
    pos: [f32; 2],
    room_id: Option<u64>,
    submodule_id: Option<u64>,
) -> ConduitNode {
    ConduitNode {
        id: PersistentId(id),
        pos,
        room_id: room_id.map(PersistentId),
        submodule_id: submodule_id.map(PersistentId),
    }
}

fn make_seg(id: u64, node_a: u64, node_b: u64, intact: bool) -> ConduitSegment {
    ConduitSegment {
        id: PersistentId(id),
        node_a: PersistentId(node_a),
        node_b: PersistentId(node_b),
        intact,
    }
}

fn make_sub(
    ship_id: PersistentId,
    category: SubmoduleCategory,
    output_mw: f32,
    draw_mw: f32,
    health: f32,
) -> Submodule {
    Submodule {
        def_id: format!("test_{category:?}").to_lowercase(),
        display_name: format!("Test {category:?}"),
        manufacturer_id: "aegis_vanguard".to_string(),
        category,
        ship_id,
        grid_pos: GridPos(0, 0),
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: output_mw,
        power_draw_mw: draw_mw,
        gas_generation: HashMap::new(),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: None,
        active: true,
        power_shed: false,
        health,
        thermal: ThermalState::default(),
    }
}

fn make_pose(
    ship_id: PersistentId,
    pos: [f32; 2],
    rotation_deg: f32,
    footprint: DeckplanFootprint,
    room_id: Option<u64>,
) -> DeckplanSubmodulePose {
    DeckplanSubmodulePose {
        ship_id,
        pos,
        rotation_deg,
        footprint,
        station_anchor: None,
        room_id: room_id.map(PersistentId),
        hardpoint_id: None,
    }
}

fn make_test_hull(hull_id: &str, base_hp: f32) -> ShipHull {
    ShipHull {
        hull_id: hull_id.to_string(),
        display_name: hull_id.to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        hull_class: HullClass::LightCourier,
        base_hull_hp: base_hp,
        current_hull_hp: base_hp,
        mass_tons: 180.0,
        hardpoints: Vec::new(),
    }
}

fn make_single_room_deckplan(gases: &[(&str, f32)]) -> ShipDeckplan {
    // 200 x 120 box centered at origin: x in [-100, 100], y in [-60, 60].
    let hull_polygon = rect_polygon(-100.0, -60.0, 100.0, 60.0);
    let walls = vec![
        WallSegment::new(PersistentId(1001), [-100.0, -60.0], [100.0, -60.0], true),
        WallSegment::new(PersistentId(1002), [100.0, -60.0], [100.0, 60.0], true),
        WallSegment::new(PersistentId(1003), [100.0, 60.0], [-100.0, 60.0], true),
        WallSegment::new(PersistentId(1004), [-100.0, 60.0], [-100.0, -60.0], true),
    ];
    ShipDeckplan {
        hull_polygon: hull_polygon.clone(),
        rooms: vec![make_room(101, "Main Bay", hull_polygon, gases)],
        walls,
        doors: Vec::new(),
        conduit_nodes: vec![
            make_node(501, [-60.0, -30.0], Some(101), Some(901)),
            make_node(502, [-60.0, 30.0], Some(101), Some(902)),
        ],
        conduit_segments: vec![make_seg(701, 501, 502, true)],
        fire_nodes: Vec::new(),
        breach_nodes: Vec::new(),
        scar_nodes: Vec::new(),
    }
}

const THERMAL_HEAT_PER_DAMAGE: f32 = 0.45;

#[allow(clippy::too_many_arguments)]
fn make_projectile(
    owner_id: PersistentId,
    pos: [f64; 2],
    vel: [f32; 2],
    profile: DamageProfile,
    damage: f32,
    armor_pen: f32,
    scar_impulse: f32,
    shield_pen: f32,
    shield_drain: f32,
) -> Projectile {
    let heat_impulse = match profile {
        DamageProfile::Thermal => damage * THERMAL_HEAT_PER_DAMAGE,
        DamageProfile::Kinetic => 0.0,
    };
    Projectile {
        owner_id,
        source_weapon_id: PersistentId(9999),
        target_id: None,
        damage_profile: profile,
        weapon_role: WeaponRole::AllPurpose,
        x: pos[0],
        y: pos[1],
        vx: vel[0],
        vy: vel[1],
        damage,
        armor_penetration: armor_pen,
        scar_impulse,
        shield_penetration_mult: shield_pen,
        shield_drain_mult: shield_drain,
        heat_impulse,
        remaining_range: 1000.0,
        is_guided_ordnance: false,
        ordnance_hp: 0.0,
    }
}

fn setup_sim_app(speed_multiplier: u8) -> App {
    let mut app = App::new();
    let fixed_dt = Duration::from_secs_f64(1.0 / 32.0);
    app.add_plugins((MinimalPlugins, SimPlugin))
        .insert_resource(Time::<Fixed>::from_duration(fixed_dt))
        .insert_resource(TimeUpdateStrategy::ManualDuration(fixed_dt));
    app.update();
    // Clear starter legacy ship/crew so tests stay isolated.
    let entities: Vec<Entity> = app
        .world_mut()
        .query_filtered::<Entity, Or<(With<ShipHull>, With<Submodule>, With<Projectile>)>>()
        .iter(app.world())
        .collect();
    for ent in entities {
        app.world_mut().despawn(ent);
    }
    app.world_mut().write_message(SetSimClock::SetSpeed {
        multiplier: speed_multiplier,
        unpause: true,
    });
    app.update();
    app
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

fn spawn_real_deckplan_ship(
    app: &mut App,
    registry: &DataRegistry,
    hull_id: &str,
    ship_pid: PersistentId,
    pose: SpaceTransform,
) -> (Entity, HashMap<u64, Entity>) {
    let hull_def = registry.hull(hull_id).expect("hull exists");
    let def = hull_def.deckplan.as_ref().expect("hull has deckplan");
    let ship_ent = app
        .world_mut()
        .spawn((
            ship_pid,
            ShipHull {
                hull_id: hull_def.id.clone(),
                display_name: hull_def.display_name.clone(),
                manufacturer_id: hull_def.manufacturer_id.clone(),
                hull_class: hull_def.hull_class,
                base_hull_hp: hull_def.base_hull_hp,
                current_hull_hp: hull_def.base_hull_hp,
                mass_tons: hull_def.mass_tons,
                hardpoints: Vec::new(),
            },
            def_to_runtime_deckplan(def),
            ShipPowerPolicy::default(),
            pose,
            SpaceVelocity::default(),
            BezierFlightPlan::default(),
        ))
        .id();

    let mut sub_map = HashMap::new();
    for entry in &def.submodules {
        let sub_def = registry
            .submodule(&entry.submodule_id)
            .expect("submodule def exists");
        let ent = app
            .world_mut()
            .spawn((
                entry.id,
                make_deckplan_sub(ship_pid, sub_def, entry),
                DeckplanSubmodulePose {
                    ship_id: ship_pid,
                    pos: entry.pos,
                    rotation_deg: entry.rotation_deg,
                    footprint: footprint_from_def(entry.footprint),
                    station_anchor: entry.station_anchor,
                    room_id: entry.room_id,
                    hardpoint_id: entry.hardpoint_id.clone(),
                },
            ))
            .id();
        sub_map.insert(entry.id.0, ent);
    }

    (ship_ent, sub_map)
}

fn make_deckplan_sub(
    ship_pid: PersistentId,
    sub_def: &project_horizon::resources::SubmoduleDef,
    entry: &DeckplanSubmoduleDef,
) -> Submodule {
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
        thermal: ThermalState::default(),
    }
}

#[test]
fn multi_target_ray_hits_resolve_in_t_enter_order_and_tie_break_perm_invariant() {
    let ship_pid = PersistentId(1);
    let dp_ordered = ShipDeckplan {
        walls: vec![
            WallSegment::new(PersistentId(20), [0.0, -50.0], [0.0, 50.0], true),
            WallSegment::new(PersistentId(10), [0.0, -50.0], [0.0, 50.0], true),
            WallSegment::new(PersistentId(30), [60.0, -50.0], [60.0, 50.0], false),
        ],
        conduit_nodes: vec![
            make_node(1, [0.0, -40.0], None, None),
            make_node(2, [0.0, 40.0], None, None),
            make_node(3, [40.0, -40.0], None, None),
            make_node(4, [40.0, 40.0], None, None),
        ],
        conduit_segments: vec![
            make_seg(55, 1, 2, true),
            make_seg(45, 1, 2, true),
            make_seg(65, 3, 4, true),
        ],
        ..Default::default()
    };

    let sub_a_pose = make_pose(
        ship_pid,
        [20.0, 0.0],
        0.0,
        DeckplanFootprint::Rect {
            width: 40.0,
            height: 20.0,
        },
        None,
    );
    let sub_b_pose = make_pose(
        ship_pid,
        [20.0, 0.0],
        45.0,
        DeckplanFootprint::Circle { radius: 20.0 },
        None,
    );
    let sub_c_pose = make_pose(
        ship_pid,
        [100.0, 0.0],
        0.0,
        DeckplanFootprint::Circle { radius: 10.0 },
        None,
    );

    let ray = Ray2D {
        origin: [-20.0, 0.0],
        dir: [1.0, 0.0],
    };

    let hits_a = collect_deckplan_ray_hits(
        &dp_ordered,
        &[
            (PersistentId(300), &sub_c_pose),
            (PersistentId(200), &sub_b_pose),
            (PersistentId(100), &sub_a_pose),
        ],
        ray,
        300.0,
    );

    // Expected order at exact t_enter ties:
    // t=20: Wall(10), Wall(20), Conduit(45), Conduit(55), Sub(100), Sub(200)
    // t=60: Conduit(65)
    // t=80: Wall(30)
    // t=110: Sub(300)
    let summary_a: Vec<(DeckplanHitKind, u64)> = hits_a.iter().map(|h| (h.kind, h.id.0)).collect();
    assert_eq!(
        summary_a,
        vec![
            (DeckplanHitKind::WallSegment, 10),
            (DeckplanHitKind::WallSegment, 20),
            (DeckplanHitKind::ConduitSegment, 45),
            (DeckplanHitKind::ConduitSegment, 55),
            (DeckplanHitKind::Submodule, 100),
            (DeckplanHitKind::Submodule, 200),
            (DeckplanHitKind::ConduitSegment, 65),
            (DeckplanHitKind::WallSegment, 30),
            (DeckplanHitKind::Submodule, 300),
        ]
    );
    for pair in hits_a.windows(2) {
        assert!(pair[0].t_enter <= pair[1].t_enter);
    }

    // Permuted input order must yield identical sorted hits.
    let dp_perm = ShipDeckplan {
        walls: dp_ordered.walls.iter().copied().rev().collect(),
        conduit_nodes: dp_ordered.conduit_nodes.iter().copied().rev().collect(),
        conduit_segments: dp_ordered.conduit_segments.iter().copied().rev().collect(),
        ..Default::default()
    };
    let hits_b = collect_deckplan_ray_hits(
        &dp_perm,
        &[
            (PersistentId(100), &sub_a_pose),
            (PersistentId(300), &sub_c_pose),
            (PersistentId(200), &sub_b_pose),
        ],
        ray,
        300.0,
    );
    assert_eq!(
        hits_a, hits_b,
        "ray hit ordering must be permutation-invariant"
    );
}

#[test]
fn kinetic_shot_severs_conduit_drops_power_damages_wall_sub_spawns_breach_and_scar() {
    let mut app = setup_sim_app(1);
    let ship_pid = PersistentId(500);
    let reactor_pid = PersistentId(901);
    let shield_pid = PersistentId(902);
    let deckplan = make_single_room_deckplan(&[("oxygen", 100.0)]);
    let ship_ent = app
        .world_mut()
        .spawn((
            ship_pid,
            make_test_hull("kinetic_target", 500.0),
            deckplan,
            ShipPowerPolicy::default(),
            SpaceTransform::default(),
            SpaceVelocity::default(),
            BezierFlightPlan::default(),
        ))
        .id();

    let _reactor_ent = app
        .world_mut()
        .spawn((
            reactor_pid,
            make_sub(ship_pid, SubmoduleCategory::Reactor, 20.0, 0.0, 100.0),
            make_pose(
                ship_pid,
                [-60.0, -30.0],
                0.0,
                DeckplanFootprint::Circle { radius: 14.0 },
                Some(101),
            ),
        ))
        .id();
    let target_sub_ent = app
        .world_mut()
        .spawn((
            shield_pid,
            make_sub(ship_pid, SubmoduleCategory::CargoBay, 0.0, 5.0, 100.0),
            make_pose(
                ship_pid,
                [20.0, 0.0],
                0.0,
                DeckplanFootprint::Rect {
                    width: 30.0,
                    height: 30.0,
                },
                Some(101),
            ),
        ))
        .id();

    // Prime power flood-fill before impact: both nodes/submodules connected and powered.
    app.update();
    let power_before = app
        .world()
        .get::<DeckplanPowerState>(ship_ent)
        .expect("power state created");
    assert!(power_before.is_submodule_powered(shield_pid));

    // Fire heavy kinetic slug from west (-140, 0) moving east (+2000, 0) through:
    // exterior wall 1004 (x=-100) -> conduit 701 (x=-60) -> submodule 902 (x=20) -> east wall 1002 (x=100).
    let proj = make_projectile(
        PersistentId(777),
        [-140.0, 0.0],
        [2000.0, 0.0],
        DamageProfile::Kinetic,
        120.0,
        0.8,
        0.8,
        1.0,
        0.0,
    );
    app.world_mut().spawn((PersistentId(800), proj));

    // Tick 1: projectile hits ship, penetrates deckplan, severs conduit 701.
    // Tick 2: deckplan_power_flood_fill_system recomputes power connectivity.
    app.update();
    app.update();

    let dp = app.world().get::<ShipDeckplan>(ship_ent).unwrap();
    assert_eq!(
        dp.conduit_segment_intact(PersistentId(701)),
        Some(false),
        "kinetic shot must sever crossed ConduitSegment 701"
    );
    let west_wall = dp
        .walls
        .iter()
        .find(|w| w.id == PersistentId(1004))
        .unwrap();
    assert!(
        west_wall.integrity < west_wall.max_integrity,
        "west exterior wall must take damage"
    );
    assert!(
        !dp.breach_nodes.is_empty(),
        "kinetic penetration must spawn a BreachNode"
    );
    assert!(
        dp.breach_nodes
            .iter()
            .all(|b| b.room_id == PersistentId(101)),
        "BreachNode must belong to enclosing room 101"
    );
    assert!(
        !dp.scar_nodes.is_empty(),
        "heavy kinetic impact must spawn at least one ScarNode"
    );
    assert!(
        dp.scar_nodes
            .iter()
            .all(|s| (1..=MAX_DEEP_SCAR_LEVEL).contains(&s.level)),
        "ScarNode level must stay in 1..=3"
    );

    let sub_after = app.world().get::<Submodule>(target_sub_ent).unwrap();
    assert!(
        sub_after.health < 100.0,
        "crossed Submodule must take damage"
    );

    let power_after = app.world().get::<DeckplanPowerState>(ship_ent).unwrap();
    assert!(
        !power_after.is_submodule_powered(shield_pid),
        "downstream submodule must lose power after conduit severing"
    );
    assert_eq!(
        deckplan_submodule_power_state(power_after, shield_pid, sub_after),
        SubmodulePowerState::Disconnected
    );
}

#[test]
fn thermal_shot_ignites_fire_gated_on_combustible_gas_and_spikes_thermal_state() {
    let fire_in_room = |gases: &[(&str, f32)]| -> (usize, f32, f32) {
        let mut app = setup_sim_app(1);
        let ship_pid = PersistentId(600);
        let sub_pid = PersistentId(950);
        let ship_ent = app
            .world_mut()
            .spawn((
                ship_pid,
                make_test_hull("thermal_target", 500.0),
                make_single_room_deckplan(gases),
                ShipPowerPolicy::default(),
                SpaceTransform::default(),
                SpaceVelocity::default(),
                BezierFlightPlan::default(),
            ))
            .id();
        let sub_ent = app
            .world_mut()
            .spawn((
                sub_pid,
                make_sub(ship_pid, SubmoduleCategory::CargoBay, 0.0, 2.0, 100.0),
                make_pose(
                    ship_pid,
                    [-20.0, 0.0],
                    0.0,
                    DeckplanFootprint::Rect {
                        width: 40.0,
                        height: 40.0,
                    },
                    Some(101),
                ),
            ))
            .id();

        let proj = make_projectile(
            PersistentId(777),
            [-140.0, 0.0],
            [2000.0, 0.0],
            DamageProfile::Thermal,
            80.0,
            0.7,
            0.35,
            1.0,
            0.0,
        );
        app.world_mut().spawn((PersistentId(801), proj));
        app.update();

        let dp = app.world().get::<ShipDeckplan>(ship_ent).unwrap();
        let sub = app.world().get::<Submodule>(sub_ent).unwrap();
        let max_fire_intensity = dp
            .fire_nodes
            .iter()
            .map(|f| f.intensity)
            .fold(0.0_f32, f32::max);
        (dp.fire_nodes.len(), max_fire_intensity, sub.thermal.heat)
    };

    let (o2_fires, o2_intensity, o2_heat) = fire_in_room(&[("oxygen", 100.0)]);
    assert!(o2_fires >= 1, "thermal hit in 100% O2 must ignite FireNode");
    assert!(
        o2_intensity > 0.0,
        "ignited FireNode must have intensity > 0"
    );
    assert!(
        o2_heat > 0.0,
        "thermal hit in O2 must spike ThermalState heat"
    );

    let (n2_fires, _, n2_heat) = fire_in_room(&[("nitrogen", 100.0)]);
    assert_eq!(
        n2_fires, 0,
        "thermal hit in non-combustible N2 must NOT ignite FireNode"
    );
    assert!(
        n2_heat > 0.0,
        "thermal hit in non-combustible N2 must still spike ThermalState heat"
    );

    let (vac_fires, _, vac_heat) = fire_in_room(&[]);
    assert_eq!(
        vac_fires, 0,
        "thermal hit in vacuum must NOT ignite FireNode"
    );
    assert!(
        vac_heat > 0.0,
        "thermal hit in vacuum must still spike ThermalState heat"
    );
}

#[test]
fn directional_shields_absorb_before_deckplan_penetration_and_bleed_through_penetrates() {
    let mut app = setup_sim_app(1);
    let ship_pid = PersistentId(700);
    let sub_pid = PersistentId(960);
    let shields = ShieldArcs::uniform(150.0, 10.0, 2.0);
    let ship_ent = app
        .world_mut()
        .spawn((
            ship_pid,
            make_test_hull("shielded_target", 500.0),
            make_single_room_deckplan(&[("oxygen", 100.0)]),
            ShipPowerPolicy::default(),
            SpaceTransform::default(),
            SpaceVelocity::default(),
            BezierFlightPlan::default(),
            shields,
        ))
        .id();
    let sub_ent = app
        .world_mut()
        .spawn((
            sub_pid,
            make_sub(ship_pid, SubmoduleCategory::CargoBay, 0.0, 1.0, 100.0),
            make_pose(
                ship_pid,
                [0.0, 0.0],
                0.0,
                DeckplanFootprint::Circle { radius: 20.0 },
                Some(101),
            ),
        ))
        .id();

    // Thermal shot hits Fore arc (+X) with zero shield bleed-through: shields absorb fully.
    let blocked = make_projectile(
        PersistentId(1),
        [140.0, 0.0],
        [-2000.0, 0.0],
        DamageProfile::Thermal,
        60.0,
        0.5,
        0.35,
        0.0,
        1.5,
    );
    app.world_mut().spawn((PersistentId(810), blocked));
    app.update();

    let shields_after_block = app.world().get::<ShieldArcs>(ship_ent).unwrap();
    assert_approx(
        shields_after_block.fore.current,
        60.0,
        1e-3,
        "fore arc drained",
    );
    assert_approx(
        shields_after_block.aft.current,
        150.0,
        1e-3,
        "aft untouched",
    );
    assert_approx(
        shields_after_block.port.current,
        150.0,
        1e-3,
        "port untouched",
    );
    assert_approx(
        shields_after_block.starboard.current,
        150.0,
        1e-3,
        "starboard untouched",
    );
    let hull_after_block = app.world().get::<ShipHull>(ship_ent).unwrap();
    assert_approx(
        hull_after_block.current_hull_hp,
        500.0,
        1e-3,
        "hull undamaged",
    );
    let dp_after_block = app.world().get::<ShipDeckplan>(ship_ent).unwrap();
    assert!(
        dp_after_block.breach_nodes.is_empty(),
        "no breaches when blocked"
    );
    assert!(
        dp_after_block.fire_nodes.is_empty(),
        "no fires when blocked"
    );
    assert!(
        dp_after_block.scar_nodes.is_empty(),
        "no scars when blocked"
    );
    assert_eq!(
        dp_after_block.conduit_segment_intact(PersistentId(701)),
        Some(true)
    );
    assert!(
        app.world().get::<Submodule>(sub_ent).unwrap().thermal.heat > 0.0,
        "shield-absorbed thermal shot applies reduced heat impulse"
    );

    // Kinetic shot with 40% shield bleed-through hits Port arc (+Y -> -Y).
    let bleed_shot = make_projectile(
        PersistentId(1),
        [0.0, 120.0],
        [0.0, -2500.0],
        DamageProfile::Kinetic,
        100.0,
        0.8,
        0.5,
        0.4,
        1.0,
    );
    app.world_mut().spawn((PersistentId(811), bleed_shot));
    app.update();

    let shields_after_bleed = app.world().get::<ShieldArcs>(ship_ent).unwrap();
    assert_approx(
        shields_after_bleed.port.current,
        90.0,
        1e-3,
        "port arc drained",
    );
    let hull_after_bleed = app.world().get::<ShipHull>(ship_ent).unwrap();
    assert_approx(
        hull_after_bleed.current_hull_hp,
        460.0,
        1e-3,
        "hull takes 40% bleed damage",
    );
    let dp_after_bleed = app.world().get::<ShipDeckplan>(ship_ent).unwrap();
    assert!(
        !dp_after_bleed.breach_nodes.is_empty(),
        "bleed-through kinetic shot breaches deckplan wall"
    );
}

#[test]
fn scar_node_escalation_1_2_3_clamped_and_caps_wall_integrity_and_conduit_reliability() {
    let mut dp = make_single_room_deckplan(&[("oxygen", 100.0)]);
    let tf = SpaceTransform::default();
    let mut next_id_raw = 5000_u64;
    let mut next_id = || {
        let id = PersistentId(next_id_raw);
        next_id_raw += 1;
        id
    };

    // Each hit pushes wall 1004 over DEEP_SCAR_STRESS_THRESHOLD (1.0) by ~1.0+ per shot.
    // Hit 1: scar_level 1
    let r1 = apply_projectile_deckplan_raycast_with_ids(
        PersistentId(1),
        &mut dp,
        &tf,
        [-100.0, 0.0],
        [1.0, 0.0],
        80.0,
        0.9,
        0.4,
        0.0,
        DamageProfile::Kinetic,
        &mut [],
        None,
        15.0,
        &mut next_id,
    );
    assert_eq!(
        r1.scar_nodes_created, 2,
        "full-hull piercing slug creates scars on both entry wall 1004 and exit wall 1002"
    );
    let wall_scar = dp
        .scar_nodes
        .iter()
        .find(|s| s.wall_segment_id == Some(PersistentId(1004)))
        .expect("scar anchored to wall 1004");
    assert_eq!(wall_scar.level, 1);
    let scar_id = wall_scar.id;

    // Reset wall integrity high to verify scar cap keeps clamping integrity downward.
    let w_mut = dp
        .walls
        .iter_mut()
        .find(|w| w.id == PersistentId(1004))
        .unwrap();
    w_mut.integrity = w_mut.max_integrity;
    let max_i = w_mut.max_integrity;

    // Hit 2: escalates same ScarNode 1 -> 2
    let r2 = apply_projectile_deckplan_raycast_with_ids(
        PersistentId(1),
        &mut dp,
        &tf,
        [-100.0, 0.0],
        [1.0, 0.0],
        80.0,
        0.9,
        0.4,
        0.0,
        DamageProfile::Kinetic,
        &mut [],
        None,
        15.0,
        &mut next_id,
    );
    assert_eq!(
        r2.scar_nodes_upgraded, 2,
        "full-hull piercing slug upgrades scars on both entry wall 1004 and exit wall 1002"
    );
    let scar2 = dp.scar_nodes.iter().find(|s| s.id == scar_id).unwrap();
    assert_eq!(scar2.level, 2);
    let w2 = dp
        .walls
        .iter()
        .find(|w| w.id == PersistentId(1004))
        .unwrap();
    assert!(
        w2.integrity <= max_i * DEEP_SCAR_INTEGRITY_CAP_MULTS[2] + 1e-4,
        "wall integrity must be capped at level 2 mult"
    );

    // Hit 3: escalates 2 -> 3
    apply_projectile_deckplan_raycast_with_ids(
        PersistentId(1),
        &mut dp,
        &tf,
        [-100.0, 0.0],
        [1.0, 0.0],
        80.0,
        0.9,
        0.4,
        0.0,
        DamageProfile::Kinetic,
        &mut [],
        None,
        15.0,
        &mut next_id,
    );
    let scar3 = dp.scar_nodes.iter().find(|s| s.id == scar_id).unwrap();
    assert_eq!(scar3.level, 3);
    let w3 = dp
        .walls
        .iter()
        .find(|w| w.id == PersistentId(1004))
        .unwrap();
    assert_eq!(w3.scar_stress, 0.0, "stress cleared at max level");
    assert!(
        w3.integrity <= max_i * DEEP_SCAR_INTEGRITY_CAP_MULTS[3] + 1e-4,
        "wall integrity must be capped at level 3 mult"
    );

    // Hit 4: massive hit stays clamped at 3 (no overflow, no duplicate wall scar).
    let r4 = apply_projectile_deckplan_raycast_with_ids(
        PersistentId(1),
        &mut dp,
        &tf,
        [-100.0, 0.0],
        [1.0, 0.0],
        200.0,
        1.0,
        2.0,
        0.0,
        DamageProfile::Kinetic,
        &mut [],
        None,
        15.0,
        &mut next_id,
    );
    assert_eq!(r4.scars_inflicted, 0);
    let wall_scars: Vec<&ScarNode> = dp
        .scar_nodes
        .iter()
        .filter(|s| s.wall_segment_id == Some(PersistentId(1004)))
        .collect();
    assert_eq!(wall_scars.len(), 1);
    assert_eq!(wall_scars[0].level, MAX_DEEP_SCAR_LEVEL);

    // Verify nearby level-3 ScarNode lowers conduit sever threshold by DEEP_SCAR_CONDUIT_RELIABILITY_MULTS[3].
    let mut dp_scar_conduit = ShipDeckplan {
        conduit_nodes: vec![
            make_node(1, [0.0, -30.0], None, None),
            make_node(2, [0.0, 30.0], None, None),
        ],
        conduit_segments: vec![make_seg(50, 1, 2, true)],
        scar_nodes: vec![ScarNode {
            id: PersistentId(88),
            pos: [0.0, 0.0],
            radius: 25.0,
            level: 3,
            wall_segment_id: None,
            submodule_id: None,
        }],
        ..Default::default()
    };
    // Energy = 2.0 is below baseline KINETIC_CONDUIT_SEVER_THRESHOLD (4.0),
    // but above 4.0 * 0.25 (1.0) because of the level-3 scar!
    assert_approx(
        DEEP_SCAR_CONDUIT_RELIABILITY_MULTS[3],
        0.25,
        1e-6,
        "lv3 mult",
    );
    let rc = apply_projectile_deckplan_raycast(
        PersistentId(1),
        &mut dp_scar_conduit,
        &tf,
        [-20.0, 0.0],
        [1.0, 0.0],
        2.0,
        0.5,
        0.0,
        0.0,
        DamageProfile::Kinetic,
        &mut [],
        None,
        15.0,
    );
    assert_eq!(rc.conduits_severed, 1);
    assert_eq!(
        dp_scar_conduit.conduit_segment_intact(PersistentId(50)),
        Some(false)
    );

    // Heavy submodule hit spawns ScarNode anchored to submodule and clamps at 3.
    let sub_pid = PersistentId(902);
    let mut sub = make_sub(
        PersistentId(1),
        SubmoduleCategory::CargoBay,
        0.0,
        1.0,
        100.0,
    );
    let sub_pose = make_pose(
        PersistentId(1),
        [0.0, 0.0],
        0.0,
        DeckplanFootprint::Circle { radius: 20.0 },
        None,
    );
    let mut dp_sub = ShipDeckplan::default();
    let rs = apply_projectile_deckplan_raycast(
        PersistentId(1),
        &mut dp_sub,
        &tf,
        [-40.0, 0.0],
        [1.0, 0.0],
        150.0,
        1.0,
        2.0,
        0.0,
        DamageProfile::Kinetic,
        &mut [(sub_pid, &sub_pose, &mut sub)],
        None,
        15.0,
    );
    assert_eq!(rs.scar_nodes_created, 1);
    assert_eq!(dp_sub.scar_nodes[0].submodule_id, Some(sub_pid));
    assert_eq!(dp_sub.scar_nodes[0].level, 3);
}

#[test]
fn determinism_across_1x_4x_16x_sim_clock_speeds() {
    #[derive(Debug, PartialEq)]
    struct Snapshot {
        hull_hp: f32,
        shields: [f32; 4],
        walls: Vec<(u64, f32, f32)>,
        conduits: Vec<(u64, bool)>,
        breaches: Vec<(u64, u64, f32)>,
        fires: Vec<(u64, u64, f32)>,
        scars: Vec<(u64, u8, Option<u64>, Option<u64>)>,
        sub_hp: f32,
        sub_heat: f32,
    }

    let run_at_speed = |speed: u8, ticks: usize| -> Snapshot {
        let mut app = setup_sim_app(speed);
        let ship_pid = PersistentId(500);
        let sub_pid = PersistentId(902);
        let ship_ent = app
            .world_mut()
            .spawn((
                ship_pid,
                make_test_hull("det_hull", 500.0),
                make_single_room_deckplan(&[("oxygen", 100.0)]),
                ShipPowerPolicy::default(),
                SpaceTransform {
                    x: 10.0,
                    y: -5.0,
                    rotation: FRAC_PI_2 * 0.25,
                },
                SpaceVelocity::default(),
                BezierFlightPlan::default(),
                ShieldArcs::uniform(40.0, 5.0, 1.0),
            ))
            .id();
        let sub_ent = app
            .world_mut()
            .spawn((
                sub_pid,
                make_sub(ship_pid, SubmoduleCategory::CargoBay, 0.0, 2.0, 100.0),
                make_pose(
                    ship_pid,
                    [0.0, 0.0],
                    0.0,
                    DeckplanFootprint::Circle { radius: 22.0 },
                    Some(101),
                ),
            ))
            .id();

        // Spawn two projectiles (kinetic + thermal) hitting in exact order.
        let p_kin = make_projectile(
            PersistentId(77),
            [-140.0, -55.0],
            [1600.0, 620.0],
            DamageProfile::Kinetic,
            110.0,
            0.85,
            0.65,
            0.6,
            1.0,
        );
        let p_thm = make_projectile(
            PersistentId(77),
            [160.0, 45.0],
            [-1500.0, -580.0],
            DamageProfile::Thermal,
            95.0,
            0.75,
            0.4,
            0.5,
            1.2,
        );
        app.world_mut().spawn((PersistentId(850), p_kin));
        app.world_mut().spawn((PersistentId(851), p_thm));

        for _ in 0..ticks {
            app.update();
        }

        let hull = app.world().get::<ShipHull>(ship_ent).unwrap();
        let sh = app.world().get::<ShieldArcs>(ship_ent).unwrap();
        let dp = app.world().get::<ShipDeckplan>(ship_ent).unwrap();
        let sub = app.world().get::<Submodule>(sub_ent).unwrap();

        // Raycast-owned fields + fire IDs/rooms match bit-identically across 1x, 4x, and 16x.
        // (`fire_nodes.intensity` is subsequently stepped by `deckplan_interior_simulation_system`
        // on per-tick batch boundaries; exact fire ignition intensity determinism across 1x/4x/16x
        // is verified separately in `space_flight_deckplan_ignition_deterministic_across_1x_4x_16x`.)
        Snapshot {
            hull_hp: hull.current_hull_hp,
            shields: [
                sh.fore.current,
                sh.aft.current,
                sh.port.current,
                sh.starboard.current,
            ],
            walls: dp
                .walls
                .iter()
                .map(|w| (w.id.0, w.integrity, w.scar_stress))
                .collect(),
            conduits: dp
                .conduit_segments
                .iter()
                .map(|c| (c.id.0, c.intact))
                .collect(),
            breaches: dp
                .breach_nodes
                .iter()
                .map(|b| (b.id.0, b.room_id.0, b.severity))
                .collect(),
            fires: dp
                .fire_nodes
                .iter()
                .map(|f| (f.id.0, f.room_id.0, 0.0))
                .collect(),
            scars: dp
                .scar_nodes
                .iter()
                .map(|s| {
                    (
                        s.id.0,
                        s.level,
                        s.wall_segment_id.map(|p| p.0),
                        s.submodule_id.map(|p| p.0),
                    )
                })
                .collect(),
            sub_hp: sub.health,
            sub_heat: sub.thermal.heat,
        }
    };

    // Total simulated duration = 16 / 32 = 0.5s across all speeds.
    let s1 = run_at_speed(1, 16);
    let s4 = run_at_speed(4, 4);
    let s16 = run_at_speed(16, 1);
    assert_eq!(s1, s4, "1x and 4x results must match identically");
    assert_eq!(s1, s16, "1x and 16x results must match identically");
    assert!(!s1.breaches.is_empty());
    assert!(!s1.scars.is_empty());
    assert!(!s1.fires.is_empty());
}

#[test]
fn space_flight_deckplan_ignition_deterministic_across_1x_4x_16x() {
    type IgnitionResult = (Vec<(u64, u64, f32)>, Vec<(u64, u8)>);
    let run_isolated = |speed: u8, ticks: usize| -> IgnitionResult {
        let mut app = App::new();
        let fixed_dt = Duration::from_secs_f64(1.0 / 32.0);
        app.add_plugins(MinimalPlugins)
            .insert_resource(Time::<Fixed>::from_duration(fixed_dt))
            .insert_resource(TimeUpdateStrategy::ManualDuration(fixed_dt))
            .insert_resource(SimClock {
                paused: false,
                speed_multiplier: speed,
                total_elapsed_seconds: 0.0,
            })
            .init_resource::<SpaceFlightConfig>()
            .init_resource::<PersistentIdGenerator>()
            .add_systems(FixedUpdate, space_flight_system);
        // Prime Bevy's Time<Fixed> virtual clock before spawning projectiles.
        app.update();

        let ship_a = PersistentId(500);
        let ship_b = PersistentId(501);
        let ent_a = app
            .world_mut()
            .spawn((
                ship_a,
                make_test_hull("det_a", 500.0),
                make_single_room_deckplan(&[("oxygen", 100.0)]),
                SpaceTransform::default(),
                SpaceVelocity::default(),
                BezierFlightPlan::default(),
            ))
            .id();
        let ent_b = app
            .world_mut()
            .spawn((
                ship_b,
                make_test_hull("det_b", 500.0),
                make_single_room_deckplan(&[("oxygen", 100.0)]),
                SpaceTransform {
                    x: 400.0,
                    y: 0.0,
                    rotation: 0.0,
                },
                SpaceVelocity::default(),
                BezierFlightPlan::default(),
            ))
            .id();
        app.world_mut().spawn((
            PersistentId(900),
            make_projectile(
                PersistentId(1),
                [-140.0, 0.0],
                [2000.0, 0.0],
                DamageProfile::Thermal,
                80.0,
                0.7,
                0.5,
                1.0,
                0.0,
            ),
        ));
        app.world_mut().spawn((
            PersistentId(901),
            make_projectile(
                PersistentId(1),
                [260.0, 0.0],
                [2000.0, 0.0],
                DamageProfile::Kinetic,
                110.0,
                0.8,
                0.6,
                1.0,
                0.0,
            ),
        ));
        for _ in 0..ticks {
            app.update();
        }
        let dp_a = app.world().get::<ShipDeckplan>(ent_a).unwrap();
        let dp_b = app.world().get::<ShipDeckplan>(ent_b).unwrap();
        let fires = dp_a
            .fire_nodes
            .iter()
            .chain(dp_b.fire_nodes.iter())
            .map(|f| (f.id.0, f.room_id.0, f.intensity))
            .collect();
        let scars = dp_a
            .scar_nodes
            .iter()
            .chain(dp_b.scar_nodes.iter())
            .map(|s| (s.id.0, s.level))
            .collect();
        (fires, scars)
    };

    let r1 = run_isolated(1, 16);
    let r4 = run_isolated(4, 4);
    let r16 = run_isolated(16, 1);
    assert_eq!(r1, r4, "isolated fire ignition & scar IDs match 1x vs 4x");
    assert_eq!(r1, r16, "isolated fire ignition & scar IDs match 1x vs 16x");
    assert!(!r1.0.is_empty());
    assert!(!r1.1.is_empty());
}

#[test]
fn starter_ships_helios_spine_sever_vs_aegis_redundant_loop() {
    let registry = DataRegistry::load_from_dir("assets/data").expect("assets/data valid");

    // 1. Helios Gladius Mk.I: single spine conduit 8003 at y=0, x in [24, 128].
    //    Severing it from the port side disconnects nose finisher cannon (9510), helm (9511),
    //    fire control (9512), and PD turret (9507).
    let mut app_helios = setup_sim_app(1);
    app_helios.insert_resource(registry.clone());
    let (helios_ent, helios_subs) = spawn_real_deckplan_ship(
        &mut app_helios,
        &registry,
        "helios_gladius_mk1",
        PersistentId(1000),
        SpaceTransform::default(),
    );
    app_helios.update();
    assert!(
        app_helios
            .world()
            .get::<DeckplanPowerState>(helios_ent)
            .unwrap()
            .is_submodule_powered(PersistentId(9511))
    );

    let helios_shot = make_projectile(
        PersistentId(42),
        [76.0, 260.0],
        [0.0, -5000.0],
        DamageProfile::Kinetic,
        140.0,
        0.9,
        0.5,
        1.0,
        0.0,
    );
    app_helios
        .world_mut()
        .spawn((PersistentId(2000), helios_shot));
    app_helios.update();
    app_helios.update();

    let h_dp = app_helios.world().get::<ShipDeckplan>(helios_ent).unwrap();
    assert_eq!(
        h_dp.conduit_segment_intact(PersistentId(8003)),
        Some(false),
        "Helios spine conduit 8003 must be severed"
    );
    let h_power = app_helios
        .world()
        .get::<DeckplanPowerState>(helios_ent)
        .unwrap();
    let helm_sub = app_helios
        .world()
        .get::<Submodule>(helios_subs[&9511])
        .unwrap();
    assert_eq!(
        deckplan_submodule_power_state(h_power, PersistentId(9511), helm_sub),
        SubmodulePowerState::Disconnected,
        "Helios helm (9511) must lose power when spine conduit 8003 is severed"
    );
    assert!(!h_power.is_submodule_powered(PersistentId(9510)));
    assert!(!h_power.is_submodule_powered(PersistentId(9512)));
    assert!(!h_power.is_submodule_powered(PersistentId(9507)));

    // 2. Aegis Mule Mk.I: redundant loop — severing the center rail conduit 7015 (and port rail
    //    7008) while the starboard rail remains intact keeps Dorsal Turret (9007) and Bridge
    //    (9010, 9011) energized via the starboard redundant bus.
    let mut app_aegis = setup_sim_app(1);
    app_aegis.insert_resource(registry.clone());
    let (aegis_ent, _) = spawn_real_deckplan_ship(
        &mut app_aegis,
        &registry,
        "aegis_mule_mk1",
        PersistentId(1001),
        SpaceTransform::default(),
    );
    app_aegis.update();

    let aegis_shot = make_projectile(
        PersistentId(42),
        [-20.0, 220.0],
        [0.0, -5000.0],
        DamageProfile::Kinetic,
        16.0,
        0.95,
        0.5,
        1.0,
        0.0,
    );
    app_aegis
        .world_mut()
        .spawn((PersistentId(2001), aegis_shot));
    app_aegis.update();
    app_aegis.update();

    let a_dp = app_aegis.world().get::<ShipDeckplan>(aegis_ent).unwrap();
    assert_eq!(
        a_dp.conduit_segment_intact(PersistentId(7015)),
        Some(false),
        "Aegis center rail conduit 7015 must be severed"
    );
    assert_eq!(
        a_dp.conduit_segment_intact(PersistentId(7012)),
        Some(true),
        "Aegis starboard rail conduit 7012 must remain intact to carry redundant power"
    );
    let a_power = app_aegis
        .world()
        .get::<DeckplanPowerState>(aegis_ent)
        .unwrap();
    assert!(
        a_power.is_submodule_powered(PersistentId(9007)),
        "Aegis dorsal turret must remain powered via redundant starboard loop"
    );
    assert!(
        a_power.is_submodule_powered(PersistentId(9010)),
        "Aegis helm must remain powered via redundant starboard loop"
    );
}

#[test]
fn degenerate_inputs_and_missing_id_gen_are_panic_free() {
    let tf = SpaceTransform::default();

    // Helper checks.
    assert!(world_to_deckplan_ray([f64::NAN, 0.0], [1.0, 0.0], &tf).is_none());
    assert!(world_to_deckplan_ray([0.0, 0.0], [0.0, 0.0], &tf).is_none());
    assert!(
        ray_circle_intersect(
            Ray2D {
                origin: [0.0, 0.0],
                dir: [1.0, 0.0],
            },
            100.0,
            PersistentId(1),
            [10.0, 0.0],
            0.0,
        )
        .is_none()
    );
    assert!(
        segment_intersects_hull_polygon([0.0, 0.0], [10.0, 0.0], &tf, &ShipDeckplan::default())
            .is_none()
    );

    // Zero-length wall/conduit, dangling node, duplicate IDs, non-positive footprints.
    let mut dp = ShipDeckplan {
        walls: vec![
            WallSegment::new(PersistentId(10), [5.0, 5.0], [5.0, 5.0], true),
            WallSegment::new(PersistentId(11), [10.0, -20.0], [10.0, 20.0], true),
            WallSegment::new(PersistentId(11), [20.0, -20.0], [20.0, 20.0], true),
        ],
        conduit_nodes: vec![
            make_node(1, [0.0, 0.0], None, None),
            make_node(2, [f32::NAN, 0.0], None, None),
        ],
        conduit_segments: vec![
            make_seg(30, 1, 1, true),
            make_seg(31, 1, 999, true),
            make_seg(32, 1, 2, true),
        ],
        ..Default::default()
    };
    let mut sub_bad_rect = make_sub(PersistentId(1), SubmoduleCategory::CargoBay, 0.0, 0.0, 50.0);
    let mut sub_bad_circle = make_sub(PersistentId(1), SubmoduleCategory::CargoBay, 0.0, 0.0, 50.0);
    let pose_bad_rect = make_pose(
        PersistentId(1),
        [15.0, 0.0],
        0.0,
        DeckplanFootprint::Rect {
            width: 0.0,
            height: -5.0,
        },
        None,
    );
    let pose_bad_circle = make_pose(
        PersistentId(1),
        [15.0, 0.0],
        0.0,
        DeckplanFootprint::Circle { radius: -3.0 },
        None,
    );

    // Non-finite energy / direction / zero ray -> safe empty report.
    let empty_report = apply_projectile_deckplan_raycast(
        PersistentId(1),
        &mut dp,
        &tf,
        [0.0, 0.0],
        [0.0, 0.0],
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
        DamageProfile::Kinetic,
        &mut [
            (PersistentId(1), &pose_bad_rect, &mut sub_bad_rect),
            (PersistentId(2), &pose_bad_circle, &mut sub_bad_circle),
        ],
        None,
        f32::NAN,
    );
    assert_eq!(empty_report.hits_resolved, 0);

    // Valid ray hits deduplicated wall 11 once; ignores zero-length/dangling/bad-footprint targets.
    let report = apply_projectile_deckplan_raycast(
        PersistentId(1),
        &mut dp,
        &tf,
        [0.0, 0.0],
        [1.0, 0.0],
        50.0,
        0.5,
        0.35,
        0.0,
        DamageProfile::Kinetic,
        &mut [
            (PersistentId(1), &pose_bad_rect, &mut sub_bad_rect),
            (PersistentId(2), &pose_bad_circle, &mut sub_bad_circle),
        ],
        None,
        15.0,
    );
    assert_eq!(report.walls_damaged, vec![PersistentId(11)]);
    assert!(report.submodules_damaged.is_empty());
    assert_eq!(report.conduits_severed, 0);

    // Missing PersistentIdGenerator resource inside space_flight_system must not panic.
    let mut app = App::new();
    let fixed_dt = Duration::from_secs_f64(1.0 / 32.0);
    app.add_plugins(MinimalPlugins)
        .insert_resource(Time::<Fixed>::from_duration(fixed_dt))
        .insert_resource(TimeUpdateStrategy::ManualDuration(fixed_dt))
        .insert_resource(SimClock {
            paused: false,
            speed_multiplier: 1,
            total_elapsed_seconds: 0.0,
        })
        .init_resource::<SpaceFlightConfig>()
        .add_systems(FixedUpdate, space_flight_system);
    // Prime Bevy's Time<Fixed> clock before firing.
    app.update();
    let ship_pid = PersistentId(999);
    let ship_ent = app
        .world_mut()
        .spawn((
            ship_pid,
            make_test_hull("no_id_gen", 500.0),
            make_single_room_deckplan(&[("oxygen", 100.0)]),
            SpaceTransform::default(),
            SpaceVelocity::default(),
            BezierFlightPlan::default(),
        ))
        .id();
    let proj = make_projectile(
        PersistentId(1),
        [-140.0, 0.0],
        [2000.0, 0.0],
        DamageProfile::Kinetic,
        120.0,
        0.8,
        0.8,
        1.0,
        0.0,
    );
    app.world_mut().spawn((PersistentId(888), proj));
    app.update();

    let dp_after = app.world().get::<ShipDeckplan>(ship_ent).unwrap();
    assert!(!dp_after.breach_nodes.is_empty());
    assert!(!dp_after.scar_nodes.is_empty());
}

#[test]
fn translated_and_rotated_deckplan_always_hits_entry_exterior_wall_first() {
    // Test multiple arbitrary non-axis-aligned ship transforms & local entry walls.
    // Wall 1004: west (-100, -60..60), Wall 1002: east (+100, -60..60),
    // Wall 1001: starboard/south (-100..100, -60), Wall 1003: port/north (-100..100, +60).
    type EntryWallCase = (f64, f64, f32, [f32; 2], [f32; 2], u64);
    let cases: &[EntryWallCase] = &[
        (317.3, -184.7, 0.43, [-140.0, 12.0], [1.0, -0.08], 1004),
        (-250.5, 412.2, 1.19, [145.0, -18.0], [-1.0, 0.12], 1002),
        (1024.0, 512.0, -2.31, [20.0, 110.0], [-0.15, -1.0], 1003),
        (-812.4, -333.9, 2.74, [-25.0, -110.0], [0.1, 1.0], 1001),
        (
            45.1,
            88.9,
            std::f32::consts::FRAC_PI_4,
            [-140.0, 0.0],
            [1.0, 0.0],
            1004,
        ),
    ];

    for &(sx, sy, rot, local_start, local_dir, expected_entry_wall) in cases {
        let (sin_r, cos_r) = f64::from(rot).sin_cos();
        let to_world = |p: [f32; 2]| -> [f64; 2] {
            [
                sx + f64::from(p[0]) * cos_r - f64::from(p[1]) * sin_r,
                sy + f64::from(p[0]) * sin_r + f64::from(p[1]) * cos_r,
            ]
        };
        let dir_world = |d: [f32; 2]| -> [f32; 2] {
            let len = f64::from(d[0]).hypot(f64::from(d[1]));
            let (nx, ny) = (f64::from(d[0]) / len, f64::from(d[1]) / len);
            [
                (nx * cos_r - ny * sin_r) as f32,
                (nx * sin_r + ny * cos_r) as f32,
            ]
        };

        let w_start = to_world(local_start);
        let w_dir = dir_world(local_dir);
        let speed = 5000.0_f32;

        // 1. Low-energy shot (damage 15 < armor 25) must be stopped by the entry exterior wall:
        //    only armor chip damage on expected_entry_wall, zero breach/scar/conduit/submodule hits.
        let mut app_low = setup_sim_app(1);
        let ship_pid = PersistentId(400);
        let sub_pid = PersistentId(902);
        let ship_ent = app_low
            .world_mut()
            .spawn((
                ship_pid,
                make_test_hull("rot_low", 500.0),
                make_single_room_deckplan(&[("oxygen", 100.0)]),
                SpaceTransform {
                    x: sx,
                    y: sy,
                    rotation: rot,
                },
                SpaceVelocity::default(),
                BezierFlightPlan::default(),
            ))
            .id();
        let sub_ent = app_low
            .world_mut()
            .spawn((
                sub_pid,
                make_sub(ship_pid, SubmoduleCategory::CargoBay, 0.0, 1.0, 100.0),
                make_pose(
                    ship_pid,
                    [0.0, 0.0],
                    0.0,
                    DeckplanFootprint::Circle { radius: 22.0 },
                    Some(101),
                ),
            ))
            .id();
        app_low.world_mut().spawn((
            PersistentId(700),
            make_projectile(
                PersistentId(1),
                w_start,
                [w_dir[0] * speed, w_dir[1] * speed],
                DamageProfile::Kinetic,
                15.0,
                0.0,
                0.5,
                1.0,
                0.0,
            ),
        ));
        app_low.update();

        let dp_low = app_low.world().get::<ShipDeckplan>(ship_ent).unwrap();
        let entry_w_low = dp_low
            .walls
            .iter()
            .find(|w| w.id == PersistentId(expected_entry_wall))
            .unwrap();
        assert_approx(
            entry_w_low.integrity,
            entry_w_low.max_integrity - 15.0 * 0.25,
            1e-3,
            "low-energy shot applies only armor chip to entry wall",
        );
        for other_w in dp_low
            .walls
            .iter()
            .filter(|w| w.id != PersistentId(expected_entry_wall))
        {
            assert_approx(
                other_w.integrity,
                other_w.max_integrity,
                1e-4,
                "other walls untouched when entry wall stops shot",
            );
        }
        assert!(
            dp_low.breach_nodes.is_empty(),
            "armor-stopped shot must not breach interior"
        );
        assert!(
            dp_low.scar_nodes.is_empty(),
            "armor-stopped shot must not spawn scars"
        );
        assert_eq!(
            dp_low.conduit_segment_intact(PersistentId(701)),
            Some(true),
            "armor-stopped shot must not sever conduit"
        );
        assert_approx(
            app_low.world().get::<Submodule>(sub_ent).unwrap().health,
            100.0,
            1e-4,
            "armor-stopped shot must not damage interior submodule",
        );

        // 2. High-energy piercing shot must damage expected_entry_wall with armor reduction
        //    and anchor a BreachNode + ScarNode to that exact entry exterior wall.
        let mut app_high = setup_sim_app(1);
        let ship_ent_h = app_high
            .world_mut()
            .spawn((
                ship_pid,
                make_test_hull("rot_high", 500.0),
                make_single_room_deckplan(&[("oxygen", 100.0)]),
                SpaceTransform {
                    x: sx,
                    y: sy,
                    rotation: rot,
                },
                SpaceVelocity::default(),
                BezierFlightPlan::default(),
            ))
            .id();
        app_high.world_mut().spawn((
            PersistentId(701),
            make_projectile(
                PersistentId(1),
                w_start,
                [w_dir[0] * speed, w_dir[1] * speed],
                DamageProfile::Kinetic,
                110.0,
                0.7,
                0.6,
                1.0,
                0.0,
            ),
        ));
        app_high.update();

        let dp_high = app_high.world().get::<ShipDeckplan>(ship_ent_h).unwrap();
        let entry_w_high = dp_high
            .walls
            .iter()
            .find(|w| w.id == PersistentId(expected_entry_wall))
            .unwrap();
        assert!(
            entry_w_high.integrity < entry_w_high.max_integrity,
            "piercing shot must damage entry exterior wall {expected_entry_wall} at ({sx}, {sy}, rot={rot})"
        );
        assert!(
            dp_high
                .breach_nodes
                .iter()
                .any(|b| b.wall_segment_id == Some(PersistentId(expected_entry_wall))),
            "piercing shot must breach entry exterior wall {expected_entry_wall} at ({sx}, {sy}, rot={rot})"
        );
        assert!(
            dp_high
                .scar_nodes
                .iter()
                .any(|s| s.wall_segment_id == Some(PersistentId(expected_entry_wall))),
            "piercing shot must scar entry exterior wall {expected_entry_wall} at ({sx}, {sy}, rot={rot})"
        );
    }
}
