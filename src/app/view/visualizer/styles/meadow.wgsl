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
