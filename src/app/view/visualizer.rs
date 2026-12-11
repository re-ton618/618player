//! The Visualizer tab: what plays, drawn as it sounds, in one of a few
//! styles ([`Style`]). A scroll over the tab moves to the next or the one
//! before, its name showing a moment at the top:
//!
//! - Nebula: a cloud that folds into itself with the mids and beats with
//!   the bass, drifting faster the louder.
//! - Halo: the spectrum as spokes around a ring that swells with the bass,
//!   the waveform circling inside it.
//! - Scope: the waveform as an oscilloscope traces it, a glowing beam on a
//!   grid.
//! - Bars: segmented bars under caps that hold and fall, the waveform
//!   behind and a reflection under them, as the old players drew it.
//! - Mesh: the spectrum's past as a wireframe landscape, the bass in its
//!   middle, rolling away to a horizon that glows with the bass.
//! - Studio: the spectrum's past painted as a spectrogram filling the
//!   tab, the newest at the right.
//! - Dots: square rings of dots, the bass in the middle and the treble at
//!   the edge, growing with their part of the spectrum while each beat
//!   ripples out through them.
//! - Kaleidoscope: the plane folded by mirrors again and again into
//!   stars and triangles, each fold's lines lit by a part of the spectrum,
//!   the facets between them by the past.
//! - Meadow: a photo of barley in the wind, drawn in ASCII: each cell of
//!   text a stroke turned as the strands under it turn. They sway like a
//!   school of fish, stirring where they stand; every sudden rise in the
//!   sound, a drum or a clap or a horn coming in, is a gust from the right
//!   (or now and then from the bottom left) that turns stretches of the
//!   whole field at once, and they swing back and settle.
//!
//! The GPU draws it where the platform has one ([`shaders_available`]): a
//! WGSL shader per style that colors every pixel. A machine without one
//! (or a shader that fails to compile) gets a simpler picture of the same
//! drawn on a canvas by the CPU.
//!
//! While the tab shows, the output keeps what it plays ([`tap`]); each
//! display frame takes the newest of it through the analysis
//! ([`Analyzer`]). With nothing playing the picture comes to rest, and
//! then nothing is drawn again until something plays.

use std::cell::Cell;
use std::f32::consts::{PI, TAU};
use std::rc::Rc;
use std::time::{Duration, Instant};

use nsh_base::theme;
use nsh_core::prelude::*;
use nsh_core::shader::{Shader, UniformValue};
use nsh_core::WheelEvent;

use crate::app::visualizer::{
    Analyzer, Picture, Style, BANDS, COLUMNS, GUSTS, HISTORY, ROWS, WAVE, WINDOW,
};
use crate::audio::tap;
use crate::ui::caption;

mod field;
mod glyphs;
mod sketch;
mod styles;

/// At rest, how often to look for something playing.
const IDLE_POLL: Duration = Duration::from_millis(120);
/// After the output last played something, how long what it played still
/// counts as playing: its callback may not run every display frame.
const STILL_FRESH: Duration = Duration::from_millis(100);
/// The longest step the analysis takes: after a stall, no jump.
const LONGEST_STEP: f32 = 0.1;
/// Scope: how far the trace, edge to edge, swings either side of the
/// middle, of the height.
const SWING: f32 = 0.36;
/// Halo: the ring, of the shorter side, and how much it swells with the
/// bass; the longest spoke, of the shorter side; how much of its slot a
/// spoke fills.
const RADIUS: f32 = 0.2;
const SWELL: f32 = 0.18;
const REACH: f32 = 0.26;
const FILL: f32 = 0.6;
/// A touchpad's travel, in points, that moves to another style, once a
/// swipe; the pause that ends a swipe, its glide included.
const SWIPE: f32 = 40.0;
const SWIPE_PAUSE: Duration = Duration::from_millis(250);
/// A style's name at the top after a scroll: shown this long, then fading
/// this many milliseconds; inset, its dots over its text.
const TOAST_SHOWN: Duration = Duration::from_millis(1400);
const TOAST_FADE_MS: f32 = 400.0;
const TOAST_INSET: f32 = 12.0;
const TOAST_PADDING_X: f32 = 12.0;
const TOAST_PADDING_Y: f32 = 6.0;
const TOAST_GAP: f32 = 4.0;
const TOAST_TEXT_SIZE: f32 = 12.0;
const DOT: f32 = 4.0;
const DOT_GAP: f32 = 4.0;
const IDLE_TEXT_SIZE: f32 = 11.0;
/// The spectrum's past goes to a shader three values to a number, eight
/// bits each: its uniforms hold at most 4 KiB, too few for a number each.
const PER_WORD: usize = 3;
const HISTORY_QUADS: usize = HISTORY.div_ceil(PER_WORD).div_ceil(4);
const _: () = assert!(HISTORY_QUADS == 171, "COMMON's `history` has 171");
const _: () = assert!(GUSTS == 12, "COMMON's `gusts` has 12");

