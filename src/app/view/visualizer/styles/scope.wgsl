// The trace's point `index`, in points.
fn trace(index: i32, size: vec2f) -> vec2f {
    let along = f32(index) / f32(WAVE - 1);
    return vec2f(along * size.x, (0.5 - wave_at(index) * SWING) * size.y);
}

fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let p = uv * size;
    let bass = uniforms.energy.x;
    let whole = uniforms.energy.w;
    let accent = uniforms.accent.rgb;

    // The screen: a faint grid, ten across and eight down, its middle line
    // brighter.
    var color = uniforms.ground.rgb;
    let cell = size / vec2f(10.0, 8.0);
    let off = abs(fract(p / cell + 0.5) - 0.5) * cell;
    color += accent * (1.0 - smoothstep(0.0, 1.0, min(off.x, off.y))) * 0.06;
    color += accent * (1.0 - smoothstep(0.0, 1.0, abs(p.y - size.y * 0.5))) * 0.08;

    // The nearest of the trace, among the segments around this column.
    let at = uv.x * f32(WAVE - 1);
    let index = i32(floor(at));
    var nearest = 1e6;
    for (var k = -4; k <= 4; k = k + 1) {
        let i = index + k;
        if (i >= 0 && i < WAVE - 1) {
            nearest = min(nearest, segment(p, trace(i, size), trace(i + 1, size)));
        }
    }

    // The beam: a bright core, in a glow that widens with the bass.
    let hue = tint(uv.x, whole);
    let width = 1.0 + 1.5 * whole;
    let core = 1.0 - smoothstep(width * 0.5, width * 0.5 + 1.0, nearest);
    color += hue * exp(-nearest / (5.0 + 9.0 * bass)) * (0.3 + 0.5 * whole);
    color = mix(color, mix(hue, vec3f(1.0), 0.4), core);
    return finish(color, uv);
}
