//! Exterior hull roof cutaway shader material and silhouette-masked hull mesh builder.
//!
//! Builds triangulated simple CCW roof meshes directly from `ShipDeckplan.hull_polygon` (`ADR-013`)
//! with outer-boundary-only edge distance attributes for portable 1–2px anti-aliased feathering
//! across DX12, Vulkan, and Metal. Keeps the legacy `ShipInteriorGrid` fallback clean until `#128`.

use crate::components::deckplan::{is_finite_vec2, polygon_signed_area};
use crate::components::{DECKPLAN_LEGACY_TILE_UNITS, ShipHull, ShipInteriorGrid};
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

/// Subtle outer-boundary anti-aliasing feather width in screen pixels (`docs/ART_BIBLE.md` §8).
pub const HULL_EDGE_FEATHER_PX: f32 = 1.5;

/// Default exterior armor bevel/rim highlight width in ship-local world units.
const DEFAULT_RIM_WIDTH_WORLD: f32 = 14.0;

/// Constant sentinel stored for interior triangulation diagonals in `Mesh::ATTRIBUTE_COLOR`
/// so barycentric interpolation yields a constant far distance and never feathers interior seams.
pub const INTERIOR_EDGE_DISTANCE_SENTINEL: f32 = 1024.0;

/// Maximum `hull_polygon` vertices packed into the portable uniform SDF array (2 verts per `Vec4`).
/// Polygons exceeding this count automatically fall back to per-triangle boundary edge distances.
pub const MAX_HULL_SDF_VERTS: usize = 32;
const HULL_SDF_VEC4_COUNT: usize = MAX_HULL_SDF_VERTS / 2;

const EDGE_DUP_EPS_F64: f64 = 1e-6;
const COLLINEAR_EPS_F64: f64 = 1e-6;
const ORIENT_EPS_F64: f64 = 1e-6;
const POINT_IN_TRI_EPS_F64: f64 = 1e-6;
const MIN_POLYGON_AREA_F32: f32 = 1e-3;

/// GPU uniform payload for `HullCutawayMaterial`, strictly 16-byte aligned for DX12/Vulkan/Metal.
#[derive(Clone, Copy, Debug, ShaderType, Reflect, PartialEq)]
pub struct HullCutawayUniform {
    pub base_color: Vec4,
    pub livery_color: Vec4,
    /// `(panel_cols, panel_rows, cutaway_alpha, livery_accent_weight)`
    pub params: Vec4,
    /// `(bounds_min_x, bounds_min_y, bounds_width, bounds_height)` in ship-local units.
    pub hull_bounds: Vec4,
    /// `(sdf_vert_count, feather_px, rim_width_world, use_polygon_sdf)`
    pub sdf_params: Vec4,
    /// Packed CCW `hull_polygon` vertices: entry `k` holds `(v[2k].x, v[2k].y, v[2k+1].x, v[2k+1].y)`.
    pub hull_verts: [Vec4; HULL_SDF_VEC4_COUNT],
}

/// Custom 2D material fading the exterior hull roof seamlessly based on camera zoom.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct HullCutawayMaterial {
    #[uniform(0)]
    pub uniform: HullCutawayUniform,
}

impl HullCutawayMaterial {
    /// Creates a cutaway material configured for a continuous `ShipDeckplan.hull_polygon` silhouette.
    ///
    /// Falls back gracefully to per-triangle boundary-edge distances when `hull_polygon` is degenerate
    /// or exceeds [`MAX_HULL_SDF_VERTS`].
    pub fn for_hull_polygon(
        hull: &ShipHull,
        hull_polygon: &[[f32; 2]],
        cutaway_alpha: f32,
    ) -> Self {
        let (base_color, livery_color) = hull_livery_colors(&hull.manufacturer_id);
        let sanitized = sanitize_hull_polygon_ccw(hull_polygon);

        let (bounds_min, bounds_max) = sanitized
            .as_deref()
            .map(polygon_bounds)
            .unwrap_or(([0.0, 0.0], [1.0, 1.0]));
        let bounds_w = (bounds_max[0] - bounds_min[0]).max(1.0);
        let bounds_h = (bounds_max[1] - bounds_min[1]).max(1.0);
        let panel_cols = (bounds_w / DECKPLAN_LEGACY_TILE_UNITS).max(1.0);
        let panel_rows = (bounds_h / DECKPLAN_LEGACY_TILE_UNITS).max(1.0);

        let mut hull_verts = [Vec4::ZERO; HULL_SDF_VEC4_COUNT];
        let mut sdf_vert_count = 0.0_f32;
        let mut use_polygon_sdf = 0.0_f32;

        if let Some(ring) = sanitized.as_deref()
            && ring.len() >= 3
            && ring.len() <= MAX_HULL_SDF_VERTS
        {
            for (slot, chunk) in hull_verts.iter_mut().zip(ring.chunks(2)) {
                let a = chunk[0];
                let b = chunk.get(1).copied().unwrap_or([0.0, 0.0]);
                *slot = Vec4::new(a[0], a[1], b[0], b[1]);
            }
            sdf_vert_count = ring.len() as f32;
            use_polygon_sdf = 1.0;
        }

        Self {
            uniform: HullCutawayUniform {
                base_color: LinearRgba::from(base_color).to_f32_array().into(),
                livery_color: LinearRgba::from(livery_color).to_f32_array().into(),
                params: Vec4::new(panel_cols, panel_rows, cutaway_alpha.clamp(0.0, 1.0), 0.85),
                hull_bounds: Vec4::new(bounds_min[0], bounds_min[1], bounds_w, bounds_h),
                sdf_params: Vec4::new(
                    sdf_vert_count,
                    HULL_EDGE_FEATHER_PX,
                    DEFAULT_RIM_WIDTH_WORLD,
                    use_polygon_sdf,
                ),
                hull_verts,
            },
        }
    }

