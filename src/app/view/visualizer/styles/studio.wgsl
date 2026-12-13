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
