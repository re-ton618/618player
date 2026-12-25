//! The panel of an editor. While closing it would lose what was changed in
//! it, it is not closed by accident: a press outside does nothing, and
//! Escape, or a phone's Back, asks first. Else both close it, as they do
//! any panel.

use nsh_core::prelude::*;

use crate::app::store::Store;
use crate::ui::{kept_panel, PanelFit, Question};

/// A [`kept_panel`] over what is edited, which has something `unsaved` or
/// not.
pub(super) fn edit_panel(
    store: Store,
    label: &'static str,
    unsaved: impl Fn() -> bool + Copy + 'static,
    close: impl Fn() + Copy + 'static,
    most: (f32, f32),
    content: impl FnOnce(PanelFit) -> View,
) -> impl IntoElement {
    let leave = move || {
        if !unsaved() {
            return close();
        }
        let question = Question {
            title: "Discard your changes?".to_owned(),
            says: "They are not saved yet.".to_owned(),
            no: "Keep editing".into(),
            yes: Some("Discard".into()),
        };
        store.once_sure(question, close);
    };
    let press_outside = move || {
        if !unsaved() {
            close();
        }
    };
    kept_panel((label, "Cancel"), leave, press_outside, most, content)
}
