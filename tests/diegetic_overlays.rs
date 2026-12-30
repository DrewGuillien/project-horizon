use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use project_horizon::components::{
    HullClass, PersistentId, ShipHull, ShipInteriorGrid, ShipTile, TileKind,
};
use project_horizon::resources::{DataRegistry, GasDef, SimClock, SpeciesDef, ToxicGasSpec};
use project_horizon::systems::{SetSimClock, SimPlugin};
use project_horizon::ui::{
    ConduitState, DeepScarVisualTier, DiegeticOverlayState, FireIntensityTier, GasHazardTier,
    OxygenVisualTier, RenderedShipRegistry, ShipRenderAssets, ShipVisualRoot, TILE_SIZE,
    TileVisualSlot, UiPlugin, classify_deep_scar_tier, classify_fire_tier, classify_gas_hazard,
    classify_oxygen_tier, deep_scar_penalty_tags, fire_glyph_scales, format_deep_scar_telemetry,
    format_tile_telemetry, tile_visual_spec, tile_visual_spec_for_context, venting_chevron_pose,
};
use std::collections::HashMap;
use std::time::Duration;

fn sample_tile(kind: TileKind) -> ShipTile {
    let is_pressurized = matches!(
        kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Airlock
    );
    let has_conduit = matches!(
        kind,
        TileKind::Floor | TileKind::Corridor | TileKind::BulkheadDoor | TileKind::Hardpoint
    );
    let mut gases = std::collections::HashMap::new();
    if is_pressurized {
        gases.insert("oxygen".to_string(), 100.0);
    }
    ShipTile {
        kind,
        door_open: matches!(kind, TileKind::BulkheadDoor),
        gases,
        fire_intensity: 0.0,
        power_connected: has_conduit,
        conduit_intact: has_conduit,
        breach_severity: 0.0,
        deep_scar_level: 0,
        submodule_id: None,
        integrity: kind.default_max_integrity(),
        max_integrity: kind.default_max_integrity(),
        armor: kind.default_armor(),
        scar_stress: 0.0,
    }
}

fn spawn_test_ship(app: &mut App, tiles: Vec<ShipTile>, width: u16, height: u16) -> Entity {
    app.world_mut()
        .spawn((
            PersistentId(42),
            ShipHull {
                hull_id: "test_hull".into(),
                display_name: "Test Vessel".into(),
                manufacturer_id: "aegis_vanguard".into(),
                hull_class: HullClass::LightCourier,
                base_hull_hp: 400.0,
                current_hull_hp: 400.0,
                mass_tons: 150.0,
                hardpoints: Vec::new(),
            },
            ShipInteriorGrid {
                width,
                height,
                tiles,
            },
            Transform::default(),
        ))
        .id()
}

fn tile_slot(app: &mut App, idx: usize) -> TileVisualSlot {
    let mut q = app.world_mut().query::<&ShipVisualRoot>();
    q.single(app.world())
        .expect("one ShipVisualRoot")
        .tile_slots[idx]
        .clone()
}

fn vis_of(app: &App, entity: Entity) -> Visibility {
    *app.world().get::<Visibility>(entity).expect("Visibility")
}

fn mat_of(app: &App, entity: Entity) -> Handle<ColorMaterial> {
    app.world()
        .get::<MeshMaterial2d<ColorMaterial>>(entity)
        .expect("MeshMaterial2d<ColorMaterial>")
        .0
        .clone()
}

fn visible_pip_count(app: &App, pips: &[Entity]) -> usize {
    pips.iter()
        .filter(|&&e| vis_of(app, e) == Visibility::Inherited)
        .count()
}

