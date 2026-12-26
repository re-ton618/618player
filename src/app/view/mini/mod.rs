mod frame;
mod list;
mod top;

use nsh_base::theme;
use nsh_core::prelude::*;

use super::join_prompt::{join_prompt, room_answers};
use crate::app::room_shade::{asked_in_mini, Question};
use crate::app::store::{store, Store};
#[cfg(not(target_os = "macos"))]
use crate::app::view::window_frame::{resize_edges, side_edges};
use crate::theme as tokens;
use crate::ui::{dialog_open, question_box, questions, tells_height};

pub(crate) use frame::attributes;

/// The mini player's content: what plays over the library's songs, over the
/// edges that resize the frameless window (macOS resizes its framed one
/// itself), and over all that what the user is asked. What a room asks lies
/// over the songs alone, so that what plays can be worked meanwhile. Every
/// scroll view in it draws the app's bar.
pub(crate) fn root() -> impl IntoElement {
    crate::ui::use_app_scrollbars();
    let store = store();
    frame::hold(store);
    // Chosen in the Settings of the full window, which this one hides.
    let listed = store.peek(|model| model.mini.preferences.list);
    let asked = store.select(asked_in_mini);
    let dialog = dialog_open();
    let under_top = view()
        .flex_1()
        .min_h(px(0.0))
        .children(listed.then(list::list))
        // One question at a time.
        .child(dynamic(move || {
            asked.get().filter(|_| !dialog()).map(|asked| room_question(store, asked).into_element())
        }));
    let root = view()
        .flex_1()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .text_size(px(11.0))
        .child(top::top())
        .child(under_top);
    #[cfg(not(target_os = "macos"))]
    let root = if listed { root.children(resize_edges()) } else { root.children(side_edges()) };
    root.child(join_prompt()).child(questions())
}

/// What a room asks, right under the top.
fn room_question(store: Store, asked: Question) -> View {
    let no = (asked.no, asked.answered(false));
    let yes = (asked.yes, asked.answered(true));
    let answers = room_answers(store, asked.who, no, yes);
    let color = if asked.warns { tokens::warning } else { || theme().muted_foreground };
    let says = Some(asked.text).filter(|text| !text.is_empty());
    let question = question_box(asked.title, says.into_iter().collect(), color, answers)
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .border_b_1()
        .border_color(move || theme().border);
    let top = store.peek(|model| top::head_height(model.mini.preferences.text));
    tells_height(question, top)
}
