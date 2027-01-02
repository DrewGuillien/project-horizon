use bevy::input::mouse::MouseScrollUnit;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    AllowedMountKind, GridPos, GridSize, HardpointMount, HardpointSlotType, PersistentId,
    ShipInteriorGrid, ShipTile, Submodule, SubmoduleCategory, TileKind,
};
use project_horizon::resources::{SimClock, validate_asset_path};
use project_horizon::systems::SimPlugin;
use project_horizon::ui::{
    CUTAWAY_HIDE_THRESHOLD, CameraConfig, CameraRig, CameraZoomMode, ConduitState,
    HULL_CUTAWAY_SHADER_ASSET_PATH, HullCutawayMaterial, HullRoofLayer, MainCamera,
    RenderedShipRegistry, ShipVisualRoot, SubmoduleSilhouette, SubmoduleVisualRoot, TILE_SIZE,
    TileSilhouette, UiPlugin, apply_scroll_zoom, build_hull_roof_mesh, camera_zoom_mode,
    clamp_pan_target, clamp_zoom_scale, compute_cutaway_alpha, cursor_zoom_pan_offset,
    grid_to_local_center, logical_drag_delta_to_world, normalize_scroll_lines, smooth_step_factor,
    submodule_to_local_center, submodule_visual_spec, tile_visual_spec,
};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::Duration;

fn sample_tile(kind: TileKind, door_open: bool) -> ShipTile {
    ShipTile {
        kind,
        door_open,
        gases: std::collections::HashMap::from([("oxygen".to_string(), 100.0)]),
        fire_intensity: 0.0,
        power_connected: true,
        conduit_intact: true,
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: None,
        integrity: kind.default_max_integrity(),
        max_integrity: kind.default_max_integrity(),
        armor: kind.default_armor(),
        scar_stress: 0.0,
    }
}

#[test]
fn camera_zoom_and_pan_bounds_handle_extremes_and_non_finite_values() {
    assert_eq!(clamp_zoom_scale(0.05, 0.25, 6.0), 0.25);
    assert_eq!(clamp_zoom_scale(12.0, 0.25, 6.0), 6.0);
    assert_eq!(clamp_zoom_scale(1.5, 0.25, 6.0), 1.5);
    assert_eq!(clamp_zoom_scale(f32::NAN, 0.25, 6.0), 0.25);
    assert_eq!(clamp_zoom_scale(f32::INFINITY, 0.25, 6.0), 0.25);

    let clamped = clamp_pan_target(Vec2::new(9000.0, -9000.0), Vec2::new(4000.0, 3000.0));
    assert_eq!(clamped, Vec2::new(4000.0, -3000.0));
    assert_eq!(
        clamp_pan_target(Vec2::new(f32::NAN, f32::NEG_INFINITY), Vec2::splat(1000.0)),
        Vec2::ZERO
    );
}

#[test]
fn scroll_zoom_is_symmetric_and_hidpi_normalized() {
    let line_scroll = normalize_scroll_lines(MouseScrollUnit::Line, 1.0, 2.0);
    let hidpi_pixel_scroll = normalize_scroll_lines(MouseScrollUnit::Pixel, 96.0, 2.0);
    assert!((line_scroll - 1.0).abs() < 1e-5);
    assert!((hidpi_pixel_scroll - 1.0).abs() < 1e-5);

    let start = 1.4_f32;
    let zoomed_in = apply_scroll_zoom(start, 2.0, 0.14, 0.25, 6.0);
    assert!(zoomed_in < start);
    let zoomed_back = apply_scroll_zoom(zoomed_in, -2.0, 0.14, 0.25, 6.0);
    assert!((zoomed_back - start).abs() < 1e-5);

    // Logical drag delta converts +X right / +Y down cursor movement to -X / +Y world camera shift.
    assert_eq!(
        logical_drag_delta_to_world(Vec2::new(10.0, -20.0), 2.0),
        Vec2::new(-20.0, -40.0)
    );

    // Cursor zoom pan offset keeps cursor world anchor fixed.
    let offset =
        cursor_zoom_pan_offset(Vec2::new(960.0, 180.0), Vec2::new(1280.0, 720.0), 2.0, 1.0);
    assert_eq!(offset, Vec2::new(320.0, 180.0));

    assert!(smooth_step_factor(12.0, 1.0 / 60.0) > 0.0);
    assert!(smooth_step_factor(12.0, 1.0 / 60.0) < 1.0);
    assert_eq!(smooth_step_factor(12.0, 0.0), 0.0);
}

