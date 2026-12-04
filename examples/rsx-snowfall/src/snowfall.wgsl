// Festive winter snowfall shader compiled at build time from WGSL -> Naga -> NV40/RSX microcode.

@group(0) @binding(0)
var<uniform> params: vec4<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) time_aspect: vec2<f32>,
};

@vertex
fn vs_main(
    @location(0) pos: vec4<f32>,
    @location(1) uv: vec2<f32>,
) -> VsOut {
    var out: VsOut;
    out.pos = pos;
    out.uv = uv;
    out.time_aspect = params.xy;
    return out;
}

// Wrap radians into [-pi, pi] for crisp NV40/RSX trig accuracy.
fn wrap_rad(a: f32) -> f32 {
    return fract(a * 0.15915494 + 0.5) * 6.2831853 - 3.1415926;
}

// Fast trig-free 2D -> 1D hash for uniform snowflake placement.
fn hash21(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(0.1031, 0.1030));
    let d = dot(q, q.yx + vec2<f32>(33.33, 33.33));
    return fract((q.x + q.y + d) * (q.x + d));
}

// Single parallax layer of wind-drifting, softly glowing snowflakes.
fn snow_layer(
    p: vec2<f32>,
    time: f32,
    scale: f32,
    fall_speed: f32,
    wind: f32,
    inv_radius: f32,
    seed: f32,
) -> f32 {
    let st = p * scale + vec2<f32>(-time * wind + seed * 17.3, time * fall_speed + seed * 31.7);
    let cell = floor(st);
    let local = fract(st) - vec2<f32>(0.5, 0.5);

    let h1 = hash21(cell + vec2<f32>(seed, seed * 2.17));
    let h2 = fract(h1 * 17.31 + 0.37);

    let phase = wrap_rad(time * (1.2 + h1 * 1.4) + h2 * 6.2831853);
    let center = vec2<f32>((h1 - 0.5) * 0.48 + sin(phase) * 0.22, (h2 - 0.5) * 0.55);

    let dist = length(local - center);
    let flake = saturate(1.0 - dist * inv_radius * (1.3 - 0.5 * h2));
    return flake * flake;
}

@fragment
fn fs_main(
    @location(0) uv: vec2<f32>,
    @location(1) time_aspect: vec2<f32>,
) -> @location(0) vec4<f32> {
    let time = time_aspect.x;
    let aspect = time_aspect.y;
    let p = vec2<f32>(uv.x * aspect, uv.y);

    // 1. Deep winter night sky gradient.
    var col = mix(vec3<f32>(0.11, 0.19, 0.35), vec3<f32>(0.015, 0.03, 0.10), saturate(uv.y * 1.15));

    // 2. Swaying Northern Lights (aurora borealis) ribbon.
    let aurora_y = 0.68 + sin(wrap_rad(p.x * 2.5 + time * 0.35)) * 0.085;
    let aurora_band = saturate(1.0 - abs(uv.y - aurora_y) * 4.5);
    let aurora_col = mix(vec3<f32>(0.08, 0.68, 0.52), vec3<f32>(0.32, 0.22, 0.72), uv.x);
    col = col + aurora_col * (aurora_band * aurora_band * 0.45);

    // 3. Full moon + soft winter halo in the upper right.
    let moon_d = length(p - vec2<f32>(aspect * 0.80, 0.78));
    let moon_disc = saturate((0.068 - moon_d) * 120.0);
    let moon_halo = saturate(1.0 - moon_d * 2.8);
    col = col + vec3<f32>(0.78, 0.88, 1.00) * (moon_halo * moon_halo * 0.35);
    col = mix(col, vec3<f32>(0.98, 0.97, 0.90), moon_disc);

    // 4. Rolling moonlit snowy hills in the foreground.
    let far_y = 0.22 + 0.055 * sin(wrap_rad(p.x * 2.1 + 0.8));
    let far_mask = saturate((far_y - uv.y) * 90.0);
    col = mix(col, vec3<f32>(0.45, 0.58, 0.78), far_mask);

    let near_y = 0.13 + 0.045 * sin(wrap_rad(p.x * 1.6 - 1.1));
    let near_mask = saturate((near_y - uv.y) * 110.0);
    col = mix(col, vec3<f32>(0.80, 0.88, 0.97), near_mask);

    // 5. Three parallax layers of falling snowflakes (far -> mid -> near bokeh).
    let s1 = snow_layer(p, time, 16.0, 0.20, 0.06, 9.0, 1.0) * 0.55;
    let s2 = snow_layer(p, time,  9.5, 0.34, 0.11, 7.0, 2.0) * 0.80;
    let s3 = snow_layer(p, time,  5.0, 0.52, 0.18, 5.5, 3.0) * 1.00;
    col = saturate(col + vec3<f32>(0.95, 0.98, 1.00) * saturate(s1 + s2 + s3));

    return vec4<f32>(col, 1.0);
}
