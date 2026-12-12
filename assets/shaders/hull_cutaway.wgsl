// Portable conservative WGSL shader for seamless exterior hull roof cutaway blending.
// Compatible with Bevy Material2d (@group(2) @binding(0)) across DX12, Vulkan, and Metal.

struct HullCutawayUniform {
    base_color: vec4<f32>,
    livery_color: vec4<f32>,
    // x = grid width (tiles), y = grid height (tiles), z = cutaway_alpha (0..=1), w = accent intensity
    params: vec4<f32>,
};

@group(2) @binding(0) var<uniform> material: HullCutawayUniform;

struct FragmentInput {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

@fragment
fn fragment(in: FragmentInput) -> @location(0) vec4<f32> {
    let alpha = clamp(material.params.z, 0.0, 1.0);
    let grid_dims = max(material.params.xy, vec2<f32>(1.0, 1.0));

    // Tile-aligned armor plating seams across the exterior hull roof.
    let cell_uv = in.uv * grid_dims;
    let cell_frac = fract(cell_uv);
    let seam_dist = min(
        min(cell_frac.x, 1.0 - cell_frac.x),
        min(cell_frac.y, 1.0 - cell_frac.y),
    );
    let panel_fill = smoothstep(0.02, 0.08, seam_dist);

    // Subtle exterior hull rim highlight along ship perimeter UVs.
    let edge_dist = min(min(in.uv.x, 1.0 - in.uv.x), min(in.uv.y, 1.0 - in.uv.y));
    let rim_highlight = 1.0 - smoothstep(0.0, 0.06, edge_dist);

    // Corporate longitudinal livery band + bow chevron marking.
    let center_band = 1.0 - smoothstep(0.10, 0.14, abs(in.uv.y - 0.5));
    let bow_stripe = smoothstep(0.76, 0.80, in.uv.x) * (1.0 - smoothstep(0.86, 0.90, in.uv.x));
    let livery_mask = clamp(max(center_band * 0.75, bow_stripe), 0.0, 1.0);

    var rgb = mix(material.base_color.rgb * 0.72, material.base_color.rgb, panel_fill);
    rgb = mix(rgb, material.livery_color.rgb, livery_mask * clamp(material.params.w, 0.0, 1.0));
    rgb = rgb + vec3<f32>(0.09, 0.11, 0.14) * rim_highlight;

    // Slightly firmer outer silhouette near full cutaway transition without obscuring interior at 0.0.
    let edge_boost = mix(1.0, 1.15, rim_highlight);
    let out_alpha = clamp(alpha * edge_boost, 0.0, 1.0);

    return vec4<f32>(rgb, out_alpha);
}
