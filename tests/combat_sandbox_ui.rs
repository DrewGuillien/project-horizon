use bevy::asset::AssetPlugin;
use bevy::ecs::message::MessageCursor;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::ui_widgets::Activate;
use project_horizon::components::{
    CombatTargetState, CrewLocation, CrewMember, CrewOrder, DamageProfile, Department,
    DroneBehavior, GridPos, GridSize, MountKind, PersistentId, Projectile, ShieldArcKind,
    ShieldArcs, ShipHull, ShipInteriorGrid, ShipTile, SpaceTransform, Submodule, SubmoduleCategory,
    TargetDrone, ThermalState, TileKind, WeaponFiringMode, WeaponHardpointState, WeaponRole,
    WeaponStatusFlags,
};
use project_horizon::resources::{DataRegistry, PersistentIdGenerator};
use project_horizon::systems::{
    AssignCrewOrder, SelectCombatTarget, SetSimClock, SimPlugin, TILE_WORLD_SIZE,
    recompute_ship_power, spawn_drone, spawn_ship,
};
#[cfg(feature = "dev-tools")]
use project_horizon::systems::{
    DevClearDronesCommand, DevSpawnDroneCommand, DevSwitchShipHullCommand,
};
use project_horizon::ui::{
    CameraRig, ClearCombatTargetButton, CoPilotStatusHudText, CombatRenderAssets,
    CombatTargetHudText, DroneExteriorSprite, DroneSilhouette, DroneVisualRoot, FlightPlannerState,
    HudInputBlocker, MainCamera, ProjectileSilhouette, ProjectileVisualRoot,
    RenderedCombatRegistry, SelectedCrewState, SelectedTileState, ShieldArcVisualRoot,
    ShieldHudBarText, SubmoduleSilhouette, SubmoduleVisualRoot, TILE_SIZE, TargetSelectionReticle,
    TileInspectorTelemetryText, UiPlugin, WeaponCombatUiState, WeaponModeButton,
    WeaponMountSilhouette, WeaponMountVisualRoot, WeaponSlotHeaderText, WeaponSlotInspectButton,
    WeaponSlotStatusText, bevy_asset_path, classify_station_status_badge,
    compute_target_range_and_bearing_deg, drone_pick_radius, drone_visual_spec,
    format_tactical_shield_bar, format_tile_and_submodule_telemetry, grid_to_local_center,
    pick_drone_at_world_pos, projectile_visual_spec, shield_arc_pct, shield_arc_segment_count,
    submodule_visual_spec_for_context, weapon_firing_mode_label, weapon_mount_tag,
    weapon_mount_visual_spec, weapon_role_tag, weapon_status_badge,
};
#[cfg(feature = "dev-tools")]
use project_horizon::ui::{
    DEV_DRONE_SPAWN_OPTIONS, DevClearDronesButton, DevDroneSandboxHeaderText, DevSpawnDroneButton,
    DevToolsTelemetryText,
};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

fn read_all_messages<M: Message + Clone>(world: &World) -> Vec<M> {
    let messages = world.resource::<Messages<M>>();
    let mut cursor = MessageCursor::<M>::default();
    cursor.read(messages).cloned().collect()
}

fn spawn_primary_window(app: &mut App) {
    let mut window = Window {
        resolution: (1280, 720).into(),
        ..default()
    };
    window.set_cursor_position(Some(Vec2::new(640.0, 360.0)));
    app.world_mut().spawn((window, bevy::window::PrimaryWindow));
}

fn move_camera_and_cursor_to_world(app: &mut App, world_target: Vec2) {
    {
        let mut cam_q = app
            .world_mut()
            .query_filtered::<&mut Transform, With<MainCamera>>();
        let mut cam_t = cam_q.single_mut(app.world_mut()).expect("MainCamera");
        cam_t.translation.x = world_target.x;
        cam_t.translation.y = world_target.y;
    }
    let mut rig = app.world_mut().resource_mut::<CameraRig>();
    rig.target_position = world_target;
    rig.initialized = false;

    let mut win_q = app
        .world_mut()
        .query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>();
    if let Ok(mut win) = win_q.single_mut(app.world_mut()) {
        let center = Vec2::new(win.width() * 0.5, win.height() * 0.5);
        win.set_cursor_position(Some(center));
    }
}

fn tap_key(app: &mut App, key: KeyCode) {
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(key);
    app.update();
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    input.release(key);
    input.clear();
}

fn click_mouse_button(app: &mut App, button: MouseButton) {
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(button);
    app.update();
    {
        let mut input = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        input.clear_just_pressed(button);
        input.release(button);
    }
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
}