/// What every style's program starts with, after the constants above
/// ([`constants`]): the uniforms, how to read them, and a band's color.
const COMMON: &str = r#"
struct Uniforms {
    bands: array<vec4f, 16>,
    peaks: array<vec4f, 16>,
    wave: array<vec4f, 32>,
    // The bass, the mids, the treble and the whole.
    energy: vec4f,
    // The drift; how far toward the next row of the past (0 to 1); the
    // rows kept so far, modulo 8.
    motion: vec4f,
    accent: vec4f,
    ground: vec4f,
    history: array<vec4f, 171>,
    // The sound's sudden rises lately: which way each blows (radians up
    // from the right), how strong it is (0: no gust), a number of its own,
    // and how long ago it landed, in seconds.
    gusts: array<vec4f, 12>,
    // A steady clock, in seconds; how loud it has been lately, and how
    // loud it is this moment.
    air: vec4f,
}

fn band(index: i32) -> f32 {
    let i = clamp(index, 0, i32(BANDS) - 1);
    return uniforms.bands[i / 4][i % 4];
}

fn peak(index: i32) -> f32 {
    let i = clamp(index, 0, i32(BANDS) - 1);
    return uniforms.peaks[i / 4][i % 4];
}

fn wave_at(index: i32) -> f32 {
    let i = clamp(index, 0, WAVE - 1);
    return uniforms.wave[i / 4][i % 4];
}

// A band's color: the accent, drawn toward a slowly turning rainbow along
// the bands, brighter the louder.
fn tint(along: f32, value: f32) -> vec3f {
    let wave = 0.5 + 0.5 * cos(TAU * (vec3f(along * 0.85) + vec3f(0.0, 0.33, 0.67) + nsh.time * 0.04));
    return mix(uniforms.accent.rgb, wave, 0.45) * (0.65 + 0.6 * value);
}

// The color at `uv`, dithered by about a step of eight bits either way so
// that faint glows on the ground fade without bands.
fn finish(color: vec3f, uv: vec2f) -> vec4f {
    let q = floor(uv * nsh.size * nsh.scale);
    let dither = (hash(q) + hash(q + vec2f(17.0, 31.0)) - 1.0) / 255.0;
    return vec4f(clamp(color + vec3f(dither), vec3f(0.0), vec3f(1.0)), 1.0);
}

// The spectrum along `x`, 0 the lowest band to 1 the highest, smoothly
// between them.
fn spectrum(x: f32) -> f32 {
    let at = clamp(x, 0.0, 1.0) * (BANDS - 1.0);
    let below = floor(at);
    return mix(band(i32(below)), band(i32(below) + 1), at - below);
}

// Column `column` of the row of the past kept `row` rows ago.
fn kept(row: i32, column: i32) -> f32 {
    let i = clamp(row, 0, ROWS - 1) * COLUMNS + clamp(column, 0, COLUMNS - 1);
    let word = i / 3;
    let three = uniforms.history[word / 4][word % 4];
    let high = floor(three / 65536.0);
    let middle = floor((three - high * 65536.0) / 256.0);
    let low = three - high * 65536.0 - middle * 256.0;
    let slot = i % 3;
    return select(select(low, middle, slot == 1), high, slot == 0) / 255.0;
}

// Column `column` of the past now: the louder of its two bands.
fn live(column: i32) -> f32 {
    let c = clamp(column, 0, COLUMNS - 1);
    return max(band(2 * c), band(2 * c + 1));
}

