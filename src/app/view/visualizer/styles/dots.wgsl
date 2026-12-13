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