fn setup_paused_sim_ui_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 60.0,
    )));
    spawn_primary_window(&mut app);
    app.update();
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();
    app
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
fn pure_combat_ui_helpers_and_non_color_telemetry() {
    assert_eq!(weapon_role_tag(WeaponRole::PointDefense), "PD");
    assert_eq!(weapon_role_tag(WeaponRole::AntiSmallCraft), "ANTI-SM");
    assert_eq!(weapon_role_tag(WeaponRole::AntiLargeCraft), "ANTI-LG");
    assert_eq!(weapon_role_tag(WeaponRole::AllPurpose), "MULTI");

    assert_eq!(weapon_mount_tag(MountKind::Fixed), "[CO-PILOT FIXED]");
    assert_eq!(weapon_mount_tag(MountKind::Turret), "[TURRET]");
    assert_eq!(
        weapon_firing_mode_label(WeaponFiringMode::HoldFire),
        "Hold Fire"
    );
    assert_eq!(
        weapon_firing_mode_label(WeaponFiringMode::FireAtWill),
        "Fire at Will"
    );
    assert_eq!(
        weapon_firing_mode_label(WeaponFiringMode::FocusTarget),
        "Focus Target"
    );

    assert_eq!(TILE_SIZE, TILE_WORLD_SIZE);

    let b_nopower = weapon_status_badge(WeaponStatusFlags::NO_POWER, false);
    let b_unmanned = weapon_status_badge(WeaponStatusFlags::UNMANNED, false);
    let b_overheat = weapon_status_badge(WeaponStatusFlags::NONE, true);
    let b_arc = weapon_status_badge(WeaponStatusFlags::OUT_OF_ARC, false);
    let b_slew = weapon_status_badge(WeaponStatusFlags::SLEWING, false);
    let b_ready = weapon_status_badge(WeaponStatusFlags::NONE, false);
    assert_eq!(b_nopower.tag, "NO POWER");
    assert_eq!(b_unmanned.tag, "UNMANNED");
    assert_eq!(b_overheat.tag, "OVERHEAT");
    assert_eq!(b_arc.tag, "OUT OF ARC");
    assert_eq!(b_slew.tag, "SLEWING");
    assert_eq!(b_ready.tag, "READY");
    // Priority chain & parity between shared helper and weapon_status_badge.
    let all_flags = WeaponStatusFlags::NO_POWER
        | WeaponStatusFlags::UNMANNED
        | WeaponStatusFlags::OVERHEATED
        | WeaponStatusFlags::OUT_OF_ARC
        | WeaponStatusFlags::SLEWING;
    assert_eq!(
        classify_station_status_badge(all_flags, true, "MANNED").tag,
        "NO POWER"
    );
    let mut no_power_cleared = all_flags;
    no_power_cleared.remove(WeaponStatusFlags::NO_POWER);
    assert_eq!(
        classify_station_status_badge(no_power_cleared, true, "MANNED").tag,
        "UNMANNED"
    );
    assert_eq!(
        classify_station_status_badge(
            WeaponStatusFlags::OUT_OF_ARC | WeaponStatusFlags::SLEWING,
            true,
            "MANNED",
        )
        .tag,
        "OVERHEAT"
    );
    assert_eq!(
        classify_station_status_badge(
            WeaponStatusFlags::OUT_OF_ARC | WeaponStatusFlags::SLEWING,
            false,
            "MANNED",
        )
        .tag,
        "OUT OF ARC"
    );
    assert_eq!(
        classify_station_status_badge(WeaponStatusFlags::SLEWING, false, "MANNED").tag,
        "SLEWING"
    );
    let manned = classify_station_status_badge(WeaponStatusFlags::NONE, false, "MANNED");
    assert_eq!(manned.tag, "MANNED");
    assert_eq!(manned.icon_label, b_ready.icon);
    assert_eq!(manned.border_color, b_ready.border_color);
    assert_eq!(manned.bg_color, b_ready.bg_color);
    for (flags, overheated) in [
        (WeaponStatusFlags::NO_POWER, false),
        (WeaponStatusFlags::UNMANNED, false),
        (WeaponStatusFlags::OVERHEATED, false),
        (WeaponStatusFlags::NONE, true),
        (WeaponStatusFlags::OUT_OF_ARC, false),
        (WeaponStatusFlags::SLEWING, false),
        (WeaponStatusFlags::NONE, false),
    ] {
        let s = classify_station_status_badge(flags, overheated, "READY");
        let w = weapon_status_badge(flags, overheated);
        assert_eq!(s.tag, w.tag);
        assert_eq!(s.icon_label, w.icon);
        assert_eq!(s.border_color, w.border_color);
        assert_eq!(s.bg_color, w.bg_color);
    }
    // Every status pairs distinct text + non-color icon badge.
    let tags = [
        b_nopower.icon,
        b_unmanned.icon,
        b_overheat.icon,
        b_arc.icon,
        b_slew.icon,
        b_ready.icon,
    ];
    for i in 0..tags.len() {
        for j in (i + 1)..tags.len() {
            assert_ne!(tags[i], tags[j]);
        }
    }

    assert_eq!(shield_arc_segment_count(100.0, 100.0), 4);
    assert_eq!(shield_arc_segment_count(75.0, 100.0), 3);
    assert_eq!(shield_arc_segment_count(50.0, 100.0), 2);
    assert_eq!(shield_arc_segment_count(10.0, 100.0), 1);
    assert_eq!(shield_arc_segment_count(0.0, 100.0), 0);
    assert_eq!(shield_arc_pct(50.0, 200.0), 25.0);
    assert_eq!(
        format_tactical_shield_bar("FORE", 75.0, 100.0),
        "FORE [###.] 75%"
    );
    assert_eq!(
        format_tactical_shield_bar("AFT", 0.0, 100.0),
        "AFT [....] 0%"
    );

    assert_eq!(
        drone_visual_spec(DroneBehavior::StationaryTarget).silhouette,
        DroneSilhouette::TargetBuoy
    );
    assert_eq!(
        drone_visual_spec(DroneBehavior::PatrolTurret).silhouette,
        DroneSilhouette::PatrolTurretHull
    );
    assert_eq!(
        drone_visual_spec(DroneBehavior::HostileGunship).silhouette,
        DroneSilhouette::GunshipChevronHull
    );

    let kinetic_proj = Projectile {
        damage_profile: DamageProfile::Kinetic,
        ..default()
    };
    let thermal_proj = Projectile {
        damage_profile: DamageProfile::Thermal,
        ..default()
    };
    let ordnance_proj = Projectile {
        is_guided_ordnance: true,
        ordnance_hp: 10.0,
        ..default()
    };
    assert_eq!(
        projectile_visual_spec(&kinetic_proj).silhouette,
        ProjectileSilhouette::KineticTracer
    );
    assert_eq!(
        projectile_visual_spec(&thermal_proj).silhouette,
        ProjectileSilhouette::ThermalPlasmaBolt
    );
    assert_eq!(
        projectile_visual_spec(&ordnance_proj).silhouette,
        ProjectileSilhouette::GuidedOrdnance
    );

    assert_eq!(
        weapon_mount_visual_spec(
            MountKind::Fixed,
            WeaponRole::AntiLargeCraft,
            DamageProfile::Thermal
        )
        .silhouette,
        WeaponMountSilhouette::FixedRailCannon
    );
    assert_eq!(
        weapon_mount_visual_spec(
            MountKind::Turret,
            WeaponRole::PointDefense,
            DamageProfile::Kinetic
        )
        .silhouette,
        WeaponMountSilhouette::TurretPointDefenseRotary
    );
    assert_eq!(
        weapon_mount_visual_spec(
            MountKind::Turret,
            WeaponRole::AntiSmallCraft,
            DamageProfile::Kinetic
        )
        .silhouette,
        WeaponMountSilhouette::TurretAntiSmallTwin
    );
    assert_eq!(
        weapon_mount_visual_spec(
            MountKind::Turret,
            WeaponRole::AntiLargeCraft,
            DamageProfile::Thermal
        )
        .silhouette,
        WeaponMountSilhouette::TurretAntiLargeHeavy
    );
    assert_eq!(
        weapon_mount_visual_spec(
            MountKind::Turret,
            WeaponRole::AllPurpose,
            DamageProfile::Thermal
        )
        .silhouette,
        WeaponMountSilhouette::TurretAllPurposeMedium
    );

    let ship_tf = SpaceTransform {
        x: 100.0,
        y: 0.0,
        rotation: std::f32::consts::FRAC_PI_2,
    };
    let (rng, brg) = compute_target_range_and_bearing_deg(&ship_tf, [100.0, 400.0]);
    assert!((rng - 400.0).abs() < 1e-2);
    assert!(brg.abs() < 1e-2);

    // Submodule silhouettes distinguish fixed breech bay vs turret gunner well when catalog loaded.
    let registry = DataRegistry::load_default().expect("load catalog");
    let fixed_sub = Submodule {
        def_id: "aegis_autocannon_fixed_s1".into(),
        display_name: "Fixed".into(),
        manufacturer_id: "aegis_vanguard".into(),
        category: SubmoduleCategory::Weapon,
        ship_id: PersistentId(1),
        grid_pos: GridPos(7, 1),
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: 0.0,
        power_draw_mw: 2.0,
        gas_generation: HashMap::new(),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: Some("hp_port_cannon".into()),
        active: true,
        power_shed: false,
        health: 100.0,
        thermal: ThermalState {
            heat: 45.0,
            max_heat: 100.0,
            overheated: false,
        },
    };
    let turret_sub = Submodule {
        def_id: "helios_pulse_turret_m1".into(),
        display_name: "Pulse Turret".into(),
        manufacturer_id: "helios_dynamics".into(),
        category: SubmoduleCategory::Weapon,
        ship_id: PersistentId(1),
        grid_pos: GridPos(4, 1),
        footprint: GridSize {
            width: 1,
            height: 1,
        },
        power_output_mw: 0.0,
        power_draw_mw: 5.5,
        gas_generation: HashMap::new(),
        gas_scrubbing: HashMap::new(),
        supports_automation: false,
        hardpoint_id: Some("hp_port_turret".into()),
        active: true,
        power_shed: false,
        health: 100.0,
        thermal: ThermalState {
            heat: 38.0,
            max_heat: 100.0,
            overheated: false,
        },
    };
    assert_eq!(
        submodule_visual_spec_for_context(&fixed_sub, Some(&registry)).silhouette,
        SubmoduleSilhouette::WeaponFixedBreech
    );
    assert_eq!(
        submodule_visual_spec_for_context(&turret_sub, Some(&registry)).silhouette,
        SubmoduleSilhouette::WeaponTurretWell
    );

    // Telemetry shows Heat %, Helios +15%, Mismatch 1.20x, and BusAdapter mitigation.
    let tile = ShipTile {
        kind: TileKind::Floor,
        door_open: false,
        gases: HashMap::from([("oxygen".into(), 100.0)]),
        fire_intensity: 0.0,
        power_connected: true,
        conduit_intact: true,
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: Some(PersistentId(11)),
        integrity: TileKind::Floor.default_max_integrity(),
        max_integrity: TileKind::Floor.default_max_integrity(),
        armor: TileKind::Floor.default_armor(),
        scar_stress: 0.0,
    };
    let grid = ShipInteriorGrid {
        width: 12,
        height: 7,
        tiles: vec![tile.clone(); 84],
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
    let aegis_hull = ShipHull {
        hull_id: "aegis_mule_mk1".into(),
        display_name: "Mule".into(),
        manufacturer_id: "aegis_vanguard".into(),
        hull_class: project_horizon::components::HullClass::LightCourier,
        base_hull_hp: 450.0,
        current_hull_hp: 450.0,
        mass_tons: 180.0,
        hardpoints: Vec::new(),
    };
    let ws = WeaponHardpointState {
        hardpoint_id: "hp_port_turret".into(),
        submodule_id: PersistentId(11),
        current_turret_angle_deg: 0.0,
        cooldown_remaining: 0.0,
        firing_mode: WeaponFiringMode::FireAtWill,
        status_flags: WeaponStatusFlags::NONE,
        shots_fired: 0,
    };
    let w_map = HashMap::from([(PersistentId(11), &ws)]);
    let matched_txt = format_tile_and_submodule_telemetry(
        GridPos(4, 1),
        &tile,
        Some(&helios_hull),
        &grid,
        &[(&PersistentId(11), &turret_sub)],
        &w_map,
        None,
        Some(&registry),
    );
    assert!(matched_txt.contains("Heat:    38%"));
    assert!(matched_txt.contains("Helios +15%"));

    let mismatch_txt = format_tile_and_submodule_telemetry(
        GridPos(4, 1),
        &tile,
        Some(&aegis_hull),
        &grid,
        &[(&PersistentId(11), &turret_sub)],
        &w_map,
        None,
        Some(&registry),
    );
    assert!(mismatch_txt.contains("Mismatch 1.20x"));

    let bus_sub = Submodule {
        def_id: "bus_adapter_universal".into(),
        display_name: "Universal Bus Adapter".into(),
        manufacturer_id: "civilian_contractors".into(),
        category: SubmoduleCategory::BusAdapter,
        ship_id: PersistentId(1),
        grid_pos: GridPos(2, 2),
        footprint: GridSize {
            width: 1,
            height: 1,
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
        thermal: ThermalState::default(),
    };
    let adapted_txt = format_tile_and_submodule_telemetry(
        GridPos(4, 1),
        &tile,
        Some(&aegis_hull),
        &grid,
        &[
            (&PersistentId(11), &turret_sub),
            (&PersistentId(12), &bus_sub),
        ],
        &w_map,
        None,
        Some(&registry),
    );
    assert!(adapted_txt.contains("BusAdapter"));
}

#[test]
fn drone_sprites_load_via_asset_server_and_render_headless_fallback() {
    // 1. With AssetPlugin: verify all 3 drones.ron placeholder PNGs load via AssetServer.
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), SimPlugin, UiPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 60.0,
    )));
    spawn_primary_window(&mut app);
    app.update();
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();

    let d1 = spawn_test_drone(&mut app, "drone_stationary_target", [350.0, 0.0], 0.0);
    let d2 = spawn_test_drone(&mut app, "drone_patrol_turret", [500.0, 120.0], 0.5);
    let d3 = spawn_test_drone(
        &mut app,
        "drone_hostile_gunship",
        [650.0, -140.0],
        std::f32::consts::PI,
    );
    app.update();

    let sprites: Vec<(Entity, Option<String>, bool, bool)> = {
        let mut q = app
            .world_mut()
            .query::<(&DroneExteriorSprite, Option<&Sprite>)>();
        q.iter(app.world())
            .map(|(ds, s)| {
                (
                    ds.drone_entity,
                    ds.sprite_path.clone(),
                    ds.loaded_via_asset_server,
                    s.is_some(),
                )
            })
            .collect()
    };
    assert_eq!(sprites.len(), 3);
    for (ent, path_opt, loaded, has_sprite) in &sprites {
        assert!(*loaded, "drone {ent:?} must load via AssetServer");
        assert!(*has_sprite, "drone {ent:?} must have Sprite component");
        let path = path_opt.as_ref().expect("drone sprite_path");
        assert!(
            Path::new(path).exists(),
            "drone PNG `{path}` missing on disk"
        );
        let bevy_path = bevy_asset_path(path);
        assert!(bevy_path.starts_with("sprites/drones/"));
    }

    // Verify PatrolTurret live rotating barrel tracks current_turret_angle_deg while paused.
    {
        let mut drone = app.world_mut().get_mut::<TargetDrone>(d2.0).unwrap();
        drone.weapon_states[0].current_turret_angle_deg = 90.0;
    }
    app.update();
    let mut d_root_q = app.world_mut().query::<&DroneVisualRoot>();
    let patrol_root = d_root_q
        .iter(app.world())
        .find(|r| r.drone_entity == d2.0)
        .expect("patrol drone visual root");
    let (_, mk, pivot_ent) = patrol_root.weapon_pivots[0];
    assert_eq!(mk, MountKind::Turret);
    let pivot_tf = app.world().get::<Transform>(pivot_ent).unwrap();
    let (axis, angle) = pivot_tf.rotation.to_axis_angle();
    let signed_angle = if axis.z >= 0.0 { angle } else { -angle };
    assert!((signed_angle - std::f32::consts::FRAC_PI_2).abs() < 1e-3);

    // Despawning a drone cleans up its DroneVisualRoot.
    app.world_mut().entity_mut(d1.0).despawn();
    app.world_mut().entity_mut(d3.0).despawn();
    app.update();
    assert_eq!(
        app.world()
            .resource::<RenderedCombatRegistry>()
            .drones
            .len(),
        1
    );

    // 2. Headless fallback without AssetPlugin: clean DroneVisualRoot & DroneExteriorSprite fallback.
    let mut headless = setup_paused_sim_ui_app();
    let _dh = spawn_test_drone(&mut headless, "drone_hostile_gunship", [400.0, 0.0], 0.0);
    headless.update();
    let mut h_q = headless.world_mut().query::<&DroneExteriorSprite>();
    let hs = h_q.single(headless.world()).expect("headless drone sprite");
    assert!(!hs.loaded_via_asset_server);
    assert_eq!(
        hs.sprite_path.as_deref(),
        Some("assets/sprites/drones/drone_hostile_gunship.png")
    );
}