// Column `column` `age` rows ago, smoothly between the rows; nothing past
// the oldest kept.
fn past(age: f32, column: i32) -> f32 {
    let scroll = uniforms.motion.y;
    if (age <= scroll) {
        return mix(live(column), kept(0, column), age / max(scroll, 1e-3));
    }
    let a = age - scroll;
    let row = i32(floor(a));
    let gone = clamp(a - f32(ROWS - 1), 0.0, 1.0);
    return mix(kept(row, column), kept(row + 1, column), fract(a)) * (1.0 - gone);
}

// The past `age` rows ago along `x`, 0 the lowest column to 1 the highest,
// smoothly between them.
fn past_along(age: f32, x: f32) -> f32 {
    let at = clamp(x, 0.0, 1.0) * f32(COLUMNS - 1);
    let below = floor(at);
    return mix(past(age, i32(below)), past(age, i32(below) + 1), at - below);
}

// A turn by `angle`.
fn turn(angle: f32) -> mat2x2f {
    let c = cos(angle);
    let s = sin(angle);
    return mat2x2f(c, s, -s, c);
}

// How far `p` is from the segment from `a` to `b`.
fn segment(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let ab = b - a;
    let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
    return length(p - a - ab * t);
}

// A number from 0 to 1 for `p`, out of its bits: the same on every GPU and
// each time it is asked. (`fract(sin(…))` is as the driver rounds it: on an
// RTX 4090 two cells of the noise disagreed about the corner they share,
// which drew a seam down the cloud.)
fn hash(p: vec2f) -> f32 {
    let bits = bitcast<vec2u>(p);
    var n = (bits.x * 0x9e3779b1u) ^ (bits.y * 0x85ebca6bu);
    n = (n ^ (n >> 16u)) * 0x7feb352du;
    n = (n ^ (n >> 15u)) * 0x846ca68bu;
    n = n ^ (n >> 16u);
    return f32(n >> 8u) / 16777216.0;
}
"#;

/// Scope on the GPU.
const SCOPE: &str = r#"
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
"#;

/// Halo on the GPU.
const HALO: &str = r#"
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
"#;

/// Nebula on the GPU.
const NEBULA: &str = r#"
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
"#;

pub(super) fn visualizer() -> impl IntoElement {
    let picture = signal(Picture::default());
    // The style's name shows as the tab opens, and after each scroll.
    let named_until = signal(Some(Instant::now() + TOAST_SHOWN));
    listen(picture, named_until);
    let resting = computed(move || picture.with(Picture::at_rest));
    let style = signal(Style::saved());

    view()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .on_wheel(scroller(style, named_until))
        .child(dynamic(move || {
            let style = style.get();
            when(shaders_available, move || match program(style) {
                Some(program) => gpu(style, program, picture, resting).into_element(),
                None => cpu(style, picture).into_element(),
            })
            .otherwise(move || cpu(style, picture).into_element())
        }))
        .child(when(move || resting.get(), idle))
        .child(toast(style, named_until))
}

/// What a scroll over the tab does: down to the next style, up to the one
/// before, round the ends; a mouse wheel's notch each, a touchpad's swipe
/// once however far it glides. Control + wheel is a zoom or a pinch, not
/// this.
fn scroller(
    style: Signal<Style>,
    named_until: Signal<Option<Instant>>,
) -> impl Fn(&WheelEvent) + 'static {
    let swipe = Rc::new(Cell::new(Swipe::default()));
    move |event: &WheelEvent| {
        if event.modifiers.ctrl {
            return;
        }
        let (dx, dy) = event.delta.xy();
        let along = if dy.abs() >= dx.abs() { dy } else { dx };
        let now = Instant::now();
        let by = if event.delta.precise() {
            swiped(&swipe, along, now)
        } else {
            direction(along)
        };
        if by != 0 {
            let next = style.get_untracked().step(by);
            style.set(next);
            next.save();
            named_until.set(Some(now + TOAST_SHOWN));
        }
    }
}

/// A touchpad's swipe so far.
#[derive(Debug, Clone, Copy, Default)]
struct Swipe {
    last: Option<Instant>,
    travel: f32,
    /// It moved to another style already.
    spent: bool,
}

