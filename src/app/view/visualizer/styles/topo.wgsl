// Value noise through space and time, eased so that the land's contours
// bend without creases and change without jumps.
fn topo_noise(p: vec3f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let lo = i.xy + i.z * vec2f(57.0, 113.0);
    let hi = lo + vec2f(57.0, 113.0);
    let a = mix(mix(hash(lo), hash(lo + vec2f(1.0, 0.0)), u.x), mix(hash(lo + vec2f(0.0, 1.0)), hash(lo + vec2f(1.0, 1.0)), u.x), u.y);
    let b = mix(mix(hash(hi), hash(hi + vec2f(1.0, 0.0)), u.x), mix(hash(hi + vec2f(0.0, 1.0)), hash(hi + vec2f(1.0, 1.0)), u.x), u.y);
    return mix(a, b, u.z);
}

fn topo_fbm(p: vec3f) -> f32 {
    var sum = 0.0;
    var amplitude = 0.5;
    var q = p;
    for (var i = 0; i < 4; i = i + 1) {
        sum += amplitude * topo_noise(q);
        q = vec3f(mat2x2f(1.6, 1.2, -1.2, 1.6) * q.xy + vec2f(1.7, 9.2), q.z * 1.6 + 3.1);
        amplitude *= 0.5;
    }
    return sum / 0.9375;
}

// The land at `p`, 0 the lowest to 1 the highest, at `t`: it changes where
// it lies, rising, sinking, joining and parting, and goes nowhere.
fn land(p: vec2f, t: f32) -> f32 {
    let warp = vec2f(
        topo_fbm(vec3f(p, t)),
        topo_fbm(vec3f(p + vec2f(5.2, 1.3), t + 3.7)),
    );
    let f = topo_fbm(vec3f(p + TOPO_WARP * warp, t * 0.7 + 11.0));
    // Eased toward the bottom and the top, never cut off at them: land cut
    // flat would be all one contour, filled in.
    return 0.5 + 0.5 * tanh((f - 0.5) * 2.0 * TOPO_RELIEF);
}

// How tall the hill a gust of `strength` raises stands `age` seconds after
// it landed, and how wide it is, as the land is measured: up at once, then
// widening as it sinks back into the land, gone with its gust.
fn hill(strength: f32, age: f32) -> vec2f {
    let over = max(strength - TOPO_HILL_LEAST, 0.0) / (1.0 - TOPO_HILL_LEAST);
    let grown = 1.0 - exp(-age / TOPO_HILL_GROW);
    let left = max(1.0 - age / GUST_SECONDS, 0.0);
    let tall = TOPO_HILL_RISE * (0.4 + 0.6 * over) * sign(over) * grown * left * sqrt(left);
    let wide = TOPO_HILL_REACH * (0.5 + 0.7 * strength) * (0.6 + 0.8 * age / GUST_SECONDS);
    return vec2f(tall, wide);
}

fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let half = 0.5 * vec2f(size.x / size.y * TOPO_SPAN * 0.7, TOPO_SPAN);
    let view = (uv - 0.5) * 2.0 * half;
    let air = uniforms.air.y;
    let loud = uniforms.air.z;
    let whole = uniforms.energy.w;
    let drift = uniforms.motion.x;
    let accent = uniforms.accent.rgb;
    let ground = uniforms.ground.rgb;

    // The land changes where it lies, the faster the louder: however long
    // it is loud, the view fills with new land.
    var height = land(view, drift * TOPO_DRIFT);

    // Every sudden rise in the sound raises a hill somewhere of its own:
    // rings born at its top that spread out and sink back into the land.
    let rough = vec2f(
        topo_noise(vec3f(view * 1.8 + vec2f(3.1, 7.7), 0.0)),
        topo_noise(vec3f(view * 1.8 + vec2f(13.3, 1.9), 0.0)),
    ) - 0.5;
    var raised = 0.0;
    for (var i = 0; i < GUSTS; i = i + 1) {
        let gust = uniforms.gusts[i];
        if (gust.y > 0.0) {
            let at = (vec2f(hash(vec2f(gust.z, 0.5)), hash(vec2f(0.5, gust.z))) - 0.5) * 2.0 * half * TOPO_HILL_ACROSS;
            let shape = hill(gust.y, gust.w);
            let d = length(view - at + rough * shape.y * TOPO_HILL_ROUGH) / max(shape.y, 1e-3);
            raised += shape.x * exp(-d * d);
        }
    }
    height += raised;

    // The contours: more of them the louder it has been lately, and all
    // pushed downhill as it is loud this moment, so that the map breathes
    // with the beat.
    let lines = TOPO_LINES_QUIET + TOPO_LINES_LOUD * air;
    let level = height * lines + loud * TOPO_SURGE;
    let apart = abs(fract(level + 0.5) - 0.5) / max(fwidth(level), 1e-4);
    let k = i32(round(level));
    let index = k % TOPO_INDEX == 0;
    let at = (f32(k) - loud * TOPO_SURGE) / lines;

    // The light, three ways: up the land as loud as it has been lately and
    // higher with each beat over that; along each height, its own pitch
    // (the bass in the valleys, the treble on the tops) as it stands out of
    // what the song has been lately; and on every tall new hill while it
    // stands. Quiet, the rings round the highest tops are lit too.
    let flood = TOPO_FLOOD_LOW + TOPO_FLOOD_AIR * air + TOPO_FLOOD_BEAT * max(whole - air, 0.0);
    let flooded = 1.0 - smoothstep(flood - 0.04, flood + 0.04, at);
    let stands = spectrum(clamp(at, 0.0, 1.0)) - air;
    let pitch = smoothstep(TOPO_PITCH_FROM, TOPO_PITCH_FROM + 0.3, stands) * TOPO_PITCH_LIGHT;
    let risen = smoothstep(0.06, 0.18, raised);
    let summit = smoothstep(TOPO_SUMMIT, TOPO_SUMMIT + 0.08, at) * (1.0 - air) * TOPO_SUMMIT_LIGHT;
    let lit = max(max(flooded, pitch), max(risen, summit)) * select(0.55, 1.0, index);
    let under = 1.0 - smoothstep(flood - 0.1, flood + 0.1, height);

    let dim = mix(accent, vec3f(0.30, 0.26, 0.85), 0.6);
    let faint = mix(ground, dim, select(0.42, 0.62, index));
    let bright = mix(accent, vec3f(1.0), 0.2 * loud + 0.25 * risen);
    let thick = select(0.8, 1.4, index) * nsh.scale;
    let core = 1.0 - smoothstep(thick * 0.5, thick * 0.5 + 1.0, apart);

    var color = ground + accent * 0.03 * max(under, risen) * (0.3 + loud);
    color = mix(color, mix(faint, bright, lit), core);
    color += accent * exp(-apart / (2.5 * nsh.scale)) * lit * (0.08 + 0.25 * max(loud, risen));
    return finish(color, uv);
}
