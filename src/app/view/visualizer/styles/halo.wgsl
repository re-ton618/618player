fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let short = min(size.x, size.y);
    let pixel = 1.0 / short;
    let p = (uv - 0.5) * size / short;
    let r = length(p);
    let bass = uniforms.energy.x;
    let whole = uniforms.energy.w;
    let drift = uniforms.motion.x;
    let accent = uniforms.accent.rgb;
    let radius = RADIUS * (1.0 + SWELL * bass);
    let out = r - radius;

    // The ground: a light around the ring as the bass hits, and ripples
    // that leave it as the music goes.
    var color = uniforms.ground.rgb;
    color += accent * exp(-abs(out) * 9.0) * (0.05 + 0.35 * bass * bass);
    let ripple = 0.5 + 0.5 * sin(out * 40.0 - drift * 4.0);
    color += accent * pow(ripple, 6.0) * exp(-max(out, 0.0) * 5.0) * 0.08 * whole * step(0.0, out);

    // Around the ring from the top, the same either side: the bass at the
    // top, the treble at the bottom.
    let angle = atan2(p.x, -p.y);
    let around = abs(angle) / (TAU * 0.5);
    let x = around * BANDS;
    let index = i32(floor(x));
    let across = abs(fract(x) - 0.5);
    // The slot's width here, in points.
    let slot = max(r * short * TAU * 0.5 / BANDS, 1e-3);
    let inside = 1.0 - smoothstep(FILL * 0.5 - 1.0 / slot, FILL * 0.5, across);
    let value = band(index);
    let reach = max(value * REACH, 2.0 * pixel);
    let gap = 3.0 * pixel;
    let hue = tint(around, value);

    // The spoke, brighter outward, and its glow past its end.
    let spoke = inside * smoothstep(gap - pixel, gap, out) * (1.0 - smoothstep(gap + reach - pixel, gap + reach, out));
    let up = clamp((out - gap) / reach, 0.0, 1.0);
    color = mix(color, hue * mix(0.6, 1.2, up), spoke);
    let beyond = max(out - gap - reach, 0.0) / pixel;
    let aside = max(across - FILL * 0.5, 0.0) * slot;
    color += hue * exp(-(beyond + aside * 1.5) / 12.0) * 0.3 * value * step(gap, out);

    // Its peak: a mark past it.
    let held = peak(index);
    if (held > 0.0) {
        let at = gap + held * REACH + 3.0 * pixel;
        let mark = 1.0 - smoothstep(pixel, 2.2 * pixel, abs(out - at));
        color = mix(color, mix(hue, vec3f(1.0), 0.5), mark * inside);
    }

    // The ring's line; inside it a disc lit by the bass, and the waveform
    // circling in it.
    let line = 1.0 - smoothstep(pixel, 2.0 * pixel, abs(out));
    color = mix(color, accent, line * (0.5 + 0.5 * whole));
    if (out < 0.0) {
        let depth = r / radius;
        color = mix(color, accent, (1.0 - depth * depth) * (0.06 + 0.3 * bass));
        let turn = (angle / TAU + 0.5) * f32(WAVE - 1);
        let below = floor(turn);
        let sound = mix(wave_at(i32(below)), wave_at(i32(below) + 1), turn - below);
        let circle = radius * (0.62 + 0.28 * sound);
        let trace = 1.0 - smoothstep(0.8 * pixel, 2.0 * pixel, abs(r - circle));
        color = mix(color, mix(tint(angle / TAU, whole), vec3f(1.0), 0.3), trace * 0.8);
    }
    return finish(color, uv);
}
