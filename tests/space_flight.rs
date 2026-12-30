use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    BezierFlightPlan, BezierSegment, CrewExertion, CrewLocation, CrewMember, CrewOrder, CrewRank,
    Department, FacingMode, GridPos, GridSize, PersistentId, ShipHull, ShipInteriorGrid, ShipTile,
    SkillType, SpaceTransform, SpaceVelocity, Submodule, SubmoduleCategory, TileKind,
};
use project_horizon::resources::{DataRegistry, PersistentIdGenerator, SimClock};
use project_horizon::systems::{
    AssignCrewOrder, BezierWaypoint, ClearBezierFlightPlan, SetBezierFlightPlan, SetSimClock,
    SimPlugin, SpaceFlightConfig, compute_ship_thrust_authority, piloting_skill_multiplier,
    resolve_station_manning, spawn_ship, step_ship_space_flight,
};
use project_horizon::ui::{UiPlugin, format_crew_order_label, order_visual_spec};
use std::collections::HashMap;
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
    // Step once to run Startup systems and initial FixedUpdate power flood fill.
    app.update();
    app
}

fn starter_ship_entity(app: &mut App) -> (Entity, PersistentId) {
    let mut q = app
        .world_mut()
        .query_filtered::<(Entity, &PersistentId), With<ShipHull>>();
    let (e, pid) = q.single(app.world()).expect("single starter ship");
    (e, *pid)
}

fn find_submodule_by_category(
    app: &mut App,
    ship_pid: PersistentId,
    cat: SubmoduleCategory,
) -> (Entity, PersistentId, Submodule) {
    let mut q = app
        .world_mut()
        .query::<(Entity, &PersistentId, &Submodule)>();
    q.iter(app.world())
        .find(|(_, _, sub)| sub.ship_id == ship_pid && sub.category == cat)
        .map(|(e, pid, sub)| (e, *pid, sub.clone()))
        .unwrap_or_else(|| panic!("expected submodule of category {cat:?} on ship {ship_pid:?}"))
}

fn find_crew_by_department(
    app: &mut App,
    dept: Department,
) -> (Entity, PersistentId, CrewMember, CrewLocation) {
    let mut q = app
        .world_mut()
        .query::<(Entity, &PersistentId, &CrewMember, &CrewLocation)>();
    q.iter(app.world())
        .find(|(_, _, member, _)| member.department == dept)
        .map(|(e, pid, m, loc)| (e, *pid, m.clone(), loc.clone()))
        .unwrap_or_else(|| panic!("expected crew in department {dept:?}"))
}

#[test]
fn flight_components_ron_bincode_round_trip_and_legacy_defaults() {
    let tf = SpaceTransform {
        x: 1234.5,
        y: -987.25,
        rotation: 1.25,
    };
    let vel = SpaceVelocity {
        vx: 85.5,
        vy: -42.0,
        angular_vel: 0.75,
    };
    let plan = BezierFlightPlan {
        segments: vec![BezierSegment {
            p0: [0.0, 0.0],
            c1: [50.0, 0.0],
            c2: [100.0, 100.0],
            p1: [150.0, 100.0],
            target_speed: 120.0,
        }],
        facing_mode: FacingMode::LockTargetBearing(Some(PersistentId(99))),
        active_segment: 0,
        segment_t: 0.35,
    };
    let order = CrewOrder::ManStation(PersistentId(42));

    let tf_ron = ron::to_string(&tf).expect("SpaceTransform RON");
    assert_eq!(ron::from_str::<SpaceTransform>(&tf_ron).unwrap(), tf);
    let vel_ron = ron::to_string(&vel).expect("SpaceVelocity RON");
    assert_eq!(ron::from_str::<SpaceVelocity>(&vel_ron).unwrap(), vel);
    let plan_ron = ron::to_string(&plan).expect("BezierFlightPlan RON");
    assert_eq!(ron::from_str::<BezierFlightPlan>(&plan_ron).unwrap(), plan);
    let order_ron = ron::to_string(&order).expect("CrewOrder::ManStation RON");
    assert_eq!(ron::from_str::<CrewOrder>(&order_ron).unwrap(), order);

    let bin_cfg = bincode::config::standard();
    let tf_bin = bincode::serde::encode_to_vec(tf, bin_cfg).expect("SpaceTransform bincode");
    let (tf_dec, _): (SpaceTransform, usize) =
        bincode::serde::decode_from_slice(&tf_bin, bin_cfg).unwrap();
    assert_eq!(tf_dec, tf);

    let vel_bin = bincode::serde::encode_to_vec(vel, bin_cfg).expect("SpaceVelocity bincode");
    let (vel_dec, _): (SpaceVelocity, usize) =
        bincode::serde::decode_from_slice(&vel_bin, bin_cfg).unwrap();
    assert_eq!(vel_dec, vel);

    let plan_bin = bincode::serde::encode_to_vec(&plan, bin_cfg).expect("BezierFlightPlan bincode");
    let (plan_dec, _): (BezierFlightPlan, usize) =
        bincode::serde::decode_from_slice(&plan_bin, bin_cfg).unwrap();
    assert_eq!(plan_dec, plan);

    let order_bin = bincode::serde::encode_to_vec(&order, bin_cfg).expect("CrewOrder bincode");
    let (order_dec, _): (CrewOrder, usize) =
        bincode::serde::decode_from_slice(&order_bin, bin_cfg).unwrap();
    assert_eq!(order_dec, order);

    // Legacy partial RON uses #[serde(default)] cleanly.
    let legacy_tf: SpaceTransform = ron::from_str("(x: 10.0)").expect("legacy SpaceTransform");
    assert_eq!(legacy_tf.x, 10.0);
    assert_eq!(legacy_tf.y, 0.0);
    assert_eq!(legacy_tf.rotation, 0.0);

    let legacy_plan: BezierFlightPlan = ron::from_str("()").expect("legacy BezierFlightPlan");
    assert!(legacy_plan.segments.is_empty());
    assert_eq!(legacy_plan.facing_mode, FacingMode::FollowTangent);
    assert_eq!(legacy_plan.active_segment, 0);
    assert_eq!(legacy_plan.segment_t, 0.0);
}

