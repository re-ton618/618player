//! About: the version that runs on a row of its own, which also checks for
//! a newer one and takes on what it found (Changelog, Ignore, Download,
//! Download & restart, then Restart) as its progress fills the row; and how
//! often the app checks by itself.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::{CELL_PADDING, CHOSEN_TINT};
use crate::app::backup::Kind;
use crate::app::store::Store;
use crate::app::view::update_prompt::{figures, fraction, notes_view, share, Phase};
use crate::app::Message;
use crate::platform::updates::{
    self, Feed, Interval, State, Step, DOWNLOAD_AND_RELAUNCH, RELAUNCH,
};
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{self, hint, label_column_row, section_title};

/// What a settings row says.
const SAID_TEXT_SIZE: f32 = 11.0;

/// The cells of a version's row, as its update changes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cells {
    /// Check for updates.
    Check {
        busy: bool,
    },
    Offered {
        installable: bool,
    },
    Downloading,
    Ready,
    Installing,
    /// The download or install failed: Try Again.
    Failed,
}

impl Cells {
    fn of(state: &State) -> Self {
        let installable = state.release.as_ref().is_some_and(|r| r.installable);
        match (Phase::of(&state.step), state.release.is_some()) {
            (Phase::Offered, true) => Self::Offered { installable },
            (Phase::Downloading, _) => Self::Downloading,
            (Phase::Ready, _) => Self::Ready,
            (Phase::Installing, _) => Self::Installing,
            (Phase::Failed, true) => Self::Failed,
            _ => Self::Check {
                busy: state.step == Step::Checking,
            },
        }
    }
}

/// About: the version's row, then how often the app checks.
pub(super) fn page(store: Store) -> View {
    let border = move || theme().border;
    let interval = computed(move || Feed::App.state().with(|state| state.interval));
    let choice = move |every: Interval| {
        ui::choice(
            every.label(),
            move || interval.get() == every,
            move || updates::choose(every),
        )
        .border_l_1()
        .border_color(border)
    };
    let mut schedule = label_column_row("Check automatically");
    for every in Interval::ALL {
        schedule = schedule.child(choice(every));
    }

    view()
        .w_full()
        .child(section_title("Version"))
        .child(version_rows(Feed::App, version, move || {
            store.dispatch(Message::CheckForUpdatesPressed)
        }))
        .child(schedule)
        .child(section_title("Settings"))
        .child(settings_row(
            store,
            "Backup",
            Kind::Backup,
            Message::BackupImportPressed,
            ("Back up", Message::BackUpPressed),
        ))
        .child(settings_row(
            store,
            "Share preferences",
            Kind::Share,
            Message::ShareImportPressed,
            ("Copy", Message::ShareCopyPressed),
        ))
}

/// A row that takes the settings out of the app (`out`) or back in: what
/// came of the last of them, or when the settings were last backed up,
/// then Import and the way out.
fn settings_row(
    store: Store,
    name: &'static str,
    kind: Kind,
    import: Message,
    out: (&'static str, Message),
) -> View {
    let border = move || theme().border;
    let line = store.select(move |model| model.backup.line(kind, model.dates));
    let said = dynamic(move || {
        let Some((said, warning)) = line.get() else {
            return view().into_element();
        };
        let said = text(SharedString::from(said))
            .text_size(px(SAID_TEXT_SIZE))
            .number_of_lines(1);
        if warning {
            said.text_color(crate::theme::warning).into_element()
        } else {
            said.text_color(move || theme().muted_foreground)
                .into_element()
        }
    });
    let (out_label, out) = out;
    label_column_row(name)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .child(said),
        )
        .child(
            ui::button("Import", move || store.dispatch(import.clone()))
                .border_l_1()
                .border_color(border),
        )
        .child(
            ui::accent_button(out_label, move || store.dispatch(out.clone()))
                .border_l_1()
                .border_color(border),
        )
}