#[test]
fn pure_overlay_classification_and_paused_poses_are_non_color_and_legible() {
    assert_eq!(
        classify_oxygen_tier(TileKind::HullWall, 0.0),
        OxygenVisualTier::Sealed
    );
    assert_eq!(
        classify_oxygen_tier(TileKind::Hardpoint, 0.0),
        OxygenVisualTier::Sealed
    );
    assert_eq!(
        classify_oxygen_tier(TileKind::Floor, 85.0),
        OxygenVisualTier::Normal
    );
    assert_eq!(
        classify_oxygen_tier(TileKind::Floor, 35.0),
        OxygenVisualTier::Low
    );
    assert_eq!(
        classify_oxygen_tier(TileKind::Corridor, 0.5),
        OxygenVisualTier::Vacuum
    );
    assert_eq!(
        classify_oxygen_tier(TileKind::Floor, f32::NAN),
        OxygenVisualTier::Vacuum
    );

    assert_eq!(classify_fire_tier(0.0), FireIntensityTier::None);
    assert_eq!(classify_fire_tier(f32::NAN), FireIntensityTier::None);
    assert_eq!(classify_fire_tier(20.0), FireIntensityTier::Smoldering);
    assert_eq!(classify_fire_tier(50.0), FireIntensityTier::Active);
    assert_eq!(classify_fire_tier(95.0), FireIntensityTier::Inferno);
    assert_eq!(FireIntensityTier::Smoldering.pip_count(), 1);
    assert_eq!(FireIntensityTier::Active.pip_count(), 2);
    assert_eq!(FireIntensityTier::Inferno.pip_count(), 3);

    // Unpowered-but-intact vs severed conduit vs hull wall specs.
    let mut unpowered_floor = sample_tile(TileKind::Floor);
    unpowered_floor.power_connected = false;
    let unpowered_spec = tile_visual_spec(&unpowered_floor, None);
    assert!(unpowered_spec.unpowered_dim);
    assert_eq!(unpowered_spec.conduit_state, ConduitState::Unpowered);

    let mut severed_corridor = sample_tile(TileKind::Corridor);
    severed_corridor.power_connected = false;
    severed_corridor.conduit_intact = false;
    let severed_spec = tile_visual_spec(&severed_corridor, None);
    assert!(severed_spec.unpowered_dim);
    assert_eq!(severed_spec.conduit_state, ConduitState::Severed);

    let mut breached_wall = sample_tile(TileKind::HullWall);
    breached_wall.breach_severity = 1.0;
    let wall_spec = tile_visual_spec(&breached_wall, None);
    assert!(!wall_spec.unpowered_dim);
    assert_eq!(wall_spec.oxygen_tier, OxygenVisualTier::Sealed);
    assert!(wall_spec.breached);

    // Paused venting chevrons retain staggered outward positions and strictly positive scales.
    let p0 = venting_chevron_pose(Vec2::ZERO, Vec2::X, 0, 0.0, 1.0, true);
    let p1 = venting_chevron_pose(Vec2::ZERO, Vec2::Y, 1, 0.0, 1.0, true);
    let p2 = venting_chevron_pose(Vec2::ZERO, Vec2::NEG_X, 2, 0.0, 1.0, true);
    assert!(p0.2.x > 4.0 && p0.2.y > 4.0);
    assert!(p1.2.x > 4.0 && p1.2.y > 4.0);
    assert!(p2.2.x > 4.0 && p2.2.y > 4.0);
    assert_ne!(p0.0, p1.0);

    // Fire glyphs scale monotonically across tiers even when paused.
    let (s_low, _) = fire_glyph_scales(FireIntensityTier::Smoldering, 0.0, true);
    let (s_mid, _) = fire_glyph_scales(FireIntensityTier::Active, 0.0, true);
    let (s_high, _) = fire_glyph_scales(FireIntensityTier::Inferno, 0.0, true);
    assert!(s_low.x < s_mid.x && s_mid.x < s_high.x);

    // Non-finite anim_phase produces finite, strictly positive outputs when unpaused.
    for bad_phase in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let (pos, rot, scale) = venting_chevron_pose(Vec2::ZERO, Vec2::X, 0, bad_phase, 1.0, false);
        assert!(pos.is_finite() && rot.is_finite() && scale.is_finite());
        assert!(scale.x > 0.0 && scale.y > 0.0);

        let (outer, inner) = fire_glyph_scales(FireIntensityTier::Inferno, bad_phase, false);
        assert!(outer.is_finite() && inner.is_finite());
        assert!(outer.x > 0.0 && outer.y > 0.0 && inner.x > 0.0 && inner.y > 0.0);
    }

    // TileKind::supports_conduit matches Floor, Corridor, BulkheadDoor, Hardpoint only.
    assert!(TileKind::Floor.supports_conduit());
    assert!(TileKind::Corridor.supports_conduit());
    assert!(TileKind::BulkheadDoor.supports_conduit());
    assert!(TileKind::Hardpoint.supports_conduit());
    assert!(!TileKind::HullWall.supports_conduit());
    assert!(!TileKind::Airlock.supports_conduit());
}