#[test]
fn ships_spawn_with_flight_components_and_ui_handles_man_station() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.update();

    let mut q = app.world_mut().query::<(
        &ShipHull,
        &SpaceTransform,
        &SpaceVelocity,
        &BezierFlightPlan,
    )>();
    let (hull, tf, vel, plan) = q.single(app.world()).expect("starter ship flight state");
    assert_eq!(hull.hull_id, "aegis_mule_mk1");
    assert_eq!(*tf, SpaceTransform::default());
    assert_eq!(*vel, SpaceVelocity::default());
    assert!(!plan.is_active());

    // Compile-safe ADR-009 UI placeholder checks for CrewOrder::ManStation.
    let label = format_crew_order_label(&CrewOrder::ManStation(PersistentId(12)));
    assert!(!label.is_empty());
    assert_eq!(
        order_visual_spec(&CrewOrder::ManStation(PersistentId(12))),
        None
    );
}

#[test]
fn set_and_clear_bezier_flight_plan_enforce_c1_entry_tangent_and_joint_continuity() {
    let mut app = setup_sim_app(false, 1);
    let (ship_entity, _) = starter_ship_entity(&mut app);

    // Give ship a +Y velocity while facing +X (rotation = 0.0) to prove C1 comes from velocity.
    {
        let mut vel = app
            .world_mut()
            .get_mut::<SpaceVelocity>(ship_entity)
            .unwrap();
        vel.vx = 0.0;
        vel.vy = 120.0;
    }

    app.world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            ship_entity,
            vec![
                BezierWaypoint {
                    pos: [240.0, 240.0],
                    target_speed: 140.0,
                },
                BezierWaypoint {
                    pos: [520.0, 120.0],
                    target_speed: 90.0,
                },
            ],
            FacingMode::FollowTangent,
        ));
    app.update();

    let plan = app
        .world()
        .get::<BezierFlightPlan>(ship_entity)
        .unwrap()
        .clone();
    assert_eq!(plan.segments.len(), 2);
    assert!(plan.is_active());
    assert_eq!(plan.active_segment, 0);

    // Verify C1 entry tangent aligns with initial velocity (0, 120) -> (+Y direction).
    let entry_deriv = plan.segments[0].derivative(0.0);
    let entry_dot = entry_deriv[0] * 0.0 + entry_deriv[1] * 120.0;
    let entry_cross = entry_deriv[0] * 120.0 - entry_deriv[1] * 0.0;
    assert!(
        entry_dot > 100.0,
        "entry tangent {entry_deriv:?} must point along velocity +Y"
    );
    assert!(
        entry_cross.abs() < 1e-2,
        "entry tangent {entry_deriv:?} must be collinear with velocity +Y (cross={entry_cross})"
    );

    // Verify C0 and C1 continuity across the waypoint joint.
    assert_eq!(plan.segments[0].p1, plan.segments[1].p0);
    let out_deriv = plan.segments[0].derivative(1.0);
    let in_deriv = plan.segments[1].derivative(0.0);
    assert!(
        (out_deriv[0] - in_deriv[0]).abs() < 1e-2 && (out_deriv[1] - in_deriv[1]).abs() < 1e-2,
        "joint derivatives must match for C1 continuity: out={out_deriv:?}, in={in_deriv:?}"
    );

    // ClearBezierFlightPlan aborts the route.
    app.world_mut()
        .write_message(ClearBezierFlightPlan { ship_entity });
    app.update();
    let cleared = app.world().get::<BezierFlightPlan>(ship_entity).unwrap();
    assert!(!cleared.is_active());
    assert!(cleared.segments.is_empty());

    // Idle flight-assist damping brings residual velocity toward 0 when route is cleared.
    for _ in 0..128 {
        app.update();
    }
    let damped_vel = app.world().get::<SpaceVelocity>(ship_entity).unwrap();
    let speed = (damped_vel.vx * damped_vel.vx + damped_vel.vy * damped_vel.vy).sqrt();
    assert!(
        speed < 2.0,
        "idle flight-assist damping should brake velocity near 0, got speed={speed}"
    );
}

