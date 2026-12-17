//! Exterior hull roof cutaway shader material and procedural hull mesh builder.

use crate::components::{ShipHull, ShipInteriorGrid};
use crate::ui::camera::CameraRig;
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use bevy::sprite_render::{AlphaMode2d, Material2d};

/// Asset path relative to `assets/` for the portable hull cutaway WGSL fragment shader.
pub const HULL_CUTAWAY_SHADER_ASSET_PATH: &str = "shaders/hull_cutaway.wgsl";

/// Alpha threshold below which the exterior roof layer is hidden to eliminate overdraw.
pub const CUTAWAY_HIDE_THRESHOLD: f32 = 0.001;

/// GPU uniform payload for `HullCutawayMaterial`, strictly 16-byte aligned for DX12/Vulkan/Metal.
#[derive(Clone, Copy, Debug, ShaderType, Reflect, PartialEq)]
pub struct HullCutawayUniform {
    pub base_color: Vec4,
    pub livery_color: Vec4,
    /// `(grid_width_tiles, grid_height_tiles, cutaway_alpha, livery_accent_weight)`
    pub params: Vec4,
}

/// Custom 2D material fading the exterior hull roof seamlessly based on camera zoom.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct HullCutawayMaterial {
    #[uniform(0)]
    pub uniform: HullCutawayUniform,
}

impl HullCutawayMaterial {
    /// Creates a new cutaway material for a ship's manufacturer livery and grid dimensions.
    pub fn for_ship(hull: &ShipHull, grid: &ShipInteriorGrid, cutaway_alpha: f32) -> Self {
        let (base_color, livery_color) = hull_livery_colors(&hull.manufacturer_id);
        Self {
            uniform: HullCutawayUniform {
                base_color: LinearRgba::from(base_color).to_f32_array().into(),
                livery_color: LinearRgba::from(livery_color).to_f32_array().into(),
                params: Vec4::new(
                    f32::from(grid.width.max(1)),
                    f32::from(grid.height.max(1)),
                    cutaway_alpha.clamp(0.0, 1.0),
                    0.85,
                ),
            },
        }
    }
}

