fn bloom_noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash(i);
    let b = hash(i + vec2f(1.0, 0.0));
    let c = hash(i + vec2f(0.0, 1.0));
    let d = hash(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn bloom_fbm(p: vec2f) -> f32 {
    var sum = 0.0;
    var amplitude = 0.5;
    var q = p;
    for (var i = 0; i < 5; i = i + 1) {
        sum += amplitude * bloom_noise(q);
        q = mat2x2f(1.6, 1.2, -1.2, 1.6) * q + vec2f(1.7, 9.2);
        amplitude *= 0.5;
    }
    return sum;
}

// The rainbow at `along`, once round for each 1 of it.
fn bloom_rainbow(along: f32) -> vec3f {
    return 0.5 + 0.5 * cos(TAU * (vec3f(along) + vec3f(0.0, 0.33, 0.67)));
}

fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0));
    let aspect = size.x / size.y;
    let p = (uv - 0.5) * vec2f(aspect, 1.0) * 2.4;
    let bass = uniforms.energy.x;
    let mids = uniforms.energy.y;
    let whole = uniforms.energy.w;
    let air = uniforms.air.y;
    let t = uniforms.motion.x * 0.12;
    let accent = uniforms.accent.rgb;
    let ground = uniforms.ground.rgb;

    // The cloud, as Nebula's: noise folded into itself, the more the mids.
    let q = vec2f(bloom_fbm(p + vec2f(0.0, t)), bloom_fbm(p + vec2f(5.2, 1.3) - vec2f(t * 0.7, 0.0)));
    let r = vec2f(
        bloom_fbm(p + 3.0 * q + vec2f(1.7, 9.2) + t * 0.5),
        bloom_fbm(p + 3.0 * q + vec2f(8.3, 2.8) - t * 0.4),
    );
    let f = bloom_fbm(p + (2.0 + 2.5 * mids) * r);

    // Here it is smoke: thin, and the accent's alone until it has been
    // loud a while. Its color is the sound's to bring.
    let turned = bloom_rainbow(f * 0.8 + length(q) * 0.5 + nsh.time * 0.02);
    let density = clamp(f * f * (0.8 + 1.3 * whole) + length(r) * 0.15 * bass, 0.0, 1.0);
    var color = mix(ground, mix(accent, turned, 0.1 + 0.35 * air), BLOOM_SMOKE * density);

    // The blooms. Each sudden rise in the sound is one, in a color of its
    // own, somewhere in the cloud: there at once, it unfurls along the
    // folds (wider the stronger), through wisps of the smoke that are its
    // own, bright strands running down the folds in it and a pale heart
    // while it is new; and it is gone by the time its gust is.
    let folds = (r - 0.5) * 1.1 + (q - 0.5) * 0.5;
    for (var i = 0; i < GUSTS; i = i + 1) {
        let gust = uniforms.gusts[i];
        if (gust.y <= 0.0) {
            continue;
        }
        let own = gust.z;
        let middle = (vec2f(hash(vec2f(own, 0.5)), hash(vec2f(0.5, own))) - 0.5)
            * vec2f(aspect * 2.4 * BLOOM_ACROSS, 2.4 * BLOOM_DOWN);
        let off = p + folds - middle;
        let reach = BLOOM_REACH * (0.4 + 0.6 * gust.y) * (0.25 + 0.75 * (1.0 - exp(-gust.w / BLOOM_GROW)));
        let near = dot(off, off) / (reach * reach);
        let body = exp(-near * 2.2);
        let lit = (1.0 - exp(-(gust.w + 0.012) / 0.03)) * pow(max(1.0 - gust.w / GUST_SECONDS, 0.0), 1.6);
        let its = hash(vec2f(own, 2.5));
        let wisp = smoothstep(0.25, 0.7, mix(f, r.x, its));
        let cover = clamp((0.35 + 0.65 * gust.y) * lit * body * (0.3 + 0.7 * wisp) * 1.9, 0.0, 1.0);

        let hue = clamp(
            (bloom_rainbow(fract(own * BLOOM_HUES) + 0.18 * (f - 0.5)) - 0.16) / 0.84,
            vec3f(0.0),
            vec3f(1.0),
        );
        let strand = pow(1.0 - abs(sin(TAU * (2.5 * f + 1.5 * mix(r.x, r.y, its)))), 5.0);
        var paint = hue * (0.82 + 0.5 * strand);
        paint = mix(paint, vec3f(1.0), 0.3 * exp(-near * 9.0) * lit + 0.25 * strand * body);
        color = mix(color, clamp(paint, vec3f(0.0), vec3f(1.0)), cover);
    }

    return finish(color, uv);
}
