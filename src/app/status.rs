//! What other apps show of what plays (Settings > Status): what the user
//! chose of Discord and of VRChat ([`crate::status`]), and whether VRChat is
//! there. What VRChat asks of the player comes back as the messages the
//! app's own buttons send, as what the system's media controls ask does
//! ([`super::media_session`]).

use super::{Effect, Model};
use crate::status::{discord, vrchat};

#[cfg(not(target_os = "android"))]
pub(super) use shared::bind;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct State {
    pub(super) discord: discord::Preferences,
    pub(super) vrchat: vrchat::Preferences,
    /// Whether something listens where VRChat does; none when there is no
    /// knowing, and while it is off.
    pub(super) reached: Option<bool>,
}

impl State {
    /// What the user chose last. A phone shows what plays in neither, and
    /// reads nothing: what a computer's backup says of them stays unheeded.
    pub(super) fn restored() -> Self {
        if cfg!(target_os = "android") {
            return Self::default();
        }
        Self {
            discord: discord::saved(),
            vrchat: vrchat::saved(),
            reached: None,
        }
    }
}

/// What was chosen is the whole of it, made out of what was before.
#[derive(Debug, Clone)]
pub(crate) enum Message {
    DiscordChosen(discord::Preferences),
    VrchatChosen(vrchat::Preferences),
    /// VRChat is there, or is not, or there is no knowing.
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone looks for no VRChat")
    )]
    Reached(Option<bool>),
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let state = &mut model.status;
    match message {
        Message::DiscordChosen(discord) if discord != state.discord => {
            state.discord.clone_from(&discord);
            vec![Effect::ShareOnDiscord(discord)]
        }
        Message::VrchatChosen(vrchat) if vrchat != state.vrchat => {
            if !vrchat.shown {
                state.reached = None;
            }
            state.vrchat.clone_from(&vrchat);
            vec![Effect::ShareInVrchat(vrchat)]
        }
        Message::DiscordChosen(_) | Message::VrchatChosen(_) => Vec::new(),
        Message::Reached(reached) => {
            // One told just before it was turned off comes after that.
            state.reached = reached.filter(|_| state.vrchat.shown);
            Vec::new()
        }
    }
}

/// What the app and VRChat tell each other beside the song.
#[cfg(not(target_os = "android"))]
mod shared {
    use nsh_core::prelude::*;
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;
    use crate::app::{Message as AppMessage, Store, media_session, queue};
    use crate::audio;
    use crate::platform::vrchat::{self as link, Player, Told};
    use crate::status::vrchat::{Part, Repeat};

    /// Has what VRChat asks drive `store`, and tells it of the player what it
    /// is to show. `player` is the engine's ([`audio::Player::sender`]).
    pub(in crate::app) fn bind(store: Store, player: std::sync::mpsc::Sender<audio::Command>) {
        let (tells, mut told) = unbounded_channel();
        link::listen(move |tell| {
            if let Told::Remote(remote) = tell
                && let Some(command) = media_session::at_once(remote)
            {
                player.send(command).ok();
            }
            tells.send(tell).ok();
        });
        spawn(async move {
            while let Some(tell) = told.recv().await {
                if let Some(message) = message(tell) {
                    store.dispatch(message);
                }
            }
        });

        let shown = store.select(shown);
        effect(move || {
            if let Some(player) = shown.get() {
                link::tell(player);
            }
        });
    }

    /// The app's message for what VRChat tells.
    pub(super) fn message(told: Told) -> Option<AppMessage> {
        Some(match told {
            Told::Remote(remote) => return media_session::message(remote),
            Told::Volume(percent) => AppMessage::VolumeChanged(percent),
            Told::Shuffle(on) => AppMessage::ShuffleChosen(on),
            Told::Repeat(repeat) => AppMessage::RepeatChosen(match repeat {
                Repeat::Off => queue::Repeat::Off,
                Repeat::One => queue::Repeat::One,
                Repeat::All => queue::Repeat::All,
            }),
            Told::Reached(reached) => AppMessage::Status(Message::Reached(reached)),
        })
    }

