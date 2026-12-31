//! Status: what Discord and VRChat show of what plays. What there is to
//! choose of either is there while it shows anything, and nothing of
//! VRChat's is worked out before.

use std::cell::Cell;
use std::rc::Rc;

use nsh_base::theme;
use nsh_core::prelude::*;

use super::arranged::{self, Said};
use super::CELL_PADDING;
use crate::app::store::Store;
use crate::app::{media_session, status, Message, Model};
use crate::platform::media::NowPlaying;
use crate::settings::arranged::{shift, toggle};
use crate::status::discord::{self, Line, Member};
use crate::status::vrchat::{
    self, compose, read_address, write_address, Bar, Between, Letters, Long, Moment, Pace, Part,
    Placed, Time, MOST_LINES, MOST_WORDS,
};
use crate::status::{Credits, Paused};
use crate::ui::{self, asked_row, choices_row, label_column_row, section_title, strip, warning_strip};

const OFF_ON: [(&str, bool); 2] = [("Off", false), ("On", true)];

const ON_DISCORD: &str = "Discord is told the song you play, and shows it on your profile. Its \
                          cover is looked up on iTunes by its artist and album.";
const IN_VRCHAT: &str = "The song you play shows in your chatbox, over your head. OSC must be on in \
                         VRChat: Action Menu > Options > OSC > Enabled.";
const IN_CLUBS: &str = "Some club worlds ask for no music in chatboxes. The world you are in is read \
                        from VRChat's log, and the public list of those clubs is fetched from GitHub.";
const BETWEEN_WORLDS: &str = "Paused music plays while VRChat loads a world, and pauses again once you \
                              are there.";
const AVATAR: &str = "For avatars with VRCOSC's media prefabs: play, skip, shuffle, repeat, the volume \
                      and seeking from the avatar's menu.";
const NOT_AN_ADDRESS: &str = "This is not an address: it is like 192.168.1.20, or 192.168.1.20:9000 \
                              with a port.";

/// What the cells of a line's or a part's row are called.
const SHOWN_THING: Said = Said {
    show: "Show",
    hide: "Hide",
    earlier: "Move earlier",
    later: "Move later",
};
/// The cell that starts a new line or stays on the one before: room for
/// "SAME LINE".
const LINE_CELL_WIDTH: f32 = 88.0;
/// The longest address: "255.255.255.255:65535".
const ADDRESS_LENGTH: u32 = 21;

/// The chatbox as it is now: a box in the middle of its block.
const PREVIEW_PADDING: f32 = 12.0;
const PREVIEW_WIDTH: f32 = 300.0;
const PREVIEW_TEXT_SIZE: f32 = 12.0;
const PREVIEW_LINE_HEIGHT: f32 = 1.5;

/// The preferences of one of the two, and what changes them.
struct Kept<P: 'static> {
    store: Store,
    /// As they are. The rows follow this and not the model, which changes
    /// with every tick of what plays.
    now: Memo<P>,
    of: fn(&Model) -> &P,
    chosen: fn(P) -> status::Message,
}

impl<P> Clone for Kept<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Copy for Kept<P> {}

impl<P: Clone + PartialEq> Kept<P> {
    fn new(store: Store, of: fn(&Model) -> &P, chosen: fn(P) -> status::Message) -> Self {
        Self { store, now: store.select(move |model| of(model).clone()), of, chosen }
    }