impl Material2d for HullCutawayMaterial {
    fn fragment_shader() -> ShaderRef {
        HULL_CUTAWAY_SHADER_ASSET_PATH.into()
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
}

/// Marker component attached to the exterior hull roof mesh entity for a rendered ship.
#[derive(Component, Debug, Clone, Copy)]
pub struct HullRoofLayer {
    pub ship_entity: Entity,
}

/// Marker and metadata component attached to the exterior `.png` hull silhouette sprite entity.
#[derive(Component, Debug, Clone)]
pub struct HullExteriorSprite {
    pub ship_entity: Entity,
    pub sprite_path: Option<String>,
    pub loaded_via_asset_server: bool,
}

/// Strips an optional leading `"assets/"` prefix so RON `sprite_path` entries load cleanly via `AssetServer`.
pub fn bevy_asset_path(registry_path: &str) -> &str {
    registry_path
        .strip_prefix("assets/")
        .unwrap_or(registry_path)
}

/// Computes world-space display dimensions for a hull's exterior placeholder `.png` sprite
/// so Courier and Gunship silhouettes frame their interior grids cleanly without distortion.
pub fn hull_sprite_size(hull_id: &str, total_w: f32, total_h: f32) -> Vec2 {
    match hull_id {
        "aegis_mule_mk1" => Vec2::new(total_w * 1.15, total_h * 1.25),
        "helios_gladius_mk1" => Vec2::new(total_w * 1.12, total_h * 1.30),
        _ => Vec2::new(total_w * 1.14, total_h * 1.24),
    }
}

/// Returns `(base_hull_color, livery_stripe_color)` per `docs/ART_BIBLE.md` corporate identities.
pub fn hull_livery_colors(manufacturer_id: &str) -> (Color, Color) {
    match manufacturer_id {
        "aegis_vanguard" => (Color::srgb(0.22, 0.28, 0.35), Color::srgb(0.31, 0.64, 0.82)),
        "helios_dynamics" => (Color::srgb(0.16, 0.18, 0.24), Color::srgb(0.95, 0.55, 0.16)),
        "freeport_syndicate" => (Color::srgb(0.24, 0.21, 0.19), Color::srgb(0.84, 0.37, 0.00)),
        _ => (Color::srgb(0.21, 0.25, 0.31), Color::srgb(0.00, 0.62, 0.45)),
    }
}

/// Builds a 2D mesh covering every cell in `grid` with normalized `[0, 1]` ship-wide UVs
/// so `hull_cutaway.wgsl` draws tile-aligned plating seams and corporate livery stripes.
pub fn build_hull_roof_mesh(grid: &ShipInteriorGrid, tile_size: f32) -> Mesh {
    let w = usize::from(grid.width);
    let h = usize::from(grid.height);
    let tile_count = w.saturating_mul(h);

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(tile_count * 4);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(tile_count * 4);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(tile_count * 4);
    let mut indices: Vec<u32> = Vec::with_capacity(tile_count * 6);

    let total_w = w as f32 * tile_size;
    let total_h = h as f32 * tile_size;
    let half_w = total_w * 0.5;
    let half_h = total_h * 0.5;

    for y in 0..h {
        for x in 0..w {
            let x0 = x as f32 * tile_size - half_w;
            let x1 = (x + 1) as f32 * tile_size - half_w;
            // Layout row 0 sits at the top (+Y) of the ship in Bevy 2D world space.
            let y_top = half_h - y as f32 * tile_size;
            let y_bot = half_h - (y + 1) as f32 * tile_size;

            let u0 = x as f32 / (w.max(1) as f32);
            let u1 = (x + 1) as f32 / (w.max(1) as f32);
            let v0 = y as f32 / (h.max(1) as f32);
            let v1 = (y + 1) as f32 / (h.max(1) as f32);

            let base_idx = positions.len() as u32;
            positions.push([x0, y_bot, 0.0]);
            positions.push([x1, y_bot, 0.0]);
            positions.push([x1, y_top, 0.0]);
            positions.push([x0, y_top, 0.0]);

            normals.extend_from_slice(&[[0.0, 0.0, 1.0]; 4]);

            uvs.push([u0, v1]);
            uvs.push([u1, v1]);
            uvs.push([u1, v0]);
            uvs.push([u0, v0]);

            indices.extend_from_slice(&[
                base_idx,
                base_idx + 1,
                base_idx + 2,
                base_idx,
                base_idx + 2,
                base_idx + 3,
            ]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// Synchronizes `HullCutawayMaterial` alpha, exterior `.png` sprite alpha, and visibility with `CameraRig.cutaway_alpha`.
#[allow(clippy::type_complexity)]
pub fn sync_hull_cutaway_system(
    rig: Res<CameraRig>,
    mut roof_query: Query<
        (&MeshMaterial2d<HullCutawayMaterial>, &mut Visibility),
        (With<HullRoofLayer>, Without<HullExteriorSprite>),
    >,
    mut sprite_query: Query<
        (Option<&mut Sprite>, &mut Visibility),
        (With<HullExteriorSprite>, Without<HullRoofLayer>),
    >,
    mut materials: ResMut<Assets<HullCutawayMaterial>>,
) {
    let alpha = rig.cutaway_alpha.clamp(0.0, 1.0);
    let desired_visibility = if alpha <= CUTAWAY_HIDE_THRESHOLD {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };

    for (mat_handle, mut visibility) in &mut roof_query {
        if *visibility != desired_visibility {
            *visibility = desired_visibility;
        }
        if let Some(mut material) = materials.get_mut(&mat_handle.0)
            && (material.uniform.params.z - alpha).abs() > f32::EPSILON
        {
            material.uniform.params.z = alpha;
        }
    }

    for (sprite_opt, mut visibility) in &mut sprite_query {
        if *visibility != desired_visibility {
            *visibility = desired_visibility;
        }
        if let Some(mut sprite) = sprite_opt {
            sprite.color.set_alpha(alpha);
        }
    }
}
