//! Presentation and UI plugin (strictly decoupled from simulation mutation).

pub mod camera;
pub mod combat_ui;
pub mod crew_ui;
pub mod cursor;
#[cfg(feature = "dev-tools")]
pub mod dev_tools;
pub mod flight_pen_tool;
pub mod flight_planner;
pub mod hud;
pub mod hull_cutaway;
pub mod overlays;
pub mod pause_menu;
pub mod power_panel;
pub mod ship_view;
pub mod space_backdrop;
pub mod tile_picker;

pub use camera::{
    CameraConfig, CameraRig, CameraZoomMode, MainCamera, apply_scroll_zoom, camera_apply_system,
    camera_input_system, camera_zoom_mode, clamp_pan_target, clamp_zoom_scale,
    compute_cutaway_alpha, cursor_zoom_pan_offset, exceeds_drag_deadzone,
    logical_drag_delta_to_world, normalize_scroll_lines, smooth_step_factor,
    spawn_main_camera_system,
};
pub use combat_ui::{
    ClearCombatTargetButton, CoPilotStatusHudPill, CoPilotStatusHudText, CombatRenderAssets,
    CombatTargetHudText, DroneExteriorSprite, DroneHpFill, DroneSilhouette, DroneVisualRoot,
    DroneVisualSpec, DroneWeaponPivot, ProjectileSilhouette, ProjectileVisualRoot,
    ProjectileVisualSpec, RenderedCombatRegistry, ShieldArcSegment, ShieldArcVisualRoot,
    ShieldFlashTracker, ShieldHudBarFill, ShieldHudBarText, TacticalCombatHudRoot,
    TargetHoverReticle, TargetSelectionReticle, WeaponAimLineBar, WeaponAimLinePivot,
    WeaponBarrelPivot, WeaponCapacitorAccent, WeaponCombatUiState, WeaponFiringArcRoot,
    WeaponModeButton, WeaponModeButtonText, WeaponMountSilhouette, WeaponMountVisualRoot,
    WeaponMountVisualSpec, WeaponRecoilBody, WeaponSlotCard, WeaponSlotHeaderText,
    WeaponSlotInspectButton, WeaponSlotStatusBadge, WeaponSlotStatusText, WeaponSlotsContainer,
    WeaponStatusBadgeSpec, combat_palette, combat_target_picking_system,
    compute_target_range_and_bearing_deg, drone_pick_radius, drone_visual_spec,
    format_tactical_shield_bar, pick_drone_at_world_pos, projectile_visual_spec, shield_arc_pct,
    shield_arc_segment_count, spawn_tactical_combat_hud_system, sync_drone_visuals_system,
    sync_projectile_visuals_system, sync_ship_shield_visuals_system,
    sync_ship_weapon_mounts_system, sync_tactical_combat_hud_system, sync_target_reticle_system,
    weapon_mount_visual_spec, weapon_status_badge,
};
pub use crew_ui::{
    CREW_PICK_RADIUS, CrewCancelOrderButton, CrewDeselectButton, CrewDossierQueries,
    CrewHoverNameplate, CrewHoverNameplateText, CrewHoverRing, CrewHudConditionSlot,
    CrewHudDeptBadge, CrewHudHeaderText, CrewHudHealthBarFill, CrewHudOrderText,
    CrewHudPortraitBox, CrewHudRankBadge, CrewHudSpeciesBadge, CrewHudStatsText, CrewHudTenureSlot,
    CrewManStationButton, CrewOrderModeButton, CrewOrderModeText, CrewOrderPathSegment,
    CrewOrderTargetGlyph, CrewRenderAssets, CrewSelectionBracket, CrewSelectionRing,
    CrewSelectionUnderglow, CrewSelectionVisualSpec, CrewStatusHudRoot, CrewVisualQueries,
    CrewVisualRoot, CrewVisualSpec, DOSSIER_BOTTOM_PX, DOSSIER_LEFT_PX,
    DOSSIER_MAX_HEIGHT_BUDGET_PX, DOSSIER_WIDTH_PX, DepartmentBadgeShape, HOVER_NAMEPLATE_HEIGHT,
    HOVER_NAMEPLATE_OFFSET_Y, HOVER_RING_DIAMETER, MAX_NAMEPLATE_CHARS, OrderGlyphKind,
    OrderVisualSpec, RenderedCrewRegistry, SELECT_BRACKET_ARM_LEN, SELECT_BRACKET_HALF_EXTENT,
    SELECT_BRACKET_THICKNESS, SELECT_ORDER_BRACKET_ARM_LEN, SELECT_ORDER_BRACKET_HALF_EXTENT,
    SELECT_ORDER_BRACKET_THICKNESS, SELECT_UNDERGLOW_DIAMETER, SelectedCrewState,
    SpeciesSilhouette, Z_CREW_BADGE, Z_CREW_NAMEPLATE, Z_CREW_SELECTION, Z_CREW_TOKEN,
    Z_ORDER_PATH, Z_ORDER_TARGET, compute_nameplate_width, crew_local_position, crew_palette,
    crew_pointer_picking_system, crew_selection_visual_spec, crew_visual_spec,
    crew_visual_spec_for_species, crew_world_position, department_badge,
    format_crew_hover_nameplate, format_crew_order_label, format_crew_status_summary,
    format_crew_status_summary_for_species, order_for_tile, order_for_tile_with_stations,
    order_visual_spec, order_visual_spec_with_target, pick_crew_at_world_pos, rank_badge_label,
    rank_tag, resolve_species_display_name, spawn_crew_status_hud_system, species_badge_tag,
    species_silhouette_for_id, sync_crew_status_hud_system, sync_crew_visuals_system,
};
pub use cursor::{
    CUSTOM_CURSOR_DISPLAY_SIZE_PX, CUSTOM_CURSOR_HOTSPOT_PX, CUSTOM_CURSOR_TEXTURE_SIZE,
    CUSTOM_HARDWARE_CURSOR_TEXTURE_SIZE, CursorMode, CustomCursorAssets, CustomCursorRoot,
    build_custom_cursor_rgba, cursor_node_position, hardware_custom_cursor_icon,
    spawn_custom_cursor_system, sync_custom_cursor_system,
};
#[cfg(feature = "dev-tools")]
pub use dev_tools::{
    DEV_DRONE_SPAWN_OPTIONS, DEV_HULL_SWITCH_OPTIONS, DevActionButton, DevActionButtonText,
    DevClearDronesButton, DevDroneSandboxHeaderText, DevGasAdjustButton, DevGasAdjustButtonText,
    DevHotkeyAction, DevHullSwitchButton, DevHullSwitchButtonText, DevPaletteAction,
    DevSpawnDroneButton, DevToggleBusAdapterButton, DevToggleBusAdapterButtonText,
    DevToggleMismatchButton, DevToggleMismatchButtonText, DevToolsDrawerBody, DevToolsGasContainer,
    DevToolsPaletteRoot, DevToolsState, DevToolsTelemetryText, DevToolsToggleButton,
    DevToolsToggleText, dev_drone_spawn_pose, dev_hotkey_command, dev_tools_hotkey_system,
    spawn_dev_tools_palette_system, sync_dev_brand_sandbox_system, sync_dev_tools_palette_system,
};
pub use flight_pen_tool::{
    ClampedWaypointHandles, INCOMING_HANDLE_LOCK_RADIUS, INCOMING_HANDLE_LOCK_T,
    MIN_AGILITY_SPEED_FLOOR, PenDragState, PenPreviewSpec, build_pen_waypoint_command,
    build_pen_waypoint_command_with_accel, clamp_control_speed, clamp_speed_and_handle_for_agility,
    compute_pen_preview_spec, compute_pen_preview_spec_with_accel, effective_agility_accel,
    incoming_handle_ratio_for_accel, is_incoming_c2_locked, resolve_agility_clamped_handles,
    resolve_flight_controls, smooth_incoming_handle_len, spawn_pen_preview_visuals,
};
pub use flight_planner::{
    BezierDragTarget, BezierHandleVisual, CameraFollowToggleButton, CameraFollowToggleText,
    CameraZoomBadgeText, ClearFlightPlanButton, FacingModeToggleButton, FacingModeToggleText,
    FireControlStatusPill, FireControlStatusText, FlightPlannerHudRoot, FlightPlannerState,
    FlightRenderAssets, FlightSplineContainer, FlightTelemetryText, FlightVisualsRoot,
    HelmStationStatusPill, HelmStationStatusText, PenPreviewContainer, VelocityGhostRoot,
    WaypointSpeedButton, WaypointSpeedText, active_trimmed_segments, adjust_waypoint_speed_command,
    append_waypoint_command, drag_bezier_handle_command, drag_bezier_handle_command_with_agility,
    drag_bezier_handle_command_with_lock, flight_palette, flight_planner_input_system,
    next_facing_mode, pick_bezier_handle, pick_bezier_handle_with_lifecycle,
    remove_waypoint_command, spawn_flight_planner_hud_system, speed_pip_count,
    sync_flight_planner_hud_system, sync_flight_planner_visuals_system, tail_forward_handle_pos,
    trim_bezier_segment_from_t, velocity_ghost_spec,
};
pub use hud::{
    ClockButtonKind, SimClockBadgeSpec, SimClockButton, SimClockButtonLabel, SimClockElapsedText,
    SimClockHudRoot, SimClockStatusBadge, SimClockStatusText, clock_command_from_keys,
    format_sim_elapsed, hud_palette, sim_clock_badge_spec, sim_clock_hotkey_system,
    spawn_sim_clock_hud_system, sync_sim_clock_hud_system,
};
pub use hull_cutaway::{
    CUTAWAY_HIDE_THRESHOLD, HULL_CUTAWAY_SHADER_ASSET_PATH, HULL_EDGE_FEATHER_PX,
    HullCutawayMaterial, HullCutawayUniform, HullExteriorSprite, HullRoofLayer, HullRoofTriangle,
    INTERIOR_EDGE_DISTANCE_SENTINEL, MAX_HULL_SDF_VERTS, TriangulatedHullPolygon, bevy_asset_path,
    build_hull_roof_mesh, build_hull_roof_mesh_from_polygon, hull_livery_colors, hull_sprite_size,
    sync_hull_cutaway_system, triangulate_hull_polygon,
};
pub use overlays::{
    BREACH_EPICENTER_OFFSET, CRITICAL_O2_THRESHOLD_PCT, DEFAULT_TOXIC_CO2_MAX_SAFE_PCT,
    DeepScarVisualTier, DiegeticOverlayState, FIRE_GLYPH_OFFSET, FireIntensityTier, GasHazardTier,
    LOW_O2_THRESHOLD_PCT, OxygenVisualTier, PAUSED_VENT_PHASES, SIGNIFICANT_NON_BREATHABLE_PCT,
    TileGasHazardSpec, TileOverlayVisual, VACUUM_O2_THRESHOLD_PCT, VENT_DIRECTIONS,
    animate_diegetic_overlays_system, classify_deep_scar_tier, classify_fire_tier,
    classify_gas_hazard, classify_oxygen_tier, deep_scar_penalty_tags,
    effective_weapon_status_flags, find_submodule_on_tile, fire_glyph_scales,
    format_brand_status_label, format_deep_scar_telemetry, format_submodule_telemetry,
    format_tile_and_submodule_telemetry, format_tile_gases_breakdown, format_tile_telemetry,
    format_tile_telemetry_with_context, format_tile_telemetry_with_gases, gas_abbreviation,
    normalized_fire_intensity, normalized_o2_fill, resolve_tile_and_submodule_telemetry,
    sorted_nonzero_tile_gases, submodule_heat_pct, venting_chevron_pose, weapon_firing_mode_label,
    weapon_mount_tag, weapon_role_tag,
};
pub use pause_menu::{
    CursorModeSettingText, DisplayModeSettingText, PauseMenuButton, PauseMenuButtonKind,
    PauseMenuMainPanel, PauseMenuOverlayRoot, PauseMenuScreen, PauseMenuSettingsPanel,
    PauseMenuState, open_pause_menu, pause_menu_input_system, resume_from_pause_menu,
    spawn_pause_menu_system, sync_pause_menu_system,
};
pub use power_panel::{
    ClearPowerOverridesButton, ClearPowerOverridesText, POWER_PRESET_OPTIONS,
    PowerCategoriesContainer, PowerCategoryMoveButton, PowerPanelDrawer, PowerPanelHudQueries,
    PowerPanelRoot, PowerPanelState, PowerPanelToggleButton, PowerPanelToggleText,
    PowerPresetBadgeText, PowerPresetButton, PowerPresetButtonText, PowerSubmoduleBadge,
    PowerSubmoduleBadgeText, PowerSubmoduleBreakerButton, PowerSubmoduleBreakerText,
    PowerSubmoduleLabelText, PowerSubmoduleOverrideButton, PowerSubmoduleOverrideText,
    PowerSubmoduleRow, PowerSubmodulesContainer, PowerSubmodulesScrollBody, PowerTelemetryBadge,
    PowerTelemetryCache, PowerTelemetryHeaderSpec, PowerTelemetryText, SubmodulePowerBadgeSpec,
    compute_power_telemetry, consumer_category_order, format_submodule_mw,
    format_submodule_row_label, next_power_priority_override, normalize_category_order,
    power_category_label, power_palette, power_panel_input_system, power_preset_label,
    power_preset_short_tag, power_priority_override_label, power_telemetry_header_spec,
    reorder_category, should_toggle_power_panel, spawn_power_panel_system,
    submodule_power_badge_spec, sync_power_panel_system,
};
pub use ship_view::{
    ConduitState, RenderedShipRegistry, ShipRenderAssets, ShipVisualRoot, StationAlertKind,
    StationBadgeSpec, StationStatusBadgeSpec, StationStatusKind, SubmoduleAimPivot,
    SubmoduleSilhouette, SubmoduleVisualRoot, SubmoduleVisualSpec, TILE_SIZE, TileSilhouette,
    TileVisualSlot, TileVisualSpec, classify_station_alert, classify_station_status_badge,
    classify_station_status_with_weapon, grid_to_local_center, resolve_ship_world_transform,
    submodule_to_local_center, submodule_visual_spec, submodule_visual_spec_for_context,
    sync_ship_visuals_system, sync_submodule_visuals_system, tile_visual_spec,
    tile_visual_spec_for_context,
};
pub use space_backdrop::{
    BACKDROP_GRID_HALF_LINES, BACKDROP_GRID_SPACING, BACKDROP_MAJOR_INTERVAL, BACKDROP_STAR_COUNT,
    BACKDROP_STAR_SPAN, BackdropGridLine, BackdropRoot, BackdropStar, BackdropStarSpec, GridAxis,
    deterministic_star_spec, snap_grid_origin, sync_space_backdrop_system, wrap_backdrop_coord,
};
pub use tile_picker::{
    HudInputBlocker, HudPointerBlockers, SelectedTileState, TileHoverReticle,
    TileInspectorHeaderText, TileInspectorHudRoot, TileInspectorTelemetryText,
    TileSelectionReticle, TileTarget, logical_cursor_to_world_2d, pick_tile_at_world_pos,
    primary_cursor_world_2d, spawn_tile_inspector_hud_system, sync_tile_inspector_hud_system,
    sync_tile_reticles_system, tile_pointer_picking_system, world_to_ship_grid_pos,
};

