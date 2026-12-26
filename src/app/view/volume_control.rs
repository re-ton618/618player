use std::cell::Cell;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::Duration;

use nsh_base::{popover, slider, theme, OpenChangeReason, PopoverEvent, SliderValue};
use nsh_core::canvas::LineCap;
use nsh_core::geometry::Axis;
use nsh_core::prelude::*;

use super::{BAR_CELL_WIDTH, BAR_ICON_SIZE};
use crate::app::store::{store, Store};
use crate::app::volume_style::Style;
use crate::app::Message;
use crate::ui::{caption, chrome_button, Icon, Tone};

const POPUP_HEIGHT: f32 = 120.0;
/// Clears the bar's line over the trigger.
const POPUP_OFFSET: f32 = 1.0;
const POPUP_PADDING: f32 = 12.0;
const SLIDER_WIDTH: f32 = 16.0;
const TAG_SIZE: f32 = 9.0;
const TAG_SPACING: f32 = 0.8;
const VALUE_SIZE: f32 = 12.0;
/// How long the slider a scroll brought up stays after the last one.
const LINGER: Duration = Duration::from_millis(1_200);
/// What a touchpad scrolls for a step of the volume, in points.
const POINTS_PER_STEP: f32 = 16.0;
const MAX_VOLUME: i32 = 100;

/// Traditional: the speaker's cell and the slider beside it, about three
/// cells of the bar.
const TRADITIONAL_WIDTH: f32 = 3.3 * BAR_CELL_WIDTH;
const SPEAKER_WIDTH: f32 = 0.8 * BAR_CELL_WIDTH;
/// The volume a press of the silent speaker brings back when it was
/// silent from the start.
const UNMUTED: u8 = 50;
/// Slider minimal: a slider alone, three cells of the bar.
const SLIDER_MINIMAL_WIDTH: f32 = 3.0 * BAR_CELL_WIDTH;
/// A slider of the bar: as the one of the cell's popup, laid along.
const BAR_PADDING: f32 = 12.0;
const BAR_HIT_HEIGHT: f32 = 16.0;
const BAR_TRACK_HEIGHT: f32 = 3.0;
const BAR_THUMB_WIDTH: f32 = 2.0;
const BAR_THUMB_HEIGHT: f32 = 11.0;
const READOUT_PADDING_X: f32 = 8.0;
const READOUT_PADDING_Y: f32 = 4.0;
/// Radial: a ring in a cell of the bar, the number inside it.
const RING_RADIUS: f32 = 13.0;
const RING_WIDTH: f32 = 2.0;
const RING_VALUE_SIZE: f32 = 10.0;
/// How long the ring's number stays after the last change, and how long
/// it takes to fade.
const NUMBER_LINGER: Duration = Duration::from_millis(2_000);
const NUMBER_FADE_MS: f32 = 400.0;
/// A drag round the ring stops at an end rather than going over the top
/// to the other: past this far from one, the other is not reached.
const RING_WRAP: i32 = 25;

/// The volume at the right end of the playback bar, as the user chose to
/// have it shown (Settings): a speaker and a slider, a cell that opens one,
/// a ring, or a slider alone.
pub(super) fn volume_control() -> impl IntoElement {
    let style = store().select(|model| model.volume_style);
    dynamic(move || match style.get() {
        Style::Traditional => traditional().into_element(),
        Style::Minimal => minimal(BAR_CELL_WIDTH, 1.0).into_element(),
        Style::Radial => radial().into_element(),
        Style::SliderMinimal => slider_minimal().into_element(),
    })
}

/// How wide the bar's volume is in `style`.
pub(super) const fn width(style: Style) -> f32 {
    match style {
        Style::Traditional => TRADITIONAL_WIDTH,
        Style::Minimal | Style::Radial => BAR_CELL_WIDTH,
        Style::SliderMinimal => SLIDER_MINIMAL_WIDTH,
    }
}

/// A cell of the bar `width` wide, with its left edge.
fn cell(width: f32) -> View {
    view()
        .group()
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .border_l_1()
        .border_color(move || theme().border)
}

/// Moves the volume to `next`, kept from 0 to 100.
fn set_volume(store: Store, next: i32) {
    store.dispatch(Message::VolumeChanged(next.clamp(0, MAX_VOLUME) as u8));
}

