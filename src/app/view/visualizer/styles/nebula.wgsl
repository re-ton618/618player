fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash(i);
    let b = hash(i + vec2f(1.0, 0.0));
    let c = hash(i + vec2f(0.0, 1.0));
    let d = hash(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p: vec2f) -> f32 {
    var sum = 0.0;
    var amplitude = 0.5;
    var q = p;
    for (var i = 0; i < 5; i = i + 1) {
        sum += amplitude * noise(q);
        q = mat2x2f(1.6, 1.2, -1.2, 1.6) * q + vec2f(1.7, 9.2);
        amplitude *= 0.5;
    }
    return sum;
}

fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let p = (uv - 0.5) * vec2f(size.x / size.y, 1.0) * 2.4;
    let bass = uniforms.energy.x;
    let mids = uniforms.energy.y;
    let whole = uniforms.energy.w;
    let t = uniforms.motion.x * 0.12;
    let accent = uniforms.accent.rgb;
    let ground = uniforms.ground.rgb;

    // The cloud: noise folded into itself, the more the mids.
    let q = vec2f(fbm(p + vec2f(0.0, t)), fbm(p + vec2f(5.2, 1.3) - vec2f(t * 0.7, 0.0)));
    let r = vec2f(
        fbm(p + 3.0 * q + vec2f(1.7, 9.2) + t * 0.5),
        fbm(p + 3.0 * q + vec2f(8.3, 2.8) - t * 0.4),
    );
    let f = fbm(p + (2.0 + 2.5 * mids) * r);

    // Its colors: the accent, turned through a rainbow by the folds.
    let rainbow = 0.5 + 0.5 * cos(TAU * (vec3f(f * 0.8 + length(q) * 0.5 + nsh.time * 0.02) + vec3f(0.0, 0.33, 0.67)));
    let hue = mix(accent, rainbow, 0.55);
    let density = clamp(f * f * (1.1 + 1.6 * whole) + length(r) * 0.15 * bass, 0.0, 1.0);
    var color = mix(ground, hue, density);

    // A heart that beats with the bass.
    color += accent * exp(-length(p) * (2.8 - 1.4 * bass)) * 0.4 * bass * bass;

    return finish(color, uv);
}
