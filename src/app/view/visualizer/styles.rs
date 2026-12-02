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
    return finish(color);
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
    return finish(mix(color, ink, cover) + glow);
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
    return finish(color);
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
    return finish(color);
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
    return finish(color);
}
"#;
