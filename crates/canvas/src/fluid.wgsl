// Stable-fluids ink (Stam 1999, after Pavel Dobryakov's WebGL fluid), as a chain
// of full-screen fragment passes over Rgba16Float textures.
//
// Coordinates: uv (0,0) is the top-left of the screen and y grows downward,
// matching pointer events. Velocity is in simulation texels per second.
//
// The dye texture carries ink in .rgb and the "matrix reveal" mask in .a: the
// pointer paints the mask, the fluid swirls it, and it fades faster than ink.

struct Params {
    texel: vec2<f32>,       // 1 / size of the simulation grid
    dt: f32,
    dissipation: f32,
    point: vec2<f32>,       // splat centre, uv
    radius: f32,
    aspect: f32,            // width / height
    color: vec4<f32>,       // splat value: velocity in .xy, or dye in .rgb
    curl: f32,              // vorticity confinement strength
    dark: f32,              // display: 0 = pigment on paper, 1 = light on night
    time: f32,
    strength: f32,          // display: how strongly dye shows
    res: vec2<f32>,         // display: canvas size in pixels
    fade: f32,              // advect: dissipation of .a (the reveal mask)
    cell: f32,              // display: matrix glyph cell size in pixels
};

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var a: texture_2d<f32>;
@group(0) @binding(3) var b: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// One oversized triangle covers the viewport.
@vertex
fn vs(@builtin(vertex_index) i: u32) -> VsOut {
    let xy = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: VsOut;
    out.pos = vec4<f32>(xy * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(xy.x, 1.0 - xy.y);
    return out;
}

fn at(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(t, samp, uv, 0.0);
}

const DX = vec2<f32>(1.0, 0.0);
const DY = vec2<f32>(0.0, 1.0);

// a = velocity
@fragment
fn fs_curl(in: VsOut) -> @location(0) vec4<f32> {
    let l = at(a, in.uv - DX * p.texel).y;
    let r = at(a, in.uv + DX * p.texel).y;
    let u = at(a, in.uv - DY * p.texel).x;
    let d = at(a, in.uv + DY * p.texel).x;
    return vec4<f32>(0.5 * ((r - l) - (d - u)), 0.0, 0.0, 1.0);
}

// a = velocity, b = curl. Pushes along the curl gradient so small eddies survive.
@fragment
fn fs_vorticity(in: VsOut) -> @location(0) vec4<f32> {
    let l = abs(at(b, in.uv - DX * p.texel).x);
    let r = abs(at(b, in.uv + DX * p.texel).x);
    let u = abs(at(b, in.uv - DY * p.texel).x);
    let d = abs(at(b, in.uv + DY * p.texel).x);
    let c = at(b, in.uv).x;
    var n = 0.5 * vec2<f32>(r - l, d - u);
    n = n / (length(n) + 1e-4);
    let force = p.curl * c * vec2<f32>(n.y, -n.x);
    let vel = at(a, in.uv).xy + force * p.dt;
    return vec4<f32>(clamp(vel, vec2<f32>(-1000.0), vec2<f32>(1000.0)), 0.0, 1.0);
}

// a = velocity. Walls reflect: a neighbour outside the screen mirrors the centre.
@fragment
fn fs_divergence(in: VsOut) -> @location(0) vec4<f32> {
    let c = at(a, in.uv).xy;
    var l = at(a, in.uv - DX * p.texel).x;
    var r = at(a, in.uv + DX * p.texel).x;
    var u = at(a, in.uv - DY * p.texel).y;
    var d = at(a, in.uv + DY * p.texel).y;
    if (in.uv.x - p.texel.x < 0.0) { l = -c.x; }
    if (in.uv.x + p.texel.x > 1.0) { r = -c.x; }
    if (in.uv.y - p.texel.y < 0.0) { u = -c.y; }
    if (in.uv.y + p.texel.y > 1.0) { d = -c.y; }
    return vec4<f32>(0.5 * (r - l + d - u), 0.0, 0.0, 1.0);
}

// a = pressure. Keep a fraction of last frame's pressure as a warm start.
@fragment
fn fs_decay(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(at(a, in.uv).x * p.dissipation, 0.0, 0.0, 1.0);
}

// a = pressure, b = divergence. One Jacobi iteration.
@fragment
fn fs_pressure(in: VsOut) -> @location(0) vec4<f32> {
    let l = at(a, in.uv - DX * p.texel).x;
    let r = at(a, in.uv + DX * p.texel).x;
    let u = at(a, in.uv - DY * p.texel).x;
    let d = at(a, in.uv + DY * p.texel).x;
    let div = at(b, in.uv).x;
    return vec4<f32>((l + r + u + d - div) * 0.25, 0.0, 0.0, 1.0);
}

// a = pressure, b = velocity. Subtract the pressure gradient: velocity becomes divergence-free.
@fragment
fn fs_gradient(in: VsOut) -> @location(0) vec4<f32> {
    let l = at(a, in.uv - DX * p.texel).x;
    let r = at(a, in.uv + DX * p.texel).x;
    let u = at(a, in.uv - DY * p.texel).x;
    let d = at(a, in.uv + DY * p.texel).x;
    let vel = at(b, in.uv).xy - vec2<f32>(r - l, d - u);
    return vec4<f32>(vel, 0.0, 1.0);
}

// a = velocity, b = quantity to carry (velocity itself, or dye). Semi-Lagrangian.
@fragment
fn fs_advect(in: VsOut) -> @location(0) vec4<f32> {
    let back = in.uv - p.dt * at(a, in.uv).xy * p.texel;
    let carried = at(b, back);
    return vec4<f32>(
        carried.rgb / (1.0 + p.dissipation * p.dt),
        carried.a / (1.0 + p.fade * p.dt),
    );
}

// a = field. Resampling into a resized grid.
@fragment
fn fs_copy(in: VsOut) -> @location(0) vec4<f32> {
    return at(a, in.uv);
}

// a = field to add to. A gaussian blob of `color` at `point`.
@fragment
fn fs_splat(in: VsOut) -> @location(0) vec4<f32> {
    var d = in.uv - p.point;
    d.x = d.x * p.aspect;
    let blob = exp(-dot(d, d) / p.radius) * p.color;
    return at(a, in.uv) + blob;
}

fn hash(q: vec2<f32>) -> f32 {
    return fract(sin(dot(q, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

// Digital rain, computed everywhere and shown only where the reveal mask is.
// Each column has a falling head trailing lit cells; each cell shows a 5x7
// dot glyph that flickers to a new shape now and then. Returns (glyph, head).
fn matrix(px: vec2<f32>) -> vec2<f32> {
    let id = floor(px / p.cell);
    let local = fract(px / p.cell);
    let rows = p.res.y / p.cell;
    let span = rows + 40.0;
    let speed = 5.0 + 9.0 * hash(vec2<f32>(id.x, 1.7));
    let head = fract(p.time * speed / span + hash(vec2<f32>(id.x, 9.1))) * span;
    let behind = head - id.y;
    if (behind < 0.0 || behind > 26.0) {
        return vec2<f32>(0.0);
    }
    // Glyph box inside the cell, then which of its 5x7 dots this pixel is.
    let g = (local - vec2<f32>(0.18, 0.1)) / vec2<f32>(0.64, 0.8);
    if (any(g < vec2<f32>(0.0)) || any(g >= vec2<f32>(1.0))) {
        return vec2<f32>(0.0);
    }
    let dotp = floor(g * vec2<f32>(5.0, 7.0));
    let shape = floor(p.time * (0.5 + 3.0 * hash(id + 3.3)) + hash(id) * 10.0);
    let on = step(0.45, hash(id * 13.1 + dotp * 7.31 + shape * 1.618));
    let trail = pow(1.0 - behind / 26.0, 1.6);
    return vec2<f32>(on * trail, on * step(behind, 1.0));
}

// a = dye. Light: dye is pigment absorbance on white paper, with pooling at the
// edges like watercolour. Dark: dye is emitted light over the page colour.
// Either way the reveal mask (.a) uncovers green rain beneath.
@fragment
fn fs_display(in: VsOut) -> @location(0) vec4<f32> {
    let px = 1.5 * p.texel;
    let here = at(a, in.uv);
    let c = here.rgb;
    let l = at(a, in.uv - DX * px).rgb;
    let r = at(a, in.uv + DX * px).rgb;
    let u = at(a, in.uv - DY * px).rgb;
    let d = at(a, in.uv + DY * px).rgb;
    let edge = sqrt((r - l) * (r - l) + (d - u) * (d - u));
    let grain = (hash(in.uv * 1024.0 + fract(p.time * 0.01)) - 0.5) * 0.012;
    let reveal = smoothstep(0.0, 1.0, clamp(here.a, 0.0, 1.0));
    var rain = vec2<f32>(0.0);
    if (reveal > 0.004) {
        rain = matrix(in.uv * p.res) * reveal;
    }

    if (p.dark < 0.5) {
        let paper = vec3<f32>(1.0, 1.0, 1.0);
        // Absorbance of #1a7f37, so glyphs read as green ink on the paper.
        let green = vec3<f32>(1.0, 0.36, 0.86);
        let absorb = max(c, vec3<f32>(0.0)) * p.strength + edge * 1.4 * p.strength
            + green * (rain.x * 1.1 + rain.y * 0.6);
        return vec4<f32>(paper * exp(-absorb) + grain, 1.0);
    }
    let night = vec3<f32>(0.051, 0.067, 0.090); // #0d1117
    let blur = (l + r + u + d) * 0.25;
    let glow = max(c * 0.75 + blur * 0.35, vec3<f32>(0.0)) * p.strength;
    var lit = night + (vec3<f32>(1.0) - exp(-glow)) * 0.85 + edge * 0.25 * p.strength;
    lit = lit + vec3<f32>(0.18, 0.85, 0.36) * rain.x * 0.9 + vec3<f32>(0.7, 1.0, 0.75) * rain.y * 0.6;
    return vec4<f32>(lit + grain, 1.0);
}