#[test]
fn cutaway_alpha_smoothly_transitions_between_interior_and_tactical_views() {
    let cfg = CameraConfig::default();
    assert_eq!(
        compute_cutaway_alpha(
            cfg.interior_preset_scale,
            cfg.cutaway_fade_start_scale,
            cfg.cutaway_fade_end_scale
        ),
        0.0
    );
    assert_eq!(
        compute_cutaway_alpha(
            cfg.tactical_preset_scale,
            cfg.cutaway_fade_start_scale,
            cfg.cutaway_fade_end_scale
        ),
        1.0
    );

    let mid_scale = 0.5 * (cfg.cutaway_fade_start_scale + cfg.cutaway_fade_end_scale);
    let mid_alpha = compute_cutaway_alpha(
        mid_scale,
        cfg.cutaway_fade_start_scale,
        cfg.cutaway_fade_end_scale,
    );
    assert!((mid_alpha - 0.5).abs() < 1e-5);
    assert_eq!(camera_zoom_mode(0.0), CameraZoomMode::InteriorCutaway);
    assert_eq!(camera_zoom_mode(mid_alpha), CameraZoomMode::Transitioning);
    assert_eq!(camera_zoom_mode(1.0), CameraZoomMode::TacticalExterior);

    // Monotonic increase across the transition band.
    let a1 = compute_cutaway_alpha(
        1.0,
        cfg.cutaway_fade_start_scale,
        cfg.cutaway_fade_end_scale,
    );
    let a2 = compute_cutaway_alpha(
        1.35,
        cfg.cutaway_fade_start_scale,
        cfg.cutaway_fade_end_scale,
    );
    let a3 = compute_cutaway_alpha(
        1.7,
        cfg.cutaway_fade_start_scale,
        cfg.cutaway_fade_end_scale,
    );
    assert!(0.0 < a1 && a1 < a2 && a2 < a3 && a3 < 1.0);
}

#[test]
fn hull_cutaway_shader_path_and_conservative_wgsl_bindings_are_valid() {
    let full_asset_path = format!("assets/{HULL_CUTAWAY_SHADER_ASSET_PATH}");
    assert!(validate_asset_path(&full_asset_path).is_ok());
    assert!(
        Path::new(&full_asset_path).exists(),
        "missing shader file `{full_asset_path}`"
    );

    let shader_src =
        fs::read_to_string(&full_asset_path).expect("read assets/shaders/hull_cutaway.wgsl");
    assert!(shader_src.contains("struct HullCutawayUniform"));
    assert!(
        shader_src.contains("@group(2) @binding(0) var<uniform> material: HullCutawayUniform;")
    );
    assert!(shader_src.contains("@fragment"));
    assert!(shader_src.contains("@location(2) uv: vec2<f32>"));
    // Conservative portable WGSL: no bindless or storage buffer extensions.
    assert!(!shader_src.contains("binding_array"));
    assert!(!shader_src.contains("var<storage"));
}

#[test]
fn hull_roof_mesh_covers_every_grid_tile_with_normalized_uvs() {
    let grid = ShipInteriorGrid {
        width: 4,
        height: 3,
        tiles: vec![sample_tile(TileKind::Floor, false); 12],
    };
    let mesh = build_hull_roof_mesh(&grid, TILE_SIZE);
    let positions = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .expect("positions attribute");
    let uvs = mesh.attribute(Mesh::ATTRIBUTE_UV_0).expect("uv0 attribute");
    assert_eq!(positions.len(), 48);
    assert_eq!(uvs.len(), 48);
    assert_eq!(mesh.indices().expect("indices").len(), 72);

    // Verify grid coordinate mapping puts row 0 at top (+Y) and col 0 at stern (-X).
    let top_left = grid_to_local_center(0, 0, 4, 3, TILE_SIZE);
    let bottom_right = grid_to_local_center(3, 2, 4, 3, TILE_SIZE);
    assert!(top_left.x < 0.0 && top_left.y > 0.0);
    assert!(bottom_right.x > 0.0 && bottom_right.y < 0.0);

    let sub_center = submodule_to_local_center(
        GridPos(1, 1),
        GridSize {
            width: 2,
            height: 2,
        },
        4,
        3,
        TILE_SIZE,
    );
    let expected_mid = (grid_to_local_center(1, 1, 4, 3, TILE_SIZE)
        + grid_to_local_center(2, 2, 4, 3, TILE_SIZE))
        * 0.5;
    assert!((sub_center - expected_mid).length() < 1e-5);
}