#[test]
fn bezier_autopilot_follows_curve_speed_targets_and_lock_target_bearing() {
    let mut app = setup_sim_app(false, 1);
    let (ship_entity, _) = starter_ship_entity(&mut app);

    // Plot a smooth curved route turning from +X toward +Y.
    app.world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            ship_entity,
            vec![
                BezierWaypoint {
                    pos: [180.0, 40.0],
                    target_speed: 140.0,
                },
                BezierWaypoint {
                    pos: [320.0, 180.0],
                    target_speed: 0.0,
                },
            ],
            FacingMode::FollowTangent,
        ));

    let mut peak_speed = 0.0_f32;
    for _ in 0..320 {
        app.update();
        let vel = app.world().get::<SpaceVelocity>(ship_entity).unwrap();
        let spd = (vel.vx * vel.vx + vel.vy * vel.vy).sqrt();
        peak_speed = peak_speed.max(spd);
    }

    let tf = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    let plan = app
        .world()
        .get::<BezierFlightPlan>(ship_entity)
        .unwrap()
        .clone();
    let dist_to_end = ((tf.x - 320.0).powi(2) + (tf.y - 180.0).powi(2)).sqrt();
    assert!(
        peak_speed > 95.0,
        "ship should accelerate toward waypoint target_speed=140, peak={peak_speed}"
    );
    assert!(
        dist_to_end < 70.0,
        "ship should track curved Bezier route to final waypoint (320, 180) with semi-Newtonian coast, ended at ({:.1}, {:.1}), dist={dist_to_end:.1}",
        tf.x,
        tf.y
    );
    assert!(
        tf.rotation > 0.25,
        "FollowTangent should rotate ship nose toward +Y curve tangent, got rot={}",
        tf.rotation
    );
    assert!(
        !plan.is_active(),
        "completed route should deactivate and hand over to idle damping"
    );

    // Now test LockTargetBearing while strafing along a curve.
    let target_pid = PersistentId(9999);
    app.world_mut().spawn((
        target_pid,
        SpaceTransform {
            x: 320.0,
            y: 600.0,
            rotation: 0.0,
        },
    ));
    app.world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            ship_entity,
            vec![BezierWaypoint {
                pos: [520.0, 180.0],
                target_speed: 100.0,
            }],
            FacingMode::LockTargetBearing(Some(target_pid)),
        ));

    for _ in 0..160 {
        app.update();
    }
    let tf2 = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    let expected_bearing = (600.0 - tf2.y).atan2(320.0 - tf2.x) as f32;
    let angle_err = (tf2.rotation - expected_bearing)
        .sin()
        .atan2((tf2.rotation - expected_bearing).cos())
        .abs();
    assert!(
        angle_err < 0.2,
        "LockTargetBearing should aim nose toward target bearing {expected_bearing:.2}, got {:.2} (err={angle_err:.2})",
        tf2.rotation
    );
    assert!(
        tf2.x > 400.0,
        "ship should continue moving laterally along Bezier path while locked on target, x={:.1}",
        tf2.x
    );
}

