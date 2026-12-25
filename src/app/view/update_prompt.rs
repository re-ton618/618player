//! The prompt that offers an update a check found, in the look of the app's
//! other prompts: a panel over the window with the version offered (and the
//! one installed), what changed, and a row of cells: Ignore, Restart later,
//! Install now. The version's box fills as the update downloads. Escape and
//! a press outside close it and answer nothing; the version's row in
//! Settings > About opens it again.

use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::platform::updates::{
    Feed, INSTALL_HINT, INSTALLS_ON_QUIT, LATER, State, Step, Then,
};
use crate::ui::{self, chrome_accent_button, chrome_text_button, hint, scroll, tracked_dialog};

const PANEL_WIDTH: f32 = 460.0;
/// What the panel leaves of the window around it, on a phone.
const SCREEN_INSET: f32 = 16.0;
const PADDING: f32 = 12.0;
const HEADLINE_TEXT_SIZE: f32 = 13.0;
/// Between the version offered and the one installed.
const INSTALLED_GAP: f32 = 6.0;
/// The share's column: "100%" stands still as it counts.
const SHARE_WIDTH: f32 = 30.0;
const TEXT_SIZE: f32 = 11.0;
const NOTES_MAX_HEIGHT: f32 = 280.0;
const NOTES_GAP: f32 = 6.0;
const BUTTONS_HEIGHT: f32 = 32.0;
/// What the window shows through the backdrop.
const BACKDROP_OPACITY: f32 = 0.6;

/// The prompt, while the app's update asks for it.
pub(in crate::app) fn update_prompt() -> impl IntoElement {
    let feed = Feed::App;
    let state = feed.state();
    let open = computed(move || state.with(|state| state.prompt && state.release.is_some()));
    when(open, move || prompt(feed))
}

/// Where an update is, as the cells that take it on change with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Phase {
    /// Nothing found, or a check going on.
    Quiet,
    Offered,
    Downloading,
    Ready,
    Installing,
    Failed,
}

impl Phase {
    pub(in crate::app) fn of(step: &Step) -> Self {
        match step {
            Step::Idle | Step::Checking | Step::Newest | Step::Unavailable => Self::Quiet,
            Step::Found => Self::Offered,
            Step::Downloading { .. } => Self::Downloading,
            Step::Ready => Self::Ready,
            Step::Installing => Self::Installing,
            Step::Failed(_) => Self::Failed,
        }
    }
}