/// The styles `swipe` moves by, scrolled `along` more at `now`.
fn swiped(swipe: &Cell<Swipe>, along: f32, now: Instant) -> isize {
    let mut current = swipe.get();
    if current
        .last
        .is_none_or(|last| now.duration_since(last) > SWIPE_PAUSE)
    {
        current = Swipe::default();
    }
    current.last = Some(now);
    let mut by = 0;
    if !current.spent {
        current.travel += along;
        if current.travel.abs() >= SWIPE {
            by = direction(current.travel);
            current.spent = true;
        }
    }
    swipe.set(current);
    by
}

/// Down (positive, toward the end) is the next.
fn direction(along: f32) -> isize {
    if along > 0.0 {
        1
    } else if along < 0.0 {
        -1
    } else {
        0
    }
}

/// The style's name at the top, fading out a moment after a scroll, under
/// dots for where it is among the others: the dots stay put while the
/// name's width changes.
fn toast(style: Signal<Style>, named_until: Signal<Option<Instant>>) -> impl IntoElement {
    let shown = computed(move || named_until.get().is_some());
    let dots = Style::ALL.map(|dot| {
        view()
            .w(px(DOT))
            .h(px(DOT))
            .rounded_full()
            .bg(move || {
                if style.get() == dot {
                    theme().primary
                } else {
                    theme().border
                }
            })
    });
    view()
        .absolute()
        .top(px(TOAST_INSET))
        .left(px(0.0))
        .right(px(0.0))
        .items_center()
        .child(
            view()
                .flex_col()
                .items_center()
                .gap(px(TOAST_GAP))
                .px(px(TOAST_PADDING_X))
                .py(px(TOAST_PADDING_Y))
                .bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
                .opacity(move || if shown.get() { 1.0_f32 } else { 0.0 })
                .transition_opacity()
                .duration(TOAST_FADE_MS)
                .ease_out()
                .child(view().flex_row().gap(px(DOT_GAP)).children(dots))
                .child(
                    caption(
                        move || SharedString::from(style.get().label()),
                        TOAST_TEXT_SIZE,
                    )
                    .text_color(move || theme().popover_foreground),
                ),
        )
}

/// Has the output keep what it plays while the tab shows, and steps the
/// analysis with it every display frame; at rest, only now and then. Puts
/// away the style's name once its time is up.
fn listen(picture: Signal<Picture>, named_until: Signal<Option<Instant>>) {
    let listener = tap::Listener::new();
    cleanup(move || drop(listener));
    spawn(async move {
        let mut analyzer = Analyzer::new();
        let mut samples = vec![0.0; WINDOW];
        let mut heard = None;
        let mut played_at = None::<Instant>;
        let mut last = Instant::now();
        loop {
            let resting = picture.with_untracked(Picture::at_rest);
            if resting {
                timer(IDLE_POLL).await;
            } else {
                next_frame().await;
            }
            let now = Instant::now();
            if named_until
                .get_untracked()
                .is_some_and(|until| now >= until)
            {
                named_until.set(None);
            }
            let taken = tap::take(&mut samples);
            let news = heard.map_or(0, |heard| taken.written.saturating_sub(heard));
            if news > 0 {
                played_at = Some(now);
            }
            heard = Some(taken.written);
            let fresh = played_at.is_some_and(|at| now.duration_since(at) < STILL_FRESH);
            let step = now.duration_since(last).as_secs_f32().min(LONGEST_STEP);
            last = now;
            if resting && !fresh {
                continue;
            }
            let news = fresh.then_some(usize::try_from(news).unwrap_or(WINDOW));
            picture.set(*analyzer.step(&samples, taken.rate, news, step));
        }
    });
}

