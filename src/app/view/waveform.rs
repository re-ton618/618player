//! The seek bar drawn as the shape of the track's sound: a row of bars,
//! each as tall as its stretch of the track is loud, those already played
//! in the theme's accent and the rest muted. Only a picture: the slider
//! over it takes the presses and the drags, as it does over a line.

use std::rc::Rc;

use nsh_base::theme;
use nsh_core::prelude::*;

use crate::audio::waveform::Shape;

/// A bar and the gap after it, in points.
const BAR_WIDTH: f32 = 2.0;
const BAR_GAP: f32 = 1.0;
/// The least a bar is tall: silence is still a line to press on.
const LEAST_HEIGHT: f32 = 1.0;
/// How much of the theme's muted text color the bars yet to play are.
const UNPLAYED_ALPHA: f32 = 0.45;
/// The quietest sound the loudest bar is scaled to fill the height: a
/// file of near silence is drawn flat, not as its noise.
const QUIETEST_FULL: f32 = 0.02;

/// How tall each of `count` bars is, from 0 to 1 of the room there is,
/// when they show all of `levels` side by side: a bar is as loud as the
/// loudest of the levels it covers (the nearest one, where there are more
/// bars than levels), and the loudest bar of a track fills the height.
fn bars(levels: &[u16], count: usize) -> Vec<f32> {
    if levels.is_empty() || count == 0 {
        return Vec::new();
    }
    let loudest = levels.iter().copied().max().unwrap_or(0);
    let full = (f32::from(loudest) / f32::from(u16::MAX)).max(QUIETEST_FULL);
    (0..count)
        .map(|bar| {
            let from = bar * levels.len() / count;
            let to = ((bar + 1) * levels.len() / count).clamp(from + 1, levels.len());
            let level = levels[from..to].iter().copied().max().unwrap_or(0);
            (f32::from(level) / f32::from(u16::MAX) / full).min(1.0)
        })
        .collect()
}

/// How many bars a bar `width` points wide has room for.
fn bars_in(width: f32) -> usize {
    if width.is_finite() && width >= BAR_WIDTH {
        ((width + BAR_GAP) / (BAR_WIDTH + BAR_GAP)) as usize
    } else {
        0
    }
}

/// `color` in the appearance the app is drawn in.
fn resolved(color: AdaptiveColor) -> Hsla {
    if dark() { color.dark } else { color.light }
}

/// The picture of `shape` over all the room it is given, played as far as
/// `played` tells (0 to 1); nothing while there is no shape.
pub(super) fn wave(
    shape: Memo<Option<Rc<Shape>>>,
    played: impl Fn() -> f32 + 'static,
) -> impl IntoElement {
    let room = signal((0.0_f32, 0.0_f32));
    // The bars change with the track and the width, not with the time.
    let heights = computed(move || {
        let (width, _) = room.get();
        shape.with(|shape| {
            shape
                .as_ref()
                .map_or_else(Vec::new, |shape| bars(shape.levels(), bars_in(width)))
        })
    });
    let step = BAR_WIDTH + BAR_GAP;
    // How many bars are played: those whose middle is before the time.
    // A bar lasts many reports of the time and many moves of a drag, and
    // the bars are drawn again only when this changes.
    let split = computed(move || {
        let (width, _) = room.get();
        let until = played().clamp(0.0, 1.0) * width;
        let count = heights.with(Vec::len);
        (0..count)
            .take_while(|&bar| bar as f32 * step + BAR_WIDTH / 2.0 < until)
            .count()
    });
    view()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(0.0))
        .pointer_events(PointerEvents::None)
        .accessibility_elements_hidden(true)
        .on_layout(move |frame: &Bounds<Points>| {
            room.set((frame.size.width.0, frame.size.height.0));
        })
        .child(
            canvas(move || {
                let accent = resolved(theme().primary);
                let rest = Hsla {
                    a: UNPLAYED_ALPHA,
                    ..resolved(theme().muted_foreground)
                };
                let (_, height) = room.get();
                heights.with(|heights| {
                    let mut painter = Painter::new();
                    if heights.is_empty() || height <= 0.0 {
                        return painter;
                    }
                    let split = split.get().min(heights.len());
                    // The played bars, then the rest: two changes of color.
                    for (color, bars) in [(accent, 0..split), (rest, split..heights.len())] {
                        if bars.is_empty() {
                            continue;
                        }
                        painter = painter.fill_color(color);
                        for bar in bars {
                            let tall = (heights[bar] * height).max(LEAST_HEIGHT);
                            painter = painter.fill_rect(
                                px(bar as f32 * step),
                                px((height - tall) / 2.0),
                                px(BAR_WIDTH),
                                px(tall),
                            );
                        }
                    }
                    painter
                })
            })
            .flex_1(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bars_are_as_many_as_fit_whatever_the_levels() {
        let levels: Vec<u16> = (0..1024).collect();
        for count in [1, 7, 300, 1024, 1025, 5000] {
            assert_eq!(bars(&levels, count).len(), count, "{count} bars");
        }
        assert!(bars(&levels, 0).is_empty());
        assert!(bars(&[], 300).is_empty());

        assert_eq!(bars_in(0.0), 0);
        assert_eq!(bars_in(1.9), 0);
        assert_eq!(bars_in(2.0), 1);
        assert_eq!(bars_in(4.9), 1);
        assert_eq!(bars_in(5.0), 2);
        assert_eq!(bars_in(300.0), 100);
        assert_eq!(bars_in(f32::NAN), 0);
        assert_eq!(bars_in(-5.0), 0);
    }

    #[test]
    fn a_bar_is_as_loud_as_the_loudest_it_covers_and_the_loudest_fills() {
        // A click in silence is not lost between two bars.
        let mut levels = vec![0_u16; 1024];
        levels[517] = 30_000;
        let drawn = bars(&levels, 100);
        let loud: Vec<usize> = (0..100).filter(|&bar| drawn[bar] > 0.0).collect();
        assert_eq!(loud, [50]);
        assert_eq!(drawn[50], 1.0);

        // Half as loud is half as tall, whatever the loudest is.
        let levels: Vec<u16> = (0..1024)
            .map(|at| if at < 512 { 4_000 } else { 8_000 })
            .collect();
        let drawn = bars(&levels, 4);
        assert_eq!(drawn, [0.5, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn more_bars_than_levels_repeat_the_nearest_level() {
        let drawn = bars(&[10_000, 20_000], 6);
        assert_eq!(drawn, [0.5, 0.5, 0.5, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn near_silence_is_drawn_flat() {
        // The noise of a silent file does not fill the bar.
        let drawn = bars(&[0, 3, 1, 2], 4);
        assert!(drawn.iter().all(|&tall| tall < 0.01), "{drawn:?}");
        assert!(bars(&[0; 8], 4).iter().all(|&tall| tall == 0.0));
    }
}
