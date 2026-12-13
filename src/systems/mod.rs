//! Fixed-timestep simulation systems and plugin registration.

pub mod atmosphere;
pub mod commands;
pub mod crew;
pub mod power;
pub mod spawner;

pub use atmosphere::{
    AtmosphereFireConfig, atmosphere_and_fire_system, is_tile_permeable, step_atmosphere_and_fire,
};
#[cfg(feature = "dev-tools")]
pub use commands::{
    DevHazardAction, DevHazardCommand, apply_dev_hazard_action, apply_dev_hazard_commands_system,
};
pub use commands::{
    SetSimClock, SimCommandSet, ToggleDoor, apply_clock_commands_system,
    apply_door_commands_system, apply_set_sim_clock, apply_toggle_door, tile_has_conduit,
    tile_has_door,
};
pub use crew::{
    CrewSimConfig, find_crew_path, interior_simulation_system, is_tile_hazardous, is_tile_walkable,
    step_crew_o2_and_health, step_crew_on_ship,
};
pub use power::{
    interior_atmosphere_and_life_support_system, power_flood_fill_system, recompute_ship_power,
    step_life_support,
};
pub use spawner::{
    STARTER_CREW_COUNT, STARTER_HULL_ID, SpawnShipError, load_catalog_startup_system, spawn_ship,
    spawn_starter_crew, spawn_starter_crew_startup_system, spawn_starter_ship_startup_system,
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
            .add_message::<SetSimClock>()
            .add_message::<ToggleDoor>();

        #[cfg(feature = "dev-tools")]
        app.add_message::<DevHazardCommand>();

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
            (apply_clock_commands_system, apply_door_commands_system).in_set(SimCommandSet::Apply),
        );

        #[cfg(feature = "dev-tools")]
        app.add_systems(
            Update,
            apply_dev_hazard_commands_system.in_set(SimCommandSet::Apply),
        );

        app.add_systems(
            FixedUpdate,
            (
                advance_sim_clock,
                power_flood_fill_system,
                interior_simulation_system,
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
