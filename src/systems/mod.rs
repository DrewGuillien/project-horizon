//! Fixed-timestep simulation systems and plugin registration.

pub mod atmosphere;
pub mod commands;
pub mod crew;
pub mod deckplan_atmosphere;
pub mod deckplan_crew;
pub mod deckplan_nav;
pub mod deckplan_penetration;
pub mod deckplan_power;
pub mod power;
pub mod space_physics;
pub mod spawner;

pub use atmosphere::{
    AtmosphereFireConfig, atmosphere_and_fire_system, is_tile_permeable, step_atmosphere_and_fire,
};
pub use commands::{
    AssignCrewOrder, BezierRouteSpec, BezierWaypoint, ClearBezierFlightPlan, SelectCombatTarget,
    SetBezierFlightPlan, SetConduitSegmentIntact, SetPowerPolicy, SetSimClock, SetWeaponFiringMode,
    SimCommandSet, ToggleDoor, ToggleSubmodulePower, apply_assign_crew_order,
    apply_assign_crew_order_for_species, apply_assign_crew_order_system,
    apply_assign_crew_order_with_stations, apply_bezier_flight_plan_commands_system,
    apply_clear_bezier_flight_plan, apply_clock_commands_system,
    apply_combat_target_commands_system, apply_door_commands_system, apply_power_commands_system,
    apply_select_combat_target, apply_set_bezier_flight_plan, apply_set_conduit_segment_intact,
    apply_set_power_policy, apply_set_sim_clock, apply_set_weapon_firing_mode, apply_toggle_door,
    apply_toggle_submodule_power, apply_weapon_firing_mode_commands_system, tile_has_conduit,
    tile_has_door,
};
#[cfg(feature = "dev-tools")]
pub use commands::{
    DEV_BUS_ADAPTER_SUBMODULE_ID, DEV_MISMATCH_SUBMODULE_ID, DevClearDronesCommand,
    DevHazardAction, DevHazardCommand, DevSpawnDroneCommand, DevSwitchShipHullCommand,
    DevTestBusAdapterSubmodule, DevTestMismatchSubmodule, DevToggleBusAdapterCommand,
    DevToggleCrossBrandMismatchCommand, apply_dev_clear_drones_commands_system,
    apply_dev_hazard_action, apply_dev_hazard_commands_system,
    apply_dev_spawn_drone_commands_system, apply_dev_switch_ship_hull_commands_system,
    apply_dev_toggle_bus_adapter_commands_system,
    apply_dev_toggle_cross_brand_mismatch_commands_system, dev_mismatch_submodule_def,
    find_free_pressurized_floor_tile,
};
pub use crew::{
    CrewSimConfig, compute_crew_order_path, compute_crew_order_path_for_species,
    compute_effective_crew_modifiers, effective_crew_max_health, find_crew_path,
    find_crew_path_for_species, find_path_to_work_target, find_path_to_work_target_for_species,
    interior_simulation_system, is_tile_hazardous, is_tile_hazardous_for_species, is_tile_walkable,
    resolve_crew_modifiers, resolve_station_target_tile_for_species, step_crew_o2_and_health,
    step_crew_on_ship, step_crew_respiration_and_health,
};
pub use deckplan_atmosphere::{
    DECKPLAN_REF_PORTAL_WIDTH, DECKPLAN_REF_ROOM_AREA, DEFAULT_SPREAD_FIRE_RADIUS,
    deckplan_atmosphere_and_fire_system, step_deckplan_atmosphere_and_fire,
    step_deckplan_atmosphere_and_fire_with_ids,
};
pub use deckplan_crew::{
    AssignDeckplanCrewOrder, DeckplanRoute, DeckplanSubmoduleRef, apply_assign_deckplan_crew_order,
    apply_assign_deckplan_crew_order_system, deckplan_interior_simulation_system,
    find_deckplan_portal_path, find_enclosing_room, step_deckplan_crew_on_ship,
    step_deckplan_crew_respiration_and_health,
};
pub use deckplan_penetration::{
    DECKPLAN_DEFAULT_RAYCAST_SCAR_IMPULSE, DEFAULT_IMPACT_FIRE_RADIUS, DEFAULT_SCAR_RADIUS,
    DeckplanHitKind, DeckplanPenetrationReport, DeckplanRayHit, apply_projectile_deckplan_raycast,
    apply_projectile_deckplan_raycast_with_ids, collect_deckplan_ray_hits, ray_circle_intersect,
    segment_intersects_hull_polygon, world_to_deckplan_ray,
};
pub use deckplan_power::{
    DeckplanPowerCache, DeckplanPowerState, deckplan_power_flood_fill_system,
    deckplan_submodule_power_state, recompute_deckplan_power_budget,
};
pub use power::{
    OVERHEAT_CLEAR_RATIO, OVERHEAT_FIRE_IGNITION_RATE_PER_SEC, OVERHEAT_THROTTLE_MULT,
    PASSIVE_COOLING_BASE_PER_SEC, PASSIVE_COOLING_PROPORTIONAL_PER_SEC, PowerBudgetSummary,
    PowerFloodFillCache, PowerFloodFillStats, SubmodulePowerState, apply_submodule_heat_impulse,
    apply_thermal_heat_impulse, compute_ship_power_reliability, cool_and_clear_thermal_overheat,
    has_powered_bus_adapter, interior_atmosphere_and_life_support_system, power_flood_fill_system,
    recompute_ship_power, recompute_ship_power_budget, sanitize_thermal_state, step_life_support,
    step_submodule_thermal, submodule_brand_synergy_multiplier, submodule_power_reliability,
    submodule_power_state, submodule_thermal_multipliers,
};
pub use space_physics::{
    PenetrationReport, ShipStationManning, ShipThrustAuthority, SpaceFlightConfig, TILE_WORLD_SIZE,
    apply_projectile_interior_raycast, apply_projectile_interior_raycast_with_scar,
    apply_shield_and_hull_damage, bezier_curvature_at, bezier_max_curvature,
    bezier_max_curvature_in_range, build_c1_bezier_segments_from_waypoints,
    compute_intercept_lead_angle_rad, compute_ship_thrust_authority,
    effective_weapon_swivel_arc_deg, enforce_c1_continuity_on_segments,
    enforce_c1_continuity_on_segments_with_options, gunnery_reload_multiplier,
    gunnery_slew_multiplier, hardpoint_world_position, is_crew_stationed_at, is_mannable_station,
    is_submodule_powered_and_intact, is_tile_on_submodule, max_turn_speed_for_curvature,
    piloting_skill_multiplier, raycast_grid_cells, resolve_station_manning, slew_turret_angle_deg,
    space_flight_system, step_shield_arcs, step_ship_space_flight, sync_ship_shield_arcs,
    world_to_grid_ray, wrap_deg_180, wrap_deg_360,
};
pub use spawner::{
    STARTER_CREW_COUNT, STARTER_HULL_ID, SpawnDroneError, SpawnShipError,
    load_catalog_startup_system, spawn_drone, spawn_ship, spawn_ship_at_pose, spawn_starter_crew,
    spawn_starter_crew_for_hull, spawn_starter_crew_startup_system,
    spawn_starter_ship_startup_system,
};

