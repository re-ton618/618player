//! The newer styles' GPU programs, and the constants they share with their
//! pictures on the CPU (`super::sketch`). Each is a `shade` after the
//! common part (`super::COMMON`): the uniforms, a band's color, the
//! spectrum's past and a few helpers.

/// Bars: the floor, of the height from the top; the tallest bar, of the
/// height; the gap either side of a bar, of its slot; an LED cell, in
/// points.
pub(super) const BAR_FLOOR: f32 = 0.8;
pub(super) const BAR_TALL: f32 = 0.66;
pub(super) const BAR_GAP: f32 = 0.12;
pub(super) const BAR_CELL: f32 = 6.0;
/// Mesh: the nearest line's depth and how much deeper each row of the
/// past lies; the camera's height; the tallest spike; the columns apart;
/// the horizon, of the height from the top; the focal length, of the
/// height; how fast the lines fade into the distance, a row.
pub(super) const MESH_NEAR: f32 = 1.0;
pub(super) const MESH_STEP: f32 = 0.28;
pub(super) const MESH_CAMERA: f32 = 0.9;
pub(super) const MESH_HEIGHT: f32 = 1.1;
pub(super) const MESH_SPACING: f32 = 0.045;
pub(super) const MESH_HORIZON: f32 = 0.34;
pub(super) const MESH_FOCAL: f32 = 1.1;
pub(super) const MESH_FOG: f32 = 0.03;
/// Mesh: the lines drawn, every other row of the past, then flat ones out
/// to the horizon.
pub(super) const MESH_LINES: i32 = 46;
/// Studio: the inset around the spectrogram, in points.
pub(super) const STUDIO_INSET: f32 = 10.0;
/// Dots: the cells across the shorter side; how loud a band is before its
/// dots grow (below it, the noise floor, nothing); how much of the past a
/// beat's ripple takes to reach the edge.
pub(super) const DOT_CELLS: f32 = 24.0;
pub(super) const DOT_FLOOR: f32 = 0.25;
pub(super) const DOT_RIPPLE: f32 = 0.6;
/// Kaleidoscope: its mirrored wedges; how far out the CPU's reaches, of
/// the shorter side; how many times the plane folds into itself.
pub(super) const KALEIDOSCOPE_WEDGES: f32 = 8.0;
pub(super) const KALEIDOSCOPE_REACH: f32 = 0.75;
pub(super) const KALEIDOSCOPE_FOLDS: i32 = 6;
/// Meadow: how wide and how long a strand is, in pixels of its glyphs, and
/// how much of it, from its root, lies under the next one's tip, where the
/// ground shows; how far its picture sways with it, of the photo's height;
/// how far behind the root its tip turns in still air, in seconds; how
/// much the strands stir in still air, how much more when it has been
/// loud, how much more their ruffle at full mids, and how far tufts of
/// them flutter when it is loud this moment, in radians; how far, in
/// radians, a gust of full strength turns the strands square to it, and
/// in how many seconds they settle; where the sun is, in radians up from
/// the right; the light the photo's median is brought to, in linear
/// light, when the sound is loud (taken in full light, it would draw
/// every cell a heavy stroke on a bright glow, and no strand would read),
/// and how much its tones are spread about it.
pub(super) const MEADOW_STRAND_WIDTH: f32 = 7.0;
pub(super) const MEADOW_STRAND_LENGTH: f32 = 70.0;
pub(super) const MEADOW_BARE: f32 = 0.1;
pub(super) const MEADOW_LENGTH: f32 = 0.05;
pub(super) const MEADOW_LAG: f32 = 0.36;
pub(super) const MEADOW_CALM: f32 = 0.16;
pub(super) const MEADOW_AIR: f32 = 0.8;
pub(super) const MEADOW_MIDS: f32 = 0.4;
pub(super) const MEADOW_FLUTTER: f32 = 0.3;
pub(super) const MEADOW_BEAT: f32 = 1.6;
pub(super) const MEADOW_SETTLE: f32 = 0.3;
pub(super) const MEADOW_SUN: f32 = 2.27;
pub(super) const MEADOW_EXPOSURE: f32 = 0.105;
pub(super) const MEADOW_CONTRAST: f32 = 1.15;
/// What the programs read of the above.
pub(super) const FLOATS: &[(&str, f32)] = &[
    ("BAR_FLOOR", BAR_FLOOR),
    ("BAR_TALL", BAR_TALL),
    ("BAR_GAP", BAR_GAP),
    ("BAR_CELL", BAR_CELL),
    ("MESH_NEAR", MESH_NEAR),
    ("MESH_STEP", MESH_STEP),
    ("MESH_CAMERA", MESH_CAMERA),
    ("MESH_HEIGHT", MESH_HEIGHT),
    ("MESH_SPACING", MESH_SPACING),
    ("MESH_HORIZON", MESH_HORIZON),
    ("MESH_FOCAL", MESH_FOCAL),
    ("MESH_FOG", MESH_FOG),
    ("STUDIO_INSET", STUDIO_INSET),
    ("DOT_CELLS", DOT_CELLS),
    ("DOT_FLOOR", DOT_FLOOR),
    ("DOT_RIPPLE", DOT_RIPPLE),
    ("KALEIDOSCOPE_WEDGES", KALEIDOSCOPE_WEDGES),
    ("KALEIDOSCOPE_REACH", KALEIDOSCOPE_REACH),
    ("MEADOW_STRAND_WIDTH", MEADOW_STRAND_WIDTH),
    ("MEADOW_STRAND_LENGTH", MEADOW_STRAND_LENGTH),
    ("MEADOW_BARE", MEADOW_BARE),
    ("MEADOW_LENGTH", MEADOW_LENGTH),
    ("MEADOW_LAG", MEADOW_LAG),
    ("MEADOW_CALM", MEADOW_CALM),
    ("MEADOW_AIR", MEADOW_AIR),
    ("MEADOW_MIDS", MEADOW_MIDS),
    ("MEADOW_FLUTTER", MEADOW_FLUTTER),
    ("MEADOW_BEAT", MEADOW_BEAT),
    ("MEADOW_SETTLE", MEADOW_SETTLE),
    ("MEADOW_SUN", MEADOW_SUN),
    ("MEADOW_EXPOSURE", MEADOW_EXPOSURE),
    ("MEADOW_CONTRAST", MEADOW_CONTRAST),
];
pub(super) const INTEGERS: &[(&str, i32)] = &[
    ("MESH_LINES", MESH_LINES),
    ("KALEIDOSCOPE_FOLDS", KALEIDOSCOPE_FOLDS),
];

