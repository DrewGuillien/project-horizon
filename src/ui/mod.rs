//! Presentation and UI plugin (strictly decoupled from simulation mutation).

pub mod camera;
pub mod hull_cutaway;
pub mod ship_view;

pub use camera::{
    CameraConfig, CameraRig, CameraZoomMode, MainCamera, apply_scroll_zoom, camera_apply_system,
    camera_input_system, camera_zoom_mode, clamp_pan_target, clamp_zoom_scale,
    compute_cutaway_alpha, cursor_zoom_pan_offset, logical_drag_delta_to_world,
    normalize_scroll_lines, smooth_step_factor, spawn_main_camera_system,
};
pub use hull_cutaway::{
    CUTAWAY_HIDE_THRESHOLD, HULL_CUTAWAY_SHADER_ASSET_PATH, HullCutawayMaterial,
    HullCutawayUniform, HullRoofLayer, build_hull_roof_mesh, hull_livery_colors,
    sync_hull_cutaway_system,
};
pub use ship_view::{
    ConduitState, RenderedShipRegistry, ShipRenderAssets, ShipVisualRoot, SubmoduleSilhouette,
    SubmoduleVisualRoot, SubmoduleVisualSpec, TILE_SIZE, TileSilhouette, TileVisualSlot,
    TileVisualSpec, grid_to_local_center, submodule_to_local_center, submodule_visual_spec,
    sync_ship_visuals_system, sync_submodule_visuals_system, tile_visual_spec,
};

use bevy::asset::AssetPlugin;
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use bevy::sprite_render::Material2dPlugin;

/// Registers the 2D cutaway camera, hull cutaway shader material, and ship interior renderer.
pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        if app.is_plugin_added::<AssetPlugin>() {
            app.add_plugins(Material2dPlugin::<HullCutawayMaterial>::default());
        } else {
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

        app.init_resource::<CameraConfig>()
            .init_resource::<CameraRig>()
            .init_resource::<RenderedShipRegistry>()
            .init_resource::<ShipRenderAssets>()
            .add_systems(Startup, spawn_main_camera_system)
            .add_systems(
                Update,
                (
                    camera_input_system,
                    camera_apply_system,
                    sync_hull_cutaway_system,
                    sync_ship_visuals_system,
                    sync_submodule_visuals_system,
                )
                    .chain(),
            );
    }
}
