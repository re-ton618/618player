//! The Visualizer tab: what plays, drawn as it sounds, in one of a few
//! styles ([`Style`]). A scroll over the tab moves to the next or the one
//! before, its name showing a moment at the top. As the tab opens, a
//! notice under the name says so for a few seconds, or until the first
//! scroll.
//!
//! Each style is a module of its own under [`styles`], with all that is
//! its alone; nothing here knows one from another. The GPU draws it where
//! the platform has one ([`shaders_available`]): a WGSL shader per style
//! that colors every pixel ([`shader`]). A machine without one (or a
//! shader that fails to compile) gets a simpler picture of the same drawn
//! on a canvas by the CPU ([`canvas`]).
//!
//! While the tab shows, the output keeps what it plays ([`tap`]); each
//! display frame takes the newest of it through the analysis
//! ([`Analyzer`]). With nothing playing the picture comes to rest: most
//! styles then stand as silence draws them, and nothing is drawn again
//! until something plays; a few go on moving, barely, by its clocks
//! ([`styles::Design::idles`]).

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use nsh_base::theme;
use nsh_core::prelude::*;
use nsh_core::WheelEvent;

use crate::app::store::store;
use crate::app::visualizer::{Analyzer, Picture, Style, WINDOW};
use crate::audio::tap;
use crate::ui::caption;

mod canvas;
mod shader;
mod styles;

use styles::design;

/// At rest, how often to look for something playing.
const IDLE_POLL: Duration = Duration::from_millis(120);
/// After the output last played something, how long what it played still
/// counts as playing: its callback may not run every display frame.
const STILL_FRESH: Duration = Duration::from_millis(100);
/// The longest step the analysis takes: after a stall, no jump.
const LONGEST_STEP: f32 = 0.1;
/// A touchpad's travel, in points, that moves to another style, once a
/// swipe; the pause that ends a swipe, its glide included.
const SWIPE: f32 = 40.0;
const SWIPE_PAUSE: Duration = Duration::from_millis(250);
/// A style's name at the top after a scroll: shown this long, then fading
/// this many milliseconds; inset, its dots over its text.
const TOAST_SHOWN: Duration = Duration::from_millis(1400);
/// How to move between the styles, under the name as the tab opens: shown
/// this long, then fading as the name does.
const HINT_SHOWN: Duration = Duration::from_secs(5);
const HINT: &str = "Scroll to see different styles";
const TOAST_FADE_MS: f32 = 400.0;
const TOAST_INSET: f32 = 12.0;
const TOAST_PADDING_X: f32 = 12.0;
const TOAST_PADDING_Y: f32 = 6.0;
const TOAST_GAP: f32 = 4.0;
const TOAST_TEXT_SIZE: f32 = 12.0;
const DOT: f32 = 4.0;
const DOT_GAP: f32 = 4.0;

pub(super) fn visualizer() -> impl IntoElement {
    let picture = signal(Picture::default());
    // The style's name shows as the tab opens, and after each scroll.
    let named_until = signal(Some(Instant::now() + TOAST_SHOWN));
    let style = signal(Style::saved());
    // How to move to another, only as the tab opens, until the first scroll.
    let hinted = signal(true);
    listen(picture, style, named_until);
    spawn(async move {
        timer(HINT_SHOWN).await;
        hinted.set(false);
    });
    let resting = computed(move || picture.with(Picture::at_rest));

    view()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .on_wheel(scroller(style, named_until, hinted))
        .child(dynamic(move || {
            let style = style.get();
            when(shaders_available, move || match shader::program(style) {
                Some(program) => shader::gpu(style, program, picture, resting).into_element(),
                None => canvas::cpu(style, picture).into_element(),
            })
            .otherwise(move || canvas::cpu(style, picture).into_element())
        }))
        .child(toasts(style, named_until, hinted))
}

/// What a scroll over the tab does: down to the next style, up to the one
/// before, round the ends; a mouse wheel's notch each, a touchpad's swipe
/// once however far it glides. Control + wheel is a zoom or a pinch, not
/// this. The first puts away how to.
fn scroller(
    style: Signal<Style>,
    named_until: Signal<Option<Instant>>,
    hinted: Signal<bool>,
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
            if hinted.get_untracked() {
                hinted.set(false);
            }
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

/// What shows at the top: the style's name, and as the tab opens how to
/// move to another.
fn toasts(
    style: Signal<Style>,
    named_until: Signal<Option<Instant>>,
    hinted: Signal<bool>,
) -> impl IntoElement {
    view()
        .absolute()
        .top(px(TOAST_INSET))
        .left(px(0.0))
        .right(px(0.0))
        .flex_col()
        .items_center()
        .gap(px(TOAST_GAP))
        .child(toast(style, named_until))
        .child(
            pill(move || hinted.get()).child(
                caption(HINT, TOAST_TEXT_SIZE).text_color(move || theme().popover_foreground),
            ),
        )
}

/// The style's name, fading out a moment after a scroll, under dots for
/// where it is among the others: the dots stay put while the name's width
/// changes.
fn toast(style: Signal<Style>, named_until: Signal<Option<Instant>>) -> View {
    let dots = Style::ALL.map(|dot| {
        view().w(px(DOT)).h(px(DOT)).rounded_full().bg(move || {
            if style.get() == dot {
                theme().primary
            } else {
                theme().border
            }
        })
    });
    pill(move || named_until.get().is_some())
        .child(view().flex_row().gap(px(DOT_GAP)).children(dots))
        .child(
            caption(
                move || SharedString::from(style.get().label()),
                TOAST_TEXT_SIZE,
            )
            .text_color(move || theme().popover_foreground),
        )
}

/// A notice at the top, there while `shown` and fading out when not.
fn pill(shown: impl Fn() -> bool + 'static) -> View {
    let shown = computed(shown);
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
}

/// Has the output keep what it plays while the tab shows, and steps the
/// analysis with it every display frame. At rest a style that idles is
/// stepped on through the silence, less often; for another it only looks
/// now and then for something playing. Puts away the style's name once
/// its time is up. While the mini player hides the tab it draws nothing.
fn listen(picture: Signal<Picture>, style: Signal<Style>, named_until: Signal<Option<Instant>>) {
    let listener = tap::Listener::new();
    cleanup(move || drop(listener));
    let store = store();
    spawn(async move {
        let mut analyzer = Analyzer::new();
        let mut samples = vec![0.0; WINDOW];
        let mut heard = None;
        let mut played_at = None::<Instant>;
        let mut last = Instant::now();
        loop {
            if store.peek(|model| model.mini.shows()) {
                timer(IDLE_POLL).await;
                continue;
            }
            let resting = picture.with_untracked(Picture::at_rest);
            let idles = design(style.get_untracked()).idles;
            if resting {
                timer(idles.unwrap_or(IDLE_POLL)).await;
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
            if resting && !fresh && idles.is_none() {
                continue;
            }
            let news = fresh.then_some(usize::try_from(news).unwrap_or(WINDOW));
            picture.set(*analyzer.step(&samples, taken.rate, news, step));
        }
    });
}

/// `color` in the appearance the app is drawn in.
fn resolved(color: AdaptiveColor) -> Hsla {
    if dark() {
        color.dark
    } else {
        color.light
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
