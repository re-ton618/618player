use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use nsh_base::{popover, slider, theme, OpenChangeReason, PopoverEvent, SliderValue};
use nsh_core::geometry::Axis;
use nsh_core::prelude::*;

use crate::app::store::store;
use crate::app::Message;
use crate::ui::caption;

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

/// The volume, as a cell of the bar with its left edge, that opens a
/// vertical slider hanging above it. A scroll over the cell or the slider
/// moves the volume a step a notch, up for louder; it brings the slider up
/// to show it, which goes again a moment after the last scroll unless the
/// pointer is on it or the cell was pressed.
pub(super) fn volume_control(cell_width: f32) -> impl IntoElement {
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
            caption("VOL", TAG_SIZE)
                .letter_spacing(AbsoluteLength::from(px(TAG_SPACING)))
                .text_color(move || theme().muted_foreground)
                .group_hover(|s| s.text_color(move || theme().foreground)),
        )
        .child(
            caption(
                move || SharedString::from(volume.get().to_string()),
                VALUE_SIZE,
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
