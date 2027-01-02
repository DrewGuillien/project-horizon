// Portable conservative WGSL shader for silhouette-masked exterior hull roof cutaway blending.
// Compatible with Bevy Material2d (@group(2) @binding(0)) across DX12, Vulkan, and Metal.
// Enforces the Clean Exterior Hull Anti-Clutter Rule: armor plating, corporate livery, and
// outer silhouette rim/AA feather only — zero interior submodule cutouts or displays.

const MAX_HULL_SDF_VERTS: u32 = 32u;
const MAX_EDGE_SENTINEL: f32 = 1024.0;

struct HullCutawayUniform {
    base_color: vec4<f32>,
    livery_color: vec4<f32>,
    // x = panel cols, y = panel rows, z = cutaway_alpha (0..=1), w = livery accent weight
    params: vec4<f32>,
    // x = bounds_min_x, y = bounds_min_y, z = bounds_width, w = bounds_height (ship-local units)
    hull_bounds: vec4<f32>,
    // x = sdf_vert_count, y = feather_px (1..=2), z = rim_width_world, w = use_polygon_sdf (0/1)
    sdf_params: vec4<f32>,
    // Packed CCW hull_polygon vertices: entry k holds (v[2k].x, v[2k].y, v[2k+1].x, v[2k+1].y)
    hull_verts: array<vec4<f32>, 16>,
};

@group(2) @binding(0) var<uniform> material: HullCutawayUniform;

struct FragmentInput {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // Per-triangle edge distances (x, y, z) to outer boundary edges in ship-local units.
    // Interior triangulation diagonals carry MAX_EDGE_SENTINEL so diagonals are never feathered.
    @location(4) color: vec4<f32>,
};

fn fetch_hull_vert(index: u32) -> vec2<f32> {
    let safe_idx = min(index, MAX_HULL_SDF_VERTS - 1u);
    let pair = material.hull_verts[safe_idx >> 1u];
    return select(pair.xy, pair.zw, (safe_idx & 1u) != 0u);
}

fn distance_to_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let ab = b - a;
    let len_sq = max(dot(ab, ab), 0.000001);
    let t = clamp(dot(p - a, ab) / len_sq, 0.0, 1.0);
    return length(p - (a + ab * t));
}

fn compute_hull_boundary_distance(local_pos: vec2<f32>, vert_count: u32) -> f32 {
    var min_dist = MAX_EDGE_SENTINEL;
    for (var i: u32 = 0u; i < MAX_HULL_SDF_VERTS; i = i + 1u) {
        if (i >= vert_count) {
            break;
        }
        let next_i = select(i + 1u, 0u, i + 1u >= vert_count);
        let d = distance_to_segment(local_pos, fetch_hull_vert(i), fetch_hull_vert(next_i));
        min_dist = min(min_dist, d);
    }
    return min_dist;
}

@fragment
fn fragment(in: FragmentInput) -> @location(0) vec4<f32> {
    let alpha = clamp(material.params.z, 0.0, 1.0);
    let panel_dims = max(material.params.xy, vec2<f32>(1.0, 1.0));

    // Reconstruct ship-local coordinates from hull AABB UVs so SDF evaluation stays exact
    // under arbitrary ship translation and rotation without extra Transform uniforms.
    let bounds_min = material.hull_bounds.xy;
    let bounds_size = max(material.hull_bounds.zw, vec2<f32>(1.0, 1.0));
    let local_pos = vec2<f32>(
        bounds_min.x + in.uv.x * bounds_size.x,
        bounds_min.y + (1.0 - in.uv.y) * bounds_size.y,
    );

    // Per-triangle boundary edge distance (interior diagonals hold MAX_EDGE_SENTINEL).
    let tri_edge_dist = min(min(in.color.x, in.color.y), in.color.z);

    let vert_count = u32(clamp(material.sdf_params.x, 0.0, f32(MAX_HULL_SDF_VERTS)));
    let has_sdf = (material.sdf_params.w > 0.5) && (vert_count >= 3u);
    let sdf_edge_dist = select(
        tri_edge_dist,
        compute_hull_boundary_distance(local_pos, vert_count),
        has_sdf,
    );
    let edge_dist_world = select(tri_edge_dist, sdf_edge_dist, has_sdf);

    // Keep fwidth() in unconditional uniform control flow for strict WGSL/naga portability.
    let px_world = max(fwidth(edge_dist_world), 0.0001);
    let feather_px = clamp(material.sdf_params.y, 1.0, 2.0);
    let aa_mask = smoothstep(0.0, px_world * feather_px, edge_dist_world);

    // Exterior armor plating seams (world-consistent scale, zero interior room cutouts).
    let cell_uv = in.uv * panel_dims;
    let cell_frac = fract(cell_uv);
    let seam_dist = min(
        min(cell_frac.x, 1.0 - cell_frac.x),
        min(cell_frac.y, 1.0 - cell_frac.y),
    );
    let panel_fill = smoothstep(0.02, 0.08, seam_dist);

    // Continuous exterior armor rim highlight following the sculpted hull_polygon perimeter.
    let rim_width = max(material.sdf_params.z, 1.0);
    let rim_highlight = 1.0 - smoothstep(0.0, rim_width, edge_dist_world);

    // Corporate longitudinal livery band + bow chevron marking.
    let center_band = 1.0 - smoothstep(0.10, 0.14, abs(in.uv.y - 0.5));
    let bow_stripe = smoothstep(0.76, 0.80, in.uv.x) * (1.0 - smoothstep(0.86, 0.90, in.uv.x));
    let livery_mask = clamp(max(center_band * 0.75, bow_stripe), 0.0, 1.0);

    var rgb = mix(material.base_color.rgb * 0.72, material.base_color.rgb, panel_fill);
    rgb = mix(rgb, material.livery_color.rgb, livery_mask * clamp(material.params.w, 0.0, 1.0));
    rgb = rgb + vec3<f32>(0.09, 0.11, 0.14) * rim_highlight;

    // Uniform cutaway zoom fade multiplied strictly by outer-boundary 1–2px AA feather.
    let out_alpha = clamp(alpha * aa_mask, 0.0, 1.0);
    return vec4<f32>(rgb, out_alpha);
}