/// A scroll over a cell moves the volume a step a notch, up for louder
/// ([`steps`]); `then` runs after each.
fn wheel(
    store: Store,
    volume: Memo<u8>,
    then: impl Fn() + Clone + 'static,
) -> impl Fn(&WheelEvent) + Clone + 'static {
    let carried = Rc::new(Cell::new(0.0f32));
    move |event: &WheelEvent| {
        // Control + wheel is a zoom or a pinch, not this.
        if event.modifiers.ctrl {
            return;
        }
        let by = steps(event.delta, &carried);
        if by != 0 {
            set_volume(store, i32::from(volume.get_untracked()) + by);
        }
        then();
    }
}

/// The volume as a slider along the bar, as the minimal cell's popup has
/// it upright; `changed` runs after each move.
fn bar(store: Store, volume: Memo<u8>, changed: impl Fn() + 'static) -> impl IntoElement {
    slider()
        .min(0.0)
        .max(f64::from(MAX_VOLUME))
        .step(1.0)
        .value(move || Some(SliderValue::Single(f64::from(volume.get()))))
        .on_change(move |value: &SliderValue| {
            if let SliderValue::Single(value) = value {
                set_volume(store, value.round() as i32);
            }
            changed();
        })
        .accessibility_label("Volume")
        .flex_1()
        .min_w(px(0.0))
        .track_style(|s| s.h(px(BAR_HIT_HEIGHT)).justify_center())
        .indicator_style(|s| s.h(px(BAR_TRACK_HEIGHT)).bg(move || theme().border))
        .range_style(|s| s.bg(move || theme().primary))
        .thumb_class("bg-primary hover:bg-foreground active:bg-foreground")
        .thumb_style(|s| s.w(px(BAR_THUMB_WIDTH)).h(px(BAR_THUMB_HEIGHT)))
}

/// The speaker that tells how loud `volume` is.
fn speaker(volume: u8) -> (Icon, &'static str) {
    match volume {
        0 => (Icon::VolumeMuted, "Unmute"),
        1..50 => (Icon::VolumeLow, "Mute"),
        _ => (Icon::Volume, "Mute"),
    }
}

/// Traditional: a speaker that tells how loud it is and silences it or
/// brings it back, and the slider beside it. A scroll over either moves
/// the volume.
fn traditional() -> impl IntoElement {
    let store = store();
    let volume = store.select(|model| model.playback.volume());
    let shown = store.select(|model| speaker(model.playback.volume()));
    // What the speaker brings back once it silenced it.
    let before = signal(UNMUTED);
    let toggle = move || {
        let now = volume.get_untracked();
        if now == 0 {
            set_volume(store, i32::from(before.get_untracked()));
        } else {
            before.set(now);
            set_volume(store, 0);
        }
    };

    cell(TRADITIONAL_WIDTH)
        .pr(px(BAR_PADDING))
        .on_wheel(wheel(store, volume, || {}))
        .child(dynamic(move || {
            let (icon, label) = shown.get();
            chrome_button(icon, BAR_ICON_SIZE, label, Tone::Quiet, toggle)
                .w(px(SPEAKER_WIDTH))
                .into_element()
        }))
        .child(bar(store, volume, || {}))
}

/// Slider minimal: a slider alone, with the volume in a box over it while
/// the pointer is on it and a moment after it moved.
fn slider_minimal() -> impl IntoElement {
    let store = store();
    let volume = store.select(|model| model.playback.volume());
    let owner = Owner::current();
    let over = signal(false);
    let lingering = signal(false);
    // Counts the moves: the wait that ends after another one hides nothing.
    let moves = signal(0u64);
    let linger = move || {
        moves.update(|count| *count += 1);
        let mine = moves.get_untracked();
        lingering.set(true);
        owner.run(|| {
            spawn(async move {
                timer(LINGER).await;
                if moves.get_untracked() == mine {
                    lingering.set(false);
                }
            });
        });
    };
    let anchor = element_ref();

    let slot = cell(SLIDER_MINIMAL_WIDTH)
        .px(px(BAR_PADDING))
        .element_ref(&anchor)
        .on_wheel(wheel(store, volume, linger))
        .on_mouse_enter(move |_: &MouseEvent| over.set(true))
        .on_mouse_leave(move |_: &MouseEvent| over.set(false))
        .child(bar(store, volume, linger));

    let readout = popover()
        .open(move || Some(over.get() || lingering.get()))
        .close_on_press_outside(false)
        .anchor(anchor)
        .placement(Placement::Top)
        .offset(px(POPUP_OFFSET))
        .popup_style(move |s| {
            s.px(px(READOUT_PADDING_X))
                .py(px(READOUT_PADDING_Y))
                .bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
        })
        .child(
            caption(
                move || SharedString::from(format!("{}%", volume.get())),
                VALUE_SIZE,
            )
            .font_weight(FontWeight::MEDIUM)
            .tabular_nums()
            .text_color(move || theme().popover_foreground),
        );

    view()
        .h_full()
        .flex_shrink_0()
        .flex_row()
        .child(slot)
        .child(readout)
}