/// Bars on the GPU.
pub(super) const BARS: &str = r#"
fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let p = uv * size;
    let bass = uniforms.energy.x;
    let whole = uniforms.energy.w;
    let accent = uniforms.accent.rgb;
    var color = uniforms.ground.rgb;

    let base = size.y * BAR_FLOOR;
    let tall = size.y * BAR_TALL;
    let margin = size.x * 0.05;
    let slot = max((size.x - 2.0 * margin) / f32(COLUMNS), 1.0);
    let x = (p.x - margin) / slot;
    let column = i32(floor(x));
    let across = fract(x);
    let pixel = 1.0 / slot;
    let within = select(0.0, 1.0, x >= 0.0 && column < COLUMNS);
    let inside = within * smoothstep(BAR_GAP - pixel, BAR_GAP, across)
        * (1.0 - smoothstep(1.0 - BAR_GAP, 1.0 - BAR_GAP + pixel, across));
    let value = live(column);
    let held = max(peak(2 * column), peak(2 * column + 1));
    let along = (f32(column) + 0.5) / f32(COLUMNS);
    let hue = tint(along, value);

    // The waveform behind, as the old players drew it.
    let at = uv.x * f32(WAVE - 1);
    let below = i32(floor(at));
    let sound = mix(wave_at(below), wave_at(below + 1), fract(at));
    let traced = base - tall * (0.55 + 0.3 * sound);
    color += accent * exp(-abs(p.y - traced) / 2.5) * (0.1 + 0.3 * whole);

    // The floor, glowing with the bass.
    color += accent * exp(-abs(p.y - base) / 3.0) * (0.15 + 0.4 * bass);

    let up = base - p.y;
    let height = value * tall;
    if (up > 0.0) {
        // Lit cells, hotter toward the top; above them, the unlit, faint.
        let level = up / tall;
        let hot = mix(hue, vec3f(1.0, 0.92, 0.75), level * level * 0.55);
        let lit = 1.0 - smoothstep(height - 0.5, height + 0.5, up);
        let in_cell = up - floor(up / BAR_CELL) * BAR_CELL;
        let led = 1.0 - smoothstep(BAR_CELL - 2.5, BAR_CELL - 1.5, in_cell);
        color = mix(color, hot * (0.55 + 0.6 * level), inside * led * lit);
        color = mix(color, accent, inside * led * (1.0 - lit) * 0.07 * step(up, tall));
        color += hue * inside * (1.0 - lit) * exp(-max(up - height, 0.0) / 10.0) * 0.2 * value;
        // The cap: it holds a moment, then falls.
        if (held > 0.0) {
            let cap = held * tall + 3.0;
            let mark = 1.0 - smoothstep(1.0, 2.0, abs(up - cap));
            color = mix(color, mix(hot, vec3f(1.0), 0.6), inside * mark);
        }
    } else {
        // The reflection on the floor.
        let down = -up;
        let lit = 1.0 - smoothstep(height * 0.45 - 0.5, height * 0.45 + 0.5, down);
        let fade = exp(-down / (tall * 0.12));
        color = mix(color, hue, inside * lit * fade * 0.35);
    }
    return finish(color, uv);
}
"#;

/// Mesh on the GPU: line by line from the nearest, each a row of the past
/// across the columns (the bass in the middle, mirrored), hidden where a
/// nearer line rises over it; the first line above a point closes the
/// face it lies on.
pub(super) const MESH: &str = r#"
// A point of the mesh: column `column` on row `row` of the past (-1: now);
// nothing past the columns and rows kept.
fn mesh_cell(row: i32, column: i32) -> f32 {
    if (column >= COLUMNS || row >= ROWS) {
        return 0.0;
    }
    if (row < 0) {
        return live(column);
    }
    return kept(row, column);
}

// The mesh's height, 0 to 1, `across` from its middle on row `row`.
fn mesh_value(across: f32, row: i32) -> f32 {
    let at = abs(across) / MESH_SPACING;
    let below = floor(at);
    let column = i32(below);
    return mix(mesh_cell(row, column), mesh_cell(row, column + 1), at - below);
}

