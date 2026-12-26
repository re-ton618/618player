//! The phone's Settings tab, in two pages (`super::pages`): the
//! categories, each its name over what it holds; then the chosen one's
//! sections under the bar back to them, the desktop's sections until the
//! phone draws its own.

use nsh_core::prelude::*;

use super::pages::{back_bar, index_row, Pages};
use crate::app::settings_tab::Category;
use crate::app::store::{store, Store};
use crate::app::tabs::Kind;
use crate::app::view::category_page;
use crate::app::{Layout, Message};
use crate::ui::scroll;

const KIND: Kind = Kind::Settings;

/// The Settings tab: the chosen category's page while it shows one, else
/// the categories.
pub(super) fn settings(pages: Pages) -> impl IntoElement {
    let store = store();
    view().flex_1().min_h(px(0.0)).child(dynamic(move || {
        if pages.shows_page(KIND) {
            page(store, pages).into_element()
        } else {
            index(store, pages).into_element()
        }
    }))
}

/// Every category, which scroll; a press opens its page.
fn index(store: Store, pages: Pages) -> impl IntoElement {
    let row = move |category: Category| {
        index_row(
            category.label().into(),
            category.summary().into(),
            move || {
                store.dispatch(Message::SettingsCategoryPressed(category));
                pages.open(KIND);
            },
        )
    };
    scroll().flex_1().min_h(px(0.0)).child(
        view()
            .w_full()
            .role(AccessibilityRole::List)
            .label("Settings categories")
            .children(Category::offered(Layout::Mobile).map(row)),
    )
}

/// The chosen category's page: the bar back to the categories over its
/// sections, which scroll. Only the index sets the category, and the page
/// is made again each time it opens from there.
fn page(store: Store, pages: Pages) -> View {
    let category = store.peek(|model| model.settings_category);
    view()
        .flex_1()
        .min_h(px(0.0))
        .child(back_bar(pages, KIND, "Settings"))
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(category_page(store, category)),
        )
}