#[test]
fn fixed_cannons_rotating_turrets_and_firing_arc_cones_render_across_triggers() {
    let mut app = setup_paused_sim_ui_app();

    let (ship_ent, ship_pid) = {
        let mut q = app
            .world_mut()
            .query_filtered::<(Entity, &PersistentId), With<ShipHull>>();
        let (e, p) = q.single(app.world()).unwrap();
        (e, *p)
    };

    // Starter aegis_mule_mk1 has 2 Fixed cannons + 1 Dorsal Turret.
    let mounts: Vec<(PersistentId, MountKind, Entity, Entity, Entity, Entity)> = {
        let mut q = app.world_mut().query::<&WeaponMountVisualRoot>();
        q.iter(app.world())
            .map(|m| {
                (
                    m.submodule_id,
                    m.mount_kind,
                    m.barrel_pivot,
                    m.arc_cone_root,
                    m.aim_line_pivot,
                    m.aim_line_bar,
                )
            })
            .collect()
    };
    assert_eq!(mounts.len(), 3);
    assert_eq!(
        mounts
            .iter()
            .filter(|(_, mk, ..)| *mk == MountKind::Fixed)
            .count(),
        2
    );
    assert_eq!(
        mounts
            .iter()
            .filter(|(_, mk, ..)| *mk == MountKind::Turret)
            .count(),
        1
    );

    // Firing-arc cones start hidden.
    for (_, _, _, cone_ent, _, _) in &mounts {
        assert_eq!(
            *app.world().get::<Visibility>(*cone_ent).unwrap(),
            Visibility::Hidden
        );
    }

    // Rotate turret state while paused -> both exterior WeaponBarrelPivot and interior SubmoduleAimPivot track it.
    let (turret_ent, turret_pid, turret_sub_pos) = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PersistentId, &Submodule, &WeaponHardpointState)>();
        q.iter(app.world())
            .find(|(_, _, s, _)| {
                s.ship_id == ship_pid && s.hardpoint_id.as_deref() == Some("hp_dorsal_turret")
            })
            .map(|(e, p, s, _)| (e, *p, s.grid_pos))
            .unwrap()
    };
    {
        let mut ws = app
            .world_mut()
            .get_mut::<WeaponHardpointState>(turret_ent)
            .unwrap();
        ws.current_turret_angle_deg = 135.0;
        ws.status_flags.insert(WeaponStatusFlags::OUT_OF_ARC);
    }
    app.update();

    let (_, _, turret_pivot, turret_cone, aim_pivot, aim_bar) = mounts
        .iter()
        .find(|(pid, ..)| *pid == turret_pid)
        .copied()
        .unwrap();
    let (_, ext_angle) = app
        .world()
        .get::<Transform>(turret_pivot)
        .unwrap()
        .rotation
        .to_axis_angle();
    assert!((ext_angle - 135.0_f32.to_radians()).abs() < 1e-3);

    let sub_aim_ent = {
        let mut q = app.world_mut().query::<&SubmoduleVisualRoot>();
        q.iter(app.world())
            .find(|r| r.submodule_entity == turret_ent)
            .and_then(|r| r.turret_well_aim_pivot)
            .expect("TurretWell aim pivot")
    };
    let (_, int_angle) = app
        .world()
        .get::<Transform>(sub_aim_ent)
        .unwrap()
        .rotation
        .to_axis_angle();
    assert!((int_angle - 135.0_f32.to_radians()).abs() < 1e-3);

    // Trigger 1: Hovering the turret's interior Floor tile reveals its firing-arc cone & aim-line.
    app.world_mut().resource_mut::<SelectedTileState>().selected =
        Some(project_horizon::ui::TileTarget {
            ship_entity: ship_ent,
            pos: turret_sub_pos,
        });
    app.update();
    assert_eq!(
        *app.world().get::<Visibility>(turret_cone).unwrap(),
        Visibility::Inherited
    );
    let (_, aim_ang) = app
        .world()
        .get::<Transform>(aim_pivot)
        .unwrap()
        .rotation
        .to_axis_angle();
    assert!((aim_ang - 135.0_f32.to_radians()).abs() < 1e-3);
    // OUT_OF_ARC swaps aim-line material to cone_out_of_arc_mat.
    let out_mat = app
        .world()
        .resource::<CombatRenderAssets>()
        .cone_out_of_arc_mat
        .clone();
    assert_eq!(
        app.world()
            .get::<MeshMaterial2d<ColorMaterial>>(aim_bar)
            .unwrap()
            .0,
        out_mat
    );

    // Clear tile selection -> cone hides again.
    app.world_mut().resource_mut::<SelectedTileState>().selected = None;
    app.update();
    assert_eq!(
        *app.world().get::<Visibility>(turret_cone).unwrap(),
        Visibility::Hidden
    );

    // Trigger 2: Clicking/selecting weapon in Weapons Tactical Strip shows its firing-arc cone.
    let inspect_btn = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &WeaponSlotInspectButton)>();
        q.iter(app.world())
            .find_map(|(e, b)| (b.submodule_id == turret_pid).then_some(e))
            .expect("WeaponSlotInspectButton")
    };
    app.world_mut().trigger(Activate {
        entity: inspect_btn,
    });
    app.update();
    assert_eq!(
        app.world()
            .resource::<WeaponCombatUiState>()
            .selected_weapon,
        Some(turret_pid)
    );
    assert_eq!(
        *app.world().get::<Visibility>(turret_cone).unwrap(),
        Visibility::Inherited
    );
    app.world_mut().trigger(Activate {
        entity: inspect_btn,
    });
    app.update();
    assert_eq!(
        *app.world().get::<Visibility>(turret_cone).unwrap(),
        Visibility::Hidden
    );

    // Trigger 3: Actively Left-dragging a Bezier handle or Right-dragging a Bezier vector shows all weapon firing-arc cones while paused.
    let wp_pos = Vec2::new(420.0, 120.0);
    app.world_mut().write_message(
        project_horizon::systems::SetBezierFlightPlan::from_waypoints(
            ship_ent,
            vec![project_horizon::systems::BezierWaypoint {
                pos: wp_pos.to_array(),
                target_speed: 120.0,
            }],
            project_horizon::components::FacingMode::FollowTangent,
        ),
    );
    app.update();
    move_camera_and_cursor_to_world(&mut app, wp_pos);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    app.update();
    assert!(
        app.world()
            .resource::<FlightPlannerState>()
            .active_drag
            .is_some()
    );
    for (_, _, _, cone_ent, _, _) in &mounts {
        assert_eq!(
            *app.world().get::<Visibility>(*cone_ent).unwrap(),
            Visibility::Inherited
        );
    }
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear_just_pressed(MouseButton::Left);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
    for (_, _, _, cone_ent, _, _) in &mounts {
        assert_eq!(
            *app.world().get::<Visibility>(*cone_ent).unwrap(),
            Visibility::Hidden
        );
    }

    // Also shown while actively Right-dragging a Bezier vector (`right_drag_exceeded_deadzone`).
    {
        let mut win_q = app
            .world_mut()
            .query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>();
        win_q
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(Vec2::new(100.0, 100.0)));
    }
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Right);
    app.update();
    {
        let mut win_q = app
            .world_mut()
            .query_filtered::<&mut Window, With<bevy::window::PrimaryWindow>>();
        win_q
            .single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(Vec2::new(140.0, 100.0)));
    }
    app.update();
    assert!(
        app.world()
            .resource::<CameraRig>()
            .right_drag_exceeded_deadzone
    );
    for (_, _, _, cone_ent, _, _) in &mounts {
        assert_eq!(
            *app.world().get::<Visibility>(*cone_ent).unwrap(),
            Visibility::Inherited
        );
    }
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Right);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
    for (_, _, _, cone_ent, _, _) in &mounts {
        assert_eq!(
            *app.world().get::<Visibility>(*cone_ent).unwrap(),
            Visibility::Hidden
        );
    }
}