#[test]
fn flight_physics_is_deterministic_across_1x_4x_16x_and_freezes_when_paused() {
    let run_with_speed =
        |speed: u8, updates: usize| -> (SpaceTransform, SpaceVelocity, BezierFlightPlan) {
            let mut app = setup_sim_app(true, 1);
            let (ship_entity, _) = starter_ship_entity(&mut app);
            app.world_mut()
                .write_message(SetBezierFlightPlan::from_waypoints(
                    ship_entity,
                    vec![
                        BezierWaypoint {
                            pos: [220.0, 110.0],
                            target_speed: 150.0,
                        },
                        BezierWaypoint {
                            pos: [400.0, 260.0],
                            target_speed: 110.0,
                        },
                    ],
                    FacingMode::FollowTangent,
                ));
            // Apply SetBezierFlightPlan while paused, then set desired speed and unpause.
            app.update();
            app.world_mut().write_message(SetSimClock::SetSpeed {
                multiplier: speed,
                unpause: true,
            });
            app.update();
            for _ in 0..updates {
                app.update();
            }
            (
                *app.world().get::<SpaceTransform>(ship_entity).unwrap(),
                *app.world().get::<SpaceVelocity>(ship_entity).unwrap(),
                app.world()
                    .get::<BezierFlightPlan>(ship_entity)
                    .unwrap()
                    .clone(),
            )
        };

    let (tf_1x, vel_1x, plan_1x) = run_with_speed(1, 48);
    let (tf_4x, vel_4x, plan_4x) = run_with_speed(4, 12);
    let (tf_16x, vel_16x, plan_16x) = run_with_speed(16, 3);

    assert!(tf_1x.x > 10.0, "ship should move in 48 ticks at 1x");
    assert!((tf_1x.x - tf_4x.x).abs() < 1e-6 && (tf_1x.y - tf_4x.y).abs() < 1e-6);
    assert!((tf_1x.x - tf_16x.x).abs() < 1e-6 && (tf_1x.y - tf_16x.y).abs() < 1e-6);
    assert!((tf_1x.rotation - tf_4x.rotation).abs() < 1e-5);
    assert!((tf_1x.rotation - tf_16x.rotation).abs() < 1e-5);
    assert!((vel_1x.vx - vel_4x.vx).abs() < 1e-5 && (vel_1x.vx - vel_16x.vx).abs() < 1e-5);
    assert_eq!(plan_1x.active_segment, plan_4x.active_segment);
    assert_eq!(plan_1x.active_segment, plan_16x.active_segment);
    assert!((plan_1x.segment_t - plan_4x.segment_t).abs() < 1e-5);

    // Pausing freezes all space flight state even at 16x speed multiplier.
    let mut paused_app = setup_sim_app(false, 16);
    let (ship_entity, _) = starter_ship_entity(&mut paused_app);
    paused_app
        .world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            ship_entity,
            vec![BezierWaypoint {
                pos: [250.0, 120.0],
                target_speed: 150.0,
            }],
            FacingMode::FollowTangent,
        ));
    paused_app.update();
    paused_app
        .world_mut()
        .write_message(SetSimClock::SetPaused(true));
    paused_app.update();
    let tf_before = *paused_app
        .world()
        .get::<SpaceTransform>(ship_entity)
        .unwrap();
    let vel_before = *paused_app
        .world()
        .get::<SpaceVelocity>(ship_entity)
        .unwrap();
    for _ in 0..20 {
        paused_app.update();
    }
    let tf_after = *paused_app
        .world()
        .get::<SpaceTransform>(ship_entity)
        .unwrap();
    let vel_after = *paused_app
        .world()
        .get::<SpaceVelocity>(ship_entity)
        .unwrap();
    assert_eq!(tf_before, tf_after);
    assert_eq!(vel_before, vel_after);
}

#[test]
fn unmanned_or_unpowered_helm_locks_out_thrusters_and_phase2_ignores_automation() {
    // 1. Stationary ship with unmanned Helm cannot accelerate or turn.
    let mut app = setup_sim_app(false, 1);
    let (ship_entity, ship_pid) = starter_ship_entity(&mut app);
    let (helm_entity, _, _) =
        find_submodule_by_category(&mut app, ship_pid, SubmoduleCategory::Helm);
    let (pilot_entity, _, _, _) = find_crew_by_department(&mut app, Department::Helm);

    // Even if supports_automation is flipped true, Phase 2 forbids uncrewed automation.
    app.world_mut()
        .get_mut::<Submodule>(helm_entity)
        .unwrap()
        .supports_automation = true;

    // Move pilot off Helm to adjacent tile (7, 1).
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: pilot_entity,
        order: CrewOrder::MoveToTile { x: 7, y: 1 },
    });
    for _ in 0..64 {
        app.update();
    }

    app.world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            ship_entity,
            vec![BezierWaypoint {
                pos: [200.0, 150.0],
                target_speed: 140.0,
            }],
            FacingMode::FollowTangent,
        ));
    for _ in 0..64 {
        app.update();
    }

    let tf_locked = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    let vel_locked = *app.world().get::<SpaceVelocity>(ship_entity).unwrap();
    assert_eq!(tf_locked.x, 0.0, "unmanned Helm must lock out thrust");
    assert_eq!(tf_locked.y, 0.0);
    assert_eq!(tf_locked.rotation, 0.0);
    assert_eq!(vel_locked.vx, 0.0);
    assert_eq!(vel_locked.vy, 0.0);

    // 2. Moving ship that loses Helm power drifts along existing momentum off the curved route.
    let mut drift_app = setup_sim_app(false, 1);
    let (d_ship, d_pid) = starter_ship_entity(&mut drift_app);
    let (_, _, helm_sub) =
        find_submodule_by_category(&mut drift_app, d_pid, SubmoduleCategory::Helm);
    {
        let mut vel = drift_app
            .world_mut()
            .get_mut::<SpaceVelocity>(d_ship)
            .unwrap();
        vel.vx = 100.0;
        vel.vy = 0.0;
    }
    // Sever conduit under Helm so Helm loses power.
    {
        let mut grid = drift_app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(d_ship)
            .unwrap();
        grid.get_mut(helm_sub.grid_pos.x(), helm_sub.grid_pos.y())
            .unwrap()
            .conduit_intact = false;
    }
    drift_app
        .world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            d_ship,
            vec![BezierWaypoint {
                pos: [0.0, 300.0],
                target_speed: 120.0,
            }],
            FacingMode::FollowTangent,
        ));
    for _ in 0..64 {
        drift_app.update();
    }
    let tf_drift = *drift_app.world().get::<SpaceTransform>(d_ship).unwrap();
    let vel_drift = *drift_app.world().get::<SpaceVelocity>(d_ship).unwrap();
    assert!(
        tf_drift.x > 80.0 && tf_drift.y.abs() < 1e-3,
        "unpowered Helm must drift straight along existing +X momentum, got ({:.1}, {:.1})",
        tf_drift.x,
        tf_drift.y
    );
    assert!((vel_drift.vx - 100.0).abs() < 1e-3 && vel_drift.vy.abs() < 1e-3);
}

