//! Progress as 618 Git shows a clone's: the strip fills with a tint of the
//! accent as the work goes, and says on itself what is going on, its
//! figures and its share.

use nsh_base::theme;
use nsh_core::LineHeight;
use nsh_core::prelude::*;

const CELL_PADDING: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
/// The fill: 10% of the accent.
const FILL_TINT: f32 = 0.1;
/// The share's column: "100%" stands still as it counts.
const SHARE_WIDTH: f32 = 34.0;
/// A share as a bar.
const BAR_HEIGHT: f32 = 3.0;

/// The fill of a progress strip, behind what the caller lays over it: as
/// wide as `fraction` of its container (`relative`), none while unknown.
pub(crate) fn progress_fill(fraction: impl Fn() -> Option<f32> + 'static) -> View {
    view()
        .absolute()
        .top(px(0.0))
        .bottom(px(0.0))
        .left(px(0.0))
        .w(move || relative(fraction().unwrap_or(0.0).clamp(0.0, 1.0)))
        .bg(move || theme().primary.opacity(FILL_TINT))
}

/// A thin bar that is filled as far as `share`, of one, in the accent. The
/// caller sets its width.
pub(crate) fn share_bar(share: impl Fn() -> f32 + 'static) -> View {
    view()
        .h(px(BAR_HEIGHT))
        .rounded_sm()
        .bg(move || theme().border)
        .child(
            view()
                .h_full()
                .w(move || relative(share()))
                .rounded_sm()
                .bg(move || theme().primary),
        )
}

/// A line of a progress strip, never wrapped: what is going on at its
/// left, cut short where it is long, and its figures at its right. A
/// `share` (a percentage) takes a column of its own at the right edge, so
/// that it stands still as it counts; where there is none, the figures
/// reach the edge.
pub(crate) fn progress_line(
    what: impl IntoReactive<SharedString>,
    figures: impl IntoReactive<SharedString>,
    share: impl Fn() -> String + Copy + 'static,
) -> View {
    let line = |says: Text| {
        says.number_of_lines(1)
            .text_size(px(TEXT_SIZE))
            .line_height(LineHeight::Multiple(1.5))
    };
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(CELL_PADDING))
        .child(
            line(text(what))
                .flex_1()
                .min_w(px(0.0))
                .text_color(move || theme().foreground),
        )
        .child(
            line(text(figures))
                .flex_shrink_0()
                .text_right()
                .tabular_nums()
                .text_color(move || theme().muted_foreground),
        )
        .child(
            line(text(move || SharedString::from(share())))
                .w(px(SHARE_WIDTH))
                .flex_shrink_0()
                .text_right()
                .tabular_nums()
                .text_color(move || theme().foreground)
                .style_when(move || share().is_empty(), |style| style.hidden()),
        )
}