#[test]
fn four_arc_shields_hit_flashes_and_kinetic_vs_thermal_projectiles() {
    let mut app = setup_paused_sim_ui_app();
    let ship_ent = {
        let mut q = app.world_mut().query_filtered::<Entity, With<ShipHull>>();
        q.single(app.world()).unwrap()
    };

    // Ship has 4-arc ShieldArcVisualRoot with 4 quadrants × 4 segments.
    let ship_shield_root = {
        let mut q = app.world_mut().query::<&ShieldArcVisualRoot>();
        q.iter(app.world())
            .find(|r| r.owner_entity == ship_ent)
            .cloned()
            .expect("ship shield visual root")
    };
    let combat_assets = app.world().resource::<CombatRenderAssets>().clone();

    // Initially full -> all 4 segments of Fore arc use shield_healthy_mat.
    for seg_ent in ship_shield_root.quadrant_segments[0] {
        assert_eq!(
            app.world()
                .get::<MeshMaterial2d<ColorMaterial>>(seg_ent)
                .unwrap()
                .0,
            combat_assets.shield_healthy_mat
        );
    }

    // Drain Fore shield by 70% -> triggers directional hit flash + reduces lit segments to 2.
    {
        let mut shields = app.world_mut().get_mut::<ShieldArcs>(ship_ent).unwrap();
        shields.fore.current = shields.fore.max * 0.30;
    }
    app.update();
    // Lit segments flash on the impact frame!
    assert_eq!(
        app.world()
            .get::<MeshMaterial2d<ColorMaterial>>(ship_shield_root.quadrant_segments[0][0])
            .unwrap()
            .0,
        combat_assets.shield_flash_mat
    );
    // Depleted segments (indices 2, 3) still flash or stay depleted; after flash decays, 2 lit remain low, 2 depleted.
    for _ in 0..25 {
        app.update();
    }
    assert_eq!(
        app.world()
            .get::<MeshMaterial2d<ColorMaterial>>(ship_shield_root.quadrant_segments[0][0])
            .unwrap()
            .0,
        combat_assets.shield_low_mat
    );
    assert_eq!(
        app.world()
            .get::<MeshMaterial2d<ColorMaterial>>(ship_shield_root.quadrant_segments[0][3])
            .unwrap()
            .0,
        combat_assets.shield_depleted_mat
    );

    // Tactical HUD strip Fore bar reflects 30%.
    let fore_hud_txt = {
        let mut q = app.world_mut().query::<(&ShieldHudBarText, &Text)>();
        q.iter(app.world())
            .find_map(|(b, t)| (b.kind == ShieldArcKind::Fore).then_some(t.0.clone()))
            .unwrap()
    };
    assert_eq!(fore_hud_txt, "FORE [##..] 30%");

    // Spawn Kinetic and Thermal projectiles and verify ProjectileVisualRoot renders & tracks poses.
    let k_ent = app
        .world_mut()
        .spawn((
            PersistentId(9001),
            Projectile {
                damage_profile: DamageProfile::Kinetic,
                x: 150.0,
                y: 20.0,
                vx: 500.0,
                vy: 0.0,
                ..default()
            },
        ))
        .id();
    let t_ent = app
        .world_mut()
        .spawn((
            PersistentId(9002),
            Projectile {
                damage_profile: DamageProfile::Thermal,
                x: -80.0,
                y: 60.0,
                vx: 0.0,
                vy: 400.0,
                ..default()
            },
        ))
        .id();
    app.update();

    let proj_vis: Vec<(Entity, Vec3)> = {
        let mut q = app
            .world_mut()
            .query::<(&ProjectileVisualRoot, &Transform)>();
        q.iter(app.world())
            .map(|(p, tf)| (p.projectile_entity, tf.translation))
            .collect()
    };
    assert_eq!(proj_vis.len(), 2);
    assert!(
        proj_vis
            .iter()
            .any(|(e, p)| *e == k_ent && (p.x - 150.0).abs() < 1e-2)
    );
    assert!(
        proj_vis
            .iter()
            .any(|(e, p)| *e == t_ent && (p.y - 60.0).abs() < 1e-2)
    );

    app.world_mut().entity_mut(k_ent).despawn();
    app.update();
    assert_eq!(
        app.world()
            .resource::<RenderedCombatRegistry>()
            .projectiles
            .len(),
        1
    );
}

