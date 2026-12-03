//! The Equalizer tab: whether the equalizer plays, whether its bands or
//! its filters do, the preset it sounds as, the curve that makes, drawn;
//! then how many bands it has, a
//! fader for the preamp and one a band, the bass and the treble, or the
//! preamp and the parametric filters, each a row that opens on its
//! settings; then the balance, the compressor, what keeps it from
//! clipping, and the presets the user keeps.

use std::rc::Rc;

use nsh_base::{button, input, slider, theme, ButtonElement, SliderScale, SliderValue};
use nsh_core::geometry::Axis;
use nsh_core::prelude::*;

use crate::app::equalizer::{
    along, built_in_names, response, Compression, Filter, FilterKind, Layout, Response, ATTACKS,
    MOST_BALANCE, MOST_FILTERS, MOST_GAIN, NAME_LENGTH, PREAMPS, RATIOS, RELEASES, THRESHOLDS,
};
use crate::app::store::{store, Store};
use crate::app::Message;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{
    self, bar_menu, caption, chrome_button, chrome_text_button, label_column_row, menu_divider,
    menu_row, section_title, Icon, Tone, LABEL_COLUMN_WIDTH,
};

/// The faders' block, its bottom line included, and its inset above and
/// below them.
const FADERS_HEIGHT: f32 = 220.0 + CHROME_BORDER_WIDTH;
const FADERS_PADDING: f32 = 10.0;
/// Between a fader's gain, its slider and its tag.
const FADER_GAP: f32 = 8.0;
/// The preamp's fader. The bands' share the rest of the width: always up
/// to [`MOST_SHARING`] of them, and more while each has at least
/// [`NARROW_FADER_WIDTH`]; with less room than that, they are that wide
/// each and scroll sideways.
const PREAMP_WIDTH: f32 = 44.0;
const MOST_SHARING: usize = 15;
const NARROW_FADER_WIDTH: f32 = 34.0;
const SLIDER_WIDTH: f32 = 16.0;
const THUMB_HEIGHT: f32 = 3.0;
/// What a fader fills under its thumb: half of its color.
const FILL_OPACITY: f32 = 0.5;
/// A fader moves in halves of a dB, the balance five percent at a time.
const STEP_DB: f64 = 0.5;
const BALANCE_STEP: f64 = 5.0;
/// The compressor's threshold moves a dB at a time, its ratio in halves,
/// its attack a millisecond and its release ten.
const THRESHOLD_STEP: f64 = 1.0;
const RATIO_STEP: f64 = 0.5;
const ATTACK_STEP: f64 = 1.0;
const RELEASE_STEP: f64 = 10.0;
/// The cell that tells what a row's slider is at.
const READING_WIDTH: f32 = 84.0;
const GAIN_TEXT_SIZE: f32 = 9.0;
const TAG_TEXT_SIZE: f32 = 9.0;
const TAG_LETTER_SPACING: f32 = 0.8;
const CELL_PADDING: f32 = 10.0;
const CELL_TEXT_SIZE: f32 = 11.0;
/// A kept preset's row, 28 and its bottom line, as a folder's is.
const KEPT_ROW_HEIGHT: f32 = 28.0 + CHROME_BORDER_WIDTH;
const FORGET_ICON_SIZE: f32 = 10.0;
/// The fill of the kept preset that plays: 10% of the accent.
const CHOSEN_TINT: f32 = 0.1;
/// The curve's plot, and under it the strip that tags its pitches; the
/// block is both and its bottom line.
const PLOT_HEIGHT: f32 = 116.0;
const PITCH_TAGS_HEIGHT: f32 = 16.0;
const CURVE_HEIGHT: f32 = PLOT_HEIGHT + PITCH_TAGS_HEIGHT + CHROME_BORDER_WIDTH;
/// What the plot leaves free above its highest gain and below its lowest,
/// so that a curve that is there is drawn whole.
const PLOT_INSET: f32 = 8.0;
/// How far the plot goes each way, in dB: as far as the bands' faders,
/// or, for a curve that goes past that, as far as a filter does.
const PLOT_RANGES: [f32; 2] = [12.0, 24.0];
/// The pitches the plot has a line at, in Hz, and their tags.
const PLOT_PITCHES: [(f64, &str); 3] = [(100.0, "100"), (1_000.0, "1K"), (10_000.0, "10K")];
/// Between a pitch's line and its tag.
const PITCH_TAG_GAP: f32 = 4.0;
/// The box a gain's tag is centered in beside its line.
const GAIN_TAG_HEIGHT: f32 = 12.0;
/// The curve's line, the dot of a filter on it, and what is under the
/// curve: 15% of its color.
const CURVE_LINE_WIDTH: f32 = 1.5;
const MARK_RADIUS: f32 = 2.5;
const CURVE_FILL_OPACITY: f32 = 0.15;
/// The line of 0 dB: half of the muted text's color.
const LEVEL_LINE_OPACITY: f32 = 0.5;

/// A filter's row, as tall as a kept preset's; the cell that numbers it,
/// and the two cells that switch it on and off.
const FILTER_ROW_HEIGHT: f32 = KEPT_ROW_HEIGHT;
const FILTER_NUMBER_WIDTH: f32 = 34.0;
const FILTER_SWITCH_WIDTH: f32 = 88.0;
/// A filter's gain and the filters' preamp move in tenths of a dB, as a
/// filter list gives them;
/// its frequency in whole Hz and its Q in hundredths along their sliders,
/// which then keep to round values ([`round_hz`], [`round_q`]).
const FILTER_STEP_DB: f64 = 0.1;
const HZ_STEP: f64 = 1.0;
const Q_STEP: f64 = 0.01;