#[test]
fn overlays_spawn_update_and_clean_up_across_o2_breach_fire_paused_and_power_states() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, UiPlugin));
    app.init_resource::<SimClock>();

    // 4x1 ship: [HullWall, Floor(0), Corridor(1), Floor(2)]
    let ship_entity = spawn_test_ship(
        &mut app,
        vec![
            sample_tile(TileKind::HullWall),
            sample_tile(TileKind::Floor),
            sample_tile(TileKind::Corridor),
            sample_tile(TileKind::Floor),
        ],
        4,
        1,
    );
    app.update();

    let assets = app.world().resource::<ShipRenderAssets>().clone();

    // 1. Healthy powered baseline: no hazard overlays or dimming visible.
    let s1 = tile_slot(&mut app, 1);
    assert_eq!(vis_of(&app, s1.unpowered_dim.unwrap()), Visibility::Hidden);
    assert_eq!(vis_of(&app, s1.o2_shade.unwrap()), Visibility::Hidden);
    assert_eq!(vis_of(&app, s1.low_o2_badge), Visibility::Hidden);
    assert_eq!(vis_of(&app, s1.o2_bar_track.unwrap()), Visibility::Hidden);
    assert_eq!(vis_of(&app, s1.o2_bar_fill.unwrap()), Visibility::Hidden);
    assert_eq!(vis_of(&app, s1.fire_shade.unwrap()), Visibility::Hidden);
    assert_eq!(vis_of(&app, s1.fire_badge), Visibility::Hidden);
    assert_eq!(visible_pip_count(&app, &s1.fire_intensity_pips), 0);
    assert_eq!(vis_of(&app, s1.breach_badge), Visibility::Hidden);
    assert_eq!(
        vis_of(&app, s1.conduit_powered_node.unwrap()),
        Visibility::Inherited
    );
    assert_eq!(
        vis_of(&app, s1.conduit_unpowered_node.unwrap()),
        Visibility::Hidden
    );

    // 2. Low-O2 state (35%): pairs yellow shading with triangle icon + proportional O2 bar.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[1].set_gas_pct("oxygen", 35.0);
    }
    app.update();

    let s1 = tile_slot(&mut app, 1);
    assert_eq!(vis_of(&app, s1.o2_shade.unwrap()), Visibility::Inherited);
    assert_eq!(mat_of(&app, s1.o2_shade.unwrap()), assets.o2_low_shade_mat);
    assert_eq!(vis_of(&app, s1.low_o2_badge), Visibility::Inherited);
    assert!(
        s1.vacuum_badge_parts
            .iter()
            .all(|&e| vis_of(&app, e) == Visibility::Hidden)
    );
    assert_eq!(
        vis_of(&app, s1.o2_bar_track.unwrap()),
        Visibility::Inherited
    );
    assert_eq!(vis_of(&app, s1.o2_bar_fill.unwrap()), Visibility::Inherited);
    assert_eq!(
        mat_of(&app, s1.o2_bar_fill.unwrap()),
        assets.hazard_low_o2_mat
    );
    let low_fill_h = app
        .world()
        .get::<Transform>(s1.o2_bar_fill.unwrap())
        .unwrap()
        .scale
        .y;

    // Lowering O2 further to 12% shrinks the bar and swaps to critical fill material.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[1].set_gas_pct("oxygen", 12.0);
    }
    app.update();
    let crit_fill_h = app
        .world()
        .get::<Transform>(s1.o2_bar_fill.unwrap())
        .unwrap()
        .scale
        .y;
    assert!(crit_fill_h < low_fill_h);
    assert_eq!(
        mat_of(&app, s1.o2_bar_fill.unwrap()),
        assets.hazard_fire_mat
    );

    // 3. Vacuum + hull breach: distinct purple shading, perimeter frame, X-octagon badge,
    // empty gauge track, breach annulus, and 3 outward venting motion chevrons.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[1].set_gas_pct("oxygen", 0.0);
        grid.tiles[1].breach_severity = 1.5;
    }
    app.update();

    assert_eq!(vis_of(&app, s1.o2_shade.unwrap()), Visibility::Inherited);
    assert_eq!(
        mat_of(&app, s1.o2_shade.unwrap()),
        assets.o2_vacuum_shade_mat
    );
    assert_eq!(vis_of(&app, s1.low_o2_badge), Visibility::Hidden);
    assert_eq!(s1.vacuum_badge_parts.len(), 3);
    assert!(
        s1.vacuum_badge_parts
            .iter()
            .all(|&e| vis_of(&app, e) == Visibility::Inherited)
    );
    assert_eq!(s1.vacuum_frame_parts.len(), 4);
    assert!(
        s1.vacuum_frame_parts
            .iter()
            .all(|&e| vis_of(&app, e) == Visibility::Inherited)
    );
    assert_eq!(
        vis_of(&app, s1.o2_bar_track.unwrap()),
        Visibility::Inherited
    );
    assert_eq!(vis_of(&app, s1.o2_bar_fill.unwrap()), Visibility::Hidden);
    assert_eq!(vis_of(&app, s1.breach_badge), Visibility::Inherited);
    assert_eq!(s1.breach_vent_chevrons.len(), 3);
    assert!(
        s1.breach_vent_chevrons
            .iter()
            .all(|&e| vis_of(&app, e) == Visibility::Inherited)
    );

    // Running updates advance venting motion phase; pausing preserves visible staggered chevrons.
    app.world_mut().resource_mut::<DiegeticOverlayState>().phase = 0.1;
    app.update();
    let first_chevron_pos = app
        .world()
        .get::<Transform>(s1.breach_vent_chevrons[0])
        .unwrap()
        .translation;
    app.world_mut().resource_mut::<DiegeticOverlayState>().phase = 0.65;
    app.update();
    let moved_chevron_pos = app
        .world()
        .get::<Transform>(s1.breach_vent_chevrons[0])
        .unwrap()
        .translation;
    assert_ne!(first_chevron_pos, moved_chevron_pos);

    // 4. Pause SimClock and ignite/escalate fire: overlays & intensity pips remain legible while paused.
    app.world_mut().resource_mut::<SimClock>().paused = true;
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[2].fire_intensity = 25.0; // Smoldering -> 1 pip
    }
    app.update();

    let s2 = tile_slot(&mut app, 2);
    assert_eq!(vis_of(&app, s2.fire_shade.unwrap()), Visibility::Inherited);
    assert_eq!(
        mat_of(&app, s2.fire_shade.unwrap()),
        assets.fire_shade_low_mat
    );
    assert_eq!(vis_of(&app, s2.fire_badge), Visibility::Inherited);
    assert_eq!(vis_of(&app, s2.fire_core.unwrap()), Visibility::Inherited);
    assert_eq!(visible_pip_count(&app, &s2.fire_intensity_pips), 1);
    let smolder_scale = app.world().get::<Transform>(s2.fire_badge).unwrap().scale;
    assert!(smolder_scale.x > 8.0 && smolder_scale.y > 8.0);
    // Venting chevrons on tile 1 stay visible and non-zero while paused.
    assert!(s1.breach_vent_chevrons.iter().all(|&e| {
        vis_of(&app, e) == Visibility::Inherited
            && app.world().get::<Transform>(e).unwrap().scale.x > 4.0
    }));

    // Escalate fire while still paused -> 3 pips, stronger shading, larger glyph.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[2].fire_intensity = 88.0; // Inferno -> 3 pips
    }
    app.update();
    assert_eq!(
        mat_of(&app, s2.fire_shade.unwrap()),
        assets.fire_shade_high_mat
    );
    assert_eq!(visible_pip_count(&app, &s2.fire_intensity_pips), 3);
    let inferno_scale = app.world().get::<Transform>(s2.fire_badge).unwrap().scale;
    assert!(inferno_scale.x > smolder_scale.x);

    // 5. Unpowered-but-intact room (tile 2) vs severed conduit (tile 3).
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[2].power_connected = false;
        grid.tiles[2].conduit_intact = true;
        grid.tiles[3].power_connected = false;
        grid.tiles[3].conduit_intact = false;
    }
    app.update();

    let s2 = tile_slot(&mut app, 2);
    let s3 = tile_slot(&mut app, 3);

    // Tile 2: dimmed room + intact unpowered conduit + hollow node, NO break marker.
    assert_eq!(
        vis_of(&app, s2.unpowered_dim.unwrap()),
        Visibility::Inherited
    );
    assert_eq!(vis_of(&app, s2.conduit.unwrap()), Visibility::Inherited);
    assert_eq!(
        mat_of(&app, s2.conduit.unwrap()),
        assets.conduit_unpowered_mat
    );
    assert_eq!(
        vis_of(&app, s2.conduit_powered_node.unwrap()),
        Visibility::Hidden
    );
    assert_eq!(
        vis_of(&app, s2.conduit_unpowered_node.unwrap()),
        Visibility::Inherited
    );
    assert!(
        s2.conduit_severed_parts
            .iter()
            .all(|&e| vis_of(&app, e) == Visibility::Hidden)
    );
    assert!(
        s2.conduit_severed_stubs
            .iter()
            .all(|&e| vis_of(&app, e) == Visibility::Hidden)
    );

    // Tile 3: dimmed room + hidden intact conduit + prominent X-break + retracted stubs above dim Z.
    assert_eq!(
        vis_of(&app, s3.unpowered_dim.unwrap()),
        Visibility::Inherited
    );
    assert_eq!(vis_of(&app, s3.conduit.unwrap()), Visibility::Hidden);
    assert_eq!(
        vis_of(&app, s3.conduit_unpowered_node.unwrap()),
        Visibility::Hidden
    );
    assert_eq!(s3.conduit_severed_parts.len(), 2);
    assert!(
        s3.conduit_severed_parts
            .iter()
            .all(|&e| vis_of(&app, e) == Visibility::Inherited)
    );
    assert_eq!(s3.conduit_severed_stubs.len(), 2);
    assert!(
        s3.conduit_severed_stubs
            .iter()
            .all(|&e| vis_of(&app, e) == Visibility::Inherited)
    );
    let dim_z = app
        .world()
        .get::<Transform>(s3.unpowered_dim.unwrap())
        .unwrap()
        .translation
        .z;
    let break_z = app
        .world()
        .get::<Transform>(s3.conduit_severed_parts[0])
        .unwrap()
        .translation
        .z;
    assert!(
        break_z > dim_z && break_z < 4.6,
        "severed break marker Z ({break_z}) must sit above unpowered dim ({dim_z}) and below hover reticle (4.6)"
    );

    // 6. Clearing hazards and restoring power hides all overlays cleanly.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        for tile in &mut grid.tiles {
            *tile = sample_tile(tile.kind);
        }
    }
    app.update();

    for idx in 1..=3 {
        let slot = tile_slot(&mut app, idx);
        assert_eq!(
            vis_of(&app, slot.unpowered_dim.unwrap()),
            Visibility::Hidden
        );
        assert_eq!(vis_of(&app, slot.o2_shade.unwrap()), Visibility::Hidden);
        assert_eq!(vis_of(&app, slot.low_o2_badge), Visibility::Hidden);
        assert!(
            slot.vacuum_badge_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Hidden)
        );
        assert!(
            slot.vacuum_frame_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Hidden)
        );
        assert_eq!(vis_of(&app, slot.o2_bar_track.unwrap()), Visibility::Hidden);
        assert_eq!(vis_of(&app, slot.o2_bar_fill.unwrap()), Visibility::Hidden);
        assert_eq!(vis_of(&app, slot.fire_shade.unwrap()), Visibility::Hidden);
        assert_eq!(vis_of(&app, slot.fire_badge), Visibility::Hidden);
        assert_eq!(visible_pip_count(&app, &slot.fire_intensity_pips), 0);
        assert_eq!(vis_of(&app, slot.breach_badge), Visibility::Hidden);
        assert!(
            slot.breach_vent_chevrons
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Hidden)
        );
        assert!(
            slot.conduit_severed_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Hidden)
        );
    }

    // 7. Despawning the ship cleans up ShipVisualRoot and overlay hierarchy.
    app.world_mut().entity_mut(ship_entity).despawn();
    app.update();
    assert!(
        app.world()
            .resource::<RenderedShipRegistry>()
            .ships
            .is_empty()
    );
    let mut roots = app.world_mut().query::<&ShipVisualRoot>();
    assert_eq!(roots.iter(app.world()).count(), 0);
}