    fn select<T: PartialEq + 'static>(self, read: impl Fn(&P) -> T + 'static) -> Memo<T> {
        computed(move || self.now.with(&read))
    }

    /// Has them be as they are but for what `change` does.
    fn change<R>(self, change: impl FnOnce(&mut P) -> R) {
        // From the model: a field settles as the page goes, and `now` with it.
        let mut changed = self.store.peek(|model| (self.of)(model).clone());
        change(&mut changed);
        self.store.dispatch(Message::Status((self.chosen)(changed)));
    }

    /// The cells of the values one of them can have, `at` being where it is.
    fn choices<T: Copy + PartialEq + 'static>(
        self,
        values: impl IntoIterator<Item = (&'static str, T)>,
        at: fn(&mut P) -> &mut T,
        read: fn(&P) -> T,
    ) -> impl IntoIterator<Item = nsh_base::ButtonElement> {
        let chosen = self.select(read);
        values.into_iter().map(move |(label, value)| {
            ui::choice(
                label,
                move || chosen.get() == value,
                move || self.change(|preferences| *at(preferences) = value),
            )
            .border_l_1()
            .border_color(move || theme().border)
        })
    }
}

/// The [`Kept::choices`] of one field of the preferences.
macro_rules! of {
    ($kept:ident . $field:ident, $values:expr) => {
        $kept.choices($values, |p| &mut p.$field, |p| p.$field)
    };
}

/// Every one of `all`, by its label.
fn labelled<T: Copy, const N: usize>(all: [T; N], label: fn(T) -> &'static str) -> [(&'static str, T); N] {
    all.map(|one| (label(one), one))
}

pub(super) fn page(store: Store) -> View {
    let discord = Kept::new(store, |model| &model.status.discord, status::Message::DiscordChosen);
    let vrchat = Kept::new(store, |model| &model.status.vrchat, status::Message::VrchatChosen);
    view()
        .w_full()
        .child(section_title("Discord"))
        .child(asked_row("Show what plays", ON_DISCORD, of!(discord.shown, OFF_ON)))
        .child(when(discord.select(|p| p.shown), move || of_discord(discord)))
        .child(section_title("VRChat"))
        .child(asked_row("Show what plays", IN_VRCHAT, of!(vrchat.shown, OFF_ON)))
        .child(when(vrchat.select(|p| p.shown), move || of_vrchat(vrchat)))
}

fn of_discord(discord: Kept<discord::Preferences>) -> View {
    let covers = [("App icon", false), ("Album", true)];
    let progress = [("Hidden", false), ("Shown", true)];
    let lines = discord.select(|p| p.lines.clone());
    let reset = move || discord.change(|p| p.lines = discord::Preferences::default().lines);

    view()
        .w_full()
        .child(choices_row("Cover", of!(discord.cover, covers)))
        .child(choices_row("Progress", of!(discord.progress, progress)))
        .child(choices_row("When paused", of!(discord.paused, labelled(Paused::ALL, Paused::label))))
        .child(member_list(discord))
        .child(arranged::title("Discord lines", reset))
        .child(dynamic(move || {
            let shown = lines.get();
            untracked(move || arranged::rows(&shown, Line::ALL, |line, shown| line_row(discord, line, shown)))
                .into_element()
        }))
}

/// What the member list says: the second line is offered while there is
/// one, and the first is said in its place otherwise.
fn member_list(discord: Kept<discord::Preferences>) -> impl IntoElement {
    let second = discord.select(|p| p.lines.len() > 1);
    dynamic(move || {
        let second = second.get();
        untracked(move || {
            let offered = Member::ALL.into_iter().filter(|&member| second || member != Member::Second);
            let cells = discord.choices(
                offered.map(|member| (member.label(), member)),
                |p| &mut p.member,
                |p| match p.member {
                    Member::Second if p.lines.len() < 2 => Member::First,
                    member => member,
                },
            );
            choices_row("Member list", cells).into_element()
        })
    })
}

fn line_row(discord: Kept<discord::Preferences>, line: Line, shown: bool) -> View {
    arranged::row(
        &SHOWN_THING,
        line.label(),
        shown,
        None,
        move |earlier| discord.change(|p| shift(&mut p.lines, &line, earlier)),
        move || discord.change(|p| toggle(&mut p.lines, line)),
    )
}