/// Where a press at `(dx, dy)` from the ring's middle sets the volume: as
/// a clock's hand goes, 0 at the top. A drag (`from` the volume it is at)
/// that goes over the top stops at the end it came to.
fn aimed(dx: f32, dy: f32, from: Option<i32>) -> i32 {
    let turn = dx.atan2(-dy).rem_euclid(TAU) / TAU;
    let next = (turn * MAX_VOLUME as f32).round() as i32;
    match from {
        Some(from) if from >= MAX_VOLUME - RING_WRAP && next <= RING_WRAP => MAX_VOLUME,
        Some(from) if from <= RING_WRAP && next >= MAX_VOLUME - RING_WRAP => 0,
        _ => next,
    }
}

/// Radial: a ring that fills as a clock's hand goes round, the number
/// inside it while the pointer comes on it or the volume changes, fading a
/// moment after. A press or a drag round it, or a scroll over it, moves
/// the volume.
fn radial() -> impl IntoElement {
    let store = store();
    let volume = store.select(|model| model.playback.volume());
    let owner = Owner::current();
    let room = signal((0.0f32, 0.0f32));
    let shown = signal(false);
    // Counts the changes: the wait that ends after another one fades
    // nothing.
    let changes = signal(0u64);
    let show = move || {
        changes.update(|count| *count += 1);
        let mine = changes.get_untracked();
        shown.set(true);
        owner.run(|| {
            spawn(async move {
                timer(NUMBER_LINGER).await;
                if changes.get_untracked() == mine {
                    shown.set(false);
                }
            });
        });
    };
    let aim = move |at: Point<Points>, dragged: bool| {
        let (width, height) = room.get_untracked();
        let from = dragged.then(|| i32::from(volume.get_untracked()));
        set_volume(
            store,
            aimed(at.x.0 - width / 2.0, at.y.0 - height / 2.0, from),
        );
        show();
    };

    let ring = canvas(move || {
        let (width, height) = room.get();
        let painter = Painter::new();
        if width <= 0.0 || height <= 0.0 {
            return painter;
        }
        let (x, y) = (width / 2.0, height / 2.0);
        let full = f32::from(volume.get()) / MAX_VOLUME as f32;
        let top = -TAU / 4.0;
        let painter = painter
            .line_width(RING_WIDTH)
            .line_cap(LineCap::Butt)
            .stroke_color(color(theme().border))
            .begin_path()
            .arc(x, y, RING_RADIUS, 0.0, TAU)
            .stroke();
        if full <= 0.0 {
            return painter;
        }
        painter
            .stroke_color(color(theme().primary))
            .begin_path()
            .arc(x, y, RING_RADIUS, top, top + full * TAU)
            .stroke()
    })
    .absolute()
    .top(px(0.0))
    .bottom(px(0.0))
    .left(px(0.0))
    .right(px(0.0));

    cell(BAR_CELL_WIDTH)
        .relative()
        .justify_center()
        .role(AccessibilityRole::Adjustable)
        .label("Volume")
        // Its presses and drags are read against it, not what is in it.
        .pointer_events(PointerEvents::BoxOnly)
        .transition_colors()
        .hover(|s| s.bg(move || theme().background))
        .on_layout(move |frame: &Bounds<Points>| {
            room.set((frame.size.width.0, frame.size.height.0));
        })
        .on_wheel(wheel(store, volume, show))
        .on_mouse_enter(move |_: &MouseEvent| show())
        .on_press_down(move |event: &PressEvent| aim(event.position, false))
        .on_mouse_move(move |event: &MouseEvent| {
            if event.pressed_button.is_some() {
                aim(event.position, true);
            }
        })
        .child(ring)
        .child(
            caption(
                move || SharedString::from(volume.get().to_string()),
                RING_VALUE_SIZE,
            )
            .font_weight(FontWeight::MEDIUM)
            .tabular_nums()
            .text_color(move || theme().foreground)
            .opacity(move || if shown.get() { 1.0_f32 } else { 0.0_f32 })
            .transition_opacity()
            .duration(NUMBER_FADE_MS),
        )
}