#[test]
fn ui_plugin_overlays_strictly_read_sim_state_without_mutating_tiles_or_clock() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, UiPlugin));
    app.insert_resource(SimClock {
        paused: false,
        speed_multiplier: 4,
        total_elapsed_seconds: 12.5,
    });

    let mut hazard_floor = sample_tile(TileKind::Floor);
    hazard_floor.set_gas_pct("oxygen", 18.5);
    hazard_floor.fire_intensity = 60.0;
    hazard_floor.breach_severity = 1.1;
    hazard_floor.power_connected = false;
    hazard_floor.conduit_intact = false;

    let mut vacuum_corridor = sample_tile(TileKind::Corridor);
    vacuum_corridor.set_gas_pct("oxygen", 0.0);
    vacuum_corridor.power_connected = false;

    let initial_tiles = vec![hazard_floor, vacuum_corridor];
    let ship_entity = spawn_test_ship(&mut app, initial_tiles.clone(), 2, 1);

    // Run both unpaused and paused update frames under UiPlugin alone.
    for _ in 0..5 {
        app.update();
    }
    app.world_mut().resource_mut::<SimClock>().paused = true;
    for _ in 0..5 {
        app.update();
    }

    let clock = app.world().resource::<SimClock>();
    assert!(clock.paused);
    assert_eq!(clock.speed_multiplier, 4);
    assert_eq!(clock.total_elapsed_seconds, 12.5);

    let grid = app.world().get::<ShipInteriorGrid>(ship_entity).unwrap();
    for (before, after) in initial_tiles.iter().zip(grid.tiles.iter()) {
        assert_eq!(before.kind, after.kind);
        assert_eq!(before.door_open, after.door_open);
        assert_eq!(before.gases, after.gases);
        assert_eq!(before.fire_intensity, after.fire_intensity);
        assert_eq!(before.power_connected, after.power_connected);
        assert_eq!(before.conduit_intact, after.conduit_intact);
        assert_eq!(before.breach_severity, after.breach_severity);
        assert_eq!(before.deep_scar_level, after.deep_scar_level);
    }
}