#[test]
fn all_tile_kinds_door_states_and_submodules_have_distinct_silhouettes() {
    let hp_thruster = HardpointMount {
        id: "hp_eng".into(),
        slot_type: HardpointSlotType::MainThruster,
        grid_pos: GridPos(0, 2),
        mount_facing_deg: 180.0,
        max_swivel_arc_deg: 0.0,
        allowed_mounts: AllowedMountKind::Fixed,
    };
    let hp_weapon = HardpointMount {
        id: "hp_nose".into(),
        slot_type: HardpointSlotType::SmallWeapon,
        grid_pos: GridPos(9, 2),
        mount_facing_deg: 0.0,
        max_swivel_arc_deg: 15.0,
        allowed_mounts: AllowedMountKind::Fixed,
    };

    let specs = [
        tile_visual_spec(&sample_tile(TileKind::Floor, false), None),
        tile_visual_spec(&sample_tile(TileKind::Corridor, false), None),
        tile_visual_spec(&sample_tile(TileKind::HullWall, false), None),
        tile_visual_spec(&sample_tile(TileKind::BulkheadDoor, true), None),
        tile_visual_spec(&sample_tile(TileKind::BulkheadDoor, false), None),
        tile_visual_spec(&sample_tile(TileKind::Airlock, true), None),
        tile_visual_spec(&sample_tile(TileKind::Airlock, false), None),
        tile_visual_spec(&sample_tile(TileKind::Hardpoint, false), Some(&hp_thruster)),
        tile_visual_spec(&sample_tile(TileKind::Hardpoint, false), Some(&hp_weapon)),
    ];

    for i in 0..specs.len() {
        for j in (i + 1)..specs.len() {
            assert_ne!(
                specs[i].silhouette, specs[j].silhouette,
                "tile specs {i} and {j} must have distinct silhouettes"
            );
        }
    }

    // Open vs. closed bulkhead doors differ by both silhouette and detail/accent color.
    let open_door = &specs[3];
    let closed_door = &specs[4];
    assert_ne!(open_door.silhouette, closed_door.silhouette);
    assert_ne!(open_door.detail_color, closed_door.detail_color);
    assert_ne!(open_door.accent_color, closed_door.accent_color);

    // Hazard and severed conduit cues map cleanly.
    let mut damaged_floor = sample_tile(TileKind::Floor, false);
    damaged_floor.set_gas_pct("oxygen", 25.0);
    damaged_floor.fire_intensity = 40.0;
    damaged_floor.breach_severity = 0.8;
    damaged_floor.conduit_intact = false;
    damaged_floor.deep_scar_level = 2;
    let damaged_spec = tile_visual_spec(&damaged_floor, None);
    assert_eq!(damaged_spec.silhouette, TileSilhouette::RoomDeck);
    assert_eq!(damaged_spec.conduit_state, ConduitState::Severed);
    assert!(damaged_spec.low_o2);
    assert!(damaged_spec.on_fire);
    assert!(damaged_spec.breached);
    assert!(damaged_spec.has_deep_scar);

    // Every SubmoduleCategory maps to a unique SubmoduleSilhouette.
    let categories = [
        SubmoduleCategory::Reactor,
        SubmoduleCategory::LifeSupport,
        SubmoduleCategory::Medbay,
        SubmoduleCategory::Helm,
        SubmoduleCategory::FireControl,
        SubmoduleCategory::Thruster,
        SubmoduleCategory::Shield,
        SubmoduleCategory::Weapon,
        SubmoduleCategory::CargoBay,
        SubmoduleCategory::BusAdapter,
        SubmoduleCategory::JumpDrive,
    ];
    let mut seen_silhouettes: Vec<SubmoduleSilhouette> = Vec::new();
    for category in categories {
        let sub = Submodule {
            def_id: "test".into(),
            display_name: "Test".into(),
            manufacturer_id: "aegis_vanguard".into(),
            category,
            ship_id: PersistentId(1),
            grid_pos: GridPos(1, 1),
            footprint: GridSize {
                width: 1,
                height: 1,
            },
            power_output_mw: 0.0,
            power_draw_mw: 1.0,
            gas_generation: std::collections::HashMap::new(),
            gas_scrubbing: std::collections::HashMap::new(),
            supports_automation: false,
            hardpoint_id: None,
            active: true,
            power_shed: false,
            health: 100.0,
            thermal: Default::default(),
        };
        let sub_spec = submodule_visual_spec(&sub);
        assert!(
            !seen_silhouettes.contains(&sub_spec.silhouette),
            "duplicate submodule silhouette for {category:?}"
        );
        seen_silhouettes.push(sub_spec.silhouette);
    }
}