/// The Equalizer tab, a column that scrolls when it does not fit: the
/// switch, the preset, how many bands there are, the faders, the tone
/// (bass, treble, balance), the
/// compressor, the level (headroom, limiter), then the presets the user
/// keeps under the field that names one. Every block owns the line under
/// it.
pub(super) fn equalizer() -> impl IntoElement {
    let store = store();
    let border = move || theme().border;
    let enabled = store.select(|model| model.equalizer.enabled());
    let parametric = store.select(|model| model.equalizer.parametric());
    let graphic = computed(move || !parametric.get());
    let headroom = store.select(|model| model.equalizer.headroom());
    let lowered = store
        .select(|model| SharedString::from(format!("{} dB", shown(-model.equalizer.lowered()))));
    let layout = store.select(|model| model.equalizer.layout());
    let limiter = store.select(|model| model.equalizer.limiter());
    let bass = store.select(|model| model.equalizer.bass());
    let treble = store.select(|model| model.equalizer.treble());
    let balance = store.select(|model| model.equalizer.balance());
    let kept = store.select(|model| kept_names(&model.equalizer));
    let none_kept = store.select(|model| model.equalizer.kept().is_empty());
    let most_gain = f64::from(MOST_GAIN) / 10.0;
    let decibels =
        |gain: Memo<i16>| computed(move || SharedString::from(format!("{} dB", shown(gain.get()))));

    let power = move |label, on: bool| {
        ui::choice(
            label,
            move || enabled.get() == on,
            move || store.dispatch(Message::EqualizerChosen(on)),
        )
        .border_l_1()
        .border_color(border)
    };
    let mode = move |label, filters: bool| {
        ui::choice(
            label,
            move || parametric.get() == filters,
            move || store.dispatch(Message::EqualizerModeChosen(filters)),
        )
        .border_l_1()
        .border_color(border)
    };
    let room = move |label, on: bool| {
        ui::choice(
            label,
            move || headroom.get() == on,
            move || store.dispatch(Message::EqualizerHeadroomChosen(on)),
        )
        .border_l_1()
        .border_color(border)
    };

    let bands = move |chosen: Layout| {
        ui::choice(
            band_count(chosen),
            move || layout.get() == chosen,
            move || store.dispatch(Message::EqualizerLayoutChosen(chosen)),
        )
        .border_l_1()
        .border_color(border)
    };
    let limit = move |label, on: bool| {
        ui::choice(
            label,
            move || limiter.get() == on,
            move || store.dispatch(Message::EqualizerLimiterChosen(on)),
        )
        .border_l_1()
        .border_color(border)
    };
    // The bass and the treble are the bands': they show while those play.
    let ends = move || {
        view()
            .w_full()
            .child(slider_row(
                store,
                Slide {
                    name: "Bass",
                    range: (-most_gain, most_gain),
                    step: STEP_DB,
                    filled: true,
                    spread: SliderScale::Linear,
                },
                enabled,
                move || f64::from(bass.get()) / 10.0,
                decibels(bass),
                |db| Message::EqualizerBassChanged((db * 10.0).round() as i16),
            ))
            .child(slider_row(
                store,
                Slide {
                    name: "Treble",
                    range: (-most_gain, most_gain),
                    step: STEP_DB,
                    filled: true,
                    spread: SliderScale::Linear,
                },
                enabled,
                move || f64::from(treble.get()) / 10.0,
                decibels(treble),
                |db| Message::EqualizerTrebleChanged((db * 10.0).round() as i16),
            ))
    };
    let tone = view()
        .w_full()
        .child(section_title("Tone"))
        .child(when(graphic, ends))
        .child(slider_row(
            store,
            Slide {
                name: "Balance",
                range: (-f64::from(MOST_BALANCE), f64::from(MOST_BALANCE)),
                step: BALANCE_STEP,
                filled: false,
                spread: SliderScale::Linear,
            },
            enabled,
            move || f64::from(balance.get()),
            computed(move || leaning(balance.get())),
            |percent| Message::EqualizerBalanceChanged(percent.round() as i8),
        ));

    let page = view()
        .w_full()
        .child(
            label_column_row("Equalizer")
                .child(power("Off", false))
                .child(power("On", true)),
        )
        .child(
            label_column_row("Mode")
                .child(mode("Graphic", false))
                .child(mode("Parametric", true)),
        )
        .child(preset_row(store))
        .child(response_curve(store))
        .child(when(graphic, move || {
            view()
                .w_full()
                .child(label_column_row("Bands").children(Layout::ALL.map(bands)))
                .child(faders(store))
        }))
        .child(when(parametric, move || filters(store)))
        .child(tone)
        .child(compressor(store))
        .child(section_title("Level"))
        .child(
            label_column_row("Headroom")
                .child(value(lowered))
                .child(room("Off", false))
                .child(room("On", true)),
        )
        .child(
            label_column_row("Limiter")
                .child(limit("Off", false))
                .child(limit("On", true)),
        )
        .child(section_title("Your presets"))
        .child(keep_row(store))
        .child(when(none_kept, move || {
            ui::strip("Name the sound as it is set to keep it as a preset.")
                .border_b_1()
                .border_color(border)
        }))
        .child(each(
            kept,
            |name: &SharedString| name.clone(),
            move |name, _| kept_row(store, name.get_untracked()),
        ));

    scroll().flex_1().min_h(px(0.0)).child(page)
}

/// The names of the presets the user kept.
fn kept_names(equalizer: &crate::app::equalizer::State) -> Vec<SharedString> {
    equalizer
        .kept()
        .iter()
        .map(|preset| preset.name.clone())
        .collect()
}