// Where on the screen, down, the mesh is at `x` (points) on row `row`,
// `z` deep.
fn mesh_y(x: f32, z: f32, row: i32, size: vec2f) -> f32 {
    let focal = size.y * MESH_FOCAL;
    let across = (x - size.x * 0.5) * z / focal;
    let value = mesh_value(across, row);
    return size.y * MESH_HORIZON + (MESH_CAMERA - value * MESH_HEIGHT) * focal / z;
}

// A point's color on the mesh, `across` from the middle, `value` high.
fn mesh_hue(across: f32, value: f32) -> vec3f {
    return tint(clamp(abs(across) / (MESH_SPACING * f32(COLUMNS)), 0.0, 1.0), value);
}

fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let p = uv * size;
    let focal = size.y * MESH_FOCAL;
    let horizon = size.y * MESH_HORIZON;
    let bass = uniforms.energy.x;
    let accent = uniforms.accent.rgb;
    let ground = uniforms.ground.rgb;
    let scroll = uniforms.motion.y;
    let parity = i32(uniforms.motion.z) % 2;

    // The sky: a glow on the horizon that beats with the bass.
    var color = ground + accent * exp(-abs(p.y - horizon) / (size.y * 0.06)) * (0.08 + 0.3 * bass);
    // The lines over it: the most covering one's color and how much, and
    // their glow.
    var ink = vec3f(0.0);
    var cover = 0.0;
    var glow = vec3f(0.0);

    // The highest of the nearer lines here, on the screen, and the nearest
    // line's place, depth and height.
    var top = 1e9;
    var near_y = 1e9;
    var near_z = MESH_NEAR;
    var near_v = 0.0;
    for (var line = -1; line < MESH_LINES; line = line + 1) {
        var row = -1;
        var age = 0.0;
        if (line >= 0) {
            row = 2 * line + parity;
            age = f32(row) + scroll;
        }
        let z = MESH_NEAR + age * MESH_STEP;
        let across = (p.x - size.x * 0.5) * z / focal;
        let value = mesh_value(across, row);
        let y = horizon + (MESH_CAMERA - value * MESH_HEIGHT) * focal / z;
        let fog = exp(-age * MESH_FOG);

        // The line, where no nearer one hides it.
        if (abs(p.y - y) < 8.0 && y < top + 1.0) {
            let slope = mesh_y(p.x + 1.0, z, row, size) - y;
            let away = abs(p.y - y) / sqrt(1.0 + slope * slope);
            let width = 0.6 + 1.4 * value;
            let shown = (1.0 - smoothstep(top, top + 1.0, y)) * fog;
            let core = (1.0 - smoothstep(width * 0.5, width * 0.5 + 1.0, away)) * shown;
            let hue = mesh_hue(across, value);
            if (core > cover) {
                cover = core;
                ink = mix(hue * (0.5 + 0.9 * value), vec3f(1.0), 0.25 * value);
            }
            glow += hue * exp(-away / 3.0) * 0.3 * value * shown;
        }

        // Below it, over the nearer lines: the face between, and the
        // columns across it.
        if (p.y >= y) {
            var depth = z;
            var height = value;
            if (line < 0) {
                // Before the nearest line: its skirt, then the flat floor.
                let floor_depth = MESH_CAMERA * focal / max(p.y - horizon, 1e-3);
                depth = min(floor_depth, z);
                height = select(0.0, value * 0.5, floor_depth >= z);
            } else {
                let t = clamp((near_y - p.y) / max(near_y - y, 1e-3), 0.0, 1.0);
                depth = mix(near_z, z, t);
                height = mix(near_v, value, t);
            }
            let wide = (p.x - size.x * 0.5) * depth / focal;
            let apart = MESH_SPACING * focal / depth;
            let off = abs(fract(wide / MESH_SPACING + 0.5) - 0.5) * apart;
            let fade = exp(-max(depth - MESH_NEAR, 0.0) / MESH_STEP * MESH_FOG);
            let hue = mesh_hue(wide, height);
            color = ground + hue * (0.03 + 0.22 * height) * fade;
            let column = (1.0 - smoothstep(0.4, 1.4, off)) * smoothstep(2.0, 6.0, apart) * fade * 0.75;
            if (column > cover) {
                cover = column;
                ink = hue * (0.4 + 0.8 * height);
            }
            break;
        }
        top = min(top, y);
        near_y = y;
        near_z = z;
        near_v = value;
    }
    return finish(mix(color, ink, cover) + glow, uv);
}
"#;

/// Studio on the GPU: the spectrogram filling the view, the newest at its
/// right and the bass at its bottom, under a grid whose time lines move
/// with it.
pub(super) const STUDIO: &str = r#"
// A spectrogram's color, 0 to 1: from the ground through the accent to
// a white heat.
fn heat(value: f32) -> vec3f {
    let v = clamp(value, 0.0, 1.0) * 4.0;
    let accent = uniforms.accent.rgb;
    let c0 = uniforms.ground.rgb;
    let c1 = accent * 0.55;
    let c2 = mix(accent, vec3f(0.95, 0.2, 0.55), 0.55);
    let c3 = vec3f(1.0, 0.68, 0.2);
    let c4 = vec3f(1.0, 1.0, 0.92);
    if (v < 1.0) {
        return mix(c0, c1, v);
    }
    if (v < 2.0) {
        return mix(c1, c2, v - 1.0);
    }
    if (v < 3.0) {
        return mix(c2, c3, v - 2.0);
    }
    return mix(c3, c4, v - 3.0);
}