/// A version's row: the version, what its update is and how far, filling
/// the row as it downloads, and the cells that take it on; under it, while
/// open, what changed.
fn version_rows(
    feed: Feed,
    version: impl Fn() -> SharedString + Copy + 'static,
    check: impl Fn() + Copy + 'static,
) -> View {
    let border = move || theme().border;
    let state = feed.state();
    let cells = computed(move || state.with(Cells::of));
    let failed = computed(move || state.with(|state| matches!(state.step, Step::Failed(_))));
    let notes_open = signal(false);
    let found =
        computed(move || state.with(|state| state.release.as_ref().map(|r| r.version.clone())));

    let what = move || {
        state.with(|state| match (&state.step, &state.release) {
            (Step::Downloading { .. }, Some(release)) => {
                SharedString::from(format!("Downloading {}", release.version))
            }
            (Step::Installing, Some(release)) => {
                SharedString::from(format!("Installing {}\u{2026}", release.version))
            }
            _ => version(),
        })
    };
    let said = move || SharedString::from(state.with(status));
    let line = dynamic(move || {
        let line = ui::progress_line(what, said, move || state.with(|state| share(&state.step)));
        if failed.get() {
            let why = move || {
                SharedString::from(state.with(|state| match &state.step {
                    Step::Failed(error) => error.clone(),
                    _ => String::new(),
                }))
            };
            line.tooltip(hint(why)).into_element()
        } else {
            line.into_element()
        }
    });

    let changelog = move || {
        ui::button("Changelog", move || {
            notes_open.update(|open| *open = !*open)
        })
        .selected(move || notes_open.get())
        .style_when(
            move || notes_open.get(),
            |s| s.bg(move || theme().primary.opacity(CHOSEN_TINT)),
        )
        .border_l_1()
        .border_color(border)
        .into_element()
    };
    let cell = move |button: nsh_base::ButtonElement| {
        button.border_l_1().border_color(border).into_element()
    };
    let actions = dynamic(move || match cells.get() {
        Cells::Check { busy } => vec![cell(ui::button("Check for updates", check).disabled(busy))],
        Cells::Offered { installable: true } => vec![
            changelog(),
            cell(ui::button("Ignore", move || feed.skip())),
            cell(ui::button("Download", move || feed.download())),
            cell(ui::accent_button(DOWNLOAD_AND_RELAUNCH, move || {
                feed.download_and_relaunch()
            })),
        ],
        Cells::Offered { installable: false } => vec![
            changelog(),
            cell(ui::button("Ignore", move || feed.skip())),
            cell(ui::accent_button("Open download page", move || {
                feed.download()
            })),
        ],
        Cells::Downloading => vec![changelog()],
        Cells::Ready => vec![
            changelog(),
            cell(ui::accent_button(RELAUNCH, move || feed.relaunch())),
        ],
        Cells::Installing => Vec::new(),
        Cells::Failed => vec![
            changelog(),
            cell(ui::button("Ignore", move || feed.skip())),
            cell(ui::accent_button("Try again", move || feed.download())),
        ],
    });

    let row = view()
        .w_full()
        .h(px(ui::ROW_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .relative()
        .border_b_1()
        .border_color(border)
        .role(AccessibilityRole::Progressbar)
        .text_color(move || {
            state.with(|state| match state.step {
                Step::Found | Step::Ready => color(theme().primary),
                Step::Failed(_) => color(crate::theme::warning()),
                _ => color(theme().muted_foreground),
            })
        })
        .child(ui::progress_fill(move || {
            state.with(|state| fraction(&state.step))
        }))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .child(line),
        )
        .child(actions);

    let notes = when(
        move || notes_open.get() && found.get().is_some(),
        move || {
            let notes = state.with_untracked(|state| {
                state
                    .release
                    .as_ref()
                    .and_then(|release| release.notes.clone())
            });
            view()
                .w_full()
                .bg(move || theme().card)
                .border_b_1()
                .border_color(border)
                .child(notes_view(notes.as_deref()))
        },
    );

    view().w_full().child(row).child(notes)
}

/// What the version's row says of its update.
fn status(state: &State) -> String {
    let version = state
        .release
        .as_ref()
        .map(|release| release.version.as_str())
        .unwrap_or_default();
    match &state.step {
        Step::Idle | Step::Unavailable | Step::Installing => String::new(),
        Step::Checking => "Checking for updates\u{2026}".to_owned(),
        Step::Newest => "Up to date".to_owned(),
        Step::Failed(_) if state.release.is_none() => "Couldn't check for updates".to_owned(),
        Step::Failed(_) => "Update failed".to_owned(),
        Step::Found => format!("{version} available"),
        Step::Downloading { .. } => figures(&state.step),
        Step::Ready => format!(
            "{version} downloaded, {} to finish",
            RELAUNCH.to_lowercase()
        ),
    }
}

/// "618 Player 0.2.0 (build 3)": as `nsh package` built it, else this
/// crate's version (a development run).
pub(super) fn version() -> SharedString {
    let info = nsh_core::element::app_info();
    let version = info
        .as_ref()
        .and_then(|info| info.version.clone())
        .unwrap_or_else(|| format!("{} (development)", env!("CARGO_PKG_VERSION")));
    let build = info
        .and_then(|info| info.build)
        .map(|build| format!(" (build {build})"))
        .unwrap_or_default();
    SharedString::from(format!("{} {version}{build}", crate::TITLE))
}
