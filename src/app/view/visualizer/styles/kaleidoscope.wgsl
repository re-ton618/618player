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