// Whether `p` is in the box from `low` to `high`, its edges smoothed.
fn inside_box(p: vec2f, low: vec2f, high: vec2f) -> f32 {
    let a = smoothstep(low - 0.5, low + 0.5, p);
    let b = 1.0 - smoothstep(high - 0.5, high + 0.5, p);
    return a.x * a.y * b.x * b.y;
}

// How near `p` is to the edge of the box from `low` to `high`, 1 on it.
fn box_edge(p: vec2f, low: vec2f, high: vec2f) -> f32 {
    let off = max(low - p, p - high);
    let away = abs(max(off.x, off.y));
    return 1.0 - smoothstep(0.5, 1.5, away);
}

fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let p = uv * size;
    let accent = uniforms.accent.rgb;
    let scroll = uniforms.motion.y;
    let rows = i32(uniforms.motion.z);
    var color = uniforms.ground.rgb;

    let low = vec2f(STUDIO_INSET);
    let high = size - vec2f(STUDIO_INSET);
    let room = max(high - low, vec2f(1.0));

    // The spectrogram: across, the rows of the past; up, the columns.
    let at = (p - low) / room;
    let age = (1.0 - at.x) * f32(ROWS - 1);
    let value = past_along(age, 1.0 - at.y);
    color = mix(color, heat(pow(value, 0.85)), inside_box(p, low, high));

    // Its grid: an octave or so apart up, eight rows apart across, moving
    // with the past.
    let line = accent * 0.18 * inside_box(p, low, high);
    let up = fract(at.y * 8.0);
    let level = 1.0 - smoothstep(0.0, 1.0, min(up, 1.0 - up) * room.y / 8.0);
    color += line * level;
    let tick = (age - scroll - f32(rows % 8)) / 8.0;
    let near_tick = abs(tick - round(tick)) * 8.0 * room.x / f32(ROWS - 1);
    color += line * (1.0 - smoothstep(0.0, 1.0, near_tick));
    color = mix(color, accent * 0.5, box_edge(p, low, high));
    return finish(color, uv);
}
"#;

/// Dots on the GPU: square rings of dots from the middle, each ring a
/// part of the spectrum (the bass in the middle, the treble at the edge),
/// its dots as big as it is loud above the noise floor; the bass as it
/// was ripples out through them as light, so that a beat spreads.
pub(super) const DOTS: &str = r#"
fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let p = uv * size;
    let short = min(size.x, size.y);
    let bass = uniforms.energy.x;
    let accent = uniforms.accent.rgb;
    let middle = size * 0.5;
    var color = uniforms.ground.rgb;
    color += accent * exp(-length(p - middle) / (short * 0.4)) * 0.12 * bass;

    // The cell, counted from the middle one, and its ring.
    let cell = max(short / DOT_CELLS, 10.0);
    let id = floor((p - middle) / cell + 0.5);
    let local = p - (middle + id * cell);
    let rings = max(floor(max(size.x, size.y) * 0.5 / cell), 1.0);
    let along = clamp(max(abs(id.x), abs(id.y)) / rings, 0.0, 1.0);

    let value = smoothstep(DOT_FLOOR, 1.0, spectrum(along));
    let age = along * f32(ROWS - 1) * DOT_RIPPLE;
    let beat = smoothstep(DOT_FLOOR, 1.0, max(past(age, 0), past(age, 1)));
    let radius = cell * (0.08 + 0.34 * value);
    let away = length(local);
    let hue = tint(along, value);

    let disc = 1.0 - smoothstep(radius - 0.75, radius + 0.75, away);
    let unlit = 1.0 - smoothstep(cell * 0.07 - 0.5, cell * 0.07 + 0.5, away);
    let lit = hue * (0.45 + 0.6 * value) + accent * 0.5 * beat;
    color = mix(color, accent * 0.2 * (1.0 + 2.0 * beat), unlit);
    color = mix(color, mix(lit, vec3f(1.0), 0.25 * value * value), disc);
    color += hue * exp(-max(away - radius, 0.0) / (cell * 0.18)) * (0.25 * value + 0.2 * beat) * (1.0 - disc);
    return finish(color, uv);
}
"#;