/// Minimal: the volume, as a cell of the bar with its left edge, that opens a
/// vertical slider hanging above it. A scroll over the cell or the slider
/// moves the volume a step a notch, up for louder; it brings the slider up
/// to show it, which goes again a moment after the last scroll unless the
/// pointer is on it or the cell was pressed.
pub(super) fn minimal(cell_width: f32, text_scale: f32) -> impl IntoElement {
    let store = store();
    let volume = store.select(|model| model.playback.volume());
    let owner = Owner::current();
    let open = signal(false);
    // The slider stays until it is dismissed: a press opened it, not a
    // scroll.
    let held = signal(false);
    // The pointer is on the slider.
    let over = signal(false);
    // Counts the scrolls: the wait that ends after another one closes
    // nothing.
    let scrolls = signal(0u64);

    let close = move || {
        open.set(false);
        held.set(false);
        over.set(false);
    };
    // Closes the slider a scroll brought up, once it was left alone.
    let linger = move || {
        scrolls.update(|count| *count += 1);
        let mine = scrolls.get_untracked();
        owner.run(|| {
            spawn(async move {
                timer(LINGER).await;
                let alone = scrolls.get_untracked() == mine
                    && !held.get_untracked()
                    && !over.get_untracked();
                if alone && open.get_untracked() {
                    close();
                }
            });
        });
    };
    let scrolled = {
        let carried = Rc::new(Cell::new(0.0f32));
        move |event: &WheelEvent| {
            // Control + wheel is a zoom or a pinch, not this.
            if event.modifiers.ctrl {
                return;
            }
            let by = steps(event.delta, &carried);
            if by != 0 {
                let next = (i32::from(volume.get_untracked()) + by).clamp(0, 100) as u8;
                store.dispatch(Message::VolumeChanged(next));
            }
            if !open.get_untracked() {
                held.set(false);
                open.set(true);
            }
            if !held.get_untracked() {
                linger();
            }
        }
    };

    let trigger = view()
        .group()
        .w(px(cell_width))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .border_l_1()
        .border_color(move || theme().border)
        .role(AccessibilityRole::Button)
        .label("Volume")
        .transition_colors()
        .hover(|s| s.bg(move || theme().background))
        .active(|s| s.bg(move || theme().border))
        .on_wheel(scrolled.clone())
        .child(
            caption("VOL", TAG_SIZE * text_scale)
                .letter_spacing(AbsoluteLength::from(px(TAG_SPACING)))
                .text_color(move || theme().muted_foreground)
                .group_hover(|s| s.text_color(move || theme().foreground)),
        )
        .child(
            caption(
                move || SharedString::from(volume.get().to_string()),
                VALUE_SIZE * text_scale,
            )
            .font_weight(FontWeight::MEDIUM)
            .tabular_nums()
            .text_color(move || theme().muted_foreground)
            .group_hover(|s| s.text_color(move || theme().foreground)),
        );

    let volume_slider = slider()
        .axis(Axis::Vertical)
        .min(0.0)
        .max(100.0)
        .step(1.0)
        .value(move || Some(SliderValue::Single(f64::from(volume.get()))))
        .on_change(move |value: &SliderValue| {
            if let SliderValue::Single(value) = value {
                store.dispatch(Message::VolumeChanged(value.round().clamp(0.0, 100.0) as u8));
            }
            // A drag of the slider a scroll brought up keeps it up.
            if open.get_untracked() && !held.get_untracked() {
                linger();
            }
        })
        .accessibility_label("Volume")
        .w(px(SLIDER_WIDTH))
        .flex_1()
        .track_style(|s| s.flex_1().w(px(SLIDER_WIDTH)).items_center())
        .indicator_style(|s| s.flex_1().w(px(3.0)).bg(move || theme().border))
        .range_style(|s| s.bg(move || theme().primary))
        .thumb_class("bg-primary hover:bg-foreground active:bg-foreground")
        .thumb_style(|s| s.w(px(SLIDER_WIDTH)).h(px(2.0)));

    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            let PopoverEvent::OpenChange(next, reason) = event else {
                return;
            };
            let brought_up = open.get_untracked() && !held.get_untracked();
            if *next || (brought_up && *reason == OpenChangeReason::TriggerPress) {
                // A press on the cell while a scroll shows the slider
                // keeps it, as a press that opens it does.
                open.set(true);
                held.set(true);
            } else {
                close();
            }
        })
        .placement(Placement::Top)
        .offset(px(POPUP_OFFSET))
        .trigger(trigger)
        .popup_style(move |s| {
            s.w(px(cell_width))
                .h(px(POPUP_HEIGHT))
                .bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
        })
        .child(
            view()
                .w_full()
                .flex_1()
                .py(px(POPUP_PADDING))
                .items_center()
                .on_wheel(scrolled)
                .on_mouse_enter(move |_: &MouseEvent| over.set(true))
                .on_mouse_leave(move |_: &MouseEvent| {
                    over.set(false);
                    if open.get_untracked() && !held.get_untracked() {
                        linger();
                    }
                })
                .child(volume_slider),
        )
}