#[test]
fn sim_plugin_and_ui_plugin_end_to_end_reflect_atmosphere_and_power_changes() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, SimPlugin, UiPlugin));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 60.0,
    )));
    app.update();
    app.world_mut().write_message(SetSimClock::SetPaused(true));
    app.update();

    let (ship_entity, target_idx) = {
        let mut q = app.world_mut().query::<(Entity, &ShipInteriorGrid)>();
        let (e, g) = q.single(app.world()).expect("starter ship spawned");
        let idx = g
            .tiles
            .iter()
            .position(|t| t.kind == TileKind::Floor && t.conduit_intact)
            .expect("starter ship has Floor tile");
        (e, idx)
    };

    // Inject breach + sever conduit on simulation grid and confirm overlays react automatically.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[target_idx].breach_severity = 1.0;
        grid.tiles[target_idx].set_gas_pct("oxygen", 28.0);
        grid.tiles[target_idx].conduit_intact = false;
        grid.tiles[target_idx].power_connected = false;
    }
    app.update();

    let slot = tile_slot(&mut app, target_idx);
    assert_eq!(vis_of(&app, slot.breach_badge), Visibility::Inherited);
    assert_eq!(vis_of(&app, slot.low_o2_badge), Visibility::Inherited);
    assert_eq!(
        vis_of(&app, slot.unpowered_dim.unwrap()),
        Visibility::Inherited
    );
    assert!(
        slot.conduit_severed_parts
            .iter()
            .all(|&e| vis_of(&app, e) == Visibility::Inherited)
    );
}