/// Kaleidoscope on the GPU: the plane folded into mirrored wedges that
/// turn with the drift, then folded into itself again and again, each
/// fold turned a little and smaller: straight mirror lines meeting in
/// stars and triangles, each fold's lit by a part of the spectrum, the
/// facets between them glowing with the past and squares where the lines
/// cross sparking with the treble.
pub(super) const KALEIDOSCOPE: &str = r#"
fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let short = min(size.x, size.y);
    let pixel = 1.0 / short;
    let p = (uv - 0.5) * size / short;
    let bass = uniforms.energy.x;
    let mids = uniforms.energy.y;
    let treble = uniforms.energy.z;
    let whole = uniforms.energy.w;
    let drift = uniforms.motion.x;
    let accent = uniforms.accent.rgb;
    let ground = uniforms.ground.rgb;

    // Into a wedge, mirrored.
    let r = length(p);
    let wedge = TAU / KALEIDOSCOPE_WEDGES;
    let turned = atan2(p.y, p.x) + drift * 0.05;
    let a = abs(turned - wedge * floor(turned / wedge + 0.5));
    var z = vec2f(cos(a), sin(a)) * r * (2.4 - 0.5 * bass);
    var scale = 2.4 - 0.5 * bass;

    var color = ground;
    var glow = vec3f(0.0);
    for (var i = 0; i < KALEIDOSCOPE_FOLDS; i = i + 1) {
        let fold = f32(i);
        let along = fold / f32(KALEIDOSCOPE_FOLDS);
        let shift = vec2f(0.55 + 0.12 * sin(drift * 0.21 + fold), 0.35 + 0.1 * cos(drift * 0.17 + fold * 1.3));
        let spin = select(-1.0, 1.0, i % 2 == 0);
        z = turn(0.55 + 0.25 * mids + spin * drift * 0.03) * (abs(z) - shift);
        z = z * 1.4;
        scale = scale * 1.4;

        // This fold's mirror lines, in points from them.
        let value = spectrum(along + 0.08);
        let away = min(abs(z.x), abs(z.y)) / scale / pixel;
        let width = 0.6 + 1.6 * value;
        let line = 1.0 - smoothstep(width * 0.5, width * 0.5 + 1.0, away);
        let hue = tint(along + 0.15 * sin(drift * 0.1), value);
        color = mix(color, hue * (0.45 + 0.9 * value), line * (0.3 + 0.7 * value));
        glow += hue * exp(-away / (3.0 + 8.0 * value)) * 0.1 * value;

        // Where they cross: a square, sparking with the treble.
        let corner = max(abs(z.x), abs(z.y)) / scale / pixel;
        let spark = 1.0 - smoothstep(1.5 + 3.0 * treble, 2.5 + 3.0 * treble, corner);
        color = mix(color, mix(hue, vec3f(1.0), 0.6), spark * (0.2 + 0.8 * treble));
    }

    // The facets: square cells of the last fold, each lit by the past.
    let facet = floor(z * 0.5);
    let seed = hash(facet - 64.0 * floor(facet / 64.0));
    let lit = past_along(seed * 20.0, seed) * step(0.35, seed);
    color += tint(seed, lit) * lit * lit * 0.35 * (0.4 + 0.6 * whole);

    // A heart that beats with the bass; the edges fall away.
    let diamond = abs(p.x) + abs(p.y);
    color += accent * exp(-diamond * (8.0 - 4.0 * bass)) * (0.1 + 0.5 * bass);
    color += glow;
    let edge = max(abs(p.x) * short / max(size.x, 1.0), abs(p.y) * short / max(size.y, 1.0)) * 2.0;
    color = mix(ground, color, 1.0 - 0.5 * smoothstep(0.75, 1.0, edge));
    return finish(color, uv);
}
"#;

