//! The reactions to what plays in a room, as the app has them: the host's
//! record of its last plays, which every guest is told the whole of, and
//! what a song's row shows of a play's ([`Badge`]).

use crate::platform::room::{Member, Reacted, Reaction, Reactions, MOST_PLAYS, MOST_REACTED};

/// What the user is called among them, where a line begins with it.
const YOU: &str = "You";
/// The most names a badge tells one by one.
const MOST_NAMED: usize = 12;

/// The last plays of the room this player hosts, the last one last, each
/// with what the people of the room made of it, the first to react first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Plays(Vec<(u64, Vec<Reacted>)>);

impl Plays {
    /// The play of this number begins: nobody reacted to it yet, and the
    /// first of too many is reacted to no more.
    pub(super) fn begins(&mut self, play: u64) {
        if self.0.len() >= MOST_PLAYS {
            self.0.remove(0);
        }
        self.0.push((play, Vec::new()));
    }

    /// The plays of the room this player hosts from here on, the last one
    /// last, as it knows them from when it was its guest: what everybody made
    /// of each, and what `me` did.
    pub(super) fn taken_over(
        plays: impl Iterator<Item = (u64, Vec<Reacted>, Reactions)>,
        me: &Member,
    ) -> Self {
        let mut taken = Self::default();
        for (play, mut by, mine) in plays {
            by.retain(|reacted| reacted.member.id != me.id);
            if !mine.is_empty() {
                by.push(Reacted {
                    member: me.clone(),
                    reactions: mine,
                });
            }
            taken.begins(play);
            if let Some((_, had)) = taken.0.last_mut() {
                *had = by;
            }
        }
        taken
    }

    /// Those of them that anybody reacted to, and how.
    pub(super) fn reacted(&self) -> impl Iterator<Item = (u64, &Vec<Reacted>)> {
        self.0.iter().filter(|(_, by)| !by.is_empty()).map(|(play, by)| (*play, by))
    }

    /// The member `was` is `now` in the room.
    pub(super) fn renumbered(&mut self, was: u64, now: u64) {
        let reacted = self.0.iter_mut().flat_map(|(_, by)| by);
        for reacted in reacted.filter(|reacted| reacted.member.id == Some(was)) {
            reacted.member.id = Some(now);
        }
    }

    pub(super) fn of(&self, play: u64) -> Option<&Vec<Reacted>> {
        self.0.iter().find(|(number, _)| *number == play).map(|(_, by)| by)
    }

    /// What `member` made of `play` is `reactions` now: the whole of what
    /// everybody did, when that is news. None for a play that is reacted
    /// to no more, or never was.
    pub(super) fn react(
        &mut self,
        play: u64,
        member: Member,
        reactions: Reactions,
    ) -> Option<Vec<Reacted>> {
        let (_, by) = self.0.iter_mut().find(|(number, _)| *number == play)?;
        let known = by.iter().position(|reacted| reacted.member.id == member.id);
        match known {
            Some(index) if by[index].reactions == reactions => return None,
            Some(index) if reactions.is_empty() => drop(by.remove(index)),
            Some(index) => by[index].reactions = reactions,
            None if reactions.is_empty() || by.len() >= MOST_REACTED => return None,
            None => by.push(Reacted { member, reactions }),
        }
        Some(by.clone())
    }
}

/// What `me` made of a play.
pub(super) fn of(by: &[Reacted], me: Option<u64>) -> Reactions {
    let mine = by.iter().find(|reacted| me.is_some() && reacted.member.id == me);
    mine.map(|reacted| reacted.reactions).unwrap_or_default()
}

/// A reaction a play has, as its song's row shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct Badge {
    pub(in crate::app) reaction: Reaction,
    /// What those are called who have it: the user, and then the first to
    /// react first.
    who: Vec<String>,
    /// This player's user is among them.
    pub(in crate::app) mine: bool,
}

impl Badge {
    pub(in crate::app) fn count(&self) -> usize {
        self.who.len()
    }

    /// Who has it, in words.
    pub(in crate::app) fn says(&self) -> String {
        let (named, more) = self.who.split_at(self.who.len().min(MOST_NAMED));
        match (named, more.len()) {
            ([], _) => String::new(),
            ([one], 0) => one.clone(),
            ([rest @ .., last], 0) => format!("{} and {last}", rest.join(", ")),
            (named, 1) => format!("{} and 1 other", named.join(", ")),
            (named, more) => format!("{} and {more} others", named.join(", ")),
        }
    }
}

/// The badges of a play that `by` reacted to, in the reactions' order.
/// `me` is this player's own number, and `mine` what it said last, which
/// may not have come back from the host yet. `called` tells what anyone else
/// is called here.
pub(super) fn badges(
    by: &[Reacted],
    me: Option<u64>,
    mine: Option<Reactions>,
    called: impl Fn(&Member) -> String,
) -> Vec<Badge> {
    let mine = mine.unwrap_or_else(|| of(by, me));
    let others = |reacted: &&Reacted| me.is_none() || reacted.member.id != me;
    let badge = |reaction| {
        let you = mine.has(reaction).then(|| YOU.to_owned());
        let has = by.iter().filter(others).filter(|reacted| reacted.reactions.has(reaction));
        let who = you.into_iter().chain(has.map(|reacted| called(&reacted.member)));
        let who: Vec<String> = who.collect();
        (!who.is_empty()).then(|| Badge {
            reaction,
            who,
            mine: mine.has(reaction),
        })
    };
    Reaction::ALL.into_iter().filter_map(badge).collect()
}

#[cfg(test)]
fn itself(member: &Member) -> String {
    member.name.clone()
}

/// One badge, of one guest.
#[cfg(test)]
pub(in crate::app) fn test_badges() -> Vec<Badge> {
    badges(&[], None, Some(Reactions::default().toggled(Reaction::Fire)), itself)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_badge_says_who_has_it_and_how_many_more() {
        let says = |people: usize| {
            let by: Vec<Reacted> = (1..=people)
                .map(|id| Reacted {
                    member: Member {
                        id: Some(id as u64),
                        name: format!("P{id}"),
                    },
                    reactions: Reactions::default().toggled(Reaction::Wow),
                })
                .collect();
            let [badge] = &badges(&by, None, None, itself)[..] else {
                panic!("not one badge");
            };
            assert_eq!((badge.count(), badge.mine), (people, false));
            badge.says()
        };
        assert_eq!(says(1), "P1");
        assert_eq!(says(2), "P1 and P2");
        assert_eq!(says(3), "P1, P2 and P3");
        assert!(says(MOST_NAMED).ends_with("P11 and P12"));
        assert!(says(MOST_NAMED + 1).ends_with("P12 and 1 other"));
        assert!(says(MOST_NAMED + 5).ends_with("P12 and 5 others"));
        assert_eq!(badges(&[], None, None, itself), []);
        // Taken back before the host said so, it is there no more.
        let mine = Some(Reactions::default());
        let fire = Reactions::default().toggled(Reaction::Fire);
        let told = Reacted {
            member: Member {
                id: Some(1),
                name: "Ada".to_owned(),
            },
            reactions: fire,
        };
        assert_eq!(badges(&[told], Some(1), mine, itself), []);
    }
}