/// All there is to VRChat while it is on: whether it answers, the chatbox
/// as it is now, what is in that, and the rest VRChat is asked and told.
fn of_vrchat(vrchat: Kept<vrchat::Preferences>) -> View {
    let border = move || theme().border;
    let reached = vrchat.store.select(|model| model.status.reached);
    let parts = vrchat.select(|p| p.parts.clone());
    let reset = move || vrchat.change(|p| p.parts = vrchat::Preferences::default().parts);
    // A row for what styles a part is there while the part is.
    let has = move |part| vrchat.select(move |p| p.shows(part));
    let time = move || choices_row("Time", of!(vrchat.time, labelled(Time::ALL, Time::label)));
    let progress = move || choices_row("Progress", of!(vrchat.bar, labelled(Bar::ALL, Bar::label)));
    let shared = vrchat.select(vrchat::Preferences::shares_a_line);
    let between =
        move || choices_row("Between", of!(vrchat.between, labelled(Between::ALL, Between::label)));
    let named = vrchat.select(vrchat::Preferences::shows_a_name);
    let names = move || {
        view()
            .w_full()
            .child(choices_row("Letters", of!(vrchat.letters, labelled(Letters::ALL, Letters::label))))
            .child(choices_row("Long names", of!(vrchat.long, labelled(Long::ALL, Long::label))))
    };
    // The world is read from the log of a VRChat on this computer, and
    // there is none for a Mac.
    let logged = vrchat.select(|p| p.address.ip().is_loopback() && !cfg!(target_os = "macos"));
    let worlds = move || {
        view()
            .w_full()
            .child(asked_row("Hide in club worlds", IN_CLUBS, of!(vrchat.quiet_in_clubs, OFF_ON)))
            .child(asked_row("Play between worlds", BETWEEN_WORLDS, of!(vrchat.between_worlds, OFF_ON)))
    };
    let small = [("Normal", false), ("Small", true)];

    view()
        .w_full()
        .child(dynamic(move || {
            let said = match reached.get()? {
                true => "VRChat is connected.",
                false => "VRChat is not open, or OSC is off in it.",
            };
            Some(strip(said).border_b_1().border_color(border).into_element())
        }))
        .child(preview(vrchat))
        .child(arranged::title("VRChat text", reset))
        .child(dynamic(move || {
            let shown = parts.get();
            untracked(move || part_rows(vrchat, &shown)).into_element()
        }))
        .child(when(has(Part::Words), move || words(vrchat)))
        .child(when(shared, between))
        .child(when(has(Part::Time), time))
        .child(when(has(Part::Progress), progress))
        .child(when(named, names))
        .child(choices_row("Box", of!(vrchat.small, small)))
        .child(choices_row("When paused", of!(vrchat.paused, labelled(Paused::ALL, Paused::label))))
        .child(choices_row("Announce new songs", of!(vrchat.announce, OFF_ON)))
        .child(choices_row("Updates every", of!(vrchat.pace, labelled(Pace::ALL, Pace::label))))
        .child(section_title("VRChat connection"))
        .child(address(vrchat))
        .child(asked_row("Avatar controls", AVATAR, of!(vrchat.avatar, OFF_ON)))
        // Last, as the address brings and takes them.
        .child(when(logged, worlds))
}

fn part_rows(vrchat: Kept<vrchat::Preferences>, shown: &[Placed]) -> View {
    let parts: Vec<_> = shown.iter().map(|placed| placed.part).collect();
    arranged::rows(&parts, Part::ALL, |part, is_shown| {
        // The first starts the first line whatever it is told.
        let follows = shown.iter().skip(1).find(|placed| placed.part == part);
        arranged::row(
            &SHOWN_THING,
            part.label(),
            is_shown,
            follows.map(|&placed| line_cell(vrchat, placed)),
            move |earlier| vrchat.change(|p| p.shift(part, earlier)),
            move || vrchat.change(|p| p.toggle(part)),
        )
    })
}