#[test]
fn drone_picking_weapons_strip_manning_and_status_badges_end_to_end() {
    // 1. UiPlugin-only check: clicking drone & clicking mode button emit commands without mutating sim directly.
    let mut ui_only = App::new();
    ui_only.add_plugins((MinimalPlugins, UiPlugin));
    spawn_primary_window(&mut ui_only);
    let ui_ship = ui_only
        .world_mut()
        .spawn((
            PersistentId(1),
            ShipHull {
                hull_id: "aegis_mule_mk1".into(),
                display_name: "Mule".into(),
                manufacturer_id: "aegis_vanguard".into(),
                hull_class: project_horizon::components::HullClass::LightCourier,
                base_hull_hp: 450.0,
                current_hull_hp: 450.0,
                mass_tons: 180.0,
                hardpoints: Vec::new(),
            },
            ShipInteriorGrid {
                width: 4,
                height: 4,
                tiles: vec![
                    ShipTile {
                        kind: TileKind::Floor,
                        door_open: false,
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
                    16
                ],
            },
            SpaceTransform::default(),
            CombatTargetState::default(),
        ))
        .id();
    let ui_drone_pid = PersistentId(42);
    ui_only.world_mut().spawn((
        ui_drone_pid,
        TargetDrone {
            display_name: "Buoy".into(),
            hull_hp: 100.0,
            max_hull_hp: 100.0,
            radius: 26.0,
            ..default()
        },
        SpaceTransform {
            x: 320.0,
            y: 0.0,
            rotation: 0.0,
        },
        ShieldArcs::default(),
    ));
    ui_only.update();

    move_camera_and_cursor_to_world(&mut ui_only, Vec2::new(320.0, 0.0));
    click_mouse_button(&mut ui_only, MouseButton::Left);
    assert_eq!(
        ui_only
            .world()
            .get::<CombatTargetState>(ui_ship)
            .unwrap()
            .selected_target,
        None,
        "UiPlugin must never mutate CombatTargetState directly"
    );
    assert!(
        read_all_messages::<SelectCombatTarget>(ui_only.world()).contains(&SelectCombatTarget {
            ship_entity: ui_ship,
            target_id: Some(ui_drone_pid),
        })
    );

    // 2. Full SimPlugin + UiPlugin paused end-to-end flow.
    let mut app = setup_paused_sim_ui_app();
    let (ship_ent, ship_pid) = {
        let mut q = app
            .world_mut()
            .query_filtered::<(Entity, &PersistentId), With<ShipHull>>();
        let (e, p) = q.single(app.world()).unwrap();
        (e, *p)
    };
    let (_drone_ent, drone_pid) = spawn_test_drone(
        &mut app,
        "drone_hostile_gunship",
        [420.0, 0.0],
        std::f32::consts::PI,
    );
    app.update();

    // Outside ShipInteriorGrid bounds, Left-click prioritizes:
    // Bezier handle/waypoint drag > hostile drone target selection > deselect crew/tile.
    let crew_ent = app
        .world_mut()
        .query_filtered::<Entity, With<CrewMember>>()
        .iter(app.world())
        .next()
        .expect("crew member");
    app.world_mut().resource_mut::<SelectedCrewState>().selected = Some(crew_ent);

    // Place a Bezier waypoint directly on top of the drone and Left-click it:
    // handle drag MUST win over drone target selection AND must NOT deselect crew.
    app.world_mut().write_message(
        project_horizon::systems::SetBezierFlightPlan::from_waypoints(
            ship_ent,
            vec![project_horizon::systems::BezierWaypoint {
                pos: [420.0, 0.0],
                target_speed: 120.0,
            }],
            project_horizon::components::FacingMode::FollowTangent,
        ),
    );
    app.update();
    move_camera_and_cursor_to_world(&mut app, Vec2::new(420.0, 0.0));
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world()
            .get::<CombatTargetState>(ship_ent)
            .unwrap()
            .selected_target,
        None
    );
    assert_eq!(
        app.world().resource::<SelectedCrewState>().selected,
        Some(crew_ent)
    );

    // Clear the flight plan so no handle sits at the drone. Now Left-click selects the drone
    // AND must NOT deselect the active crew member.
    app.world_mut()
        .write_message(project_horizon::systems::ClearBezierFlightPlan {
            ship_entity: ship_ent,
        });
    app.update();

    // Click drone -> selects target, updates reticle & Tactical Strip target readout.
    move_camera_and_cursor_to_world(&mut app, Vec2::new(420.0, 0.0));
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world()
            .get::<CombatTargetState>(ship_ent)
            .unwrap()
            .selected_target,
        Some(drone_pid)
    );
    let (reticle_vis, reticle_label_ent) = {
        let mut q = app
            .world_mut()
            .query::<(&TargetSelectionReticle, &Visibility)>();
        let (r, v) = q.single(app.world()).unwrap();
        (*v, r.label)
    };
    assert_eq!(reticle_vis, Visibility::Visible);
    let reticle_txt = app
        .world()
        .get::<Text2d>(reticle_label_ent)
        .unwrap()
        .0
        .clone();
    assert!(reticle_txt.contains("[TGT] 420u"));
    let hud_tgt_txt = {
        let mut q = app
            .world_mut()
            .query_filtered::<&Text, With<CombatTargetHudText>>();
        q.single(app.world()).unwrap().0.clone()
    };
    assert!(hud_tgt_txt.contains("Corsair Raider Gunship Drone"));

    // Verify Co-Pilot FireControl starts manned by starter gunner -> fixed weapons READY, dorsal turret UNMANNED.
    let copilot_txt = {
        let mut q = app
            .world_mut()
            .query_filtered::<&Text, With<CoPilotStatusHudText>>();
        q.single(app.world()).unwrap().0.clone()
    };
    assert!(copilot_txt.contains("MANNED"));

    let (fixed_pid, turret_ent, turret_pid, turret_pos, fixed_pos) = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &PersistentId, &Submodule)>();
        let mut fixed_pid = PersistentId(0);
        let mut fixed_pos = GridPos(0, 0);
        let mut turret_ent = Entity::PLACEHOLDER;
        let mut turret_pid = PersistentId(0);
        let mut turret_pos = GridPos(0, 0);
        for (e, pid, s) in q.iter(app.world()) {
            if s.ship_id != ship_pid || s.category != SubmoduleCategory::Weapon {
                continue;
            }
            if s.hardpoint_id.as_deref() == Some("hp_port_cannon") {
                fixed_pid = *pid;
                fixed_pos = s.grid_pos;
            } else if s.hardpoint_id.as_deref() == Some("hp_dorsal_turret") {
                turret_ent = e;
                turret_pid = *pid;
                turret_pos = s.grid_pos;
            }
        }
        (fixed_pid, turret_ent, turret_pid, turret_pos, fixed_pos)
    };

    // Strip header shows [ANTI-SM] [CO-PILOT FIXED] and [MULTI] [TURRET].
    let headers: Vec<String> = {
        let mut q = app.world_mut().query::<(&WeaponSlotHeaderText, &Text)>();
        q.iter(app.world()).map(|(_, t)| t.0.clone()).collect()
    };
    assert!(
        headers
            .iter()
            .any(|h| h.contains("[ANTI-SM]") && h.contains("[CO-PILOT FIXED]"))
    );
    assert!(
        headers
            .iter()
            .any(|h| h.contains("[MULTI]") && h.contains("[TURRET]"))
    );
    let badge_for = |world: &mut World, pid: PersistentId| -> String {
        let mut q = world.query::<(&WeaponSlotStatusText, &Text)>();
        q.iter(world)
            .find_map(|(b, t)| (b.submodule_id == pid).then_some(t.0.clone()))
            .unwrap()
    };
    assert_eq!(badge_for(app.world_mut(), fixed_pid), "[OK] READY");
    assert_eq!(badge_for(app.world_mut(), turret_pid), "[!] UNMANNED");

    // Toggle Fixed weapon firing mode to HoldFire via WeaponModeButton Activate while paused.
    let hold_btn = {
        let mut q = app.world_mut().query::<(Entity, &WeaponModeButton)>();
        q.iter(app.world())
            .find_map(|(e, b)| {
                (b.submodule_id == fixed_pid && b.mode == WeaponFiringMode::HoldFire).then_some(e)
            })
            .expect("HoldFire button")
    };
    app.world_mut().trigger(Activate { entity: hold_btn });
    app.update();
    let fixed_mode = {
        let mut q = app
            .world_mut()
            .query::<(&PersistentId, &WeaponHardpointState)>();
        q.iter(app.world())
            .find_map(|(p, ws)| (*p == fixed_pid).then_some(ws.firing_mode))
            .unwrap()
    };
    assert_eq!(fixed_mode, WeaponFiringMode::HoldFire);

    // Assign a crew member to man the Dorsal Turret Floor tile (6, 4) via [M] Order Mode -> issues ManStation!
    let crew_ent = {
        let mut q = app
            .world_mut()
            .query::<(Entity, &CrewMember, &CrewLocation)>();
        q.iter(app.world())
            .find_map(|(e, m, _)| (m.department == Department::Logistics).then_some(e))
            .unwrap()
    };
    app.world_mut().resource_mut::<SelectedCrewState>().selected = Some(crew_ent);
    tap_key(&mut app, KeyCode::KeyM);
    let grid = app
        .world()
        .get::<ShipInteriorGrid>(ship_ent)
        .unwrap()
        .clone();
    let turret_world = grid_to_local_center(
        turret_pos.x(),
        turret_pos.y(),
        grid.width,
        grid.height,
        TILE_SIZE,
    );
    move_camera_and_cursor_to_world(&mut app, turret_world);
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world()
            .get::<CrewMember>(crew_ent)
            .unwrap()
            .current_order,
        CrewOrder::ManStation(turret_pid)
    );
    // Also verify fixed breech Floor tile (7, 1) accepts ManStation cleanly via order_for_tile_with_stations.
    let fixed_tile = grid.get(fixed_pos.x(), fixed_pos.y()).unwrap();
    let subs_vec: Vec<(PersistentId, Submodule)> = {
        let mut q = app.world_mut().query::<(&PersistentId, &Submodule)>();
        q.iter(app.world()).map(|(p, s)| (*p, s.clone())).collect()
    };
    let sub_refs: Vec<(&PersistentId, &Submodule)> = subs_vec.iter().map(|(p, s)| (p, s)).collect();
    assert_eq!(
        project_horizon::ui::order_for_tile_with_stations(
            fixed_pos, fixed_tile, &sub_refs, ship_pid
        ),
        Some(CrewOrder::ManStation(fixed_pid))
    );

    // Station the crew member at the dorsal turret tile so it becomes READY while paused, then OVERHEAT.
    {
        let mut loc = app.world_mut().get_mut::<CrewLocation>(crew_ent).unwrap();
        loc.tile = turret_pos;
        loc.path.clear();
    }
    app.update();
    assert_eq!(badge_for(app.world_mut(), turret_pid), "[OK] READY");

    {
        let mut sub = app.world_mut().get_mut::<Submodule>(turret_ent).unwrap();
        sub.thermal.overheated = true;
    }
    {
        let mut ws = app
            .world_mut()
            .get_mut::<WeaponHardpointState>(turret_ent)
            .unwrap();
        ws.status_flags = WeaponStatusFlags::OVERHEATED;
    }
    app.update();
    let turret_badge = badge_for(app.world_mut(), turret_pid);
    assert!(
        turret_badge.contains("OVERHEAT"),
        "expected OVERHEAT badge, got `{turret_badge}`"
    );

    // Clear target button clears CombatTargetState.selected_target.
    let clear_btn = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<ClearCombatTargetButton>>();
        q.single(app.world()).unwrap()
    };
    app.world_mut().trigger(Activate { entity: clear_btn });
    app.update();
    assert_eq!(
        app.world()
            .get::<CombatTargetState>(ship_ent)
            .unwrap()
            .selected_target,
        None
    );

    // Verify HudInputBlocker prevents drone click-through.
    let blocker_ent = app
        .world_mut()
        .spawn((
            HudInputBlocker,
            Hovered(true),
            Node {
                display: Display::Flex,
                ..default()
            },
        ))
        .id();
    move_camera_and_cursor_to_world(&mut app, Vec2::new(420.0, 0.0));
    click_mouse_button(&mut app, MouseButton::Left);
    assert_eq!(
        app.world()
            .get::<CombatTargetState>(ship_ent)
            .unwrap()
            .selected_target,
        None
    );
    app.world_mut().entity_mut(blocker_ent).despawn();
    let _ = (
        AssignCrewOrder {
            crew_entity: crew_ent,
            order: CrewOrder::FollowDepartmentStance,
        },
        pick_drone_at_world_pos(Vec2::ZERO, std::iter::empty(), 1.0),
        drone_pick_radius(26.0, 1.0),
        spawn_ship as fn(&mut Commands, &DataRegistry, &str, &mut PersistentIdGenerator) -> _,
        recompute_ship_power as fn(&mut ShipInteriorGrid, Option<PersistentId>, &[&Submodule]),
    );
}