/// A cell that tells a value: it fills what the row's other cells leave.
fn value(shown: Memo<SharedString>) -> View {
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .px(px(CELL_PADDING))
        .justify_center()
        .border_l_1()
        .border_color(move || theme().border)
        .child(
            text(shown)
                .text_size(px(CELL_TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums(),
        )
}

/// The preset the equalizer sounds as (`Custom` when it is none of them),
/// the cell whose menu chooses one, the app's then the user's, and the
/// cell that brings what plays back to rest: every band and the preamp,
/// or the preamp and every filter, which goes.
fn preset_row(store: Store) -> View {
    let border = move || theme().border;
    let preset = store.select(|model| {
        model
            .equalizer
            .preset()
            .unwrap_or_else(|| SharedString::from("Custom"))
    });
    let kept = store.select(|model| kept_names(&model.equalizer));
    let choose = move |name: SharedString| store.dispatch(Message::EqualizerPresetChosen(name));

    let trigger = view()
        .group()
        .h_full()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .px(px(CELL_PADDING))
        .border_l_1()
        .border_color(border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .role(AccessibilityRole::Button)
        .label("Choose a preset")
        .child(
            text("Presets")
                .text_size(px(CELL_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        );
    let built_in: Vec<_> = built_in_names()
        .map(|name| menu_row(name, move || choose(SharedString::from(name))))
        .collect();
    let menu = bar_menu(trigger)
        .children(built_in)
        .child(when(
            move || kept.with(|kept| !kept.is_empty()),
            menu_divider,
        ))
        .child(each(
            kept,
            |name: &SharedString| name.clone(),
            move |name, _| {
                let name = name.get_untracked();
                menu_row(name.clone(), move || choose(name.clone()))
            },
        ));

    label_column_row("Preset")
        .child(value(preset))
        .child(menu)
        .child(
            ui::button("Reset", move || store.dispatch(Message::EqualizerReset))
                .border_l_1()
                .border_color(border),
        )
}

/// Where the curve is drawn: as wide and as tall as its plot, in points,
/// and as far each way as it goes, in dB.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plot {
    width: f32,
    height: f32,
    range: f32,
}

impl Plot {
    /// The plot of `width` that holds `response`: the first of
    /// [`PLOT_RANGES`] the whole curve is within, or the last.
    fn of(response: &Response, width: f32) -> Self {
        let farthest = response
            .points
            .iter()
            .fold(0.0_f32, |farthest, (_, db)| farthest.max(db.abs()));
        let [.., widest] = PLOT_RANGES;
        let fits = PLOT_RANGES.into_iter().find(|range| farthest <= *range);
        Self {
            width,
            height: PLOT_HEIGHT,
            range: fits.unwrap_or(widest),
        }
    }

    /// Where a pitch `along` the plot's pitches (0 to 1) is, from its left.
    fn x(&self, along: f32) -> f32 {
        along * self.width
    }

    /// Where a gain of `db` is, from the plot's top; one past its range
    /// is at its edge.
    fn y(&self, db: f32) -> f32 {
        let share = (self.range - db.clamp(-self.range, self.range)) / (2.0 * self.range);
        PLOT_INSET + share * (self.height - 2.0 * PLOT_INSET)
    }

    /// The gains the plot has a line at, high to low: half of its range
    /// each way, and 0.
    fn gains(&self) -> [f32; 3] {
        [self.range / 2.0, 0.0, -self.range / 2.0]
    }
}

/// The curve of what plays, drawn: the gains its lines are at in the
/// rows' name column, then the plot over the tags of its pitches. It is
/// the curve that is set, drawn muted while the equalizer is off, as the
/// faders are. Its 0 dB is the level: the preamp and the headroom move
/// that, not the curve.
fn response_curve(store: Store) -> View {
    let border = move || theme().border;
    let enabled = store.select(|model| model.equalizer.enabled());
    // Measured again only when the bands or the filters that play change.
    let shape = store.select(|model| model.equalizer.shape());
    let curve = computed(move || response(&shape.get()));
    let range = computed(move || curve.with(|curve| Plot::of(curve, 0.0).range));
    let width = signal(0.0_f32);

    let gain_tag = move |line: usize| {
        // Where a line is does not move with the range: only its tag does.
        let rest = Plot::of(&Response::default(), 0.0);
        let top = rest.y(rest.gains()[line]);
        let tagged = move || {
            let plot = Plot {
                range: range.get(),
                ..rest
            };
            gain_tagged(plot.gains()[line])
        };
        view()
            .absolute()
            .top(px(top - GAIN_TAG_HEIGHT / 2.0))
            .left(px(0.0))
            .right(px(0.0))
            .h(px(GAIN_TAG_HEIGHT))
            .px(px(CELL_PADDING))
            .items_end()
            .justify_center()
            .child(
                caption(tagged, TAG_TEXT_SIZE)
                    .tabular_nums()
                    .text_color(move || theme().muted_foreground),
            )
    };
    // The strip under the plot, cut where the plot's lines are: each
    // pitch's tag starts the part its line starts.
    let mut edges: Vec<f32> = PLOT_PITCHES.iter().map(|(hz, _)| along(*hz)).collect();
    edges.insert(0, 0.0);
    edges.push(1.0);
    let tags = [""]
        .into_iter()
        .chain(PLOT_PITCHES.iter().map(|(_, tag)| *tag));
    let parts: Vec<View> = tags
        .zip(edges.windows(2))
        .map(|(tag, edge)| {
            view()
                .w(px(0.0))
                .flex_grow(edge[1] - edge[0])
                .h_full()
                .pl(px(PITCH_TAG_GAP))
                .justify_center()
                .child(
                    caption(tag, TAG_TEXT_SIZE)
                        .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                        .text_color(move || theme().muted_foreground),
                )
        })
        .collect();

    let drawn = canvas(move || {
        let ink = if enabled.get() {
            color(theme().primary)
        } else {
            color(theme().muted_foreground)
        };
        let lines = color(theme().border);
        let level = color(theme().muted_foreground.opacity(LEVEL_LINE_OPACITY));
        let width = width.get();
        if width <= 0.0 {
            return Painter::new();
        }
        curve.with(|curve| {
            draw(
                Painter::new(),
                curve,
                Plot::of(curve, width),
                [ink, lines, level],
            )
        })
    });

    view()
        .w_full()
        .h(px(CURVE_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .label("Response curve")
        .child(
            view()
                .w(px(LABEL_COLUMN_WIDTH))
                .h_full()
                .flex_shrink_0()
                .children([gain_tag(0), gain_tag(1), gain_tag(2)]),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .border_l_1()
                .border_color(border)
                .child(
                    view()
                        .w_full()
                        .h(px(PLOT_HEIGHT))
                        .flex_shrink_0()
                        .on_layout(move |frame: &Bounds<Points>| {
                            let wide = frame.size.width.0;
                            if width.get_untracked() != wide {
                                width.set(wide);
                            }
                        })
                        .child(drawn.flex_1()),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(PITCH_TAGS_HEIGHT))
                        .flex_shrink_0()
                        .flex_row()
                        .children(parts),
                ),
        )
}

/// Draws `curve` on `plot`: the lines of its gains and its pitches, the
/// line of 0 dB over them, what is between that and the curve filled
/// faintly, the curve, and a dot where each filter sits on it. The colors
/// are the curve's, the lines' and the 0 dB line's.
fn draw(
    mut painter: Painter,
    curve: &Response,
    plot: Plot,
    [ink, lines, level]: [Hsla; 3],
) -> Painter {
    let [above, rest, below] = plot.gains().map(|db| plot.y(db));
    painter = painter.fill_color(lines);
    for y in [above, below] {
        painter = painter.fill_rect(0.0, y - 0.5, plot.width, 1.0);
    }
    for (hz, _) in PLOT_PITCHES {
        painter = painter.fill_rect(plot.x(along(hz)) - 0.5, 0.0, 1.0, plot.height);
    }
    painter = painter
        .fill_color(level)
        .fill_rect(0.0, rest - 0.5, plot.width, 1.0);
    let path = path_of(curve, plot);
    let (Some(first), Some(last)) = (path.first().copied(), path.last().copied()) else {
        return painter;
    };

    painter = painter.begin_path().move_to(first.0, rest);
    for (x, y) in &path {
        painter = painter.line_to(*x, *y);
    }
    painter = painter
        .line_to(last.0, rest)
        .close_path()
        .fill_color(ink.opacity(CURVE_FILL_OPACITY))
        .fill()
        .begin_path()
        .move_to(first.0, first.1);
    for (x, y) in &path[1..] {
        painter = painter.line_to(*x, *y);
    }
    painter = painter
        .stroke_color(ink)
        .line_width(CURVE_LINE_WIDTH)
        .stroke()
        .fill_color(ink);
    for (place, db) in &curve.marks {
        painter = painter
            .begin_path()
            .arc(
                plot.x(*place),
                plot.y(*db),
                MARK_RADIUS,
                0.0,
                std::f32::consts::TAU,
            )
            .fill();
    }
    painter
}

/// Where `curve`'s points are on `plot`, left to right.
fn path_of(curve: &Response, plot: Plot) -> Vec<(f32, f32)> {
    curve
        .points
        .iter()
        .map(|(place, db)| (plot.x(*place), plot.y(*db)))
        .collect()
}

/// A gain of whole `db` as the plot tags its line: `+6`, `0`, `−12`.
fn gain_tagged(db: f32) -> SharedString {
    let whole = db.round() as i32;
    let sign = match whole {
        0 => "",
        1.. => "+",
        _ => "\u{2212}",
    };
    SharedString::from(format!("{sign}{}", whole.unsigned_abs()))
}

/// The faders: the preamp's with its right edge, then one a band of the
/// layout, low to high, made again when there are other bands.
fn faders(store: Store) -> View {
    let border = move || theme().border;
    let enabled = store.select(|model| model.equalizer.enabled());
    let preamp = store.select(|model| model.equalizer.preamp());
    let layout = store.select(|model| model.equalizer.layout());
    // How wide the room the bands' faders have is, and whether they all
    // fit in it side by side.
    let room = signal(0.0_f32);
    let sharing = computed(move || {
        let count = layout.get().count();
        count <= MOST_SHARING || room.get() >= count as f32 * NARROW_FADER_WIDTH
    });

    view()
        .w_full()
        .h(px(FADERS_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .child(
            fader(
                store,
                enabled,
                Fader {
                    tag: SharedString::from("PRE"),
                    name: SharedString::from("Preamp"),
                    width: Some(PREAMP_WIDTH),
                },
                preamp,
                Message::EqualizerPreampChanged,
            )
            .border_r_1()
            .border_color(border),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .on_layout(move |frame: &Bounds<Points>| {
                    let width = frame.size.width.0;
                    if room.get_untracked() != width {
                        room.set(width);
                    }
                })
                .child(dynamic(move || {
                    band_faders(store, enabled, layout.get(), sharing.get())
                })),
        )
}

/// The faders of `layout`'s bands, filling what the preamp's leaves:
/// `sharing` the width, or each as wide as a fader needs, in a row that
/// scrolls sideways.
fn band_faders(store: Store, enabled: Memo<bool>, layout: Layout, sharing: bool) -> AnyElement {
    let width = (!sharing).then_some(NARROW_FADER_WIDTH);
    let bands: Vec<_> = layout
        .frequencies()
        .iter()
        .enumerate()
        .map(|(band, &hz)| {
            let gain = store.select(move |model| model.equalizer.band(band));
            fader(
                store,
                enabled,
                Fader {
                    tag: tag(layout, hz),
                    name: spoken(hz),
                    width,
                },
                gain,
                move |gain| Message::EqualizerBandChanged(band, gain),
            )
        })
        .collect();
    let row = view().h_full().flex_row().children(bands);
    match width {
        Some(_) => scroll()
            .horizontal()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(row)
            .into_element(),
        None => row.flex_1().min_h(px(0.0)).w_full().into_element(),
    }
}

/// What tells a fader from the others: the tag under it, what a screen
/// reader says for it, and how wide it is when it does not share the
/// width with the others.
struct Fader {
    tag: SharedString,
    name: SharedString,
    width: Option<f32>,
}

/// A fader: its gain over a vertical slider over its tag. It moves while
/// the equalizer is off too, drawn muted: the sound is set, then heard.
/// Every move is `changed`'s message; the end of one keeps the sound.
fn fader(
    store: Store,
    enabled: Memo<bool>,
    fader: Fader,
    gain: Memo<i16>,
    changed: impl Fn(i16) -> Message + 'static,
) -> View {
    let Fader { tag, name, width } = fader;
    let most = f64::from(MOST_GAIN) / 10.0;
    let lit = move || {
        if enabled.get() {
            theme().primary
        } else {
            theme().muted_foreground
        }
    };
    let control = slider()
        .axis(Axis::Vertical)
        .min(-most)
        .max(most)
        .step(STEP_DB)
        .value(move || Some(SliderValue::Single(f64::from(gain.get()) / 10.0)))
        .on_change(move |value: &SliderValue| {
            if let SliderValue::Single(db) = value {
                store.dispatch(changed((db * 10.0).round() as i16));
            }
        })
        .on_change_end(move |_: &SliderValue| store.dispatch(Message::EqualizerSettled))
        .accessibility_label(name)
        .w(px(SLIDER_WIDTH))
        .flex_1()
        .track_style(|s| s.flex_1().w(px(SLIDER_WIDTH)).items_center())
        .indicator_style(|s| s.flex_1().w(px(3.0)).bg(move || theme().border))
        .range_style(move |s| s.bg(move || lit().opacity(FILL_OPACITY)))
        .thumb_style(move |s| s.w(px(SLIDER_WIDTH)).h(px(THUMB_HEIGHT)).bg(lit));

    let column = view()
        .h_full()
        .items_center()
        .py(px(FADERS_PADDING))
        .gap(px(FADER_GAP));
    let column = match width {
        Some(width) => column.w(px(width)).flex_shrink_0(),
        None => column.flex_1().min_w(px(0.0)),
    };
    column
        .child(
            caption(move || shown(gain.get()), GAIN_TEXT_SIZE)
                .tabular_nums()
                .text_color(move || {
                    if gain.get() == 0 {
                        theme().muted_foreground
                    } else {
                        theme().foreground
                    }
                }),
        )
        .child(control)
        .child(
            caption(tag, TAG_TEXT_SIZE)
                .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                .text_color(move || theme().muted_foreground),
        )
}

/// The compressor: its switch, then a slider for each of what it does.
/// The times spread by orders of magnitude: a millisecond matters among
/// the short ones.
fn compressor(store: Store) -> View {
    let border = move || theme().border;
    let on = store.select(|model| model.equalizer.compressor());
    // Lit while it is heard: the equalizer plays, and it does.
    let heard = store.select(|model| model.equalizer.enabled() && model.equalizer.compressor());
    let compression = store.select(|model| model.equalizer.compression());
    let switch = move |label, chosen: bool| {
        ui::choice(
            label,
            move || on.get() == chosen,
            move || store.dispatch(Message::EqualizerCompressorChosen(chosen)),
        )
        .border_l_1()
        .border_color(border)
    };
    // What the compression is with one of its settings at a slider's value.
    let with = move |set: fn(&mut Compression, f64)| {
        move |value: f64| {
            let mut next = compression.get_untracked();
            set(&mut next, value);
            Message::EqualizerCompressionChanged(next)
        }
    };
    let range = |(least, most): (u16, u16)| (f64::from(least), f64::from(most));

    view()
        .w_full()
        .child(section_title("Compressor"))
        .child(
            label_column_row("Active")
                .child(switch("Off", false))
                .child(switch("On", true)),
        )
        .child(slider_row(
            store,
            Slide {
                name: "Threshold",
                range: (
                    f64::from(THRESHOLDS.0) / 10.0,
                    f64::from(THRESHOLDS.1) / 10.0,
                ),
                step: THRESHOLD_STEP,
                filled: true,
                spread: SliderScale::Linear,
            },
            heard,
            move || f64::from(compression.get().threshold) / 10.0,
            computed(move || {
                SharedString::from(format!("{} dB", shown(compression.get().threshold)))
            }),
            with(|compression, db| compression.threshold = (db * 10.0).round() as i16),
        ))
        .child(slider_row(
            store,
            Slide {
                name: "Ratio",
                range: (f64::from(RATIOS.0) / 10.0, f64::from(RATIOS.1) / 10.0),
                step: RATIO_STEP,
                filled: true,
                spread: SliderScale::Linear,
            },
            heard,
            move || f64::from(compression.get().ratio) / 10.0,
            computed(move || ratio(compression.get().ratio)),
            with(|compression, ratio| compression.ratio = (ratio * 10.0).round() as u16),
        ))
        .child(slider_row(
            store,
            Slide {
                name: "Attack",
                range: range(ATTACKS),
                step: ATTACK_STEP,
                filled: true,
                spread: SliderScale::Logarithmic,
            },
            heard,
            move || f64::from(compression.get().attack),
            computed(move || SharedString::from(format!("{} ms", compression.get().attack))),
            with(|compression, milliseconds| compression.attack = milliseconds.round() as u16),
        ))
        .child(slider_row(
            store,
            Slide {
                name: "Release",
                range: range(RELEASES),
                step: RELEASE_STEP,
                filled: true,
                spread: SliderScale::Logarithmic,
            },
            heard,
            move || f64::from(compression.get().release),
            computed(move || SharedString::from(format!("{} ms", compression.get().release))),
            with(|compression, milliseconds| compression.release = milliseconds.round() as u16),
        ))
}

/// What a [`slider_row`]'s slider is: its name, where it starts and ends,
/// the step it moves in, whether it fills up to its thumb (a gain) or only
/// shows where it is (the balance), and how its values spread along it.
struct Slide {
    name: &'static str,
    range: (f64, f64),
    step: f64,
    filled: bool,
    spread: SliderScale,
}

/// A row whose value is set along a slider: its name, the slider, and the
/// cell that tells what it is at (`reading`). Drawn muted while what it
/// sets is not heard (`enabled`), as the faders are. Every move is
/// `changed`'s message; the end of one keeps the sound.
fn slider_row(
    store: Store,
    slide: Slide,
    enabled: Memo<bool>,
    at: impl Fn() -> f64 + 'static,
    reading: Memo<SharedString>,
    changed: impl Fn(f64) -> Message + 'static,
) -> View {
    let told = text(reading)
        .text_size(px(CELL_TEXT_SIZE))
        .number_of_lines(1)
        .tabular_nums();
    slide_row(store, slide, enabled, at, changed, told)
}

/// A [`slider_row`] whose last cell is a field: it tells the value, and
/// takes one typed in its place, which `typed` makes a message of (none
/// of what is not a value). A typed value is set on Return or when the
/// field is left, and kept at once.
fn typed_slider_row(
    store: Store,
    slide: Slide,
    enabled: Memo<bool>,
    at: impl Fn() -> f64 + 'static,
    reading: Memo<SharedString>,
    changed: impl Fn(f64) -> Message + 'static,
    typed: impl Fn(&str) -> Option<Message> + 'static,
) -> View {
    // What is being typed, until it is set or let go.
    let draft = signal(None::<String>);
    let set: Rc<dyn Fn()> = Rc::new(move || {
        let Some(text) = draft.get_untracked() else {
            return;
        };
        if let Some(message) = typed(&text) {
            store.dispatch(message);
            store.dispatch(Message::EqualizerSettled);
        }
        draft.set(None);
    });
    let left = set.clone();
    let field = input()
        .value(move || draft.get().unwrap_or_else(|| reading.get().to_string()))
        .on_change(move |text: &str| {
            // The value moving under the field is not a key pressed in it.
            if text != reading.get_untracked().as_ref() {
                draft.set(Some(text.to_owned()));
            }
        })
        .on_submit(move |_: &str| set())
        .on_blur(move || left())
        .label(slide.name)
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().background).blend(color(theme().primary.opacity(0.35))))
        .w_full()
        .text_size(px(CELL_TEXT_SIZE))
        .text_color(move || theme().foreground);
    slide_row(store, slide, enabled, at, changed, field)
}

/// What [`slider_row`] and [`typed_slider_row`] share: the name, the
/// slider, and the cell `reading` is in.
fn slide_row(
    store: Store,
    slide: Slide,
    enabled: Memo<bool>,
    at: impl Fn() -> f64 + 'static,
    changed: impl Fn(f64) -> Message + 'static,
    reading: impl IntoElement,
) -> View {
    let border = move || theme().border;
    let Slide {
        name,
        range: (least, most),
        step,
        filled,
        spread,
    } = slide;
    let lit = move || {
        if enabled.get() {
            theme().primary
        } else {
            theme().muted_foreground
        }
    };
    let fill = if filled { FILL_OPACITY } else { 0.0 };
    let control = slider()
        .min(least)
        .max(most)
        .step(step)
        .scale(spread)
        .value(move || Some(SliderValue::Single(at())))
        .on_change(move |value: &SliderValue| {
            if let SliderValue::Single(value) = value {
                store.dispatch(changed(*value));
            }
        })
        .on_change_end(move |_: &SliderValue| store.dispatch(Message::EqualizerSettled))
        .accessibility_label(name)
        .flex_1()
        .min_w(px(0.0))
        .track_style(|s| s.h(px(SLIDER_WIDTH)).justify_center())
        .indicator_style(|s| s.h(px(3.0)).bg(move || theme().border))
        .range_style(move |s| s.bg(move || lit().opacity(fill)))
        .thumb_style(move |s| s.w(px(THUMB_HEIGHT)).h(px(SLIDER_WIDTH)).bg(lit));

    label_column_row(name)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .items_center()
                .px(px(CELL_PADDING))
                .border_l_1()
                .border_color(border)
                .child(control),
        )
        .child(
            view()
                .w(px(READING_WIDTH))
                .h_full()
                .flex_shrink_0()
                .px(px(CELL_PADDING))
                .justify_center()
                .border_l_1()
                .border_color(border)
                .focus_within(|s| s.bg(move || theme().card))
                .child(reading),
        )
}

/// The parametric filters: their preamp, which is not the bands'; the
/// section's title with how many filters there are of how many there may
/// be, the cell that reads a list of them from a file and the one that
/// adds one; what the list last read brought; then a row a filter. One
/// row at a time is open on its filter's settings.
fn filters(store: Store) -> View {
    let border = move || theme().border;
    let enabled = store.select(|model| model.equalizer.enabled());
    let preamp = store.select(|model| model.equalizer.preamp());
    let count = store.select(|model| model.equalizer.filters().len());
    let places = computed(move || (0..count.get()).collect::<Vec<usize>>());
    let none = computed(move || count.get() == 0);
    let full = computed(move || count.get() >= MOST_FILTERS);
    let counted =
        computed(move || SharedString::from(format!("{} of {MOST_FILTERS}", count.get())));
    let notice = store.select(|model| model.equalizer_notice.clone());
    // The filter whose settings show under its row.
    let open = signal(None::<usize>);
    // A new filter opens: it lifts nothing until it is set.
    let add = move || {
        open.set(Some(count.get_untracked()));
        store.dispatch(Message::EqualizerFilterAdded);
    };

    view()
        .w_full()
        .child(typed_slider_row(
            store,
            Slide {
                name: "Preamp",
                range: (f64::from(PREAMPS.0) / 10.0, f64::from(PREAMPS.1) / 10.0),
                step: FILTER_STEP_DB,
                filled: true,
                spread: SliderScale::Linear,
            },
            enabled,
            move || f64::from(preamp.get()) / 10.0,
            computed(move || SharedString::from(format!("{} dB", shown(preamp.get())))),
            |db| Message::EqualizerPreampChanged((db * 10.0).round() as i16),
            |text| {
                let tenths = (typed_number(text)? * 10.0).round();
                let held = tenths.clamp(f64::from(PREAMPS.0), f64::from(PREAMPS.1));
                Some(Message::EqualizerPreampChanged(held as i16))
            },
        ))
        .child(
            section_title("Filters")
                .child(
                    view()
                        .h_full()
                        .flex_shrink_0()
                        .px(px(CELL_PADDING))
                        .justify_center()
                        .child(
                            text(counted)
                                .text_size(px(CELL_TEXT_SIZE))
                                .number_of_lines(1)
                                .tabular_nums()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(
                    chrome_text_button("Import", move || {
                        store.dispatch(Message::EqualizerImportPressed)
                    })
                    .border_l_1()
                    .border_color(border),
                )
                .child(
                    chrome_text_button("Add filter", add)
                        .disabled(full)
                        .border_l_1()
                        .border_color(border),
                ),
        )
        .child(dynamic(move || match notice.get() {
            Some(notice) if notice.warning => ui::warning_strip(notice.said)
                .border_b_1()
                .border_color(border)
                .into_element(),
            Some(notice) => ui::strip(notice.said)
                .border_b_1()
                .border_color(border)
                .into_element(),
            None => view().into_element(),
        }))
        .child(when(none, move || {
            ui::strip(
                "No filters. Add one, or import a list of them: a text file as squig.link, \
                 AutoEq and Equalizer APO write.",
            )
            .border_b_1()
            .border_color(border)
        }))
        .child(each(
            places,
            |place: &usize| *place,
            move |place, _| filter_row(store, place.get_untracked(), open),
        ))
}

/// A filter's row: its number, then what it is (its kind, where it sits,
/// what it lifts by and its Q), a press on which opens its settings under
/// it or closes them; the cells that switch it on and off; and the cell
/// that takes it out. Muted while it lifts nothing, in the accent on a
/// tint of it while it is open.
fn filter_row(store: Store, index: usize, open: Signal<Option<usize>>) -> View {
    let border = move || theme().border;
    let filter = store.select(move |model| model.equalizer.filter(index).unwrap_or_default());
    let opened = computed(move || open.get() == Some(index));
    let ink = move || {
        if opened.get() {
            theme().primary
        } else if filter.get().plays() {
            theme().foreground
        } else {
            theme().muted_foreground
        }
    };
    let cell = move |told: fn(&Filter) -> SharedString| {
        view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .px(px(CELL_PADDING))
            .justify_center()
            .border_l_1()
            .border_color(border)
            .child(
                text(move || told(&filter.get()))
                    .text_size(px(CELL_TEXT_SIZE))
                    .number_of_lines(1)
                    .tabular_nums()
                    .text_color(ink),
            )
    };
    let what: ButtonElement = button()
        .group()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .transition_colors()
        .style_when(opened, |s| {
            s.bg(move || theme().primary.opacity(CHOSEN_TINT))
        })
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .selected(opened)
        .accessibility_label(SharedString::from(format!("Filter {}", index + 1)))
        .on_press(move || {
            open.set((!opened.get_untracked()).then_some(index));
        })
        .child(
            view()
                .w(px(FILTER_NUMBER_WIDTH))
                .h_full()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(
                    caption(SharedString::from((index + 1).to_string()), GAIN_TEXT_SIZE)
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(cell(|filter| SharedString::from(kind_name(filter.kind))))
        .child(cell(|filter| hertz(filter.hz)))
        .child(cell(|filter| {
            SharedString::from(format!("{} dB", shown(filter.gain)))
        }))
        .child(cell(|filter| {
            SharedString::from(format!("Q {}", q_shown(filter.q)))
        }));
    let switch = move |label, on: bool| {
        ui::choice(
            label,
            move || filter.get().on == on,
            move || {
                let next = Filter {
                    on,
                    ..filter.get_untracked()
                };
                store.dispatch(Message::EqualizerFilterChanged(index, next));
                store.dispatch(Message::EqualizerSettled);
            },
        )
        .border_l_1()
        .border_color(border)
    };
    // The rows after it move up a place, and the open one with them.
    let remove = move || {
        open.update(|open| {
            *open = match *open {
                Some(at) if at == index => None,
                Some(at) if at > index => Some(at - 1),
                other => other,
            };
        });
        store.dispatch(Message::EqualizerFilterRemoved(index));
    };

    view()
        .w_full()
        .child(
            view()
                .w_full()
                .h(px(FILTER_ROW_HEIGHT))
                .flex_shrink_0()
                .flex_row()
                .border_b_1()
                .border_color(border)
                .child(what)
                .child(
                    view()
                        .w(px(FILTER_SWITCH_WIDTH))
                        .h_full()
                        .flex_shrink_0()
                        .flex_row()
                        .child(switch("Off", false))
                        .child(switch("On", true)),
                )
                .child(
                    chrome_button(
                        Icon::Close,
                        FORGET_ICON_SIZE,
                        "Remove filter",
                        Tone::Danger,
                        remove,
                    )
                    .w(px(FILTER_ROW_HEIGHT))
                    .border_l_1()
                    .border_color(border),
                ),
        )
        .child(when(opened, move || filter_settings(store, index)))
}

/// A filter's settings: its kind, then a slider and a field each for its
/// frequency, its gain and its Q. The frequency and the Q spread by
/// orders of magnitude, as pitch and width are heard. Lit while the
/// filter is heard: the equalizer plays, and it is on.
fn filter_settings(store: Store, index: usize) -> View {
    let border = move || theme().border;
    let filter = store.select(move |model| model.equalizer.filter(index).unwrap_or_default());
    let heard = store.select(move |model| {
        model.equalizer.enabled()
            && model
                .equalizer
                .filter(index)
                .is_some_and(|filter| filter.on)
    });
    // What the filter is with one of its settings at a value.
    let with = move |set: fn(&mut Filter, f64)| {
        move |value: f64| {
            let mut next = filter.get_untracked();
            set(&mut next, value);
            Message::EqualizerFilterChanged(index, next)
        }
    };
    // The same, of a value typed in a field: held to the setting's range.
    let typed = move |read: fn(&str) -> Option<f64>, set: fn(&mut Filter, f64)| {
        move |text: &str| read(text).map(with(set))
    };
    let kind = move |kind: FilterKind| {
        ui::choice(
            kind_name(kind),
            move || filter.get().kind == kind,
            move || {
                let next = Filter {
                    kind,
                    ..filter.get_untracked()
                };
                store.dispatch(Message::EqualizerFilterChanged(index, next));
                store.dispatch(Message::EqualizerSettled);
            },
        )
        .border_l_1()
        .border_color(border)
    };
    let most_gain = f64::from(Filter::MOST_GAIN) / 10.0;

    view()
        .w_full()
        .child(label_column_row("Type").children(FilterKind::ALL.map(kind)))
        .child(typed_slider_row(
            store,
            Slide {
                name: "Frequency",
                range: (f64::from(Filter::HZ.0), f64::from(Filter::HZ.1)),
                step: HZ_STEP,
                filled: false,
                spread: SliderScale::Logarithmic,
            },
            heard,
            move || f64::from(filter.get().hz),
            computed(move || hertz(filter.get().hz)),
            with(|filter, hz| filter.hz = round_hz(hz)),
            typed(typed_hz, |filter, hz| filter.hz = held(hz, Filter::HZ)),
        ))
        .child(typed_slider_row(
            store,
            Slide {
                name: "Gain",
                range: (-most_gain, most_gain),
                step: FILTER_STEP_DB,
                filled: true,
                spread: SliderScale::Linear,
            },
            heard,
            move || f64::from(filter.get().gain) / 10.0,
            computed(move || SharedString::from(format!("{} dB", shown(filter.get().gain)))),
            with(|filter, db| filter.gain = (db * 10.0).round() as i16),
            typed(typed_number, |filter, db| {
                let most = f64::from(Filter::MOST_GAIN);
                filter.gain = (db * 10.0).round().clamp(-most, most) as i16;
            }),
        ))
        .child(typed_slider_row(
            store,
            Slide {
                name: "Q",
                range: (
                    f64::from(Filter::Q.0) / 1_000.0,
                    f64::from(Filter::Q.1) / 1_000.0,
                ),
                step: Q_STEP,
                filled: false,
                spread: SliderScale::Logarithmic,
            },
            heard,
            move || f64::from(filter.get().q) / 1_000.0,
            computed(move || q_shown(filter.get().q)),
            with(|filter, q| filter.q = round_q(q)),
            typed(typed_number, |filter, q| {
                filter.q = held(q * 1_000.0, Filter::Q)
            }),
        ))
}

/// The field that names the sound as it is set, and the cell that keeps
/// it under that name; Return in the field keeps it too.
fn keep_row(store: Store) -> View {
    let border = move || theme().border;
    let name = signal(String::new());
    let nameless = computed(move || name.with(|name| name.trim().is_empty()));
    let keep = move || {
        let kept = name.get_untracked();
        if !kept.trim().is_empty() {
            store.dispatch(Message::EqualizerPresetKept(kept));
            name.set(String::new());
        }
    };

    let field = input()
        .value(name)
        .on_change(move |text: &str| name.set(text.to_owned()))
        .on_submit(move |_: &str| keep())
        .max_length(NAME_LENGTH as u32)
        .placeholder("Preset name")
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().background).blend(color(theme().primary.opacity(0.35))))
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(CELL_TEXT_SIZE))
        .text_color(move || theme().foreground);

    view()
        .w_full()
        .h(px(ui::ROW_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .items_center()
                .px(px(CELL_PADDING))
                .focus_within(|s| s.bg(move || theme().card))
                .child(field),
        )
        .child(
            ui::button("Save", keep)
                .disabled(nameless)
                .border_l_1()
                .border_color(border),
        )
}

/// A kept preset: its name, a press on which gives the equalizer its
/// sound, in the accent on a tint of it while it is the one that plays;
/// and the cell that lets it go.
fn kept_row(store: Store, name: SharedString) -> View {
    let border = move || theme().border;
    let chosen = {
        let name = name.clone();
        store.select(move |model| model.equalizer.preset().as_ref() == Some(&name))
    };
    let choose = {
        let name = name.clone();
        move || store.dispatch(Message::EqualizerPresetChosen(name.clone()))
    };
    let forget = {
        let name = name.clone();
        move || store.dispatch(Message::EqualizerPresetForgotten(name.clone()))
    };

    let preset: ButtonElement = button()
        .group()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .px(px(CELL_PADDING))
        .transition_colors()
        .style_when(chosen, |s| {
            s.bg(move || theme().primary.opacity(CHOSEN_TINT))
        })
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .selected(chosen)
        .accessibility_label(name.clone())
        .on_press(choose)
        .child(
            text(name)
                .text_size(px(CELL_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if chosen.get() {
                        theme().primary
                    } else {
                        theme().foreground
                    }
                }),
        );

    view()
        .w_full()
        .h(px(KEPT_ROW_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .child(preset)
        .child(
            chrome_button(
                Icon::Close,
                FORGET_ICON_SIZE,
                "Delete preset",
                Tone::Danger,
                forget,
            )
            .w(px(KEPT_ROW_HEIGHT))
            .border_l_1()
            .border_color(border),
        )
}

/// A gain of `tenths` of a dB as a fader shows it: `+3.5`, `0`, `−12.0`.
fn shown(tenths: i16) -> SharedString {
    let sign = match tenths {
        0 => return SharedString::from("0"),
        1.. => "+",
        _ => "\u{2212}",
    };
    let size = tenths.unsigned_abs();
    SharedString::from(format!("{sign}{}.{}", size / 10, size % 10))
}

/// What a filter's kind is called.
const fn kind_name(kind: FilterKind) -> &'static str {
    match kind {
        FilterKind::Peak => "Peak",
        FilterKind::LowShelf => "Low shelf",
        FilterKind::HighShelf => "High shelf",
    }
}

/// A filter's frequency as its row and its field tell it: `1250 Hz`.
fn hertz(hz: u16) -> SharedString {
    SharedString::from(format!("{hz} Hz"))
}

/// A Q of `thousandths` as its row and its field tell it, to the last of
/// its three places that says anything, and one at least: `1.0`, `0.707`.
fn q_shown(thousandths: u16) -> SharedString {
    let said = format!("{}.{:03}", thousandths / 1_000, thousandths % 1_000);
    let said = said.trim_end_matches('0');
    let said = if said.ends_with('.') {
        format!("{said}0")
    } else {
        said.to_owned()
    };
    SharedString::from(said)
}

/// `value` to the nearest whole number of a setting's `range`.
fn held(value: f64, range: (u16, u16)) -> u16 {
    value.round().clamp(f64::from(range.0), f64::from(range.1)) as u16
}

/// Where a filter's frequency slider leaves it at `hz`: a slider cannot
/// land on every one of ten octaves' hertz, so it keeps to steps that
/// grow with the frequency (1 Hz below 100, then 5, then 50, then 100
/// from 10 kHz). A typed frequency is kept as typed.
fn round_hz(hz: f64) -> u16 {
    let step = match hz {
        hz if hz < 100.0 => 1.0,
        hz if hz < 1_000.0 => 5.0,
        hz if hz < 10_000.0 => 50.0,
        _ => 100.0,
    };
    held((hz / step).round() * step, Filter::HZ)
}

/// Where a filter's Q slider leaves it at `q`, in thousandths: hundredths
/// below 1, twentieths below 5, tenths from there.
fn round_q(q: f64) -> u16 {
    let step = match q {
        q if q < 1.0 => 0.01,
        q if q < 5.0 => 0.05,
        _ => 0.1,
    };
    held((q / step).round() * step * 1_000.0, Filter::Q)
}

/// The number typed in a field, whatever follows it (its unit, as the
/// field told it): `-3.5` of `−3.5 dB`. A comma is the decimal point some
/// keyboards have; none of what does not start with a number.
fn typed_number(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".").replace('\u{2212}', "-");
    let end = text
        .find(|character: char| !(character.is_ascii_digit() || "+-.".contains(character)))
        .unwrap_or(text.len());
    text[..end]
        .parse()
        .ok()
        .filter(|number: &f64| number.is_finite())
}

/// The frequency typed in a field, in Hz: a number, in thousands when a
/// `k` follows it (`1.2k`, `1.2 kHz`).
fn typed_hz(text: &str) -> Option<f64> {
    let number = typed_number(text)?;
    let unit = text.trim_start_matches(|character: char| !character.is_alphabetic());
    let thousands = unit.starts_with(['k', 'K']);
    Some(if thousands { number * 1_000.0 } else { number })
}

/// How many bands `layout` has, as its choice tells it.
const fn band_count(layout: Layout) -> &'static str {
    match layout {
        Layout::Five => "5",
        Layout::Ten => "10",
        Layout::Fifteen => "15",
        Layout::ThirtyOne => "31",
    }
}

/// `hz` in hertz, or in thousands of them from 1000 on, and which.
fn pitch(hz: f32) -> (f32, bool) {
    if hz >= 1_000.0 {
        (hz / 1_000.0, true)
    } else {
        (hz, false)
    }
}

/// A band's frequency as the tag under its fader: `63`, `31.5`, `1K`,
/// `12.5K`. The ten bands an octave apart drop what is past the point:
/// 31.25 Hz is `31`.
fn tag(layout: Layout, hz: f32) -> SharedString {
    let (value, thousands) = pitch(hz);
    let value = if layout == Layout::Ten {
        value.trunc()
    } else {
        value
    };
    let unit = if thousands { "K" } else { "" };
    SharedString::from(format!("{value}{unit}"))
}

/// A band's frequency as a screen reader says it: `31.5 hertz`.
fn spoken(hz: f32) -> SharedString {
    let (value, thousands) = pitch(hz);
    let unit = if thousands { "kilohertz" } else { "hertz" };
    SharedString::from(format!("{value} {unit}"))
}

/// A compressor's ratio, in `tenths`, as its row tells it: `3.0 : 1`.
fn ratio(tenths: u16) -> SharedString {
    SharedString::from(format!("{}.{} : 1", tenths / 10, tenths % 10))
}

/// A balance of `percent` as its row tells it: `Center`, `Left 35%`.
fn leaning(percent: i8) -> SharedString {
    let side = match percent {
        0 => return SharedString::from("Center"),
        1.. => "Right",
        _ => "Left",
    };
    SharedString::from(format!("{side} {}%", percent.unsigned_abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_band_is_tagged_by_its_frequency() {
        let tags = |layout: Layout| -> Vec<String> {
            layout
                .frequencies()
                .iter()
                .map(|hz| tag(layout, *hz).to_string())
                .collect()
        };
        assert_eq!(
            tags(Layout::Ten),
            ["31", "62", "125", "250", "500", "1K", "2K", "4K", "8K", "16K"]
        );
        assert_eq!(tags(Layout::Five), ["63", "250", "1K", "4K", "16K"]);
        let thirds = tags(Layout::ThirtyOne);
        assert_eq!(thirds[..4], ["20", "25", "31.5", "40"]);
        assert_eq!(thirds[18..23], ["1.25K", "1.6K", "2K", "2.5K", "3.15K"]);
        assert_eq!(thirds[28..], ["12.5K", "16K", "20K"]);
        assert_eq!(spoken(31.25).as_ref(), "31.25 hertz");
        assert_eq!(spoken(6_300.0).as_ref(), "6.3 kilohertz");
    }

    #[test]
    fn a_filter_is_told_by_its_kind_its_frequency_and_its_q() {
        assert_eq!(
            FilterKind::ALL.map(kind_name),
            ["Peak", "Low shelf", "High shelf"]
        );
        assert_eq!(hertz(20).as_ref(), "20 Hz");
        assert_eq!(hertz(12_500).as_ref(), "12500 Hz");
        assert_eq!(q_shown(1_000).as_ref(), "1.0");
        assert_eq!(q_shown(707).as_ref(), "0.707");
        assert_eq!(q_shown(4_300).as_ref(), "4.3");
        assert_eq!(q_shown(100).as_ref(), "0.1");
        assert_eq!(q_shown(20_000).as_ref(), "20.0");
        // A filter's gain goes twice as far as a fader's.
        assert_eq!(shown(-240).as_ref(), "\u{2212}24.0");
    }

    #[test]
    fn a_slider_leaves_a_filter_at_round_values_within_its_range() {
        assert_eq!(round_hz(20.4), 20);
        assert_eq!(round_hz(63.6), 64);
        assert_eq!(round_hz(437.0), 435);
        assert_eq!(round_hz(1_234.0), 1_250);
        assert_eq!(round_hz(12_349.0), 12_300);
        assert_eq!(round_hz(5.0), Filter::HZ.0);
        assert_eq!(round_hz(99_999.0), Filter::HZ.1);
        assert_eq!(round_q(0.707), 710);
        assert_eq!(round_q(1.42), 1_400);
        assert_eq!(round_q(7.77), 7_800);
        assert_eq!(round_q(0.0), Filter::Q.0);
        assert_eq!(round_q(50.0), Filter::Q.1);
    }

    #[test]
    fn a_typed_value_is_read_with_or_without_its_unit() {
        assert_eq!(typed_number("3.5"), Some(3.5));
        assert_eq!(typed_number(" +3,5 dB "), Some(3.5));
        assert_eq!(typed_number("\u{2212}13.1 dB"), Some(-13.1));
        assert_eq!(typed_number("-6"), Some(-6.0));
        assert_eq!(typed_number("0.707"), Some(0.707));
        assert_eq!(typed_number(""), None);
        assert_eq!(typed_number("loud"), None);
        assert_eq!(typed_number("dB 3"), None);

        assert_eq!(typed_hz("1250 Hz"), Some(1_250.0));
        assert_eq!(typed_hz("1250"), Some(1_250.0));
        assert_eq!(typed_hz("1.2k"), Some(1_200.0));
        assert_eq!(typed_hz("1,2 kHz"), Some(1_200.0));
        assert_eq!(typed_hz("high"), None);
        // What is typed is kept as typed, held to the setting's range.
        assert_eq!(held(1_234.4, Filter::HZ), 1_234);
        assert_eq!(held(3.0, Filter::HZ), Filter::HZ.0);
        assert_eq!(held(706.6, Filter::Q), 707);
    }

    #[test]
    fn the_plot_holds_the_curve_and_puts_its_lines_where_its_tags_are() {
        let curve = |highest: f32, lowest: f32| Response {
            points: vec![(0.0, 0.0), (0.25, highest), (0.75, lowest), (1.0, 0.0)],
            marks: Vec::new(),
        };
        // As far as the faders go while the curve is within that, as far
        // as a filter goes past it, and no further.
        assert_eq!(Plot::of(&Response::default(), 500.0).range, 12.0);
        assert_eq!(Plot::of(&curve(12.0, -3.0), 500.0).range, 12.0);
        assert_eq!(Plot::of(&curve(3.0, -12.5), 500.0).range, 24.0);
        assert_eq!(Plot::of(&curve(40.0, 0.0), 500.0).range, 24.0);

        let plot = Plot::of(&curve(6.0, -30.0), 500.0);
        assert_eq!((plot.width, plot.height), (500.0, PLOT_HEIGHT));
        assert_eq!(plot.gains(), [12.0, 0.0, -12.0]);
        // 0 dB is across the middle, the range at the insets, and what is
        // past the range at its edge.
        assert_eq!(plot.y(0.0), PLOT_HEIGHT / 2.0);
        assert_eq!(plot.y(24.0), PLOT_INSET);
        assert_eq!(plot.y(-24.0), PLOT_HEIGHT - PLOT_INSET);
        assert_eq!(plot.y(-30.0), plot.y(-24.0));
        assert_eq!((plot.x(0.0), plot.x(0.5), plot.x(1.0)), (0.0, 250.0, 500.0));
        assert_eq!(
            path_of(&curve(6.0, -30.0), plot),
            [
                (0.0, plot.y(0.0)),
                (125.0, plot.y(6.0)),
                (375.0, PLOT_HEIGHT - PLOT_INSET),
                (500.0, plot.y(0.0)),
            ]
        );
        // The lines are at the same places whatever the range, a quarter
        // and three quarters of the way between the insets: their tags
        // do not move.
        let near = Plot::of(&Response::default(), 500.0);
        assert_eq!(near.gains(), [6.0, 0.0, -6.0]);
        assert_eq!(
            near.gains().map(|db| near.y(db)),
            plot.gains().map(|db| plot.y(db))
        );
        assert_eq!(
            near.y(6.0),
            PLOT_INSET + (PLOT_HEIGHT - 2.0 * PLOT_INSET) / 4.0
        );

        assert_eq!(gain_tagged(6.0).as_ref(), "+6");
        assert_eq!(gain_tagged(0.0).as_ref(), "0");
        assert_eq!(gain_tagged(-12.0).as_ref(), "\u{2212}12");
        // The strip under the plot is cut where the plot's lines are.
        let cuts: Vec<f32> = PLOT_PITCHES.iter().map(|(hz, _)| along(*hz)).collect();
        assert!(
            (cuts[0] - 0.233).abs() < 0.001 && (cuts[2] - 0.9).abs() < 0.001,
            "{cuts:?}"
        );
    }

    #[test]
    fn a_ratio_is_told_to_one() {
        assert_eq!(ratio(10).as_ref(), "1.0 : 1");
        assert_eq!(ratio(35).as_ref(), "3.5 : 1");
        assert_eq!(ratio(200).as_ref(), "20.0 : 1");
    }

    #[test]
    fn a_balance_is_told_by_its_side() {
        assert_eq!(leaning(0).as_ref(), "Center");
        assert_eq!(leaning(-35).as_ref(), "Left 35%");
        assert_eq!(leaning(100).as_ref(), "Right 100%");
    }

    #[test]
    fn a_gain_is_shown_signed_to_a_tenth_of_a_db() {
        assert_eq!(shown(0).as_ref(), "0");
        assert_eq!(shown(35).as_ref(), "+3.5");
        assert_eq!(shown(120).as_ref(), "+12.0");
        assert_eq!(shown(-5).as_ref(), "\u{2212}0.5");
        assert_eq!(shown(-120).as_ref(), "\u{2212}12.0");
    }
}