use crate::systems::{
    AssignCrewOrder, ClearBezierFlightPlan, SelectCombatTarget, SetBezierFlightPlan,
    SetPowerPolicy, SetSimClock, SetWeaponFiringMode, SimCommandSet, ToggleDoor,
    ToggleSubmodulePower,
};
#[cfg(feature = "dev-tools")]
use crate::systems::{
    DevClearDronesCommand, DevHazardCommand, DevSpawnDroneCommand, DevSwitchShipHullCommand,
    DevToggleBusAdapterCommand, DevToggleCrossBrandMismatchCommand,
};
use bevy::asset::AssetPlugin;
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use bevy::sprite_render::Material2dPlugin;
use bevy::ui_widgets::ButtonPlugin;

/// Registers the 2D cutaway camera, hull cutaway shader material, ship interior renderer,
/// RTwP `SimClock` HUD, tile picker, and (when `dev-tools` is enabled) playtester hazard controls.
pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        if app.is_plugin_added::<AssetPlugin>() {
            if !app.world().contains_resource::<Assets<Image>>() {
                app.init_asset::<Image>();
            }
            app.add_plugins(Material2dPlugin::<HullCutawayMaterial>::default());
        }
        if !app.world().contains_resource::<Assets<Mesh>>() {
            app.init_resource::<Assets<Mesh>>();
        }
        if !app.world().contains_resource::<Assets<ColorMaterial>>() {
            app.init_resource::<Assets<ColorMaterial>>();
        }
        if !app
            .world()
            .contains_resource::<Assets<HullCutawayMaterial>>()
        {
            app.init_resource::<Assets<HullCutawayMaterial>>();
        }

        if !app.is_plugin_added::<ButtonPlugin>() {
            app.add_plugins(ButtonPlugin);
        }

        if !app.world().contains_resource::<ButtonInput<KeyCode>>() {
            app.init_resource::<ButtonInput<KeyCode>>();
        }
        if !app.world().contains_resource::<ButtonInput<MouseButton>>() {
            app.init_resource::<ButtonInput<MouseButton>>();
        }
        if !app.world().contains_resource::<Messages<MouseWheel>>() {
            app.add_message::<MouseWheel>();
        }
        if !app.world().contains_resource::<Messages<SetSimClock>>() {
            app.add_message::<SetSimClock>();
        }
        if !app.world().contains_resource::<Messages<ToggleDoor>>() {
            app.add_message::<ToggleDoor>();
        }
        if !app.world().contains_resource::<Messages<AssignCrewOrder>>() {
            app.add_message::<AssignCrewOrder>();
        }
        if !app
            .world()
            .contains_resource::<Messages<SetBezierFlightPlan>>()
        {
            app.add_message::<SetBezierFlightPlan>();
        }
        if !app
            .world()
            .contains_resource::<Messages<ClearBezierFlightPlan>>()
        {
            app.add_message::<ClearBezierFlightPlan>();
        }
        if !app
            .world()
            .contains_resource::<Messages<SelectCombatTarget>>()
        {
            app.add_message::<SelectCombatTarget>();
        }
        if !app
            .world()
            .contains_resource::<Messages<SetWeaponFiringMode>>()
        {
            app.add_message::<SetWeaponFiringMode>();
        }
        if !app.world().contains_resource::<Messages<SetPowerPolicy>>() {
            app.add_message::<SetPowerPolicy>();
        }
        if !app
            .world()
            .contains_resource::<Messages<ToggleSubmodulePower>>()
        {
            app.add_message::<ToggleSubmodulePower>();
        }
        #[cfg(feature = "dev-tools")]
        if !app
            .world()
            .contains_resource::<Messages<DevHazardCommand>>()
        {
            app.add_message::<DevHazardCommand>();
        }
        #[cfg(feature = "dev-tools")]
        if !app
            .world()
            .contains_resource::<Messages<DevSpawnDroneCommand>>()
        {
            app.add_message::<DevSpawnDroneCommand>();
        }
        #[cfg(feature = "dev-tools")]
        if !app
            .world()
            .contains_resource::<Messages<DevClearDronesCommand>>()
        {
            app.add_message::<DevClearDronesCommand>();
        }
        #[cfg(feature = "dev-tools")]
        if !app
            .world()
            .contains_resource::<Messages<DevSwitchShipHullCommand>>()
        {
            app.add_message::<DevSwitchShipHullCommand>();
        }
        #[cfg(feature = "dev-tools")]
        if !app
            .world()
            .contains_resource::<Messages<DevToggleCrossBrandMismatchCommand>>()
        {
            app.add_message::<DevToggleCrossBrandMismatchCommand>();
        }
        #[cfg(feature = "dev-tools")]
        if !app
            .world()
            .contains_resource::<Messages<DevToggleBusAdapterCommand>>()
        {
            app.add_message::<DevToggleBusAdapterCommand>();
        }

        if !app.world().contains_resource::<ClearColor>() {
            app.insert_resource(ClearColor(Color::srgb(0.02, 0.03, 0.06)));
        }

        if !app
            .world()
            .contains_resource::<crate::resources::PlayerSettings>()
        {
            let default_settings = crate::resources::PlayerSettings::default_for_env();
            app.insert_resource(default_settings);
        }
        let initial_cursor_mode = app
            .world()
            .resource::<crate::resources::PlayerSettings>()
            .cursor_mode;
        if !app.world().contains_resource::<CursorMode>() {
            app.insert_resource(initial_cursor_mode);
        }

        app.init_resource::<CameraConfig>()
            .init_resource::<CameraRig>()
            .init_resource::<PauseMenuState>()
            .init_resource::<PowerPanelState>()
            .init_resource::<DiegeticOverlayState>()
            .init_resource::<RenderedShipRegistry>()
            .init_resource::<ShipRenderAssets>()
            .init_resource::<CombatRenderAssets>()
            .init_resource::<RenderedCombatRegistry>()
            .init_resource::<ShieldFlashTracker>()
            .init_resource::<WeaponCombatUiState>()
            .init_resource::<FlightRenderAssets>()
            .init_resource::<CrewRenderAssets>()
            .init_resource::<RenderedCrewRegistry>()
            .init_resource::<SelectedCrewState>()
            .init_resource::<SelectedTileState>()
            .init_resource::<FlightPlannerState>();

        #[cfg(feature = "dev-tools")]
        app.init_resource::<DevToolsState>();

        app.add_systems(
            Startup,
            (
                spawn_main_camera_system,
                spawn_sim_clock_hud_system,
                spawn_flight_planner_hud_system,
                spawn_power_panel_system,
                spawn_tactical_combat_hud_system,
                spawn_crew_status_hud_system,
                spawn_tile_inspector_hud_system,
                spawn_pause_menu_system,
                spawn_custom_cursor_system,
            ),
        );

        #[cfg(feature = "dev-tools")]
        app.add_systems(Startup, spawn_dev_tools_palette_system);

        app.add_systems(
            Update,
            (
                camera_input_system,
                flight_planner_input_system,
                combat_target_picking_system,
                pause_menu_input_system,
                power_panel_input_system,
                crew_pointer_picking_system,
                tile_pointer_picking_system,
                sim_clock_hotkey_system,
            )
                .chain()
                .before(SimCommandSet::Apply),
        );

        #[cfg(feature = "dev-tools")]
        app.add_systems(Update, dev_tools_hotkey_system.before(SimCommandSet::Apply));

        app.add_systems(
            Update,
            (
                (
                    (
                        camera_apply_system,
                        sync_space_backdrop_system,
                        sync_hull_cutaway_system,
                        sync_ship_visuals_system,
                        animate_diegetic_overlays_system,
                        sync_submodule_visuals_system,
                        sync_ship_shield_visuals_system,
                    )
                        .chain(),
                    (
                        sync_ship_weapon_mounts_system,
                        sync_drone_visuals_system,
                        sync_projectile_visuals_system,
                        sync_crew_visuals_system,
                        sync_flight_planner_visuals_system,
                        sync_target_reticle_system,
                        sync_tile_reticles_system,
                    )
                        .chain(),
                )
                    .chain(),
                (
                    sync_sim_clock_hud_system,
                    sync_flight_planner_hud_system,
                    sync_power_panel_system,
                    sync_tactical_combat_hud_system,
                    sync_crew_status_hud_system,
                    sync_tile_inspector_hud_system,
                    sync_pause_menu_system,
                    sync_custom_cursor_system,
                )
                    .chain(),
            )
                .chain()
                .after(SimCommandSet::Apply),
        );

        #[cfg(feature = "dev-tools")]
        app.add_systems(
            Update,
            (sync_dev_tools_palette_system, sync_dev_brand_sandbox_system)
                .after(SimCommandSet::Apply),
        );
    }
}