#[test]
fn tile_inspector_displays_heat_pct_and_brand_status() {
    let mut app = setup_paused_sim_ui_app();
    let ship_ent = {
        let mut q = app.world_mut().query_filtered::<Entity, With<ShipHull>>();
        q.single(app.world()).unwrap()
    };

    // Install a Helios weapon on the starter Aegis Mule (cross-brand mismatch 1.20x) with 64% heat.
    let helios_sub_pid = PersistentId(777);
    let ship_pid = *app.world().get::<PersistentId>(ship_ent).unwrap();
    app.world_mut().spawn((
        helios_sub_pid,
        Submodule {
            def_id: "helios_pulse_turret_m1".into(),
            display_name: "Helios M1 Swivel Pulse Turret".into(),
            manufacturer_id: "helios_dynamics".into(),
            category: SubmoduleCategory::Weapon,
            ship_id: ship_pid,
            grid_pos: GridPos(4, 2),
            footprint: GridSize {
                width: 1,
                height: 1,
            },
            power_output_mw: 0.0,
            power_draw_mw: 5.5,
            gas_generation: HashMap::new(),
            gas_scrubbing: HashMap::new(),
            supports_automation: false,
            hardpoint_id: Some("hp_dorsal_turret".into()),
            active: true,
            power_shed: false,
            health: 100.0,
            thermal: ThermalState {
                heat: 64.0,
                max_heat: 100.0,
                overheated: false,
            },
        },
        WeaponHardpointState {
            hardpoint_id: "hp_dorsal_turret".into(),
            submodule_id: helios_sub_pid,
            current_turret_angle_deg: 0.0,
            cooldown_remaining: 0.0,
            firing_mode: WeaponFiringMode::FireAtWill,
            status_flags: WeaponStatusFlags::SLEWING,
            shots_fired: 0,
        },
    ));
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_ent)
            .unwrap();
        let tile = grid.get_mut(4, 2).unwrap();
        tile.submodule_id = Some(helios_sub_pid);
        tile.power_connected = true;
    }
    {
        let mut crew_q = app.world_mut().query::<&mut CrewLocation>();
        if let Some(mut loc) = crew_q.iter_mut(app.world_mut()).next() {
            loc.tile = GridPos(4, 2);
            loc.path.clear();
        }
    }
    // Move cursor off-ship so SelectedTileState.selected (4, 2) drives TileInspectorHudRoot cleanly.
    move_camera_and_cursor_to_world(&mut app, Vec2::new(-1200.0, -1200.0));
    app.world_mut().resource_mut::<SelectedTileState>().selected =
        Some(project_horizon::ui::TileTarget {
            ship_entity: ship_ent,
            pos: GridPos(4, 2),
        });
    app.update();

    let inspector_txt = {
        let mut q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorTelemetryText>>();
        q.single(app.world()).unwrap().0.clone()
    };
    assert!(inspector_txt.contains("Heat:    64%"));
    assert!(inspector_txt.contains("Mismatch 1.20x"));
    assert!(inspector_txt.contains("SLEWING"));

    #[cfg(feature = "dev-tools")]
    {
        let dev_txt = {
            let mut q = app
                .world_mut()
                .query_filtered::<&Text, With<DevToolsTelemetryText>>();
            q.single(app.world()).unwrap().0.clone()
        };
        assert!(dev_txt.contains("Heat:    64%"));
        assert!(dev_txt.contains("Mismatch 1.20x"));
    }
}