/// The constants every program shares with the CPU's drawing.
fn constants() -> String {
    let floats = [
        ("BANDS", BANDS as f32),
        ("TAU", TAU),
        ("SWING", SWING),
        ("RADIUS", RADIUS),
        ("SWELL", SWELL),
        ("REACH", REACH),
        ("FILL", FILL),
    ]
    .into_iter()
    .chain(styles::FLOATS.iter().copied());
    let integers = [
        ("WAVE", WAVE as i32),
        ("COLUMNS", COLUMNS as i32),
        ("ROWS", ROWS as i32),
        ("GUSTS", GUSTS as i32),
    ]
    .into_iter()
    .chain(styles::INTEGERS.iter().copied());
    let mut source = String::new();
    for (name, value) in floats {
        source += &format!("const {name}: f32 = {value:?};\n");
    }
    for (name, value) in integers {
        source += &format!("const {name}: i32 = {value};\n");
    }
    source
}

/// The GPU's program for `style`.
fn source(style: Style) -> String {
    let body = match style {
        Style::Nebula => NEBULA,
        Style::Halo => HALO,
        Style::Scope => SCOPE,
        Style::Bars => styles::BARS,
        Style::Mesh => styles::MESH,
        Style::Studio => styles::STUDIO,
        Style::Dots => styles::DOTS,
        Style::Kaleidoscope => styles::KALEIDOSCOPE,
        Style::Meadow => styles::MEADOW,
    };
    let glyphs = if style == Style::Meadow {
        field::wgsl() + &glyphs::wgsl()
    } else {
        String::new()
    };
    format!("{}{COMMON}{glyphs}{body}", constants())
}

/// The GPU's program for `style`, or `None` (said why) when it does not
/// compile.
fn program(style: Style) -> Option<Shader> {
    Shader::compile(&source(style))
        .inspect_err(|error| {
            eprintln!(
                "The {} visualizer's shader failed to compile: {error}",
                style.label()
            );
        })
        .ok()
}

/// The picture drawn by the GPU. Meadow's draws through its photo, which
/// its program reads as what it draws (`sample_content`).
fn gpu(
    style: Style,
    program: Shader,
    picture: Signal<Picture>,
    resting: Memo<bool>,
) -> impl IntoElement {
    let view = match (style, field::picture()) {
        (Style::Meadow, Some(photo)) => shader_effect().child(
            image(photo)
                .object_fit(ResizeMode::Stretch)
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0)),
        ),
        _ => shader(),
    };
    view.source(program)
        .uniform("bands", move || picture.with(|picture| quads(&picture.bands)))
        .uniform("peaks", move || picture.with(|picture| quads(&picture.peaks)))
        .uniform("wave", move || picture.with(|picture| quads(&picture.wave)))
        .uniform("energy", move || {
            picture.with(|picture| UniformValue::from(picture.energy))
        })
        .uniform("motion", move || {
            picture.with(|picture| {
                let rows = (picture.rows % 8) as f32;
                UniformValue::from([picture.drift, picture.scroll, rows, 0.0])
            })
        })
        .uniform("history", move || {
            picture.with(|picture| quads(&packed(&picture.history)))
        })
        .uniform("gusts", move || {
            picture.with(|picture| {
                UniformValue::List(picture.gusts.map(UniformValue::from).to_vec())
            })
        })
        .uniform("air", move || {
            picture.with(|picture| {
                UniformValue::from([picture.clock, picture.air, picture.loud, 0.0])
            })
        })
        .uniform("accent", move || {
            UniformValue::from(resolved(theme().primary))
        })
        .uniform("ground", move || {
            UniformValue::from(resolved(theme().background))
        })
        // At rest it stops: its haze and colors stand still.
        .paused(move || resting.get())
        .flex_1()
        .min_h(px(0.0))
}

/// The picture drawn by the CPU: a simpler one of the same.
fn cpu(style: Style, picture: Signal<Picture>) -> impl IntoElement {
    let room = signal((0.0_f32, 0.0_f32));
    view()
        .flex_1()
        .min_h(px(0.0))
        .on_layout(move |frame: &Bounds<Points>| {
            room.set((frame.size.width.0, frame.size.height.0));
        })
        .child(
            canvas(move || {
                let accent = resolved(theme().primary);
                let ground = resolved(theme().background);
                let room = room.get();
                let painter = Painter::new();
                if room.0 <= 0.0 || room.1 <= 0.0 {
                    return painter;
                }
                picture.with(|picture| match style {
                    Style::Nebula => nebula(painter, picture, room, accent),
                    Style::Halo => halo(painter, picture, room, accent),
                    Style::Scope => scope(painter, picture, room, accent),
                    Style::Bars => sketch::bars(painter, picture, room, accent),
                    Style::Mesh => sketch::mesh(painter, picture, room, accent, ground),
                    Style::Studio => sketch::studio(painter, picture, room, accent),
                    Style::Dots => sketch::dots(painter, picture, room, accent),
                    Style::Kaleidoscope => sketch::kaleidoscope(painter, picture, room, accent),
                    Style::Meadow => sketch::meadow(painter, picture, room, accent),
                })
            })
            .flex_1(),
        )
}