    /// What VRChat is told of the player: nothing unless something there
    /// shows it.
    pub(super) fn shown(model: &Model) -> Option<Player> {
        let vrchat = &model.status.vrchat;
        let wanted = vrchat.shown && (vrchat.avatar || vrchat.shows(Part::Volume));
        wanted.then(|| Player {
            volume: model.playback.volume(),
            shuffled: model.queue.shuffled(),
            repeat: match model.queue.repeat() {
                queue::Repeat::Off => Repeat::Off,
                queue::Repeat::One => Repeat::One,
                queue::Repeat::All => Repeat::All,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::shared::{message, shown};
    use super::*;
    use crate::app::{Message as AppMessage, queue, update as update_app};
    use crate::platform::media::Remote;
    use crate::platform::vrchat::{Player, Told};
    use crate::status::vrchat::{Part, Placed, Repeat};

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update_app(app, AppMessage::Status(message))
    }

    fn vrchat_on() -> vrchat::Preferences {
        vrchat::Preferences { shown: true, ..vrchat::Preferences::default() }
    }

    #[test]
    fn a_choice_is_carried_out_once() {
        let mut app = Model::default();
        let discord = discord::Preferences { cover: false, ..discord::Preferences::default() };
        let effects = send(&mut app, Message::DiscordChosen(discord.clone()));
        assert_eq!(effects, [Effect::ShareOnDiscord(discord.clone())]);
        assert!(send(&mut app, Message::DiscordChosen(discord)).is_empty());

        let effects = send(&mut app, Message::VrchatChosen(vrchat_on()));
        assert_eq!(effects, [Effect::ShareInVrchat(vrchat_on())]);
        assert!(send(&mut app, Message::VrchatChosen(vrchat_on())).is_empty());
    }

    #[test]
    fn whether_vrchat_is_there_is_known_only_while_it_is_on() {
        let mut app = Model::default();
        let _ = send(&mut app, Message::VrchatChosen(vrchat_on()));
        let _ = send(&mut app, Message::Reached(Some(true)));
        assert_eq!(app.status.reached, Some(true));

        let _ = send(&mut app, Message::VrchatChosen(vrchat::Preferences::default()));
        assert_eq!(app.status.reached, None);
        // Told before it was off, and heard after.
        let _ = send(&mut app, Message::Reached(Some(true)));
        assert_eq!(app.status.reached, None);
    }

    #[test]
    fn what_the_avatar_asks_is_done_as_the_apps_own_buttons_do_it() {
        let mut app = Model::default();
        let mut ask = |told| {
            let _ = update_app(&mut app, message(told).unwrap());
            (app.playback.volume(), app.queue.shuffled(), app.queue.repeat())
        };
        assert_eq!(ask(Told::Volume(40)), (40, false, queue::Repeat::Off));
        assert_eq!(ask(Told::Shuffle(true)), (40, true, queue::Repeat::Off));
        assert_eq!(ask(Told::Repeat(Repeat::One)), (40, true, queue::Repeat::One));
        assert_eq!(ask(Told::Repeat(Repeat::All)), (40, true, queue::Repeat::All));
        assert!(matches!(message(Told::Remote(Remote::Next)), Some(AppMessage::NextPressed)));
    }

    #[test]
    fn the_player_is_told_of_only_where_something_in_vrchat_shows_it() {
        let mut app = Model::default();
        let _ = update_app(&mut app, AppMessage::VolumeChanged(40));
        let _ = update_app(&mut app, AppMessage::RepeatChosen(queue::Repeat::All));
        let told = Player { volume: 40, shuffled: false, repeat: Repeat::All };
        let volume = vec![Placed { part: Part::Volume, new_line: true }];
        for (preferences, wanted) in [
            (vrchat_on(), None),
            (vrchat::Preferences { avatar: true, ..vrchat_on() }, Some(told)),
            (vrchat::Preferences { parts: volume.clone(), ..vrchat_on() }, Some(told)),
            (
                vrchat::Preferences { shown: false, avatar: true, parts: volume, ..vrchat_on() },
                None,
            ),
        ] {
            app.status.vrchat = preferences;
            assert_eq!(shown(&app), wanted);
        }
    }
}