/// Whether a part starts a line of its own, or follows the one before it.
fn line_cell(vrchat: Kept<vrchat::Preferences>, Placed { part, new_line }: Placed) -> nsh_base::ButtonElement {
    let (tag, does) = if new_line {
        ("NEW LINE", "Put on the same line")
    } else {
        ("SAME LINE", "Start a new line")
    };
    arranged::tag_cell(tag, LINE_CELL_WIDTH, new_line, does, move || {
        vrchat.change(|p| p.break_line(part))
    })
}

/// The chatbox's text as it is now, its lines centered as VRChat has them.
/// It is as tall as the chosen parts can make it, and a long line is cut:
/// what is under it stays in its place whatever plays.
fn preview(vrchat: Kept<vrchat::Preferences>) -> View {
    let border = move || theme().border;
    let said = chatbox_text(vrchat);
    let is_text = computed(move || said.with(Result::is_ok));
    // By its place: a second that passes changes the lines that tell it.
    let lines = move || {
        said.with(|said| {
            let said = said.as_deref().unwrap_or_else(|none| none);
            said.split('\n').map(|line| SharedString::from(line.to_owned())).enumerate().collect::<Vec<_>>()
        })
    };
    let most_lines = vrchat.select(most_lines);
    view()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .p(px(PREVIEW_PADDING))
        .border_b_1()
        .border_color(border)
        .child(
            view()
                .w(px(PREVIEW_WIDTH))
                .max_w_full()
                .px(px(CELL_PADDING))
                .py(px(CELL_PADDING))
                .bg(move || theme().card)
                .border_1()
                .border_color(border)
                .child(
                    view()
                        .w_full()
                        .min_h(move || {
                            let line_height = PREVIEW_TEXT_SIZE * PREVIEW_LINE_HEIGHT * font_scale();
                            px(most_lines.get() as f32 * line_height)
                        })
                        .justify_center()
                        .child(each(
                            lines,
                            |(at, _): &(usize, SharedString)| *at,
                            move |line, _| {
                                text(move || line.with(|(_, line)| line.clone()))
                                    .text_size(px(PREVIEW_TEXT_SIZE))
                                    .line_height(nsh_core::LineHeight::Multiple(PREVIEW_LINE_HEIGHT))
                                    .number_of_lines(1)
                                    .text_center()
                                    .text_color(move || {
                                        if is_text.get() { theme().foreground } else { theme().muted_foreground }
                                    })
                            },
                        )),
                ),
        )
}

/// What the chatbox says now, or of a sample song while none plays; or why
/// it says nothing.
fn chatbox_text(vrchat: Kept<vrchat::Preferences>) -> Memo<Result<String, &'static str>> {
    let store = vrchat.store;
    let playing = store.select(media_session::shown);
    let at = store.select(|model| {
        let at = if model.room.tuned() {
            model.room.position_ms()
        } else {
            model.playback.position_ms()
        };
        // By the second, as the time is written.
        at / 1_000 * 1_000
    });
    let volume = store.select(|model| model.playback.volume());
    let of_song = move |preferences: &vrchat::Preferences, song: &NowPlaying| {
        let position_ms = at.get();
        // As many updates as there were had it played from its start.
        let turn = u128::from(position_ms) / preferences.pace.every().as_millis();
        let unknown = Credits::default();
        let moment = Moment {
            title: &song.title,
            artist: song.artist.as_deref(),
            album: song.album.as_deref(),
            credits: song.credits.as_deref().unwrap_or(&unknown),
            duration_ms: song.duration_ms,
            position_ms,
            playing: song.playing,
            volume: volume.get(),
            announced: false,
            turn: u32::try_from(turn).unwrap_or(u32::MAX),
        };
        compose(preferences, &moment)
    };
    let of_sample = move |preferences: &vrchat::Preferences| {
        let credits = Credits {
            album_artist: Some("Claude Debussy".to_owned()),
            genre: Some("Classical".to_owned()),
            track_number: Some(3),
        };
        let moment = Moment {
            title: "Clair de lune",
            artist: Some("Claude Debussy"),
            album: Some("Suite bergamasque"),
            credits: &credits,
            duration_ms: Some(300_000),
            position_ms: 84_000,
            playing: true,
            volume: volume.get(),
            announced: false,
            turn: 0,
        };
        compose(preferences, &moment)
    };
    computed(move || {
        let text = vrchat.now.with(|preferences| {
            playing.with(|playing| match playing {
                Some(song) if !song.playing && preferences.paused == Paused::Hidden => None,
                Some(song) => Some(of_song(preferences, song)),
                None => Some(of_sample(preferences)),
            })
        });
        match text {
            None => Err("Hidden while paused."),
            Some(text) if text.is_empty() => Err("This song has none of what is shown."),
            Some(text) => Ok(text),
        }
    })
}