#[test]
fn thruster_loss_causes_drift_and_courier_exceeds_gunship_agility_with_helios_synergy() {
    // 1. Thruster loss drift on a turning route.
    let mut app = setup_sim_app(false, 1);
    let (ship_entity, ship_pid) = starter_ship_entity(&mut app);
    let (_, _, thruster_sub) =
        find_submodule_by_category(&mut app, ship_pid, SubmoduleCategory::Thruster);
    {
        let mut vel = app
            .world_mut()
            .get_mut::<SpaceVelocity>(ship_entity)
            .unwrap();
        vel.vx = 110.0;
        vel.vy = 0.0;
    }
    // Sever conduit under the Thruster tile so Thruster loses power.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.get_mut(thruster_sub.grid_pos.x(), thruster_sub.grid_pos.y())
            .unwrap()
            .conduit_intact = false;
    }
    app.world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            ship_entity,
            vec![BezierWaypoint {
                pos: [50.0, 280.0],
                target_speed: 120.0,
            }],
            FacingMode::FollowTangent,
        ));
    for _ in 0..64 {
        app.update();
    }
    let tf = *app.world().get::<SpaceTransform>(ship_entity).unwrap();
    assert!(
        tf.x > 90.0 && tf.y.abs() < 1e-3,
        "unpowered Thruster must drift along existing +X momentum instead of turning toward +Y: ({:.1}, {:.1})",
        tf.x,
        tf.y
    );

    // 2. Courier vs Gunship agility + Helios +15% brand synergy check.
    let registry = DataRegistry::load_default().expect("load catalog");
    let config = SpaceFlightConfig::default();

    let mut world = World::new();
    let mut id_gen = PersistentIdGenerator::default();
    let (mule_e, gladius_e) = {
        let mut commands = world.commands();
        let m = spawn_ship(&mut commands, &registry, "aegis_mule_mk1", &mut id_gen).unwrap();
        let g = spawn_ship(&mut commands, &registry, "helios_gladius_mk1", &mut id_gen).unwrap();
        (m, g)
    };
    world.flush();

    // Power both ships' grids.
    let mut sub_q = world.query::<&Submodule>();
    let all_subs: Vec<Submodule> = sub_q.iter(&world).cloned().collect();

    let compute_auth = |entity: Entity| {
        let pid = *world.get::<PersistentId>(entity).unwrap();
        let hull = world.get::<ShipHull>(entity).unwrap().clone();
        let mut grid = world.get::<ShipInteriorGrid>(entity).unwrap().clone();
        let ship_subs: Vec<&Submodule> = all_subs.iter().filter(|s| s.ship_id == pid).collect();
        project_horizon::systems::recompute_ship_power(&mut grid, Some(pid), &ship_subs);
        compute_ship_thrust_authority(&hull, &grid, &ship_subs, Some(&registry), &config)
    };

    let mule_auth = compute_auth(mule_e);
    let gladius_auth = compute_auth(gladius_e);

    // Helios Gladius receives +15% Helios synergy on its 560 kN thruster -> 644 kN.
    assert!(
        (gladius_auth.total_thrust_kn - 560.0 * 1.15).abs() < 1e-2,
        "expected Helios +15% synergy (644 kN), got {}",
        gladius_auth.total_thrust_kn
    );
    // Lighter Aegis Mule (180t) retains higher linear & angular acceleration than heavier Gladius (340t).
    assert!(
        mule_auth.max_linear_accel > gladius_auth.max_linear_accel,
        "Courier linear accel ({}) must exceed Gunship ({})",
        mule_auth.max_linear_accel,
        gladius_auth.max_linear_accel
    );
    assert!(
        mule_auth.max_angular_accel > gladius_auth.max_angular_accel,
        "Courier angular accel ({}) must exceed Gunship ({})",
        mule_auth.max_angular_accel,
        gladius_auth.max_angular_accel
    );

    // Unmatched hull/reactor does NOT grant Helios +15% synergy to a Helios thruster.
    let mule_pid = *world.get::<PersistentId>(mule_e).unwrap();
    let mule_hull = world.get::<ShipHull>(mule_e).unwrap().clone();
    let mut mule_grid = world.get::<ShipInteriorGrid>(mule_e).unwrap().clone();
    let aegis_reactor = all_subs
        .iter()
        .find(|s| s.ship_id == mule_pid && s.category == SubmoduleCategory::Reactor)
        .unwrap()
        .clone();
    let mut mismatched_helios_thruster = all_subs
        .iter()
        .find(|s| {
            s.category == SubmoduleCategory::Thruster && s.manufacturer_id == "helios_dynamics"
        })
        .unwrap()
        .clone();
    mismatched_helios_thruster.ship_id = mule_pid;
    mismatched_helios_thruster.grid_pos = GridPos(1, 1);
    let mismatch_subs = [&aegis_reactor, &mismatched_helios_thruster];
    project_horizon::systems::recompute_ship_power(&mut mule_grid, Some(mule_pid), &mismatch_subs);
    let mismatch_auth = compute_ship_thrust_authority(
        &mule_hull,
        &mule_grid,
        &mismatch_subs,
        Some(&registry),
        &config,
    );
    assert!(
        (mismatch_auth.total_thrust_kn - 560.0).abs() < 1e-2,
        "mismatched Helios thruster on Aegis hull/reactor must NOT get +15% synergy, got {}",
        mismatch_auth.total_thrust_kn
    );
}