use crate::resources::{PersistentIdGenerator, SimClock};
use bevy::prelude::*;

/// Registers authoritative simulation resources and fixed-timestep systems.
pub struct SimPlugin;

impl Plugin for SimPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SimClock>()
            .init_resource::<PersistentIdGenerator>()
            .init_resource::<AtmosphereFireConfig>()
            .init_resource::<CrewSimConfig>()
            .init_resource::<SpaceFlightConfig>()
            .init_resource::<PowerFloodFillStats>()
            .add_message::<SetSimClock>()
            .add_message::<ToggleDoor>()
            .add_message::<AssignCrewOrder>()
            .add_message::<AssignDeckplanCrewOrder>()
            .add_message::<SetBezierFlightPlan>()
            .add_message::<ClearBezierFlightPlan>()
            .add_message::<SelectCombatTarget>()
            .add_message::<SetWeaponFiringMode>()
            .add_message::<SetPowerPolicy>()
            .add_message::<ToggleSubmodulePower>()
            .add_message::<SetConduitSegmentIntact>();

        #[cfg(feature = "dev-tools")]
        app.add_message::<DevHazardCommand>()
            .add_message::<DevSpawnDroneCommand>()
            .add_message::<DevClearDronesCommand>()
            .add_message::<DevSwitchShipHullCommand>()
            .add_message::<DevToggleCrossBrandMismatchCommand>()
            .add_message::<DevToggleBusAdapterCommand>();

        app.add_systems(
            Startup,
            (
                load_catalog_startup_system,
                spawn_starter_ship_startup_system,
                spawn_starter_crew_startup_system,
            )
                .chain(),
        )
        .add_systems(
            Update,
            (
                apply_clock_commands_system,
                apply_door_commands_system,
                apply_assign_crew_order_system,
                apply_assign_deckplan_crew_order_system,
                apply_bezier_flight_plan_commands_system,
                apply_combat_target_commands_system,
                apply_weapon_firing_mode_commands_system,
                apply_power_commands_system,
            )
                .in_set(SimCommandSet::Apply),
        );

        #[cfg(feature = "dev-tools")]
        app.add_systems(
            Update,
            (
                apply_dev_hazard_commands_system,
                apply_dev_spawn_drone_commands_system,
                apply_dev_clear_drones_commands_system,
                apply_dev_switch_ship_hull_commands_system,
                apply_dev_toggle_cross_brand_mismatch_commands_system,
                apply_dev_toggle_bus_adapter_commands_system,
            )
                .in_set(SimCommandSet::Apply),
        );

        app.add_systems(
            FixedUpdate,
            (
                advance_sim_clock,
                power_flood_fill_system,
                deckplan_power_flood_fill_system,
                interior_simulation_system,
                deckplan_interior_simulation_system,
                space_flight_system,
            )
                .chain(),
        );
    }
}

/// Advances authoritative simulation time according to `SimClock` pause and speed state.
pub fn advance_sim_clock(time: Res<Time<Fixed>>, mut clock: ResMut<SimClock>) {
    let scale = clock.effective_scale();
    if scale > 0.0 {
        clock.total_elapsed_seconds += time.delta_secs_f64() * scale;
    }
}
