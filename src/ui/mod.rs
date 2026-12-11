//! Presentation and UI plugin (strictly decoupled from simulation mutation).

use bevy::prelude::*;

/// Registers RTwP HUD, overlays, and input presentation systems.
pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, _app: &mut App) {}
}