#[test]
fn inferno_flame_glyph_never_overlaps_top_fire_intensity_pip() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, UiPlugin));

    let mut inferno_floor = sample_tile(TileKind::Floor);
    inferno_floor.fire_intensity = 95.0;
    spawn_test_ship(&mut app, vec![inferno_floor], 1, 1);
    app.update();

    let slot = tile_slot(&mut app, 0);
    let fire_tf = app.world().get::<Transform>(slot.fire_badge).unwrap();
    let top_pip_tf = app
        .world()
        .get::<Transform>(slot.fire_intensity_pips[2])
        .unwrap();

    // Even at peak unpaused pulse (flicker = 1.10), the Inferno flame bottom tip stays strictly above top pip.
    let (peak_outer, _) = fire_glyph_scales(FireIntensityTier::Inferno, 0.25, false);
    let flame_lowest_y = fire_tf.translation.y - peak_outer.y * 0.5;
    let top_pip_highest_y = top_pip_tf.translation.y + top_pip_tf.scale.y * 0.5;
    assert!(
        top_pip_highest_y < flame_lowest_y,
        "expected top pip top ({top_pip_highest_y}) < Inferno flame bottom ({flame_lowest_y})"
    );
    assert!(
        top_pip_tf.translation.z > fire_tf.translation.z,
        "expected fire pips Z ({}) > fire badge Z ({})",
        top_pip_tf.translation.z,
        fire_tf.translation.z
    );
}

#[test]
fn multi_gas_tile_overlays_render_hatched_stippled_patterns_and_gas_code_badges() {
    let mut custom_gases = HashMap::new();
    custom_gases.insert(
        "oxygen".to_string(),
        GasDef {
            id: "oxygen".to_string(),
            display_name: "Oxygen (O2)".to_string(),
            supports_combustion: true,
            diffusion_rate_mult: 1.0,
        },
    );
    custom_gases.insert(
        "nitrogen".to_string(),
        GasDef {
            id: "nitrogen".to_string(),
            display_name: "Nitrogen (N2)".to_string(),
            supports_combustion: false,
            diffusion_rate_mult: 1.0,
        },
    );
    custom_gases.insert(
        "carbon_dioxide".to_string(),
        GasDef {
            id: "carbon_dioxide".to_string(),
            display_name: "Carbon Dioxide (CO2)".to_string(),
            supports_combustion: false,
            diffusion_rate_mult: 0.9,
        },
    );
    custom_gases.insert(
        "argon".to_string(),
        GasDef {
            id: "argon".to_string(),
            display_name: "Argon (Ar)".to_string(),
            supports_combustion: false,
            diffusion_rate_mult: 0.8,
        },
    );

    // 1. Pure classification across clean O2, toxic CO2, non-breathable N2, and sealed walls.
    let clean = sample_tile(TileKind::Floor);
    let clean_hazard = classify_gas_hazard(&clean, None, Some(&custom_gases));
    assert_eq!(clean_hazard.tier, GasHazardTier::None);
    assert_eq!(clean_hazard.dominant_gas_code, None);

    let mut toxic = sample_tile(TileKind::Floor);
    toxic.set_gas_pct("oxygen", 70.0);
    toxic.set_gas_pct("carbon_dioxide", 25.0);
    let toxic_spec = tile_visual_spec_for_context(&toxic, None, None, Some(&custom_gases));
    assert_eq!(toxic_spec.gas_hazard_tier, GasHazardTier::Toxic);
    assert_eq!(toxic_spec.gas_hazard_code.as_deref(), Some("CO2"));

    let mut non_breathable = sample_tile(TileKind::Corridor);
    non_breathable.set_gas_pct("oxygen", 40.0);
    non_breathable.set_gas_pct("nitrogen", 60.0);
    let nb_spec = tile_visual_spec_for_context(&non_breathable, None, None, Some(&custom_gases));
    assert_eq!(nb_spec.gas_hazard_tier, GasHazardTier::NonBreathable);
    assert_eq!(nb_spec.gas_hazard_code.as_deref(), Some("N2"));

    let mut wall = sample_tile(TileKind::HullWall);
    wall.set_gas_pct("carbon_dioxide", 90.0);
    assert_eq!(
        classify_gas_hazard(&wall, None, Some(&custom_gases)).tier,
        GasHazardTier::None
    );

    // Custom SpeciesDef toxic gas threshold uses GasDef parenthesized code.
    let custom_species = SpeciesDef {
        id: "test".to_string(),
        display_name: "Test".to_string(),
        silhouette_id: "humanoid_standard".to_string(),
        breathable_gas: None,
        toxic_gases: vec![ToxicGasSpec {
            gas_id: "argon".to_string(),
            max_safe_pct: 5.0,
            damage_per_sec: 4.0,
        }],
        respiratory_byproduct: None,
        modifiers: Default::default(),
        default_traits: Vec::new(),
        sprite_path: None,
        portrait_path: None,
    };
    let mut argon_tile = sample_tile(TileKind::Floor);
    argon_tile.set_gas_pct("argon", 15.0);
    let argon_hazard = classify_gas_hazard(&argon_tile, Some(&custom_species), Some(&custom_gases));
    assert_eq!(argon_hazard.tier, GasHazardTier::Toxic);
    assert_eq!(argon_hazard.dominant_gas_code.as_deref(), Some("Ar"));

    // 2. End-to-end world-space pattern & Text2d badge reactivity in UiPlugin.
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, UiPlugin));
    let catalog = DataRegistry::load_default().expect("starter catalog loads");
    app.insert_resource(catalog);
    app.init_resource::<SimClock>();

    let ship_entity = spawn_test_ship(&mut app, vec![sample_tile(TileKind::Floor)], 1, 1);
    app.update();

    // Initially clean O2: hatch, stipple, and gas code badge are hidden.
    {
        let slot = tile_slot(&mut app, 0);
        assert!(
            slot.gas_hazard_hatch_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Hidden)
        );
        assert!(
            slot.gas_hazard_stipple_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Hidden)
        );
        assert_eq!(
            vis_of(&app, slot.gas_hazard_badge_text.unwrap()),
            Visibility::Hidden
        );
    }

    // Inject toxic CO2 (30%): hatched stripes & '!CO2' badge become visible; stipple stays hidden.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[0].set_gas_pct("carbon_dioxide", 30.0);
    }
    app.update();

    {
        let slot = tile_slot(&mut app, 0);
        assert!(!slot.gas_hazard_hatch_parts.is_empty());
        assert!(
            slot.gas_hazard_hatch_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Inherited)
        );
        assert!(
            slot.gas_hazard_stipple_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Hidden)
        );
        let badge_e = slot.gas_hazard_badge_text.unwrap();
        assert_eq!(vis_of(&app, badge_e), Visibility::Inherited);
        assert_eq!(app.world().get::<Text2d>(badge_e).unwrap().0, "!CO2");
    }

    // Replace CO2 with 50% N2: stipple pattern & 'N2' badge become visible; hatch hides.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[0].set_gas_pct("carbon_dioxide", 0.0);
        grid.tiles[0].set_gas_pct("nitrogen", 50.0);
    }
    app.update();

    {
        let slot = tile_slot(&mut app, 0);
        assert!(
            slot.gas_hazard_hatch_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Hidden)
        );
        assert!(!slot.gas_hazard_stipple_parts.is_empty());
        assert!(
            slot.gas_hazard_stipple_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Inherited)
        );
        let badge_e = slot.gas_hazard_badge_text.unwrap();
        assert_eq!(vis_of(&app, badge_e), Visibility::Inherited);
        assert_eq!(app.world().get::<Text2d>(badge_e).unwrap().0, "N2");
    }
}