    /// Creates a legacy cutaway material for a ship's manufacturer livery and grid dimensions.
    pub fn for_ship(hull: &ShipHull, grid: &ShipInteriorGrid, cutaway_alpha: f32) -> Self {
        let (base_color, livery_color) = hull_livery_colors(&hull.manufacturer_id);
        let grid_w = f32::from(grid.width.max(1));
        let grid_h = f32::from(grid.height.max(1));
        let world_w = grid_w * DECKPLAN_LEGACY_TILE_UNITS;
        let world_h = grid_h * DECKPLAN_LEGACY_TILE_UNITS;
        Self {
            uniform: HullCutawayUniform {
                base_color: LinearRgba::from(base_color).to_f32_array().into(),
                livery_color: LinearRgba::from(livery_color).to_f32_array().into(),
                params: Vec4::new(grid_w, grid_h, cutaway_alpha.clamp(0.0, 1.0), 0.85),
                hull_bounds: Vec4::new(-world_w * 0.5, -world_h * 0.5, world_w, world_h),
                sdf_params: Vec4::new(0.0, HULL_EDGE_FEATHER_PX, DEFAULT_RIM_WIDTH_WORLD, 0.0),
                hull_verts: [Vec4::ZERO; HULL_SDF_VEC4_COUNT],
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

/// A single CCW-wound triangle produced from triangulating a ship's continuous `hull_polygon`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HullRoofTriangle {
    /// Triangle vertices `[v0, v1, v2]` in ship-local coordinates, guaranteed CCW winding.
    pub vertices: [[f32; 2]; 3],
    /// Boundary flags `[e0, e1, e2]` where `e_k` is `true` iff the edge **opposite** `vertices[k]`
    /// lies on the original outer `hull_polygon` boundary (`false` for interior diagonals).
    pub boundary_edges: [bool; 3],
}

/// Result of triangulating a simple 2D polygon into CCW triangles with outer-edge flags.
#[derive(Debug, Clone, PartialEq)]
pub struct TriangulatedHullPolygon {
    /// Sanitized CCW outer boundary vertices.
    pub boundary: Vec<[f32; 2]>,
    /// Triangulated CCW triangles covering `boundary`.
    pub triangles: Vec<HullRoofTriangle>,
    /// Ship-local axis-aligned bounding box minimum `[min_x, min_y]`.
    pub bounds_min: [f32; 2],
    /// Ship-local axis-aligned bounding box maximum `[max_x, max_y]`.
    pub bounds_max: [f32; 2],
}

#[inline]
fn dist_sq_f64(a: [f32; 2], b: [f32; 2]) -> f64 {
    let dx = f64::from(b[0]) - f64::from(a[0]);
    let dy = f64::from(b[1]) - f64::from(a[1]);
    dx * dx + dy * dy
}

#[inline]
fn seg_len_f64(a: [f32; 2], b: [f32; 2]) -> f64 {
    dist_sq_f64(a, b).sqrt()
}

#[inline]
fn orient2d_f64(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f64 {
    let abx = f64::from(b[0]) - f64::from(a[0]);
    let aby = f64::from(b[1]) - f64::from(a[1]);
    let acx = f64::from(c[0]) - f64::from(a[0]);
    let acy = f64::from(c[1]) - f64::from(a[1]);
    abx * acy - aby * acx
}

fn polygon_bounds(vertices: &[[f32; 2]]) -> ([f32; 2], [f32; 2]) {
    let Some(&first) = vertices.first() else {
        return ([0.0, 0.0], [0.0, 0.0]);
    };
    let mut min_x = first[0];
    let mut min_y = first[1];
    let mut max_x = first[0];
    let mut max_y = first[1];
    for &v in vertices.iter().skip(1) {
        if v[0] < min_x {
            min_x = v[0];
        }
        if v[1] < min_y {
            min_y = v[1];
        }
        if v[0] > max_x {
            max_x = v[0];
        }
        if v[1] > max_y {
            max_y = v[1];
        }
    }
    ([min_x, min_y], [max_x, max_y])
}

/// Validates finiteness, removes consecutive duplicates and collinear pass-through vertices,
/// rejects degenerate/zero-area rings, and normalizes winding to positive CCW.
fn sanitize_hull_polygon_ccw(vertices: &[[f32; 2]]) -> Option<Vec<[f32; 2]>> {
    if vertices.len() < 3 || vertices.iter().any(|&v| !is_finite_vec2(v)) {
        return None;
    }

    // 1. Strip consecutive duplicate vertices (including closing wrap-around).
    let mut ring: Vec<[f32; 2]> = Vec::with_capacity(vertices.len());
    for &v in vertices {
        let is_dup = ring
            .last()
            .is_some_and(|&prev| seg_len_f64(prev, v) <= EDGE_DUP_EPS_F64);
        if !is_dup {
            ring.push(v);
        }
    }
    while ring.len() > 1 {
        let (Some(&first), Some(&last)) = (ring.first(), ring.last()) else {
            break;
        };
        if seg_len_f64(last, first) <= EDGE_DUP_EPS_F64 {
            ring.pop();
        } else {
            break;
        }
    }
    if ring.len() < 3 {
        return None;
    }

    // 2. Strip strictly collinear pass-through vertices (preserve fold-backs for rejection below).
    let mut changed = true;
    while changed && ring.len() >= 3 {
        changed = false;
        let n = ring.len();
        let mut keep = Vec::with_capacity(n);
        for i in 0..n {
            let prev = ring[(i + n - 1) % n];
            let curr = ring[i];
            let next = ring[(i + 1) % n];
            let abx = f64::from(curr[0]) - f64::from(prev[0]);
            let aby = f64::from(curr[1]) - f64::from(prev[1]);
            let bcx = f64::from(next[0]) - f64::from(curr[0]);
            let bcy = f64::from(next[1]) - f64::from(curr[1]);
            let len_ab = (abx * abx + aby * aby).sqrt();
            let len_bc = (bcx * bcx + bcy * bcy).sqrt();
            let cross = abx * bcy - aby * bcx;
            let dot = abx * bcx + aby * bcy;
            let is_passthrough = cross.abs() <= COLLINEAR_EPS_F64 * len_ab * len_bc && dot > 0.0;
            if is_passthrough {
                changed = true;
            } else {
                keep.push(curr);
            }
        }
        ring = keep;
    }
    if ring.len() < 3 {
        return None;
    }

    // 3. Ensure non-degenerate area and normalize to positive CCW winding.
    let area = polygon_signed_area(&ring);
    if !area.is_finite() || area.abs() <= MIN_POLYGON_AREA_F32 {
        return None;
    }
    if area < 0.0 {
        ring.reverse();
    }
    Some(ring)
}

#[inline]
fn is_polygon_boundary_edge(u: usize, v: usize, vertex_count: usize) -> bool {
    (u + 1) % vertex_count == v || (v + 1) % vertex_count == u
}

fn point_in_triangle_inclusive(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let eps_ab = POINT_IN_TRI_EPS_F64 * seg_len_f64(a, b).max(1.0);
    let eps_bc = POINT_IN_TRI_EPS_F64 * seg_len_f64(b, c).max(1.0);
    let eps_ca = POINT_IN_TRI_EPS_F64 * seg_len_f64(c, a).max(1.0);
    orient2d_f64(a, b, p) >= -eps_ab
        && orient2d_f64(b, c, p) >= -eps_bc
        && orient2d_f64(c, a, p) >= -eps_ca
}

/// Triangulates a simple 2D polygon (convex or concave) into CCW triangles via ear-clipping.
///
/// Reuses `is_finite_vec2` and `polygon_signed_area` from `crate::components::deckplan`.
/// Returns `None` gracefully on degenerate, collinear, duplicate-collapsed, or non-finite input
/// with zero panics.
pub fn triangulate_hull_polygon(vertices: &[[f32; 2]]) -> Option<TriangulatedHullPolygon> {
    let ring = sanitize_hull_polygon_ccw(vertices)?;
    let n = ring.len();
    let (bounds_min, bounds_max) = polygon_bounds(&ring);

    let mut remaining: Vec<usize> = (0..n).collect();
    let mut triangles: Vec<HullRoofTriangle> = Vec::with_capacity(n.saturating_sub(2));

    while remaining.len() > 3 {
        let len = remaining.len();
        let mut clipped = false;

        for pos in 0..len {
            let i_prev = remaining[(pos + len - 1) % len];
            let i_curr = remaining[pos];
            let i_next = remaining[(pos + 1) % len];

            let a = ring[i_prev];
            let b = ring[i_curr];
            let c = ring[i_next];

            // Must be strictly convex in CCW winding.
            let area2 = orient2d_f64(a, b, c);
            if area2 <= ORIENT_EPS_F64 {
                continue;
            }

            // No other remaining polygon vertex may fall inside or on this ear triangle.
            let contains_other = remaining.iter().any(|&other| {
                if other == i_prev || other == i_curr || other == i_next {
                    return false;
                }
                point_in_triangle_inclusive(ring[other], a, b, c)
            });
            if contains_other {
                continue;
            }

            triangles.push(HullRoofTriangle {
                vertices: [a, b, c],
                boundary_edges: [
                    is_polygon_boundary_edge(i_curr, i_next, n),
                    is_polygon_boundary_edge(i_next, i_prev, n),
                    is_polygon_boundary_edge(i_prev, i_curr, n),
                ],
            });
            remaining.remove(pos);
            clipped = true;
            break;
        }

        if !clipped {
            // Self-intersecting or degenerate fold-back polygon: fail cleanly without panicking.
            return None;
        }
    }

    if remaining.len() == 3 {
        let i0 = remaining[0];
        let i1 = remaining[1];
        let i2 = remaining[2];
        let v0 = ring[i0];
        let v1 = ring[i1];
        let v2 = ring[i2];
        if orient2d_f64(v0, v1, v2) <= ORIENT_EPS_F64 {
            return None;
        }
        triangles.push(HullRoofTriangle {
            vertices: [v0, v1, v2],
            boundary_edges: [
                is_polygon_boundary_edge(i1, i2, n),
                is_polygon_boundary_edge(i2, i0, n),
                is_polygon_boundary_edge(i0, i1, n),
            ],
        });
    }

    if triangles.is_empty() {
        return None;
    }

    Some(TriangulatedHullPolygon {
        boundary: ring,
        triangles,
        bounds_min,
        bounds_max,
    })
}

fn edge_altitude_f32(area2: f64, a: [f32; 2], b: [f32; 2]) -> f32 {
    let len = seg_len_f64(a, b);
    if len <= EDGE_DUP_EPS_F64 {
        INTERIOR_EDGE_DISTANCE_SENTINEL
    } else {
        (area2 / len) as f32
    }
}

struct HullRoofMeshBuilder {
    bounds_min: [f32; 2],
    bounds_w: f32,
    bounds_max_y: f32,
    bounds_h: f32,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl HullRoofMeshBuilder {
    fn new(bounds_min: [f32; 2], bounds_max: [f32; 2], vert_capacity: usize) -> Self {
        Self {
            bounds_min,
            bounds_w: (bounds_max[0] - bounds_min[0]).max(1.0),
            bounds_max_y: bounds_max[1],
            bounds_h: (bounds_max[1] - bounds_min[1]).max(1.0),
            positions: Vec::with_capacity(vert_capacity),
            normals: Vec::with_capacity(vert_capacity),
            uvs: Vec::with_capacity(vert_capacity),
            colors: Vec::with_capacity(vert_capacity),
            indices: Vec::with_capacity(vert_capacity),
        }
    }

    /// Appends one unshared CCW triangle with AABB UVs and outer-boundary-only perpendicular edge
    /// distance attributes encoded in `colors` (`[d_opp_v0, d_opp_v1, d_opp_v2, 1.0]`).
    ///
    /// Interior edges (`boundary_edges[k] == false`) write [`INTERIOR_EDGE_DISTANCE_SENTINEL`] on
    /// all three vertices so interpolation remains strictly constant across interior diagonals.
    fn push_triangle(&mut self, tri: HullRoofTriangle) {
        let [v0, v1, v2] = tri.vertices;
        let [b0, b1, b2] = tri.boundary_edges;
        let area2 = orient2d_f64(v0, v1, v2).abs();
        let s = INTERIOR_EDGE_DISTANCE_SENTINEL;

        let h0 = if b0 {
            edge_altitude_f32(area2, v1, v2)
        } else {
            s
        };
        let h1 = if b1 {
            edge_altitude_f32(area2, v2, v0)
        } else {
            s
        };
        let h2 = if b2 {
            edge_altitude_f32(area2, v0, v1)
        } else {
            s
        };

        let base_idx = self.positions.len() as u32;
        for v in [v0, v1, v2] {
            self.positions.push([v[0], v[1], 0.0]);
            self.normals.push([0.0, 0.0, 1.0]);
            let u = (v[0] - self.bounds_min[0]) / self.bounds_w;
            let vt = (self.bounds_max_y - v[1]) / self.bounds_h;
            self.uvs.push([u, vt]);
        }

        self.colors
            .push([h0, if b1 { 0.0 } else { s }, if b2 { 0.0 } else { s }, 1.0]);
        self.colors
            .push([if b0 { 0.0 } else { s }, h1, if b2 { 0.0 } else { s }, 1.0]);
        self.colors
            .push([if b0 { 0.0 } else { s }, if b1 { 0.0 } else { s }, h2, 1.0]);

        self.indices
            .extend_from_slice(&[base_idx, base_idx + 1, base_idx + 2]);
    }

    fn finish(self) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        mesh.insert_indices(Indices::U32(self.indices));
        mesh
    }
}

/// Builds a silhouette-masked 2D roof mesh directly from `ShipDeckplan.hull_polygon` (`ADR-013`).
///
/// Aligns `ATTRIBUTE_UV_0` to the hull AABB (`v = 0` at top `+Y`, `v = 1` at bottom `-Y`) and
/// writes boundary-only perpendicular edge distances into `ATTRIBUTE_COLOR` for portable
/// 1–2px outer-edge AA feathering with zero interior diagonal seams.
/// Returns `None` if `hull_polygon` is degenerate or non-simple.
pub fn build_hull_roof_mesh_from_polygon(hull_polygon: &[[f32; 2]]) -> Option<Mesh> {
    let tri_data = triangulate_hull_polygon(hull_polygon)?;
    let mut builder = HullRoofMeshBuilder::new(
        tri_data.bounds_min,
        tri_data.bounds_max,
        tri_data.triangles.len() * 3,
    );
    for tri in tri_data.triangles {
        builder.push_triangle(tri);
    }
    Some(builder.finish())
}

/// Legacy fallback: builds a 2D mesh covering every cell in `grid` with normalized `[0, 1]`
/// ship-wide UVs and outer-perimeter-only edge distances matching `hull_cutaway.wgsl`.
pub fn build_hull_roof_mesh(grid: &ShipInteriorGrid, tile_size: f32) -> Mesh {
    let w = usize::from(grid.width);
    let h = usize::from(grid.height);
    let tile_count = w.saturating_mul(h);

    let total_w = (w as f32 * tile_size).max(1.0);
    let total_h = (h as f32 * tile_size).max(1.0);
    let half_w = total_w * 0.5;
    let half_h = total_h * 0.5;

    let mut builder =
        HullRoofMeshBuilder::new([-half_w, -half_h], [half_w, half_h], tile_count * 6);

    for y in 0..h {
        for x in 0..w {
            let x0 = x as f32 * tile_size - half_w;
            let x1 = (x + 1) as f32 * tile_size - half_w;
            // Layout row 0 sits at the top (+Y) of the ship in Bevy 2D world space.
            let y_top = half_h - y as f32 * tile_size;
            let y_bot = half_h - (y + 1) as f32 * tile_size;

            let bl = [x0, y_bot];
            let br = [x1, y_bot];
            let tr = [x1, y_top];
            let tl = [x0, y_top];

            let is_left = x == 0;
            let is_right = x + 1 == w;
            let is_top = y == 0;
            let is_bottom = y + 1 == h;

            // CCW triangle 0: (bl, br, tr); edges opp [bl, br, tr] = [right, diag, bottom]
            builder.push_triangle(HullRoofTriangle {
                vertices: [bl, br, tr],
                boundary_edges: [is_right, false, is_bottom],
            });
            // CCW triangle 1: (bl, tr, tl); edges opp [bl, tr, tl] = [top, left, diag]
            builder.push_triangle(HullRoofTriangle {
                vertices: [bl, tr, tl],
                boundary_edges: [is_top, is_left, false],
            });
        }
    }

    builder.finish()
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