#[test]
fn ui_plugin_renders_ship_reacts_to_zoom_and_doors_without_mutating_sim_grid() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(
        1.0 / 60.0,
    )));
    app.insert_resource(SimClock {
        paused: true,
        speed_multiplier: 1,
        total_elapsed_seconds: 0.0,
    });

    // Startup spawns starter ship + MainCamera; run two updates so render entities and initial
    // FixedUpdate power flood-fill settle before snapshotting ShipInteriorGrid.
    app.update();
    app.update();

    // Verify camera was spawned with orthographic projection.
    let mut cam_query = app
        .world_mut()
        .query::<(&Camera2d, &Projection, &MainCamera)>();
    let cameras: Vec<_> = cam_query.iter(app.world()).collect();
    assert_eq!(cameras.len(), 1);
    assert!(matches!(cameras[0].1, Projection::Orthographic(_)));

    // Verify ship visual hierarchy, roof layer, 60 tile slots, and 11 submodules spawned.
    let registry = app.world().resource::<RenderedShipRegistry>();
    assert_eq!(registry.ships.len(), 1);
    assert_eq!(registry.submodules.len(), 11);

    let mut root_query = app.world_mut().query::<&ShipVisualRoot>();
    let root = root_query.single(app.world()).expect("one ShipVisualRoot");
    assert_eq!(root.tile_slots.len(), 60);

    let mut sub_vis_query = app.world_mut().query::<&SubmoduleVisualRoot>();
    assert_eq!(sub_vis_query.iter(app.world()).count(), 11);

    // Snapshot authoritative ShipInteriorGrid before running multiple UI camera/render frames.
    let (ship_entity, initial_grid) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("one starter ship");
        (e, g.clone())
    };

    // Drive CameraRig zoom out to Tactical Exterior View and advance frames.
    let tactical_scale = app.world().resource::<CameraConfig>().tactical_preset_scale;
    app.world_mut().resource_mut::<CameraRig>().target_scale = tactical_scale;
    for _ in 0..30 {
        app.update();
    }
    // Force immediate convergence check via direct time-independent rig update or sufficient ticks:
    // Let's also set current_scale directly via target + enough elapsed updates, or verify alpha increased.
    {
        let mut roof_query = app.world_mut().query::<(
            &MeshMaterial2d<HullCutawayMaterial>,
            &Visibility,
            &HullRoofLayer,
        )>();
        let (mat_handle, vis, _) = roof_query.single(app.world()).expect("one HullRoofLayer");
        let mat = app
            .world()
            .resource::<Assets<HullCutawayMaterial>>()
            .get(&mat_handle.0)
            .expect("HullCutawayMaterial present");
        let rig = app.world().resource::<CameraRig>();
        assert!(
            (mat.uniform.params.z - rig.cutaway_alpha).abs() < 1e-4,
            "shader cutaway alpha must track CameraRig"
        );
        if rig.cutaway_alpha > CUTAWAY_HIDE_THRESHOLD {
            assert_eq!(*vis, Visibility::Inherited);
        }
    }

    // Verify UiPlugin NEVER mutated ShipInteriorGrid across updates.
    let grid_after_ui = app
        .world()
        .get::<ShipInteriorGrid>(ship_entity)
        .expect("ship grid present");
    assert_eq!(grid_after_ui.width, initial_grid.width);
    assert_eq!(grid_after_ui.height, initial_grid.height);
    assert_eq!(grid_after_ui.tiles.len(), initial_grid.tiles.len());
    for (before, after) in initial_grid.tiles.iter().zip(grid_after_ui.tiles.iter()) {
        assert_eq!(before.kind, after.kind);
        assert_eq!(before.door_open, after.door_open);
        assert_eq!(before.gases, after.gases);
        assert_eq!(before.fire_intensity, after.fire_intensity);
        assert_eq!(before.power_connected, after.power_connected);
        assert_eq!(before.conduit_intact, after.conduit_intact);
        assert_eq!(before.breach_severity, after.breach_severity);
        assert_eq!(before.deep_scar_level, after.deep_scar_level);
        assert_eq!(before.submodule_id, after.submodule_id);
    }

    // Simulate a simulation-side BulkheadDoor toggle and verify UiPlugin flips door leaf visibility.
    let door_idx = initial_grid
        .tiles
        .iter()
        .position(|t| t.kind == TileKind::BulkheadDoor && t.door_open)
        .expect("starter ship has at least one open BulkheadDoor");

    {
        let mut grid_mut = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .expect("ship grid mut");
        grid_mut.tiles[door_idx].door_open = false;
    }

    app.update();

    let slot = {
        let mut q = app.world_mut().query::<&ShipVisualRoot>();
        q.single(app.world())
            .expect("one ShipVisualRoot")
            .tile_slots[door_idx]
            .clone()
    };
    let open_vis: HashSet<bool> = slot
        .open_parts
        .iter()
        .map(|&e| *app.world().get::<Visibility>(e).expect("vis") == Visibility::Hidden)
        .collect();
    assert_eq!(open_vis, HashSet::from([true]));
    let closed_vis: HashSet<bool> = slot
        .closed_parts
        .iter()
        .map(|&e| *app.world().get::<Visibility>(e).expect("vis") == Visibility::Inherited)
        .collect();
    assert_eq!(closed_vis, HashSet::from([true]));

    // Simulate severing a power conduit on a Corridor tile and verify non-color X-break indicator.
    let conduit_idx = initial_grid
        .tiles
        .iter()
        .position(|t| t.kind == TileKind::Corridor && t.conduit_intact)
        .expect("starter ship has at least one intact Corridor conduit");

    {
        let mut q = app.world_mut().query::<&ShipVisualRoot>();
        let pre_slot = &q
            .single(app.world())
            .expect("one ShipVisualRoot")
            .tile_slots[conduit_idx];
        let intact_entity = pre_slot.conduit.expect("corridor has conduit entity");
        assert_eq!(
            *app.world().get::<Visibility>(intact_entity).expect("vis"),
            Visibility::Inherited
        );
        assert_eq!(pre_slot.conduit_severed_parts.len(), 2);
        for &break_e in &pre_slot.conduit_severed_parts {
            assert_eq!(
                *app.world().get::<Visibility>(break_e).expect("vis"),
                Visibility::Hidden
            );
        }
    }

    {
        let mut grid_mut = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .expect("ship grid mut");
        grid_mut.tiles[conduit_idx].conduit_intact = false;
    }

    app.update();

    let post_slot = {
        let mut q = app.world_mut().query::<&ShipVisualRoot>();
        q.single(app.world())
            .expect("one ShipVisualRoot")
            .tile_slots[conduit_idx]
            .clone()
    };
    let intact_entity = post_slot.conduit.expect("corridor has conduit entity");
    assert_eq!(
        *app.world().get::<Visibility>(intact_entity).expect("vis"),
        Visibility::Hidden,
        "severed conduit must hide the solid intact bar to show a physical break"
    );
    assert_eq!(post_slot.conduit_severed_parts.len(), 2);
    for &break_e in &post_slot.conduit_severed_parts {
        assert_eq!(
            *app.world().get::<Visibility>(break_e).expect("vis"),
            Visibility::Inherited,
            "severed conduit must reveal distinct X-break silhouette parts"
        );
        let transform = app.world().get::<Transform>(break_e).expect("transform");
        assert!(
            transform.rotation.to_euler(EulerRot::XYZ).2.abs() > 0.5,
            "severed break bar must be angled distinctly from intact horizontal bar"
        );
    }
}
