//! Questions over the window, in the app's own look: a heading, what the
//! user is to know before, and the cells that answer it. [`ask`] waits for a
//! yes or a no, [`tell`] only says something; [`questions`], which each
//! layout has over all else, shows them, one after another. [`asking`] is
//! the look alone, for a question that is the model's.

use std::cell::Cell;
use std::rc::Rc;

use nsh_base::{button, theme, ButtonElement};
use nsh_core::element::global;
use nsh_core::prelude::*;
use tokio::sync::oneshot;

use super::{chrome_danger_button, chrome_text_button, tracked_dialog};

const PANEL_WIDTH: f32 = 400.0;
/// What the panel leaves at least of the window around it.
const SCREEN_INSET: f32 = 16.0;
const PADDING: f32 = 12.0;
const LINES_GAP: f32 = 6.0;
const TITLE_TEXT_SIZE: f32 = 13.0;
const TEXT_SIZE: f32 = 11.0;
const BUTTONS_HEIGHT: f32 = 32.0;
/// What the window shows through the backdrop.
const BACKDROP_OPACITY: f32 = 0.6;

/// What is asked before something that is not to happen by accident.
#[derive(Clone, Debug)]
pub(crate) struct Question {
    pub(crate) title: String,
    pub(crate) says: String,
    /// The harmless answer: it has the focus, and Escape and a press
    /// outside give it too.
    pub(crate) no: SharedString,
    /// The answer that does it; none where something is only told.
    pub(crate) yes: Option<SharedString>,
}

/// Where the answer to a question goes. Shared, as a signal's value is one
/// that can be cloned.
type Answer = Rc<Cell<Option<oneshot::Sender<bool>>>>;

/// The questions that wait for an answer, the oldest first: that one is
/// shown.
#[derive(Clone, Default)]
struct Waiting {
    asked: Vec<(u64, Question, Answer)>,
    last: u64,
}

impl Waiting {
    fn add(&mut self, question: Question) -> (u64, oneshot::Receiver<bool>) {
        let (answer, answered) = oneshot::channel();
        self.last += 1;
        let answer = Rc::new(Cell::new(Some(answer)));
        self.asked.push((self.last, question, answer));
        (self.last, answered)
    }

    /// Answers the question `id`, once: a second press on its way finds it
    /// gone, and is no answer to the one behind it.
    fn answer(&mut self, id: u64, yes: bool) {
        if let Some(at) = self.asked.iter().position(|(asked, ..)| *asked == id) {
            let (.., answer) = self.asked.remove(at);
            if let Some(answer) = answer.take() {
                // Nobody waits for it any more: then nothing is done.
                let _ = answer.send(yes);
            }
        }
    }
}

/// Takes the question away with the task that asked it.
struct Asked(u64);

impl Drop for Asked {
    fn drop(&mut self) {
        let waiting = global::<Waiting>();
        if waiting.with_untracked(|waiting| waiting.asked.iter().any(|(id, ..)| *id == self.0)) {
            waiting.update(|waiting| waiting.answer(self.0, false));
        }
    }
}

/// Asks `question`; true only once the cell that says yes was pressed. The
/// question goes with the task that asks: `Store::once_sure` has one that
/// lasts.
pub(crate) async fn ask(question: Question) -> bool {
    let waiting = global::<Waiting>();
    let mut asked = waiting.get_untracked();
    let (id, answered) = asked.add(question);
    waiting.set(asked);
    let _asked = Asked(id);
    answered.await.unwrap_or(false)
}

/// Tells the user something, until they put it away.
pub(crate) async fn tell(title: String, says: String) {
    let no = "OK".into();
    ask(Question { title, says, no, yes: None }).await;
}

/// The question that is asked now, over the window.
pub(crate) fn questions() -> impl IntoElement {
    let waiting = global::<Waiting>();
    let shown = computed(move || {
        waiting.with(|waiting| waiting.asked.first().map(|(id, ..)| *id))
    });
    dynamic(move || {
        shown.get().and_then(|id| {
            let question = waiting.with_untracked(|waiting| {
                waiting.asked.first().map(|(_, question, _)| question.clone())
            });
            question.map(|question| shown_question(waiting, id, question).into_element())
        })
    })
}

