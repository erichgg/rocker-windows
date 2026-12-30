// Two kinds of thing are drawn: curves, and boxes (cards, dots, letters, and thumbnails are all boxes).

struct View { size: vec2f, atlas: f32, pad: f32, slide: vec2f, pad2: vec2f }
@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var letters: texture_2d_array<f32>;
@group(0) @binding(2) var small: texture_2d_array<f32>;
@group(0) @binding(3) var large: texture_2d_array<f32>;
@group(0) @binding(4) var smooth_: sampler;

fn place(q: vec2f) -> vec4f { let p = q + view.slide; return vec4f(p.x / view.size.x * 2.0 - 1.0, 1.0 - p.y / view.size.y * 2.0, 0.0, 1.0); }

struct BoxIn {
    @builtin(vertex_index) n: u32,
    @location(0) at: vec4f,
    @location(1) from_: vec4f,
    @location(2) fill: vec4f,
    @location(3) line: vec4f,
    @location(4) shape: vec4f, // corner, line width, layer, detail step
    @location(5) kind: u32,
}
struct BoxOut {
    @builtin(position) pos: vec4f,
    @location(0) p: vec2f,
    @location(1) @interpolate(flat) half_: vec2f,
    @location(2) uv: vec2f,
    @location(3) @interpolate(flat) fill: vec4f,
    @location(4) @interpolate(flat) line: vec4f,
    @location(5) @interpolate(flat) shape: vec4f,
    @location(6) @interpolate(flat) kind: u32,
}

@vertex fn box_v(i: BoxIn) -> BoxOut {
    let corner = vec2f(f32(i.n & 1u), f32(i.n >> 1u));
    let grow = select(0.0, 1.0, i.kind == 0u || i.kind == 3u || i.kind == 5u);
    let half_ = i.at.zw * 0.5;
    var o: BoxOut;
    o.p = (corner * 2.0 - 1.0) * (half_ + grow);
    // An outlined book or photo stroke. Rotate its quad, keeping local
    // coordinates for the same antialiased edge as every other box.
    var delta = o.p;
    if (i.kind == 5u) {
        let unit = i.from_.xy;
        delta = mat2x2f(unit, vec2f(-unit.y, unit.x)) * delta;
    }
    o.pos = place(i.at.xy + half_ + delta);
    o.half_ = half_;
    o.uv = i.from_.xy + corner * i.from_.zw;
    o.fill = i.fill; o.line = i.line; o.shape = i.shape; o.kind = i.kind;
    return o;
}

fn rounded(p: vec2f, h: vec2f, r: f32) -> f32 {
    let q = abs(p) - h + r;
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment fn box_f(i: BoxOut) -> @location(0) vec4f {
    if (i.kind == 1u) {
        let a = textureSampleLevel(letters, smooth_, i.uv / view.atlas, u32(i.shape.z), 0.0).r * i.fill.a;
        return vec4f(i.fill.rgb * a, a);
    }
    if (i.kind == 2u || i.kind == 4u) {
        // Round at the top, square where it meets the card's name. A logo is round all the way.
        let a = clamp(0.5 - rounded(i.p, i.half_, select(i.shape.x, 0.0, i.p.y > 0.0 && i.line.a == 0.0)), 0.0, 1.0) * i.fill.a;
        var c: vec4f;
        if (i.kind == 2u) { c = textureSampleLevel(small, smooth_, i.uv, u32(i.shape.z), 0.0); }
        else { c = textureSampleLevel(large, smooth_, i.uv, u32(i.shape.z), i.shape.w); }
        return vec4f(c.rgb * a, a);
    }
    let d = rounded(i.p, i.half_, i.shape.x);
    let all_ = clamp(0.5 - d, 0.0, 1.0);
    let inside = clamp(0.5 - d - i.shape.y, 0.0, 1.0);
    var edge = (all_ - inside) * i.line.a;
    if (i.kind == 3u) {
        // Dashes, along whichever side is nearest.
        let q = i.half_ - abs(i.p);
        let along = select(i.p.y, i.p.x, q.y < q.x);
        edge *= step(fract(along / i.shape.w), 0.54);
    }
    let body = inside * i.fill.a;
    return vec4f(i.fill.rgb * body + i.line.rgb * edge, body + edge);
}

// Straight down out of the card, one curve, straight down into the next.
override PIECES: u32 = 48u;
struct CurveIn {
    @builtin(vertex_index) n: u32,
    @location(0) a: vec3f, // x, where it leaves the card, where the curve starts
    @location(1) b: vec3f, // x and y where it ends, width
    @location(2) ink: vec4f,
}
struct CurveOut {
    @builtin(position) pos: vec4f,
    @location(0) off: f32,
    @location(1) @interpolate(flat) half_: f32,
    @location(2) @interpolate(flat) ink: vec4f,
}
@vertex fn curve_v(i: CurveIn) -> CurveOut {
    let k = i.n >> 1u;
    let side = f32(i.n & 1u) * 2.0 - 1.0;
    var p = i.a.xy;
    var dir = vec2f(0.0, 1.0);
    if (k > 0u) {
        // The pieces crowd toward the ends, more so the wider the curve, because that's where it bends.
        let d = i.b.y - i.a.z;
        let crowd = clamp(1.4 + 0.4 * log2(abs(i.b.x - i.a.x) / max(d, 1.0) + 1e-3), 1.4, 3.0);
        let s = f32(k - 1u) / f32(PIECES);
        let near = 0.5 * pow(max(2.0 * min(s, 1.0 - s), 1e-6), crowd); // a power of zero isn't defined there
        let t = select(1.0 - near, near, s < 0.5);
        let u = 1.0 - t;
        let p0 = i.a.xz;
        let p1 = vec2f(i.a.x, i.a.z + d * 0.62);
        let p2 = vec2f(i.b.x, i.b.y - d * 0.62);
        let p3 = i.b.xy;
        p = u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
        let v = 3.0 * u * u * (p1 - p0) + 6.0 * u * t * (p2 - p1) + 3.0 * t * t * (p3 - p2);
        if (dot(v, v) > 1e-6) { dir = normalize(v); }
    }
    let half_ = i.b.z * 0.5;
    let off = side * (half_ + 1.0);
    var o: CurveOut;
    o.pos = place(p + vec2f(-dir.y, dir.x) * off);
    o.off = off; o.half_ = half_; o.ink = i.ink;
    return o;
}
@fragment fn curve_f(i: CurveOut) -> @location(0) vec4f {
    let a = clamp(i.half_ + 0.5 - abs(i.off), 0.0, 1.0) * i.ink.a;
    return vec4f(i.ink.rgb * a, a);
}