/// The most lines the chosen parts make: those they start, and the one that
/// says a song is paused where no time does.
fn most_lines(preferences: &vrchat::Preferences) -> usize {
    let parts = &preferences.parts;
    // The first starts one whatever it is told.
    let started = 1 + parts.iter().skip(1).filter(|placed| placed.new_line).count();
    (started + usize::from(!preferences.shows(Part::Time))).min(MOST_LINES)
}

/// The user's own words.
fn words(vrchat: Kept<vrchat::Preferences>) -> View {
    let field = ui::Field {
        typed: signal(vrchat.now.with_untracked(|p| p.words.clone())),
        placeholder: "What you want to say",
        most: MOST_WORDS as u32,
        auto_focus: false,
        select_on_focus: false,
        edged: true,
        digits: false,
    };
    let keep = move |typed: &str| vrchat.change(|p| p.words = typed.to_owned());
    label_column_row("Your text").child(settled_field(field, keep))
}

/// Where VRChat listens, kept if it reads as an address; an empty field is
/// this computer. Under it, that what is typed does not read as one.
fn address(vrchat: Kept<vrchat::Preferences>) -> View {
    let border = move || theme().border;
    let read = |typed: &str| match typed.trim() {
        "" => Some(vrchat::Preferences::default().address),
        typed => read_address(typed),
    };
    let typed = signal(vrchat.now.with_untracked(|p| write_address(p.address)));
    let wrong = computed(move || typed.with(|typed| read(typed).is_none()));
    let field = ui::Field {
        typed,
        placeholder: "127.0.0.1",
        most: ADDRESS_LENGTH,
        auto_focus: false,
        select_on_focus: true,
        edged: true,
        digits: false,
    };
    let keep = move |text: &str| {
        if let Some(address) = read(text) {
            // As it was read; the field may be gone.
            typed.try_set(write_address(address));
            vrchat.change(|p| p.address = address);
        }
    };
    view()
        .w_full()
        .child(label_column_row("Address").child(settled_field(field, keep)))
        .child(when(wrong, move || {
            warning_strip(NOT_AN_ADDRESS).border_b_1().border_color(border)
        }))
}

/// A field whose text `keep` is told on Enter, once the field is left and
/// as it goes, if any was typed since: never while it is typed, when an
/// address may be another device's for a moment.
fn settled_field(field: ui::Field<&'static str>, keep: impl Fn(&str) + 'static) -> View {
    // Apart from the field's signal, which is gone before a cleanup runs.
    let draft = Rc::new(Cell::new(None::<String>));
    let settle = Rc::new({
        let draft = Rc::clone(&draft);
        move || {
            if let Some(typed) = draft.take() {
                keep(&typed);
            }
        }
    });
    let at = element_ref();
    let (left, gone) = (Rc::clone(&settle), Rc::clone(&settle));
    at.on_focus_out(move || left());
    // A tab closed by its key takes the focus watch with it.
    cleanup(move || gone());
    let on_change = move |typed: &str| draft.set(Some(typed.to_owned()));
    ui::field_at(at, field, on_change, move || settle())
}