#[test]
fn deep_scar_overlays_escalate_levels_1_to_3_within_tile_bounds_and_telemetry_tags() {
    use project_horizon::components::GridPos;

    // 1. Pure tier classification (clamped 0..=3).
    assert_eq!(classify_deep_scar_tier(0), DeepScarVisualTier::None);
    assert_eq!(classify_deep_scar_tier(1), DeepScarVisualTier::Scorched);
    assert_eq!(classify_deep_scar_tier(2), DeepScarVisualTier::Buckled);
    assert_eq!(classify_deep_scar_tier(3), DeepScarVisualTier::BreachWeld);
    assert_eq!(classify_deep_scar_tier(9), DeepScarVisualTier::BreachWeld);
    assert_eq!(DeepScarVisualTier::None.level(), 0);
    assert_eq!(DeepScarVisualTier::Scorched.level(), 1);
    assert_eq!(DeepScarVisualTier::Buckled.level(), 2);
    assert_eq!(DeepScarVisualTier::BreachWeld.level(), 3);

    // 2. Penalty tags and telemetry formatting across TileKind categories and levels 0..=3.
    let clean_floor = sample_tile(TileKind::Floor);
    assert!(deep_scar_penalty_tags(&clean_floor).is_empty());
    assert_eq!(format_deep_scar_telemetry(&clean_floor), "[CLEAN] None");
    assert!(format_tile_telemetry(GridPos(1, 1), &clean_floor).contains("Scar:    [CLEAN] None"));

    for lv in 1..=3_u8 {
        let mut floor = sample_tile(TileKind::Floor);
        floor.apply_deep_scar_increment(lv);
        let tags = deep_scar_penalty_tags(&floor);
        assert_eq!(tags, vec!["Integrity Cap", "Atmo Leak", "Conduit Unstable"]);
        let line = format_deep_scar_telemetry(&floor);
        assert!(line.contains(&format!("SCAR Lv.{lv}")));
        assert!(line.contains(&format!("{:.0}", floor.effective_max_integrity())));
        assert!(line.contains("Integrity Cap"));
        assert!(line.contains("Atmo Leak"));
        assert!(line.contains("Conduit Unstable"));

        let spec = tile_visual_spec(&floor, None);
        assert!(spec.has_deep_scar);
        assert_eq!(spec.deep_scar_level, lv);
        assert_eq!(spec.deep_scar_tier.level(), lv);
    }

    let mut airlock = sample_tile(TileKind::Airlock);
    airlock.apply_deep_scar_increment(2);
    assert_eq!(
        deep_scar_penalty_tags(&airlock),
        vec!["Integrity Cap", "Atmo Leak"]
    );

    let mut hardpoint = sample_tile(TileKind::Hardpoint);
    hardpoint.apply_deep_scar_increment(2);
    assert_eq!(
        deep_scar_penalty_tags(&hardpoint),
        vec!["Integrity Cap", "Conduit Unstable"]
    );

    let mut wall = sample_tile(TileKind::HullWall);
    wall.apply_deep_scar_increment(3);
    assert_eq!(deep_scar_penalty_tags(&wall), vec!["Integrity Cap"]);

    // 3. End-to-end UiPlugin progressive overlay visibility, bounds, Z-layering, and read-only safety.
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, UiPlugin));
    app.init_resource::<SimClock>();

    let ship_entity = spawn_test_ship(&mut app, vec![sample_tile(TileKind::Floor)], 1, 1);
    app.update();

    // Level 0: all scar overlays hidden.
    let slot = tile_slot(&mut app, 0);
    assert!(!slot.scar_lv1_parts.is_empty());
    assert!(!slot.scar_lv2_parts.is_empty());
    assert!(!slot.scar_lv3_parts.is_empty());
    assert_eq!(vis_of(&app, slot.scar_badge), Visibility::Hidden);
    assert!(
        slot.scar_lv1_parts
            .iter()
            .chain(slot.scar_lv2_parts.iter())
            .chain(slot.scar_lv3_parts.iter())
            .all(|&e| vis_of(&app, e) == Visibility::Hidden)
    );

    // Level 1 -> Level 2 -> Level 3 progressive visibility.
    for lv in 1..=3_u8 {
        {
            let mut grid = app
                .world_mut()
                .get_mut::<ShipInteriorGrid>(ship_entity)
                .unwrap();
            grid.tiles[0].deep_scar_level = lv;
        }
        app.update();

        let slot = tile_slot(&mut app, 0);
        assert_eq!(vis_of(&app, slot.scar_badge), Visibility::Inherited);
        assert!(
            slot.scar_lv1_parts
                .iter()
                .all(|&e| vis_of(&app, e) == Visibility::Inherited)
        );
        let expect_lv2 = if lv >= 2 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        assert!(
            slot.scar_lv2_parts
                .iter()
                .all(|&e| vis_of(&app, e) == expect_lv2)
        );
        let expect_lv3 = if lv >= 3 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        assert!(
            slot.scar_lv3_parts
                .iter()
                .all(|&e| vis_of(&app, e) == expect_lv3)
        );

        // UiPlugin must never mutate authoritative scar level.
        assert_eq!(
            app.world()
                .get::<ShipInteriorGrid>(ship_entity)
                .unwrap()
                .tiles[0]
                .deep_scar_level,
            lv
        );
    }

    // Verify Lv.3 hazard badge Text2d is present and all scar geometry stays inside tile bounds
    // and strictly between submodules (Z = 3.2) and atmospheric shade/active hazards (Z = 3.65).
    let slot = tile_slot(&mut app, 0);
    let half_tile = TILE_SIZE * 0.5;
    let mut found_s3_text = false;
    for &entity in std::iter::once(&slot.scar_badge)
        .chain(slot.scar_lv1_parts.iter())
        .chain(slot.scar_lv2_parts.iter())
        .chain(slot.scar_lv3_parts.iter())
    {
        let tf = app.world().get::<Transform>(entity).unwrap();
        let rel_x = tf.translation.x - slot.center.x;
        let rel_y = tf.translation.y - slot.center.y;
        assert!(
            tf.translation.z > 3.2 && tf.translation.z < 3.65,
            "scar overlay Z ({}) must sit in (3.2, 3.65)",
            tf.translation.z
        );

        if let Some(t2d) = app.world().get::<Text2d>(entity) {
            if t2d.0 == "!S3" {
                found_s3_text = true;
            }
            assert!(
                rel_x.abs() < half_tile && rel_y.abs() < half_tile,
                "scar text badge ({rel_x}, {rel_y}) must stay inside tile bounds"
            );
        } else {
            let (sin_a, cos_a) = tf.rotation.to_euler(EulerRot::ZYX).0.sin_cos();
            let half_ext_x =
                (tf.scale.x.abs() * cos_a.abs() + tf.scale.y.abs() * sin_a.abs()) * 0.5;
            let half_ext_y =
                (tf.scale.x.abs() * sin_a.abs() + tf.scale.y.abs() * cos_a.abs()) * 0.5;
            assert!(
                rel_x.abs() + half_ext_x <= half_tile && rel_y.abs() + half_ext_y <= half_tile,
                "scar mesh at ({rel_x}, {rel_y}) with extents ({half_ext_x}, {half_ext_y}) exceeds half-tile {half_tile}"
            );
        }
    }
    assert!(found_s3_text, "expected Lv.3 '!S3' Text2d hazard badge");

    // Resetting deep_scar_level to 0 hides all scar layers cleanly.
    {
        let mut grid = app
            .world_mut()
            .get_mut::<ShipInteriorGrid>(ship_entity)
            .unwrap();
        grid.tiles[0].deep_scar_level = 0;
    }
    app.update();
    let slot = tile_slot(&mut app, 0);
    assert_eq!(vis_of(&app, slot.scar_badge), Visibility::Hidden);
    assert!(
        slot.scar_lv1_parts
            .iter()
            .chain(slot.scar_lv2_parts.iter())
            .chain(slot.scar_lv3_parts.iter())
            .all(|&e| vis_of(&app, e) == Visibility::Hidden)
    );
}