fn shown_question(waiting: Signal<Waiting>, id: u64, question: Question) -> impl IntoElement {
    let Question { title, says, no, yes } = question;
    let answer = move |yes: bool| waiting.update(|waiting| waiting.answer(id, yes));
    let cell = |button: ButtonElement| button.flex_1().h_full();
    let mut answers = vec![cell(chrome_text_button(no.clone(), move || answer(false)))];
    answers.extend(yes.map(|yes| {
        cell(chrome_danger_button(yes, move || answer(true)))
            .border_l_1()
            .border_color(move || theme().border)
    }));
    asking(title, vec![says], answers, no, move || answer(false))
}

/// How tall a window is to be for the question in it: 0 while there is none.
#[derive(Clone, Copy, Default)]
struct Height(f32);

pub(crate) fn asked_height() -> Memo<f32> {
    let height = global::<Height>();
    computed(move || height.get().0)
}

/// Has [`asked_height`] tell of `question` for as long as the calling owner
/// lives, with `beside` for what is over and under it.
pub(crate) fn tells_height(question: View, beside: f32) -> View {
    let height = global::<Height>();
    cleanup(move || height.set(Height::default()));
    question.on_layout(move |frame: &Bounds<Points>| {
        height.set(Height(frame.size.height.0 + beside));
    })
}

/// A question in itself: `title`, what the user is to know before (`says`),
/// in `color`, and the cells that answer it.
pub(crate) fn question_box(
    title: String,
    says: Vec<String>,
    color: fn() -> AdaptiveColor,
    answers: Vec<ButtonElement>,
) -> View {
    let said = says.into_iter().map(|line| text(line).text_size(px(TEXT_SIZE)).text_color(color));
    let header = view()
        .w_full()
        .p(px(PADDING))
        .gap(px(LINES_GAP))
        .child(
            text(title)
                .text_size(px(TITLE_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .children(said.collect::<Vec<_>>());
    let buttons = view()
        .w_full()
        .h(px(BUTTONS_HEIGHT))
        .flex_row()
        .border_t_1()
        .border_color(move || theme().border)
        .children(answers);
    view()
        .w_full()
        .flex_shrink_0()
        .bg(move || theme().popover)
        .child(header)
        .child(buttons)
}

/// A question over the window: `title`, what the user is to know before
/// (`says`), and the cells that answer it; the first of them that can be
/// pressed has the focus. A press outside, called `closes`, and Escape
/// `close` it.
pub(crate) fn asking(
    title: String,
    says: Vec<String>,
    answers: Vec<ButtonElement>,
    closes: impl Into<SharedString>,
    close: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let closes: SharedString = closes.into();
    let panel = question_box(title.clone(), says, || theme().muted_foreground, answers)
        .max_w(px(PANEL_WIDTH))
        .border_1()
        .border_color(move || theme().border);
    let panel = tells_height(panel, 2.0 * SCREEN_INSET);
    let backdrop = button()
        .absolute()
        .top(px(0.0))
        .bottom(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .bg(move || theme().background.opacity(BACKDROP_OPACITY))
        // The keyboard has Escape for it, and the cells.
        .focusable(false)
        .accessibility_label(closes)
        .on_press(close);
    tracked_dialog()
        .animation(ModalAnimation::Fade)
        .label(title)
        .on_cancel(close)
        .child(
            view()
                .flex_1()
                .w_full()
                .h_full()
                .p(px(SCREEN_INSET))
                .items_center()
                .justify_center()
                .child(backdrop)
                .child(panel),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(title: &str) -> Question {
        Question {
            title: title.to_owned(),
            says: String::new(),
            no: "Cancel".into(),
            yes: Some("Delete".into()),
        }
    }

    #[test]
    fn a_second_press_does_not_answer_the_question_behind_the_first() {
        let mut waiting = Waiting::default();
        let (first, mut sure) = waiting.add(question("Delete the playlist?"));
        let (second, mut other) = waiting.add(question("Leave the room?"));
        waiting.answer(first, true);
        waiting.answer(first, true);
        assert_eq!(sure.try_recv(), Ok(true));
        assert!(other.try_recv().is_err());
        assert_eq!(waiting.asked[0].1.title, "Leave the room?");
        waiting.answer(second, false);
        assert_eq!(other.try_recv(), Ok(false));
        assert!(waiting.asked.is_empty());
    }
}