/// The waveform over the middle line, in a glow.
fn scope(
    painter: Painter,
    picture: &Picture,
    (width, height): (f32, f32),
    accent: Hsla,
) -> Painter {
    let [bass, _, _, whole] = picture.energy;
    let middle = height * 0.5;
    let step = width / (WAVE - 1) as f32;
    let mut painter = painter
        .fill_color(accent.opacity(0.15))
        .fill_rect(0.0, middle - 0.5, width, 1.0)
        .begin_path();
    for (index, &value) in picture.wave.iter().enumerate() {
        let (x, y) = (index as f32 * step, middle - value * SWING * height);
        painter = if index == 0 {
            painter.move_to(x, y)
        } else {
            painter.line_to(x, y)
        };
    }
    painter
        .stroke_color(accent.opacity(0.2 + 0.2 * whole))
        .line_width(4.0 + 6.0 * bass)
        .stroke()
        .stroke_color(accent)
        .line_width(1.0 + 1.5 * whole)
        .stroke()
}

/// Spokes around a ring, mirrored either side, over a disc lit by the bass.
fn halo(
    mut painter: Painter,
    picture: &Picture,
    (width, height): (f32, f32),
    accent: Hsla,
) -> Painter {
    let [bass, _, _, whole] = picture.energy;
    let short = width.min(height);
    let (cx, cy) = (width / 2.0, height / 2.0);
    let radius = short * RADIUS * (1.0 + SWELL * bass);
    let slot = PI / BANDS as f32;
    let gap = 3.0;
    painter = painter
        .fill_color(accent.opacity(0.06 + 0.3 * bass))
        .begin_path()
        .arc(cx, cy, radius, 0.0, TAU)
        .fill()
        .stroke_color(accent.opacity(0.5 + 0.5 * whole))
        .line_width(1.5)
        .stroke()
        .line_width((radius * slot * FILL).max(1.0));
    for (band, (&value, &peak)) in picture.bands.iter().zip(&picture.peaks).enumerate() {
        let reach = (value * REACH * short).max(2.0);
        for side in [-1.0_f32, 1.0] {
            let angle = side * (band as f32 + 0.5) * slot;
            let (dx, dy) = (angle.sin(), -angle.cos());
            let at = |out: f32| (cx + dx * (radius + out), cy + dy * (radius + out));
            let ((x0, y0), (x1, y1)) = (at(gap), at(gap + reach));
            painter = painter
                .stroke_color(accent.opacity(0.35 + 0.65 * value))
                .begin_path()
                .move_to(x0, y0)
                .line_to(x1, y1)
                .stroke();
            if peak > 0.0 {
                let held = gap + peak * REACH * short;
                let ((x0, y0), (x1, y1)) = (at(held + 2.0), at(held + 4.0));
                painter = painter
                    .stroke_color(accent)
                    .begin_path()
                    .move_to(x0, y0)
                    .line_to(x1, y1)
                    .stroke();
            }
        }
    }
    painter
}

