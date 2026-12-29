struct Params {
    area: vec4<f32>,
    bounds: vec4<f32>,
    mask: vec4<f32>,
    radii: vec4<f32>,
    sigma: f32,
    scale: f32,
    strength: f32,
    pad: f32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;

// A triangle over the whole target; the scissor keeps it to the area.
@vertex
fn vs_area(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

// Never reads outside the area, where the texture holds something older.
fn read(at: vec2<f32>, scale: f32) -> vec4<f32> {
    let inside = clamp(at, params.area.xy / scale + 0.5, params.area.zw / scale - 0.5);
    return textureSampleLevel(source, smooth_sampler, inside / vec2<f32>(textureDimensions(source)), 0.0);
}

@fragment
fn fs_shrink(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy * params.scale;
    let step = params.scale / 4.0;
    return 0.25 * (read(at + vec2<f32>(-step, -step), 1.0) + read(at + vec2<f32>(step, -step), 1.0)
        + read(at + vec2<f32>(-step, step), 1.0) + read(at + vec2<f32>(step, step), 1.0));
}

fn blurred(at: vec2<f32>, direction: vec2<f32>) -> vec4<f32> {
    let reach = i32(ceil(params.sigma * 2.5));
    var sum = read(at, params.scale);
    var total = 1.0;
    for (var i = 1; i <= reach; i++) {
        let weight = exp(-0.5 * f32(i * i) / (params.sigma * params.sigma));
        sum += weight * (read(at + direction * f32(i), params.scale) + read(at - direction * f32(i), params.scale));
        total += 2.0 * weight;
    }
    return sum / total;
}

@fragment
fn fs_across(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return blurred(position.xy, vec2<f32>(1.0, 0.0));
}

@fragment
fn fs_down(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return blurred(position.xy, vec2<f32>(0.0, 1.0));
}

@fragment
fn fs_paint(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy;
    if (any(at < params.mask.xy) || any(at > params.mask.zw)) {
        discard;
    }
    let half_size = (params.bounds.zw - params.bounds.xy) * 0.5;
    let from_center = at - params.bounds.xy - half_size;
    let right = from_center.x > 0.0;
    let radius = select(select(params.radii.x, params.radii.y, right),
                        select(params.radii.w, params.radii.z, right), from_center.y > 0.0);
    let corner = abs(from_center) - half_size + radius;
    let distance = length(max(corner, vec2<f32>(0.0))) + min(max(corner.x, corner.y), 0.0) - radius;
    let cover = saturate(0.5 - distance) * params.strength;
    return vec4<f32>(read(at / params.scale, params.scale).rgb, 1.0) * cover;
}
