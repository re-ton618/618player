//! The tag editor: a panel over the window with its title and the cell
//! that closes it, a field a tag, and the cover's line. What cannot be
//! written is said over the fields before anything is typed; a field Save
//! will change is marked in the accent. Once something is changed, a row
//! under the fields says how many changes Save makes and to what, with
//! Save at its end. Nothing is written before Save; Escape, a press
//! outside it and the closing cell close it with nothing written. A save
//! that did not write every file stays, to say which were written and why
//! the others were not.

use nsh_base::{button, dialog, input, theme};
use nsh_core::prelude::*;

use crate::app::store::{store, Store};
use crate::app::tag_editor::{Editor, Field, Line, Message as EditorMessage, Stage};
use crate::app::Message;
use super::BAR_ICON_SIZE;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{
    Icon, Tone, caption, chrome_accent_button, chrome_button, chrome_text_button, hint, strip,
    warning_strip,
};

const LABEL: &str = "Edit tags";
/// The panel: at most this wide and this tall, and clear of the window's
/// edges by its margin (less in a window as narrow as a phone's).
const PANEL_MAX_WIDTH: f32 = 520.0;
const PANEL_MAX_HEIGHT: f32 = 720.0;
const PANEL_MARGIN: f32 = 32.0;
const NARROW_PANEL_MARGIN: f32 = 8.0;
const NARROW_WINDOW: f32 = 600.0;
/// The title, 28 and its bottom line, as section titles are; the cell
/// that closes the editor is a square of it.
const TITLE_CELL: f32 = 28.0;
const TITLE_HEIGHT: f32 = TITLE_CELL + CHROME_BORDER_WIDTH;
const TITLE_TEXT_SIZE: f32 = 10.0;
const TITLE_LETTER_SPACING: f32 = 0.8;
/// A field's row, 32 and its bottom line; the buttons' row, 32.
const FIELD_HEIGHT: f32 = 32.0 + CHROME_BORDER_WIDTH;
const FIELD_PADDING: f32 = 10.0;
const FIELD_TEXT_SIZE: f32 = 12.0;
const LABEL_WIDTH: f32 = 100.0;
const LABEL_TEXT_SIZE: f32 = 11.0;
const BUTTONS_HEIGHT: f32 = 32.0;
const FIELD_MAX_LENGTH: u32 = 500;
/// A line of the report: the file's name over what became of it.
const REPORT_PADDING_Y: f32 = 6.0;
const REPORT_TEXT_SIZE: f32 = 11.0;
/// What the window shows through the backdrop.
const BACKDROP_OPACITY: f32 = 0.6;

/// What the panel holds, by the editor's stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    Reading,
    /// The fields, to edit or while they are written.
    Form,
    Report,
}

/// The editor, while the model has one.
pub(in crate::app) fn tag_editor() -> impl IntoElement {
    let store = store();
    let open = store.select(|model| model.tag_editor.editor().is_some());
    when(open, move || editor(store))
}

/// Something of the editor, or `otherwise` once it is closed.
fn of<T: Clone + PartialEq + 'static>(
    store: Store,
    otherwise: T,
    read: impl Fn(&Editor) -> T + 'static,
) -> Memo<T> {
    store.select(move |model| {
        model
            .tag_editor
            .editor()
            .map_or_else(|| otherwise.clone(), &read)
    })
}

/// Something of the editor as it is now, read once; `otherwise` once it
/// is closed.
fn now<T>(store: Store, otherwise: T, read: impl FnOnce(&Editor) -> T) -> T {
    store.peek(|model| model.tag_editor.editor().map_or(otherwise, read))
}

fn send(store: Store, message: EditorMessage) {
    store.dispatch(Message::TagEditor(message));
}

