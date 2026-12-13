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