fn prompt(feed: Feed) -> impl IntoElement {
    let state = feed.state();
    let border = move || theme().border;
    // What it offers stays while it is open.
    let release = state
        .with_untracked(|state| state.release.clone())
        .unwrap_or_default();
    let phase = computed(move || state.with(|state| Phase::of(&state.step)));
    let installable = release.installable;

    let installed =
        (!release.current.is_empty()).then(|| format!("({} installed)", release.current));
    // The version offered, and the one installed; the download fills it
    // as it arrives, its figures at its right.
    let figures_said = move || SharedString::from(state.with(|state| figures(&state.step)));
    let share_said = move || state.with(|state| share(&state.step));
    let header = view()
        .w_full()
        .relative()
        .flex_shrink_0()
        .role(AccessibilityRole::Progressbar)
        .child(ui::progress_fill(move || {
            state.with(|state| fraction(&state.step))
        }))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(PADDING))
                .px(px(PADDING))
                .py(px(PADDING))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(INSTALLED_GAP))
                        .child(
                            text(format!("{} {} is available", release.name, release.version))
                                .text_size(px(HEADLINE_TEXT_SIZE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().foreground),
                        )
                        .children(installed.map(|installed| {
                            text(installed)
                                .text_size(px(HEADLINE_TEXT_SIZE))
                                .text_color(move || theme().muted_foreground)
                        })),
                )
                .child(
                    text(figures_said)
                        .flex_shrink_0()
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground)
                        .style_when(move || figures_said().is_empty(), |s| s.hidden()),
                )
                .child(
                    text(move || SharedString::from(share_said()))
                        .w(px(SHARE_WIDTH))
                        .flex_shrink_0()
                        .text_right()
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .tabular_nums()
                        .text_color(move || theme().foreground)
                        .style_when(move || share_said().is_empty(), |s| s.hidden()),
                ),
        );

    let notes = scroll()
        .w_full()
        .max_h(px(NOTES_MAX_HEIGHT))
        .border_t_1()
        .border_color(border)
        .bg(move || theme().background)
        .child(notes_view(release.notes.as_deref()));

    // What becomes of the update, at the left of the cells; why it failed is
    // whole in its tooltip.
    let said = move || SharedString::from(state.with(outcome));
    let status = dynamic(move || {
        let line = view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .px(px(PADDING))
            .justify_center()
            .child(
                text(said)
                    .text_size(px(TEXT_SIZE))
                    .number_of_lines(1)
                    .text_color(move || {
                        if phase.get() == Phase::Failed {
                            theme().destructive
                        } else {
                            theme().muted_foreground
                        }
                    }),
            );
        let whole = match phase.get() {
            Phase::Failed => Some(said()),
            Phase::Ready => INSTALL_HINT.map(SharedString::from),
            _ => None,
        };
        match whole {
            Some(whole) => line.tooltip(hint(whole)).into_element(),
            None => line.into_element(),
        }
    });
    let cell = move |button: nsh_base::ButtonElement| {
        button.border_l_1().border_color(border).into_element()
    };
    let ignore = dynamic(move || {
        let offered = match phase.get() {
            Phase::Offered | Phase::Ready | Phase::Failed => true,
            // Android's download goes on without the app.
            Phase::Downloading => INSTALLS_ON_QUIT,
            Phase::Quiet | Phase::Installing => false,
        };
        offered.then(|| {
            chrome_text_button("Ignore", move || feed.skip())
                .border_r_1()
                .border_color(border)
        })
    });
    let actions = dynamic(move || {
        let close = move |label| cell(chrome_text_button(label, move || feed.dismiss()));
        match phase.get() {
            Phase::Offered if !installable => vec![
                close("Later"),
                cell(chrome_accent_button("Open download page", move || {
                    feed.download()
                })),
            ],
            Phase::Downloading if !INSTALLS_ON_QUIT => vec![close("Hide")],
            Phase::Offered | Phase::Downloading | Phase::Ready => vec![
                cell(chrome_text_button(LATER, move || feed.later())),
                cell(chrome_accent_button("Install now", move || {
                    feed.install_now()
                })),
            ],
            Phase::Quiet => vec![close("Hide")],
            Phase::Installing => Vec::new(),
            Phase::Failed => vec![
                close("Close"),
                cell(chrome_accent_button("Try again", move || feed.download())),
            ],
        }
    });
    let buttons = view()
        .h(px(BUTTONS_HEIGHT))
        .flex_row()
        .border_t_1()
        .border_color(border)
        .child(ignore)
        .child(status)
        .child(actions);

    let panel = view()
        .w_full()
        .max_w(px(PANEL_WIDTH))
        .bg(move || theme().popover)
        .border_1()
        .border_color(border)
        .child(header)
        .child(notes)
        .child(buttons);

    tracked_dialog()
        .animation(ModalAnimation::Fade)
        .label("Software Update")
        .on_cancel(move || feed.dismiss())
        .child(
            view()
                .flex_1()
                .w_full()
                .h_full()
                .p(px(SCREEN_INSET))
                .items_center()
                .justify_center()
                .child(
                    button()
                        .absolute()
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .bg(move || theme().background.opacity(BACKDROP_OPACITY))
                        .accessibility_label("Close")
                        .on_press(move || feed.dismiss()),
                )
                .child(panel),
        )
}

/// What becomes of the update, in the prompt.
fn outcome(state: &State) -> String {
    match (&state.step, state.then) {
        (Step::Downloading { .. }, Then::Relaunch) => "Installs once downloaded".to_owned(),
        // On the desktop the cells say it all.
        (Step::Ready, _) if !INSTALLS_ON_QUIT => "Downloaded".to_owned(),
        (Step::Installing, _) => "Installing\u{2026}".to_owned(),
        (Step::Failed(error), _) => format!("The update failed: {error}"),
        _ => String::new(),
    }
}

/// A download's figures: "3.2 MB of 18.4 MB  ·  2.1 MB/s".
pub(in crate::app) fn figures(step: &Step) -> String {
    match *step {
        Step::Downloading {
            received,
            total,
            rate,
        } => {
            let moved = progress_label(received, total);
            if rate == 0 {
                moved
            } else {
                format!("{moved}  \u{b7}  {}/s", megabytes(rate))
            }
        }
        _ => String::new(),
    }
}

/// A download's share: "42%", while its total is known.
pub(in crate::app) fn share(step: &Step) -> String {
    match *step {
        Step::Downloading {
            total: Some(total), ..
        } if total > 0 => format!("{:.0}%", fraction(step).unwrap_or(0.0) * 100.0),
        _ => String::new(),
    }
}

