//! Fixed-timestep simulation systems and plugin registration.

use crate::resources::SimClock;
use bevy::prelude::*;

/// Registers authoritative simulation resources and fixed-timestep systems.
pub struct SimPlugin;

impl Plugin for SimPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SimClock>()
            .add_systems(FixedUpdate, advance_sim_clock);
    }
}

/// Advances authoritative simulation time according to `SimClock` pause and speed state.
pub fn advance_sim_clock(time: Res<Time<Fixed>>, mut clock: ResMut<SimClock>) {
    let scale = clock.effective_scale();
    if scale > 0.0 {
        clock.total_elapsed_seconds += time.delta_secs_f64() * scale;
    }
}