#[cfg(feature = "dev-tools")]
#[test]
fn dev_tools_drone_sandbox_spawns_all_three_presets_and_clears_drones() {
    let mut app = setup_paused_sim_ui_app();

    let spawn_buttons: Vec<(Entity, String)> = {
        let mut q = app.world_mut().query::<(Entity, &DevSpawnDroneButton)>();
        q.iter(app.world())
            .map(|(e, b)| (e, b.drone_def_id.clone()))
            .collect()
    };
    assert_eq!(spawn_buttons.len(), DEV_DRONE_SPAWN_OPTIONS.len());

    // Click each of the 3 drones.ron preset spawn buttons.
    for (btn_ent, drone_id) in &spawn_buttons {
        app.world_mut().trigger(Activate { entity: *btn_ent });
        app.update();
        let msgs = read_all_messages::<DevSpawnDroneCommand>(app.world());
        assert!(
            msgs.iter().any(|m| m.drone_def_id == *drone_id),
            "expected DevSpawnDroneCommand for {drone_id}"
        );
    }

    let spawned_ids: Vec<String> = {
        let mut q = app.world_mut().query::<&TargetDrone>();
        q.iter(app.world())
            .map(|d| d.drone_def_id.clone())
            .collect()
    };
    assert_eq!(spawned_ids.len(), 3);
    for (expected_id, _) in DEV_DRONE_SPAWN_OPTIONS {
        assert!(spawned_ids.iter().any(|id| id == expected_id));
    }

    let hdr = {
        let mut q = app
            .world_mut()
            .query_filtered::<&Text, With<DevDroneSandboxHeaderText>>();
        q.single(app.world()).unwrap().0.clone()
    };
    assert!(hdr.contains("Active: 3"));

    // Click Clear Drones button -> emits DevClearDronesCommand and despawns all 3 drones.
    let clear_btn = {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<DevClearDronesButton>>();
        q.single(app.world()).unwrap()
    };
    app.world_mut().trigger(Activate { entity: clear_btn });
    app.update();
    assert!(!read_all_messages::<DevClearDronesCommand>(app.world()).is_empty());
    assert_eq!(
        app.world_mut()
            .query::<&TargetDrone>()
            .iter(app.world())
            .count(),
        0
    );

    // Switch hull to helios_gladius_mk1 and verify Weapons Strip rebuilds 4 weapons + PD + ANTI-LG + Helios +15%.
    app.world_mut().write_message(DevSwitchShipHullCommand {
        hull_id: "helios_gladius_mk1".into(),
    });
    app.update();
    app.update();

    let headers: Vec<String> = {
        let mut q = app.world_mut().query::<(&WeaponSlotHeaderText, &Text)>();
        q.iter(app.world()).map(|(_, t)| t.0.clone()).collect()
    };
    assert_eq!(headers.len(), 4);
    assert!(
        headers
            .iter()
            .any(|h| h.contains("[PD]") && h.contains("[TURRET]"))
    );
    assert!(
        headers
            .iter()
            .any(|h| h.contains("[ANTI-LG]") && h.contains("[CO-PILOT FIXED]"))
    );

    let gladius_ent = {
        let mut q = app.world_mut().query_filtered::<Entity, With<ShipHull>>();
        q.single(app.world()).unwrap()
    };
    move_camera_and_cursor_to_world(&mut app, Vec2::new(-1200.0, -1200.0));
    app.world_mut().resource_mut::<SelectedTileState>().selected =
        Some(project_horizon::ui::TileTarget {
            ship_entity: gladius_ent,
            pos: GridPos(10, 1),
        });
    app.update();
    let gladius_inspector = {
        let mut q = app
            .world_mut()
            .query_filtered::<&Text, With<TileInspectorTelemetryText>>();
        q.single(app.world()).unwrap().0.clone()
    };
    assert!(gladius_inspector.contains("Helios +15%"));
}