/// How much of the download is here, `0.0` to `1.0`: none while the total
/// is unknown or nothing downloads, all once it is downloaded.
pub(in crate::app) fn fraction(step: &Step) -> Option<f32> {
    match *step {
        Step::Downloading {
            received,
            total: Some(total),
            ..
        } if total > 0 => Some((received.min(total) as f64 / total as f64) as f32),
        Step::Ready | Step::Installing => Some(1.0),
        _ => None,
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// "3.2 MB of 18.4 MB", or what is here while the total is unknown.
fn progress_label(received: u64, total: Option<u64>) -> String {
    match total {
        Some(total) => format!("{} of {}", megabytes(received), megabytes(total)),
        None => megabytes(received),
    }
}

/// What changed, as the release's Markdown says it, in the app's type: its
/// headings, its list items behind a bullet, and its paragraphs.
fn notes_view(notes: Option<&str>) -> View {
    let blocks = notes.map(blocks).unwrap_or_default();
    let mut column = view()
        .w_full()
        .px(px(PADDING))
        .py(px(PADDING))
        .gap(px(NOTES_GAP));
    if blocks.is_empty() {
        return column.child(
            text("No notes were published with this version.")
                .text_size(px(TEXT_SIZE))
                .text_color(move || theme().muted_foreground),
        );
    }
    for block in blocks {
        let line = |said: String| {
            text(said)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(TEXT_SIZE))
                .line_height(nsh_core::LineHeight::Multiple(1.5))
                .selectable(true)
        };
        column = match block {
            Block::Heading(said) => column.child(
                line(said)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || theme().foreground),
            ),
            Block::Item(said) => column.child(
                view()
                    .w_full()
                    .flex_row()
                    .gap(px(NOTES_GAP))
                    .child(
                        text("\u{2022}")
                            .text_size(px(TEXT_SIZE))
                            .line_height(nsh_core::LineHeight::Multiple(1.5))
                            .text_color(move || theme().primary),
                    )
                    .child(line(said).text_color(move || theme().popover_foreground)),
            ),
            Block::Text(said) => {
                column.child(line(said).text_color(move || theme().muted_foreground))
            }
        };
    }
    column
}

/// A block of the notes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Block {
    Heading(String),
    Item(String),
    Text(String),
}

/// The notes' blocks: a line each, blank lines dropped, Markdown's marks
/// taken off what they mark.
fn blocks(notes: &str) -> Vec<Block> {
    notes
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.chars().all(|c| matches!(c, '-' | '*' | '_')))
        .map(|line| {
            if line.starts_with('#') {
                Block::Heading(inline(line.trim_start_matches('#').trim()))
            } else if let Some(item) = ["- ", "* ", "+ "]
                .iter()
                .find_map(|bullet| line.strip_prefix(bullet))
            {
                Block::Item(inline(item.trim()))
            } else {
                Block::Text(inline(line))
            }
        })
        .collect()
}

/// `text` without its emphasis and code marks, its links their text.
fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let (before, after) = rest.split_at(open);
        out.push_str(before);
        let link = after[1..]
            .split_once("](")
            .and_then(|(label, tail)| tail.find(')').map(|close| (label, &tail[close + 1..])));
        match link {
            Some((label, tail)) => {
                out.push_str(label);
                rest = tail;
            }
            None => {
                out.push('[');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace("__", "").replace('`', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notes_read_as_headings_items_and_text_without_their_marks() {
        let notes = "## What's new\n\n- **Faster** scans\n* See [the docs](https://x.y/z) for `nsh`\n---\nThanks!";
        assert_eq!(
            blocks(notes),
            [
                Block::Heading("What's new".into()),
                Block::Item("Faster scans".into()),
                Block::Item("See the docs for nsh".into()),
                Block::Text("Thanks!".into()),
            ]
        );
        assert_eq!(inline("a [b] c"), "a [b] c");
    }

    #[test]
    fn the_download_reads_in_megabytes_and_fills_its_bar() {
        assert_eq!(
            progress_label(3_200_000, Some(18_400_000)),
            "3.2 MB of 18.4 MB"
        );
        assert_eq!(progress_label(512_000, None), "0.5 MB");
        let half = Step::Downloading {
            received: 50,
            total: Some(100),
            rate: 2_100_000,
        };
        assert_eq!(fraction(&half), Some(0.5));
        assert_eq!(share(&half), "50%");
        assert_eq!(figures(&half), "0.0 MB of 0.0 MB  \u{b7}  2.1 MB/s");
        assert_eq!(fraction(&Step::Ready), Some(1.0));
        assert_eq!(fraction(&Step::Found), None);
    }
}