fn editor(store: Store) -> impl IntoElement {
    let border = move || theme().border;
    let close = move || send(store, EditorMessage::Closed);
    // The room the window has, once it is laid out.
    let room = signal((0.0f32, 0.0f32));
    let margin = |width: f32| {
        if width < NARROW_WINDOW {
            NARROW_PANEL_MARGIN
        } else {
            PANEL_MARGIN
        }
    };
    let width = computed(move || {
        let (room, _) = room.get();
        if room <= 0.0 {
            return PANEL_MAX_WIDTH;
        }
        (room - 2.0 * margin(room)).clamp(0.0, PANEL_MAX_WIDTH)
    });
    let height = computed(move || {
        let (across, room) = room.get();
        if room <= 0.0 {
            return PANEL_MAX_HEIGHT;
        }
        (room - 2.0 * margin(across)).clamp(0.0, PANEL_MAX_HEIGHT)
    });

    // What it is open on stays while it is open.
    let title = now(store, String::new(), Editor::title);
    let shown = of(store, Shown::Report, |editor| match editor.stage() {
        Stage::Reading => Shown::Reading,
        Stage::Editing | Stage::Saving => Shown::Form,
        Stage::Done => Shown::Report,
    });
    let body = dynamic(move || match shown.get() {
        Shown::Reading => view().into_element(),
        Shown::Form => form(store).into_element(),
        Shown::Report => report(store).into_element(),
    });
    let status = of(store, (String::new(), false), Editor::status);
    let said = computed(move || SharedString::from(status.get().0));
    let wrong = computed(move || status.get().1);
    let told = computed(move || status.with(|(said, _)| !said.is_empty()));
    // The row of Save is there once there is something to save.
    let changed = of(store, false, |editor| {
        matches!(editor.stage(), Stage::Editing | Stage::Saving) && editor.changes() > 0
    });
    let save = move || {
        let does = of(store, String::new(), Editor::save_said);
        let does = computed(move || SharedString::from(does.get()));
        let unsavable = of(store, true, |editor| !editor.savable());
        view()
            .w_full()
            .h(px(BUTTONS_HEIGHT + CHROME_BORDER_WIDTH))
            .flex_shrink_0()
            .flex_row()
            .border_b_1()
            .border_color(border)
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .justify_center()
                    .px(px(FIELD_PADDING))
                    .role(AccessibilityRole::Text)
                    .tooltip(hint(does))
                    .child(
                        text(does)
                            .text_size(px(LABEL_TEXT_SIZE))
                            .number_of_lines(1)
                            .text_color(move || theme().muted_foreground),
                    ),
            )
            .child(
                chrome_accent_button("Save", move || send(store, EditorMessage::SavePressed))
                    .h_full()
                    .flex_shrink_0()
                    .disabled(unsavable)
                    .border_l_1()
                    .border_color(border),
            )
    };

    let panel = view()
        .w(move || px(width.get()))
        .max_h(move || px(height.get()))
        .bg(move || theme().popover)
        // Every row owns the line under it: the last one's is the panel's.
        .border_t_1()
        .border_l_1()
        .border_r_1()
        .border_color(border)
        .child(
            view()
                .h(px(TITLE_HEIGHT))
                .flex_shrink_0()
                .flex_row()
                .bg(move || theme().card)
                .border_b_1()
                .border_color(border)
                .child(
                    // Cut short where it is longer than the row, with the
                    // whole of it in a tooltip.
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .justify_center()
                        .px(px(FIELD_PADDING))
                        .role(AccessibilityRole::Header)
                        .tooltip(hint(SharedString::from(title.clone())))
                        .child(
                            caption(title.to_uppercase(), TITLE_TEXT_SIZE)
                                .letter_spacing(AbsoluteLength::from(px(TITLE_LETTER_SPACING)))
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(
                    chrome_button(Icon::Close, BAR_ICON_SIZE, "Close", Tone::Danger, close)
                        .w(px(TITLE_CELL))
                        .h_full()
                        .flex_shrink_0()
                        .border_l_1()
                        .border_color(border),
                ),
        )
        .child(
            scroll()
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(body),
        )
        .child(when(told, move || {
            dynamic(move || {
                let line = if wrong.get() {
                    warning_strip(said)
                } else {
                    strip(said)
                };
                line.border_b_1().border_color(border).into_element()
            })
        }))
        .child(when(changed, save));

    dialog()
        .animation(ModalAnimation::Fade)
        .label(LABEL)
        .on_cancel(close)
        .child(
            view()
                .flex_1()
                .w_full()
                .h_full()
                .items_center()
                .justify_center()
                .on_layout(move |frame: &Bounds<Points>| {
                    room.set((frame.size.width.0, frame.size.height.0));
                })
                .child(
                    button()
                        .absolute()
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .bg(move || theme().background.opacity(BACKDROP_OPACITY))
                        .accessibility_label("Cancel")
                        .on_press(close),
                )
                .child(panel),
        )
}

/// What cannot be written, the fields, and the cover's line.
fn form(store: Store) -> impl IntoElement {
    let fields: Vec<Field> = now(store, Vec::new(), |editor| editor.fields().collect());
    let notice = of(store, None, Editor::notice);
    let noticed = computed(move || notice.with(Option::is_some));
    let said = computed(move || notice.get().unwrap_or_default());
    // Read of the model once for all the rows, which each follow these.
    let invalid = of(store, None, Editor::invalid);
    let locked = of(store, true, |editor| !editor.editable());
    let first = fields.first().copied();
    let rows = fields.into_iter().fold(view().w_full(), |rows, field| {
        rows.child(field_row(store, field, Some(field) == first, invalid, locked))
    });
    view()
        .w_full()
        .child(when(noticed, move || {
            warning_strip(said)
                .border_b_1()
                .border_color(move || theme().border)
        }))
        .child(rows)
        .child(cover_row(store, locked))
}

/// A row's label cell: muted, in the accent when Save changes what it
/// names, in the destructive color when that cannot be saved as it is.
fn label(says: &'static str, touched: Memo<bool>, invalid: Memo<bool>) -> impl IntoElement {
    view()
        .w(px(LABEL_WIDTH))
        .flex_shrink_0()
        .child(
            text(says)
                .text_size(px(LABEL_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if invalid.get() {
                        theme().destructive
                    } else if touched.get() {
                        theme().primary
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
}

fn row() -> View {
    view()
        .w_full()
        .h(px(FIELD_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .px(px(FIELD_PADDING))
        .border_b_1()
        .border_color(move || theme().border)
}

/// A tag's row: its name, and the field that holds what the files say of
/// it until something else is typed. `invalid` is the field that cannot
/// be saved as it is written, `locked` whether nothing can be typed.
fn field_row(
    store: Store,
    field: Field,
    focused: bool,
    invalid: Memo<Option<Field>>,
    locked: Memo<bool>,
) -> impl IntoElement {
    let value = of(store, String::new(), move |editor| editor.text(field).to_owned());
    let placeholder = of(store, String::new(), move |editor| {
        editor.placeholder(field).to_owned()
    });
    let touched = of(store, false, move |editor| editor.touched(field));
    let invalid = computed(move || invalid.get() == Some(field));
    let entry = input()
        .value(value)
        .on_change(move |text: &str| send(store, EditorMessage::Typed(field, text.to_owned())))
        .on_submit(move |_: &str| send(store, EditorMessage::SavePressed))
        .auto_focus(focused)
        .readonly(locked)
        .max_length(FIELD_MAX_LENGTH)
        .placeholder(placeholder)
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().popover).blend(color(theme().primary.opacity(0.35))))
        .label(field.label())
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(FIELD_TEXT_SIZE))
        .text_color(move || {
            if locked.get() {
                theme().muted_foreground
            } else {
                theme().foreground
            }
        });
    row()
        .focus_within(|s| s.bg(move || theme().background))
        .child(label(field.label(), touched, invalid))
        .child(entry)
}

/// The cover's row: whether the files have one or what is to become of
/// it, and the cells that pick another, remove it, or leave it.
fn cover_row(store: Store, locked: Memo<bool>) -> impl IntoElement {
    let border = move || theme().border;
    let said = of(store, String::new(), Editor::cover_said);
    let said = computed(move || SharedString::from(said.get()));
    let touched = of(store, false, Editor::cover_touched);
    let unremovable = of(store, true, |editor| {
        !editor.editable() || !editor.cover_removable()
    });
    let never = computed(|| false);
    row()
        .pr(px(0.0))
        .child(label("Cover", touched, never))
        .child(
            text(said)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(FIELD_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
        .child(when(touched, move || {
            chrome_text_button("Keep", move || send(store, EditorMessage::CoverKeepPressed))
                .h_full()
                .border_l_1()
                .border_color(border)
        }))
        .child(
            chrome_text_button("Remove", move || send(store, EditorMessage::CoverRemovePressed))
                .h_full()
                .disabled(unremovable)
                .border_l_1()
                .border_color(border),
        )
        .child(
            chrome_text_button("Choose\u{2026}", move || send(store, EditorMessage::CoverPressed))
                .h_full()
                .disabled(locked)
                .border_l_1()
                .border_color(border),
        )
}

/// What became of each file: its name over what was done or why nothing
/// was, those that were not written first and in the warning color.
fn report(store: Store) -> impl IntoElement {
    let lines = now(store, Vec::new(), |editor| editor.report().to_vec());
    lines.into_iter().fold(view().w_full(), |list, line| {
        let Line {
            name,
            written,
            said,
        } = line;
        list.child(
            view()
                .w_full()
                .px(px(FIELD_PADDING))
                .py(px(REPORT_PADDING_Y))
                .border_b_1()
                .border_color(move || theme().border)
                .role(AccessibilityRole::Text)
                .child(
                    text(name)
                        .text_size(px(FIELD_TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(said)
                        .text_size(px(REPORT_TEXT_SIZE))
                        .line_height(nsh_core::LineHeight::Multiple(1.5))
                        .text_color(move || {
                            if written {
                                color(theme().muted_foreground)
                            } else {
                                color(tokens::warning())
                            }
                        }),
                ),
        )
    })
}
