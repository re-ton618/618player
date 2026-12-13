struct Uniforms {
    bands: array<vec4f, 16>,
    peaks: array<vec4f, 16>,
    wave: array<vec4f, 32>,
    // The bass, the mids, the treble and the whole.
    energy: vec4f,
    // The drift; how far toward the next row of the past (0 to 1); the
    // rows kept so far, modulo 8.
    motion: vec4f,
    accent: vec4f,
    ground: vec4f,
    history: array<vec4f, 171>,
    // The sound's sudden rises lately: which way each blows (radians up
    // from the right), how strong it is (0: no gust), a number of its own,
    // and how long ago it landed, in seconds.
    gusts: array<vec4f, 12>,
    // A steady clock, in seconds; how loud it has been lately, and how
    // loud it is this moment.
    air: vec4f,
}

fn band(index: i32) -> f32 {
    let i = clamp(index, 0, i32(BANDS) - 1);
    return uniforms.bands[i / 4][i % 4];
}

fn peak(index: i32) -> f32 {
    let i = clamp(index, 0, i32(BANDS) - 1);
    return uniforms.peaks[i / 4][i % 4];
}

fn wave_at(index: i32) -> f32 {
    let i = clamp(index, 0, WAVE - 1);
    return uniforms.wave[i / 4][i % 4];
}

// A band's color: the accent, drawn toward a slowly turning rainbow along
// the bands, brighter the louder.
fn tint(along: f32, value: f32) -> vec3f {
    let wave = 0.5 + 0.5 * cos(TAU * (vec3f(along * 0.85) + vec3f(0.0, 0.33, 0.67) + nsh.time * 0.04));
    return mix(uniforms.accent.rgb, wave, 0.45) * (0.65 + 0.6 * value);
}

// The color at `uv`, dithered by about a step of eight bits either way so
// that faint glows on the ground fade without bands.
fn finish(color: vec3f, uv: vec2f) -> vec4f {
    let q = floor(uv * nsh.size * nsh.scale);
    let dither = (hash(q) + hash(q + vec2f(17.0, 31.0)) - 1.0) / 255.0;
    return vec4f(clamp(color + vec3f(dither), vec3f(0.0), vec3f(1.0)), 1.0);
}

// The spectrum along `x`, 0 the lowest band to 1 the highest, smoothly
// between them.
fn spectrum(x: f32) -> f32 {
    let at = clamp(x, 0.0, 1.0) * (BANDS - 1.0);
    let below = floor(at);
    return mix(band(i32(below)), band(i32(below) + 1), at - below);
}

// Column `column` of the row of the past kept `row` rows ago.
fn kept(row: i32, column: i32) -> f32 {
    let i = clamp(row, 0, ROWS - 1) * COLUMNS + clamp(column, 0, COLUMNS - 1);
    let word = i / 3;
    let three = uniforms.history[word / 4][word % 4];
    let high = floor(three / 65536.0);
    let middle = floor((three - high * 65536.0) / 256.0);
    let low = three - high * 65536.0 - middle * 256.0;
    let slot = i % 3;
    return select(select(low, middle, slot == 1), high, slot == 0) / 255.0;
}

// Column `column` of the past now: the louder of its two bands.
fn live(column: i32) -> f32 {
    let c = clamp(column, 0, COLUMNS - 1);
    return max(band(2 * c), band(2 * c + 1));
}

// Column `column` `age` rows ago, smoothly between the rows; nothing past
// the oldest kept.
fn past(age: f32, column: i32) -> f32 {
    let scroll = uniforms.motion.y;
    if (age <= scroll) {
        return mix(live(column), kept(0, column), age / max(scroll, 1e-3));
    }
    let a = age - scroll;
    let row = i32(floor(a));
    let gone = clamp(a - f32(ROWS - 1), 0.0, 1.0);
    return mix(kept(row, column), kept(row + 1, column), fract(a)) * (1.0 - gone);
}

// The past `age` rows ago along `x`, 0 the lowest column to 1 the highest,
// smoothly between them.
fn past_along(age: f32, x: f32) -> f32 {
    let at = clamp(x, 0.0, 1.0) * f32(COLUMNS - 1);
    let below = floor(at);
    return mix(past(age, i32(below)), past(age, i32(below) + 1), at - below);
}

// A turn by `angle`.
fn turn(angle: f32) -> mat2x2f {
    let c = cos(angle);
    let s = sin(angle);
    return mat2x2f(c, s, -s, c);
}

// How far `p` is from the segment from `a` to `b`.
fn segment(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let ab = b - a;
    let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
    return length(p - a - ab * t);
}

// A number from 0 to 1 for `p`, out of its bits: the same on every GPU and
// each time it is asked. (`fract(sin(…))` is as the driver rounds it: on an
// RTX 4090 two cells of the noise disagreed about the corner they share,
// which drew a seam down the cloud.)
fn hash(p: vec2f) -> f32 {
    let bits = bitcast<vec2u>(p);
    var n = (bits.x * 0x9e3779b1u) ^ (bits.y * 0x85ebca6bu);
    n = (n ^ (n >> 16u)) * 0x7feb352du;
    n = (n ^ (n >> 15u)) * 0x846ca68bu;
    n = n ^ (n >> 16u);
    return f32(n >> 8u) / 16777216.0;
}