/// Meadow on the GPU: its photo ([`super::field`]) in ASCII, as
/// living-ascii draws its own: a field of strands, each cell of text
/// ([`super::glyphs`]) a stroke of the strand on top of it. The strands lie
/// in rows along the way the photo's run, end to end; a cell works out
/// which it is on and how far up it, so that the cells of one strand turn
/// as one blade, more toward its tip, each strand its own way. It runs at
/// rest as the photo's strands run at its middle, and carries the photo
/// where it stood at rest, so that the photo sways with it.
///
/// In still air the strands stir where they stand, like a school of fish:
/// whole regions turn together one way and then another, smaller ones
/// ruffle within them, the whole leans a little and each strand adds a
/// motion of its own, none of it crossing the field.
///
/// The sound blows on them in gusts ([`Picture::gusts`]): every sudden
/// rise of it, a drum or a clap or a horn coming in, is a gust the frame
/// it is heard, from the right or now and then from the bottom left. A
/// gust comes from nowhere in the view and crosses nothing: it falls on
/// ragged stretches of the whole field at once, the more of it the
/// stronger but never all of it, and in its lee only half as hard; it
/// turns their strands toward the way it blows (flat, from the right; up
/// and over, from below), those square to it the most; they swing back
/// and settle, each at its own pace. A faint sheen and glints go over
/// them as they turn, and a little of the accent. How loud it has been
/// lately stirs the whole more, the mids ruffle it, and tufts flutter
/// while it is loud.
///
/// [`Picture::gusts`]: crate::app::visualizer::Picture::gusts
///
/// The cell draws the stroke of its strand's heading (or, where no strand
/// shows, a dot of the density ramp), its color solved so that the cell
/// averages to the field's.
pub(super) const MEADOW: &str = r#"
fn meadow_noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash(i);
    let b = hash(i + vec2f(1.0, 0.0));
    let c = hash(i + vec2f(0.0, 1.0));
    let d = hash(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Noise of `octaves` octaves, 0 to 1.
fn meadow_fbm(p: vec2f, octaves: i32) -> f32 {
    var sum = 0.0;
    var total = 0.0;
    var amplitude = 0.5;
    var q = p;
    for (var i = 0; i < octaves; i = i + 1) {
        sum += amplitude * meadow_noise(q);
        total += amplitude;
        q = mat2x2f(1.6, 1.2, -1.2, 1.6) * q + vec2f(1.7, 9.2);
        amplitude *= 0.5;
    }
    return sum / total;
}

// Noise of `octaves` octaves about 0 that changes where it stands as `z`
// goes on: one field fades into the next each 1 of it, as strong between
// them as at either.
fn meadow_churn(p: vec2f, z: f32, octaves: i32) -> f32 {
    let k = floor(z);
    let u = smoothstep(0.0, 1.0, z - k);
    let one = meadow_fbm(p + 37.0 * vec2f(hash(vec2f(k, 0.5)), hash(vec2f(0.5, k))), octaves) - 0.5;
    let next = meadow_fbm(p + 37.0 * vec2f(hash(vec2f(k + 1.0, 0.5)), hash(vec2f(0.5, k + 1.0))), octaves) - 0.5;
    return mix(one, next, u) / sqrt((1.0 - u) * (1.0 - u) + u * u);
}

fn meadow_luma(c: vec3f) -> f32 {
    return dot(c, vec3f(0.2126, 0.7152, 0.0722));
}

// `p` (0 to 1 across the photo and down it) mirrored back onto it past its
// edges, kept off the edges so that the photo and its map do not bleed.
fn meadow_mirrored(p: vec2f) -> vec2f {
    let folded = 1.0 - abs(1.0 - fract(p * 0.5) * 2.0);
    return clamp(folded, vec2f(0.004), vec2f(0.996));
}

// The photo at `p`, straight sRGB.
fn meadow_photo(p: vec2f) -> vec3f {
    let at = meadow_mirrored(p);
    return sample_content(vec2f(at.x * PHOTO_SHARE, at.y)).rgb;
}

// Its map at `p`: which way its strands run, as a doubled angle (red and
// green, 0 to 1 for -1 to 1), and its hills of light (blue).
fn meadow_map(p: vec2f) -> vec3f {
    let at = meadow_mirrored(p);
    return sample_content(vec2f(PHOTO_SHARE + at.x * (1.0 - PHOTO_SHARE), at.y)).rgb;
}

fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let mids = uniforms.energy.y;
    let treble = uniforms.energy.z;
    let whole = uniforms.energy.w;
    // A steady clock: nothing here runs faster the louder.
    let t = uniforms.air.x;
    let air = uniforms.air.y;
    let loud = uniforms.air.z;

    // The cell this point is in, its pixel in the glyph (a pixel of the
    // screen, or a point where a point is several), and the cell's middle.
    let unit = max(round(nsh.scale), 1.0);
    let glyph = vec2f(f32(GLYPH_WIDTH), f32(GLYPH_HEIGHT));
    let pixel = floor(uv * size * nsh.scale / unit);
    let cell = floor(pixel / glyph);
    let inner = pixel - cell * glyph;
    let cell_size = glyph * unit / nsh.scale / size;
    let middle = (cell + 0.5) * cell_size;

    // The photo covers the view: the cell's middle on it, down, and the
    // same in its heights, up.
    let aspect = size.x / size.y;
    let shown = vec2f(min(1.0, aspect / PHOTO_ASPECT), min(1.0, PHOTO_ASPECT / aspect));
    let on_photo = 0.5 + (middle - 0.5) * shown;
    let q = vec2f(on_photo.x * PHOTO_ASPECT, 1.0 - on_photo.y);
    let wind = vec2f(cos(PHOTO_WIND), sin(PHOTO_WIND));

    // The strand on top here. Strands lie in rows along the way most of
    // the photo's run, wavering a little, end to end in each: which row,
    // which strand of it and how far up it this cell is (0 its root, 1 its
    // tip). Under the next one's tip, the ground shows.
    let spot = (cell + 0.5) * glyph * vec2f(1.0, -1.0);
    let along = dot(spot, wind);
    let across = dot(spot, vec2f(-wind.y, wind.x));
    let lane = floor((across + 12.0 * (meadow_noise(vec2f(along / 90.0, across / 60.0)) - 0.5)) / MEADOW_STRAND_WIDTH);
    let strand_length = MEADOW_STRAND_LENGTH * (0.7 + 0.6 * hash(vec2f(lane, 3.0)));
    let run = along / strand_length + 17.0 * hash(vec2f(lane, 11.0));
    let strand = vec2f(floor(run), lane);
    let s = run - strand.x;
    let id = hash(strand);
    let phase = hash(vec2f(lane + 7.0, strand.x));
    let up = 0.25 + 0.75 * s;
    let bare = s < MEADOW_BARE;

    // At rest it runs as the photo's strands run at its middle, its tip
    // leftward, with a curl of its own; where they run no clear way, the
    // way most do, scattered.
    let its_middle = middle + (0.5 - s) * strand_length * vec2f(wind.x, -wind.y) * cell_size / glyph;
    let way = meadow_map(0.5 + (its_middle - 0.5) * shown).rg * 2.0 - 1.0;
    var combed = 0.5 * atan2(way.y, way.x);
    if (dot(vec2f(cos(combed), sin(combed)), wind) < 0.0) {
        combed += TAU * 0.5;
    }
    let off_wind = atan2(sin(combed - PHOTO_WIND), cos(combed - PHOTO_WIND));
    let clarity = smoothstep(0.04, 0.3, length(way));
    let curl = (hash(strand + vec2f(13.0, 0.0)) - 0.5) * 0.6 * (s - 0.5);
    let rest = PHOTO_WIND + mix((id - 0.5) * 0.9, off_wind, clarity) + curl;

    // The gusts. Each falls on ragged stretches of the whole field at once
    // (the more of it the stronger, where its own number says, but never
    // all of it, and in its lee half as hard), blowing a
    // little another way from place to place, and turns the strands toward
    // the way it blows, those square to it the most: at once, then back
    // past their rest and settling, each at its own pace.
    var struck = 0.0;
    var beat = 0.0;
    for (var i = 0; i < GUSTS; i = i + 1) {
        let gust = uniforms.gusts[i];
        if (gust.y <= 0.0) {
            continue;
        }
        let falls = 37.0 * vec2f(hash(vec2f(gust.z, 0.5)), hash(vec2f(0.5, gust.z)));
        let fallen = smoothstep(0.0, 0.22, meadow_fbm(q * 3.0 + falls, 2) - mix(0.44, 0.24, gust.y))
            * mix(0.5, 1.0, smoothstep(0.2, 0.55, meadow_noise(q * 1.3 + falls.yx + vec2f(9.1, 4.3))));
        if (fallen <= 0.0) {
            continue;
        }
        let toward = gust.x + 1.4 * (meadow_noise(q * 2.0 + falls.yx) - 0.5);
        let turn = clamp(MEADOW_BEAT * (0.45 + 0.55 * gust.y) * sin(toward - rest), -1.1, 1.1);
        let pressed = fallen * (1.0 - exp(-(gust.w + 0.012) / 0.02)) * exp(-gust.w / (MEADOW_SETTLE * (0.7 + 0.6 * id)));
        struck += turn * pressed * cos(TAU * (0.5 + 0.5 * phase) * gust.w);
        beat += gust.y * pressed;
    }
    beat = min(beat, 1.0);

    // Still air: regions that turn together where they stand, one way and
    // then another (each place at its own moments, so that the field never
    // pauses as one), a ruffle of smaller ones within them that the mids
    // stir, flurries where the ruffle runs high, a slow lean of the whole
    // and the strand's own motion; tufts that flutter while it is loud.
    // The tip turns a moment after the root.
    let z = t - MEADOW_LAG * up + 2.0 * meadow_noise(q * 0.9 + vec2f(3.1, 7.7)) / 0.45;
    let stir = clamp(meadow_churn(q * 2.4 + wind * 0.03 * t, 0.45 * z, 2) * 3.0, -1.0, 1.0);
    let ruffled = meadow_churn(q * 6.0 + vec2f(5.2, 1.3), 0.7 * z + 0.5, 2);
    let ruffle = clamp(ruffled * 3.0, -1.0, 1.0);
    let flurry = smoothstep(0.05, 0.3, ruffled);
    let tuft = smoothstep(0.15, 0.85, abs(meadow_fbm(q * 13.0 + vec2f(19.4, 1.6) + vec2f(0.15, 0.13) * t, 2) - 0.5) * 3.3);
    let flutter = MEADOW_FLUTTER * loud * tuft * sin(TAU * (4.0 + 3.0 * phase) * t + 40.0 * id);
    let lean = 0.25 * (meadow_noise(vec2f(t / 6.0, 3.0)) * 2.0 - 1.0);
    let amp = MEADOW_CALM * (1.0 + MEADOW_AIR * air) * (1.0 + 0.6 * flurry);
    let own = 0.12 * sin(TAU * 0.5 * t + phase * TAU) + 0.06 * sin(TAU * 0.75 * t + phase * 10.7);
    let bend = clamp((0.6 * stir + (0.4 + MEADOW_MIDS * mids) * ruffle + lean) * amp + own + flutter + struck, -1.45, 1.45) * pow(up, 1.1);
    let heading = rest + bend;

    // Its color: the photo where it stood at rest, over the cell, leaning
    // toward the brightest to keep the glints.
    let reach = MEADOW_LENGTH * (0.8 + 0.4 * id) * up;
    let swayed = vec2f(cos(heading), sin(heading)) - vec2f(cos(rest), sin(rest));
    let o = q - reach * swayed;
    let origin = vec2f(o.x / PHOTO_ASPECT, 1.0 - o.y);
    let spread = cell_size * shown * 0.25;
    var sum = vec3f(0.0);
    var brightest = vec3f(0.0);
    for (var k = 0; k < 4; k = k + 1) {
        let corner = vec2f(f32(k % 2), f32(k / 2)) * 2.0 - 1.0;
        let sample = meadow_photo(origin + corner * spread);
        sum += sample;
        brightest = max(brightest, sample);
    }
    let seen = sum * 0.25;
    var color = pow(mix(seen, brightest, 0.3), vec3f(2.2));

    // Exposed for strokes: its median brought down to where a middling
    // stroke draws it, its tones spread a little about that.
    color *= MEADOW_EXPOSURE / PHOTO_MEDIAN
        * pow(max(meadow_luma(color), 1e-5) / PHOTO_MEDIAN, MEADOW_CONTRAST - 1.0);

    // Relit: its hills under a sun that swings slowly, beside the light
    // the photo was taken in; darker toward the root.
    let nudge = 0.012;
    let dx = meadow_map(origin - vec2f(nudge, 0.0)).b - meadow_map(origin + vec2f(nudge, 0.0)).b;
    let dy = meadow_map(origin + vec2f(0.0, nudge)).b - meadow_map(origin - vec2f(0.0, nudge)).b;
    let normal = normalize(vec3f(dx * 7.0, dy * 7.0, 1.0));
    let azimuth = MEADOW_SUN + 0.7 * sin(TAU * t / 20.0);
    let sun = normalize(vec3f(cos(azimuth), sin(azimuth), 0.8));
    let taken = normalize(vec3f(cos(MEADOW_SUN), sin(MEADOW_SUN), 0.75));
    let relit = clamp((0.3 + max(dot(normal, sun), 0.0)) / (0.3 + max(dot(normal, taken), 0.0)), 0.5, 2.0);
    color *= mix(1.0, relit, 0.7) * (0.6 + 0.45 * pow(up, 0.6));
    if (bare) {
        color *= 0.62;
    }

    // The sound's light, within the exposure: quiet dims the whole and
    // loud brings it back, what a gust falls on a little in the accent
    // and under a sheen; glints where strands turn across the sun, with the
    // flurries, the gusts and the treble. None of it flashes: the sound
    // shows in how the strands move.
    let accent = pow(max(uniforms.accent.rgb, vec3f(0.0)), vec3f(2.2));
    let albedo = accent / max(max(accent.r, max(accent.g, accent.b)), 1e-4);
    color *= 0.6 + 0.4 * smoothstep(0.0, 0.8, whole);
    color *= 0.85 + 0.1 * beat;
    color = mix(color, color * albedo * 1.15, 0.15 * beat);
    let sheen = beat * (0.5 + 0.5 * up);
    color *= 1.0 + 0.06 * sheen;
    color += mix(PHOTO_TINT, albedo, 0.5) * sheen * 0.04 * (0.1 + meadow_luma(color));
    let off = (abs(bend) - 0.4) / 0.08;
    let glint = exp(-off * off) * smoothstep(0.2, 1.0, up);
    color += vec3f(1.0, 0.94, 0.7) * glint * (0.05 + 0.2 * flurry + 0.08 * beat + 0.25 * treble) * (0.1 + meadow_luma(color));

    // A shoulder: the brightest ease toward full in their own color, and
    // none clip to white.
    let most = max(color.r, max(color.g, color.b));
    if (most > 0.55) {
        color *= (0.55 + 0.45 * (1.0 - exp((0.55 - most) / 0.45))) / most;
    }

    // Graded to the screen.
    color = pow(max(color, vec3f(0.0)), vec3f(1.0 / 2.2));
    let grey = meadow_luma(color);
    color = clamp(mix(vec3f(grey), color, 1.16) * 1.06, vec3f(0.0), vec3f(1.0));
    let l = meadow_luma(color);

    // The glyph: a stroke of the heading, heavier the brighter; where no
    // strand clearly shows, and on the ground between strands, the ramp.
    let v = smoothstep(0.0, 0.8, l);
    let sure = smoothstep(0.04, 0.12, meadow_luma(seen) * up + 0.03 * id);
    var index = clamp(i32(floor(pow(v, 1.3) * f32(GLYPH_RAMP))), 0, GLYPH_RAMP - 1);
    if (sure > 0.3 && v > 0.03 && !bare) {
        let weight = select(select(select(3, 2, v < 0.75), 1, v < 0.4), 0, v < 0.15);
        let half_turn = TAU * 0.5;
        let turned = heading - half_turn * floor(heading / half_turn);
        let bin = i32(floor(turned / (half_turn / f32(GLYPH_BINS)) + 0.5)) % GLYPH_BINS;
        index = GLYPH_RAMP + weight * GLYPH_BINS + bin;
    }

    // The color solve: the stroke the cell's own hue, brightened (a lot in
    // shade so that it reads, a little in light), easing toward cream near
    // full; behind it a glow that makes up the rest of what the cell
    // should average to.
    let f = GLYPH_COVERS[index];
    let target_l = l * (0.82 + 0.17 * smoothstep(0.15, 0.7, l));
    let top = max(color.r, max(color.g, color.b));
    let hue = color / max(top, 1e-4);
    let boost = mix(2.0, 1.3, smoothstep(0.2, 0.7, l));
    let gain = min(min(1.0, top * boost), target_l / max(f * max(meadow_luma(hue), 1e-4), 1e-4));
    var ink = hue * gain;
    ink = mix(ink, vec3f(meadow_luma(ink)) * vec3f(1.04, 1.0, 0.82), 0.35 * smoothstep(0.75, 1.0, gain));
    var glow = 0.0;
    if (f < 0.999) {
        glow = clamp((target_l - f * meadow_luma(ink)) / ((1.0 - f) * max(l, 1e-4)), 0.0, 1.0 / max(top, 1e-4));
    }

    let column = i32(inner.x);
    let row = i32(inner.y);
    var lit = false;
    if (row < GLYPH_HEIGHT - 1) {
        lit = ((GLYPHS[index] >> u32(row * GLYPH_WIDTH + column)) & 1u) == 1u;
    }
    var out = select(color * glow, ink, lit);
    let corner = (uv - 0.5) * vec2f(1.15, 0.85);
    out *= 1.0 - 0.22 * pow(clamp(dot(corner, corner) * 2.4, 0.0, 1.0), 1.6);
    return finish(out, uv);
}
"#;