#[test]
fn crew_order_man_station_parks_crew_on_helm_fire_control_weapon_and_scales_piloting() {
    let mut app = setup_sim_app(false, 1);
    let (ship_entity, ship_pid) = starter_ship_entity(&mut app);
    let (_, helm_pid, helm_sub) =
        find_submodule_by_category(&mut app, ship_pid, SubmoduleCategory::Helm);
    let (_, fc_pid, fc_sub) =
        find_submodule_by_category(&mut app, ship_pid, SubmoduleCategory::FireControl);
    let (_, weapon_pid, weapon_sub) =
        find_submodule_by_category(&mut app, ship_pid, SubmoduleCategory::Weapon);
    let (_, reactor_pid, _) =
        find_submodule_by_category(&mut app, ship_pid, SubmoduleCategory::Reactor);
    let (pilot_entity, _, _, _) = find_crew_by_department(&mut app, Department::Helm);
    let (eng_entity, _, _, _) = find_crew_by_department(&mut app, Department::Engineering);
    let (log_entity, _, _, _) = find_crew_by_department(&mut app, Department::Logistics);

    // Move pilot away from Helm first so Helm becomes unmanned.
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: pilot_entity,
        order: CrewOrder::MoveToTile { x: 4, y: 2 },
    });
    for _ in 0..128 {
        app.update();
    }

    // Now pause and assign ManStation orders to Helm, FireControl, and Weapon.
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();

    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: pilot_entity,
        order: CrewOrder::ManStation(helm_pid),
    });
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: eng_entity,
        order: CrewOrder::ManStation(fc_pid),
    });
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: log_entity,
        order: CrewOrder::ManStation(weapon_pid),
    });
    // Invalid non-station Reactor target should be rejected cleanly.
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: pilot_entity,
        order: CrewOrder::ManStation(reactor_pid),
    });
    app.update();

    // Even while paused, A* path to Helm should already be precomputed on CrewLocation!
    let pilot_loc_paused = app.world().get::<CrewLocation>(pilot_entity).unwrap();
    let pilot_member_paused = app.world().get::<CrewMember>(pilot_entity).unwrap();
    assert_eq!(
        pilot_member_paused.current_order,
        CrewOrder::ManStation(helm_pid)
    );
    assert!(
        !pilot_loc_paused.path.is_empty(),
        "ManStation path should be precomputed while paused"
    );

    // Unpause and run until all 3 crew reach their stations.
    app.world_mut().write_message(SetSimClock::SetPaused(false));
    for _ in 0..300 {
        app.update();
    }

    let pilot_loc = app.world().get::<CrewLocation>(pilot_entity).unwrap();
    let pilot_member = app.world().get::<CrewMember>(pilot_entity).unwrap();
    let pilot_ex = *app.world().get::<CrewExertion>(pilot_entity).unwrap();
    assert_eq!(pilot_loc.tile, helm_sub.grid_pos);
    assert_eq!(pilot_member.current_order, CrewOrder::ManStation(helm_pid));
    assert_eq!(pilot_ex, CrewExertion::Working);

    let eng_loc = app.world().get::<CrewLocation>(eng_entity).unwrap();
    let eng_member = app.world().get::<CrewMember>(eng_entity).unwrap();
    assert_eq!(eng_loc.tile, fc_sub.grid_pos);
    assert_eq!(eng_member.current_order, CrewOrder::ManStation(fc_pid));

    let log_loc = app.world().get::<CrewLocation>(log_entity).unwrap();
    let log_member = app.world().get::<CrewMember>(log_entity).unwrap();
    assert_eq!(log_loc.tile, weapon_sub.grid_pos);
    assert_eq!(log_member.current_order, CrewOrder::ManStation(weapon_pid));

    // Verify resolve_station_manning reports Helm, FireControl, and Weapon station manned.
    let grid = app
        .world()
        .get::<ShipInteriorGrid>(ship_entity)
        .unwrap()
        .clone();
    let mut sub_q = app.world_mut().query::<(&PersistentId, &Submodule)>();
    let subs: Vec<(PersistentId, Submodule)> = sub_q
        .iter(app.world())
        .map(|(p, s)| (*p, s.clone()))
        .collect();
    let mut crew_q = app.world_mut().query::<(&CrewMember, &CrewLocation)>();
    let crew: Vec<(CrewMember, CrewLocation)> = crew_q
        .iter(app.world())
        .map(|(m, l)| (m.clone(), l.clone()))
        .collect();
    let sub_refs: Vec<(&PersistentId, &Submodule)> = subs.iter().map(|(p, s)| (p, s)).collect();
    let crew_refs: Vec<(&CrewMember, &CrewLocation)> = crew.iter().map(|(m, l)| (m, l)).collect();
    let manning = resolve_station_manning(ship_pid, &grid, &sub_refs, &crew_refs);
    assert!(manning.helm_manned && manning.helm_operational);
    assert!(manning.fire_control_manned && manning.fire_control_operational);
    assert!(manning.manned_weapon_stations.contains_key(&weapon_pid));

    // Piloting skill scaling: higher Piloting gives higher responsiveness and faster acceleration.
    assert!(piloting_skill_multiplier(6.0) > piloting_skill_multiplier(1.0));

    let measure_distance_for_skill = |skill_level: f32| -> f64 {
        let mut test_app = setup_sim_app(false, 1);
        let (s_e, _) = starter_ship_entity(&mut test_app);
        let (p_e, _, _, _) = find_crew_by_department(&mut test_app, Department::Helm);
        test_app
            .world_mut()
            .get_mut::<CrewMember>(p_e)
            .unwrap()
            .skills
            .insert(SkillType::Piloting, skill_level);
        test_app
            .world_mut()
            .write_message(SetBezierFlightPlan::from_waypoints(
                s_e,
                vec![BezierWaypoint {
                    pos: [1200.0, 0.0],
                    target_speed: 800.0,
                }],
                FacingMode::FollowTangent,
            ));
        for _ in 0..80 {
            test_app.update();
        }
        test_app.world().get::<SpaceTransform>(s_e).unwrap().x
    };

    let dist_rookie = measure_distance_for_skill(0.0);
    let dist_ace = measure_distance_for_skill(8.0);
    assert!(
        dist_ace > dist_rookie + 5.0,
        "higher Piloting skill must scale thrust responsiveness (ace={dist_ace:.2}, rookie={dist_rookie:.2})"
    );
}