/// How many steps a scroll by `delta` moves the volume, up for louder: one
/// a notch of a wheel, however many lines the system has a notch scroll;
/// one every [`POINTS_PER_STEP`] of a touchpad, what is short of a step
/// `carried` to the next scroll.
fn steps(delta: WheelDelta, carried: &Cell<f32>) -> i32 {
    let (dx, dy) = delta.xy();
    let along = if dy.abs() >= dx.abs() { dy } else { dx };
    if !delta.precise() {
        carried.set(0.0);
        // Scrolling toward the start is up: louder.
        return if along < 0.0 {
            1
        } else if along > 0.0 {
            -1
        } else {
            0
        };
    }
    let total = carried.get() - along;
    let whole = (total / POINTS_PER_STEP).trunc();
    carried.set(total - whole * POINTS_PER_STEP);
    whole as i32
}

#[cfg(test)]
mod tests {
    use nsh_core::geometry::point;

    use super::*;

    #[test]
    fn a_press_round_the_ring_sets_the_volume_as_a_clock_reads_and_a_drag_stops_at_the_top() {
        // A press: where it is, 0 at the top, clockwise.
        assert_eq!(aimed(0.0, -10.0, None), 0);
        assert_eq!(aimed(10.0, 0.0, None), 25);
        assert_eq!(aimed(0.0, 10.0, None), 50);
        assert_eq!(aimed(-10.0, 0.0, None), 75);
        // A drag over the top stays at the end it came to.
        assert_eq!(aimed(-1.0, -10.0, Some(5)), 0);
        assert_eq!(aimed(1.0, -10.0, Some(97)), 100);
        assert_eq!(aimed(10.0, 0.0, Some(20)), 25);
    }

    #[test]
    fn the_speaker_tells_how_loud_it_is() {
        assert_eq!(speaker(0).0, Icon::VolumeMuted);
        assert_eq!(speaker(30).0, Icon::VolumeLow);
        assert_eq!(speaker(100).0, Icon::Volume);
    }

    #[test]
    fn a_notch_is_a_step_and_a_touchpad_steps_as_far_as_it_scrolls() {
        let carried = Cell::new(0.0);
        let lines = |y: f32| WheelDelta::Lines(point(0.0, y));
        let points = |y: f32| WheelDelta::Points(point(Points(0.0), Points(y)));

        // A notch up is louder, down quieter, however many lines it is.
        assert_eq!(steps(lines(-3.0), &carried), 1);
        assert_eq!(steps(lines(-1.0), &carried), 1);
        assert_eq!(steps(lines(3.0), &carried), -1);
        assert_eq!(steps(lines(0.0), &carried), 0);

        // A touchpad: what is short of a step is carried on.
        assert_eq!(steps(points(-10.0), &carried), 0);
        assert_eq!(steps(points(-10.0), &carried), 1);
        assert_eq!(steps(points(-44.0), &carried), 3);
        assert_eq!(steps(points(40.0), &carried), -2);
    }
}