/// Glowing clouds that wander with the drift and swell with their bands.
fn nebula(
    mut painter: Painter,
    picture: &Picture,
    (width, height): (f32, f32),
    accent: Hsla,
) -> Painter {
    const CLOUDS: usize = 7;
    const LAYERS: usize = 4;
    let [bass, _, _, whole] = picture.energy;
    let drift = picture.drift;
    let short = width.min(height);
    for cloud in 0..CLOUDS {
        let phase = cloud as f32 * 0.9;
        let wander = (drift * 0.23 + phase).sin() * (drift * 0.11 + phase * 1.7).cos();
        let x = width * (0.5 + 0.32 * wander);
        let y = height * (0.5 + 0.3 * (drift * 0.19 + phase * 1.3).cos());
        let value = picture.bands[cloud * BANDS / CLOUDS];
        let radius = short * (0.1 + 0.12 * value + 0.1 * bass);
        let color = Hsla {
            h: (accent.h + cloud as f32 * 0.07 + drift * 0.01).fract(),
            ..accent
        };
        for layer in 0..LAYERS {
            let scale = 1.0 - layer as f32 / LAYERS as f32 * 0.75;
            painter = painter
                .fill_color(color.opacity(0.04 + 0.1 * value + 0.05 * whole))
                .begin_path()
                .arc(x, y, radius * scale, 0.0, TAU)
                .fill();
        }
    }
    painter
}

/// Over the picture at rest: what brings it to life.
fn idle() -> impl IntoElement {
    view()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(0.0))
        .items_center()
        .justify_center()
        .child(
            text("Play something to see it here.")
                .text_size(px(IDLE_TEXT_SIZE))
                .text_color(move || theme().muted_foreground),
        )
}

/// `values` as a shader's `array<vec4f, N>`.
fn quads(values: &[f32]) -> UniformValue {
    UniformValue::List(
        values
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&quad| UniformValue::from(quad))
            .collect(),
    )
}

/// The spectrum's past as a shader takes it: three values to a number,
/// the first in its highest eight bits, whole numbers below 2^24 that an
/// `f32` holds exactly.
fn packed(history: &[f32; HISTORY]) -> [f32; HISTORY_QUADS * 4] {
    let mut words = [0.0; HISTORY_QUADS * 4];
    for (word, values) in words.iter_mut().zip(history.chunks(PER_WORD)) {
        *word = (0..PER_WORD).fold(0.0, |packed, slot| {
            let value = values.get(slot).copied().unwrap_or_default();
            packed * 256.0 + (value.clamp(0.0, 1.0) * 255.0).round()
        });
    }
    words
}

/// `color` in the appearance the app is drawn in.
fn resolved(color: AdaptiveColor) -> Hsla {
    if dark() { color.dark } else { color.light }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_styles_program_compiles() {
        for style in Style::ALL {
            if let Err(error) = Shader::compile(&source(style)) {
                panic!("{}: {error}", style.label());
            }
        }
    }

    #[test]
    fn the_uniforms_hold_what_the_picture_has() {
        let picture = Picture::default();
        let count = |value: UniformValue| match value {
            UniformValue::List(list) => list.len(),
            _ => 0,
        };
        assert_eq!(count(quads(&picture.bands)), 16);
        assert_eq!(count(quads(&picture.wave)), 32);
        assert_eq!(count(quads(&packed(&picture.history))), HISTORY_QUADS);
    }

    #[test]
    fn the_past_unpacks_as_the_shaders_read_it() {
        let history: [f32; HISTORY] = std::array::from_fn(|i| (i * 37 % 256) as f32 / 255.0);
        let words = packed(&history);
        for (i, &value) in history.iter().enumerate() {
            let three = words[i / 3];
            let high = (three / 65536.0).floor();
            let middle = ((three - high * 65536.0) / 256.0).floor();
            let low = three - high * 65536.0 - middle * 256.0;
            let read = [high, middle, low][i % 3] / 255.0;
            assert!((read - value).abs() < 1e-6, "{i}: {read} for {value}");
        }
    }

    #[test]
    fn a_swipe_moves_once_however_far_it_glides() {
        let swipe = Cell::new(Swipe::default());
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        // Short of the travel, nothing; then one step, and none for the
        // glide that follows.
        assert_eq!(swiped(&swipe, 15.0, at(0)), 0);
        assert_eq!(swiped(&swipe, 30.0, at(16)), 1);
        for frame in 2..40 {
            assert_eq!(swiped(&swipe, 25.0, at(frame * 16)), 0);
        }
        // After a pause, a swipe the other way steps back.
        assert_eq!(swiped(&swipe, -50.0, at(40 * 16 + 400)), -1);
        assert_eq!(direction(3.0), 1);
        assert_eq!(direction(0.0), 0);
    }
}