#[test]
fn u16_max_submodule_footprint_bounds_never_panic() {
    let mut tiles = vec![
        ShipTile {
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
        4
    ];
    tiles[0].power_connected = true;
    let grid = ShipInteriorGrid {
        width: 2,
        height: 2,
        tiles,
    };
    let ship_pid = PersistentId(1);
    let helm_pid = PersistentId(2);
    let huge_sub = Submodule {
        def_id: "test_helm".to_string(),
        display_name: "Test Helm".to_string(),
        manufacturer_id: "aegis_vanguard".to_string(),
        category: SubmoduleCategory::Helm,
        ship_id: ship_pid,
        grid_pos: GridPos(u16::MAX - 1, u16::MAX - 1),
        footprint: GridSize {
            width: u16::MAX,
            height: u16::MAX,
        },
        power_output_mw: 0.0,
        power_draw_mw: 1.0,
        gas_generation: HashMap::new(),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: None,
        active: true,
        power_shed: false,
        health: 100.0,
        thermal: Default::default(),
    };
    let member = CrewMember {
        name: "Test".to_string(),
        species_id: "human".to_string(),
        department: Department::Helm,
        rank: CrewRank::Specialist,
        mentor_id: None,
        skills: HashMap::new(),
        traits: Vec::new(),
        health: 100.0,
        max_health: 100.0,
        morale: 100.0,
        fatigue: 0.0,
        current_order: CrewOrder::ManStation(helm_pid),
    };
    let loc = CrewLocation {
        ship_id: ship_pid,
        tile: GridPos(1, 1),
        move_progress: 0.0,
        path: Vec::new(),
        work_progress: 0.0,
    };
    let manning = resolve_station_manning(
        ship_pid,
        &grid,
        &[(&helm_pid, &huge_sub)],
        &[(&member, &loc)],
    );
    assert!(!manning.helm_manned);
}

#[test]
fn explicit_segments_and_validation_and_sanitization_edge_cases() {
    let mut app = setup_sim_app(false, 1);
    let (ship_entity, ship_pid) = starter_ship_entity(&mut app);
    let (helm_entity, helm_pid, _) =
        find_submodule_by_category(&mut app, ship_pid, SubmoduleCategory::Helm);
    let (pilot_entity, _, _, _) = find_crew_by_department(&mut app, Department::Helm);

    // 1. Explicit kinked segments receive C1 entry velocity tangent and C1 joint alignment.
    {
        let mut vel = app
            .world_mut()
            .get_mut::<SpaceVelocity>(ship_entity)
            .unwrap();
        vel.vx = 0.0;
        vel.vy = 80.0;
    }
    app.world_mut()
        .write_message(SetBezierFlightPlan::from_segments(
            ship_entity,
            vec![
                BezierSegment {
                    p0: [0.0, 0.0],
                    c1: [50.0, 0.0],
                    c2: [80.0, 120.0],
                    p1: [120.0, 120.0],
                    target_speed: 100.0,
                },
                BezierSegment {
                    p0: [999.0, 999.0],
                    c1: [120.0, 0.0],
                    c2: [200.0, 200.0],
                    p1: [240.0, 240.0],
                    target_speed: -10.0,
                },
            ],
            FacingMode::FollowTangent,
        ));
    app.update();

    let plan = app.world().get::<BezierFlightPlan>(ship_entity).unwrap();
    assert_eq!(plan.segments.len(), 2);
    let d0 = plan.segments[0].derivative(0.0);
    assert!(d0[1] > 10.0 && d0[0].abs() < 1e-2);
    assert_eq!(plan.segments[0].p1, plan.segments[1].p0);
    let d_out = plan.segments[0].derivative(1.0);
    let d_in = plan.segments[1].derivative(0.0);
    assert!((d_out[0] - d_in[0]).abs() < 1e-2 && (d_out[1] - d_in[1]).abs() < 1e-2);
    assert_eq!(plan.segments[1].target_speed, 0.0);

    // 2. Empty or NaN waypoints clear an active plan safely without panicking.
    app.world_mut()
        .write_message(SetBezierFlightPlan::from_waypoints(
            ship_entity,
            vec![BezierWaypoint {
                pos: [f32::NAN, 10.0],
                target_speed: 50.0,
            }],
            FacingMode::FollowTangent,
        ));
    app.update();
    assert!(
        !app.world()
            .get::<BezierFlightPlan>(ship_entity)
            .unwrap()
            .is_active()
    );

    // 3. Destroyed Helm resets ManStation back to FollowDepartmentStance; dead crew rejects ManStation.
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: pilot_entity,
        order: CrewOrder::ManStation(helm_pid),
    });
    app.update();
    assert_eq!(
        app.world()
            .get::<CrewMember>(pilot_entity)
            .unwrap()
            .current_order,
        CrewOrder::ManStation(helm_pid)
    );
    app.world_mut()
        .get_mut::<Submodule>(helm_entity)
        .unwrap()
        .health = 0.0;
    app.update();
    assert_eq!(
        app.world()
            .get::<CrewMember>(pilot_entity)
            .unwrap()
            .current_order,
        CrewOrder::FollowDepartmentStance
    );

    app.world_mut()
        .get_mut::<Submodule>(helm_entity)
        .unwrap()
        .health = 100.0;
    app.world_mut()
        .get_mut::<CrewMember>(pilot_entity)
        .unwrap()
        .health = 0.0;
    app.world_mut().write_message(AssignCrewOrder {
        crew_entity: pilot_entity,
        order: CrewOrder::ManStation(helm_pid),
    });
    app.update();
    assert_eq!(
        app.world()
            .get::<CrewMember>(pilot_entity)
            .unwrap()
            .current_order,
        CrewOrder::FollowDepartmentStance
    );

    // 4. Non-finite SpaceTransform / SpaceVelocity & BezierSegment evaluation sanitize cleanly.
    let mut tf = SpaceTransform {
        x: f64::NAN,
        y: f64::INFINITY,
        rotation: f32::NAN,
    };
    let mut vel = SpaceVelocity {
        vx: f32::NAN,
        vy: f32::NEG_INFINITY,
        angular_vel: f32::NAN,
    };
    let mut empty_plan = BezierFlightPlan::default();
    let cfg = SpaceFlightConfig::default();
    step_ship_space_flight(
        &mut tf,
        &mut vel,
        &mut empty_plan,
        project_horizon::systems::ShipThrustAuthority::default(),
        &project_horizon::systems::ShipStationManning::default(),
        &HashMap::new(),
        1.0 / 64.0,
        &cfg,
    );
    assert!(tf.x.is_finite() && tf.y.is_finite() && tf.rotation.is_finite());
    assert!(vel.vx.is_finite() && vel.vy.is_finite() && vel.angular_vel.is_finite());
    let seg = BezierSegment {
        p0: [0.0, 0.0],
        c1: [10.0, 0.0],
        c2: [20.0, 0.0],
        p1: [30.0, 0.0],
        target_speed: 50.0,
    };
    assert_eq!(seg.evaluate(f32::NAN), [0.0, 0.0]);
    assert!(seg.approx_arc_length(8) > 29.0);
}
