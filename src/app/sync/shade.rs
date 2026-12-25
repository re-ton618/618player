//! What a phone shows of a sync while nobody looks at the app: how far it
//! is, in a notification that keeps it going with the screen off, and what
//! came of it once it is over ([`crate::platform::sync_shade`]). A computer
//! has no use for either.

#[cfg(target_os = "android")]
use nsh_core::prelude::*;

use super::{Shown, State};

/// How a sync stands, in a line under a title.
#[derive(Debug, Clone, PartialEq)]
struct Shade {
    title: String,
    text: String,
    /// How much of it is done, where that is known.
    share: Option<f32>,
}

/// What there is to show: the sync that is under way, or whose last words
/// are on their way still; or what came of the last one.
#[derive(Debug, Clone, PartialEq, Default)]
struct Shades {
    now: Option<Shade>,
    over: Option<Shade>,
}

impl Shades {
    fn of(state: &State) -> Self {
        let over = state.over.as_ref().map(|over| Shade {
            title: match over.ended {
                None => format!("Sync with {} is done", over.device),
                Some(_) => format!("Sync with {} ended early", over.device),
            },
            text: over.ended.iter().chain(&over.lines).cloned().collect::<Vec<_>>().join("\n"),
            share: None,
        });
        let name = state.with();
        let title = format!("Sync with {name}");
        let now = match state.shows() {
            Shown::Devices => state.lingers.then(|| Shade {
                title: "Sync".to_owned(),
                text: "Finishing\u{2026}".to_owned(),
                share: None,
            }),
            Shown::Busy(text) => Some(Shade { title, text, share: None }),
            Shown::Choosing => Some(Shade {
                title,
                text: "Choose in the app what goes and what comes.".to_owned(),
                share: None,
            }),
            Shown::Going { is_away: true, .. } => Some(Shade {
                title,
                text: format!("{name} is not there. It goes on by itself once it is back."),
                share: state.going().map(|going| going.whole().1),
            }),
            Shown::Going { .. } => state.going().map(|going| {
                let (text, share) = going.whole();
                Shade { title, text, share: Some(share) }
            }),
        };
        Self { now, over }
    }
}

/// Has the notification follow `store`, and its Stop stop the sync.
#[cfg(target_os = "android")]
pub(in crate::app) fn bind(store: crate::app::Store) {
    use crate::app::Message as AppMessage;
    use crate::platform::sync_shade;
    use nsh_core::platform::Lifecycle;

    let (stops, mut stopped) = tokio::sync::mpsc::unbounded_channel();
    sync_shade::listen(move || {
        let _ = stops.send(());
    });
    spawn(async move {
        while stopped.recv().await.is_some() {
            store.dispatch(AppMessage::Sync(super::Message::LeavePressed));
        }
    });

    effect(move || {
        if lifecycle() == Lifecycle::Active {
            sync_shade::seen();
        }
    });

    let shades = store.select(|model| Shades::of(&model.sync));
    let before = std::cell::RefCell::new(Shades::default());
    effect(move || {
        let shades = shades.get();
        let before = before.replace(shades.clone());
        if shades.now != before.now {
            match &shades.now {
                Some(now) => sync_shade::show(&now.title, &now.text, now.share),
                None => sync_shade::clear(),
            }
        }
        // Who looks at the app has it there.
        if shades.over != before.over
            && let Some(over) = &shades.over
            && untracked(lifecycle) != Lifecycle::Active
        {
            sync_shade::done(&over.title, &over.text);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::sync::going::Over;

    #[test]
    fn a_sync_shows_until_its_last_words_are_said_and_then_what_came_of_it() {
        let mut state = State::default();
        assert_eq!(Shades::of(&state), Shades::default());
        state.lingers = true;
        state.over = Some(Over {
            device: "PC".to_owned(),
            ended: None,
            lines: vec!["2 songs came from PC".to_owned(), "1 song went to PC".to_owned()],
            failed: Vec::new(),
            more: 0,
        });
        let shades = Shades::of(&state);
        assert_eq!(shades.now.unwrap().text, "Finishing\u{2026}");
        let over = shades.over.unwrap();
        assert_eq!(over.title, "Sync with PC is done");
        assert_eq!(over.text, "2 songs came from PC\n1 song went to PC");
        state.lingers = false;
        assert_eq!(Shades::of(&state).now, None);
    }
}
