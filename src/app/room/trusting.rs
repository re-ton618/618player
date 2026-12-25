//! Whom of a room's people this player's user trusts, as the room shows it:
//! what they are called here, what is said of them, and what the user may
//! say to them about it. A name is only what somebody calls themselves, so
//! who is a friend is shown apart from it, and so is who merely sounds like
//! one.
//!
//! What a friend is called on this player's screens is its user's own word
//! ([`super::super::friends::State::called`]). It is told to nobody: the
//! others in the room are told what each calls itself.

use crate::platform::room::friends::{FriendId, News, Standing, Word, MOST_FRIENDS};

/// What trust comes to, wherever it is asked for or asked about.
const MEANS: &str = "Trusted friends come into each other's rooms without being asked about, unless they \
                     chose to be asked first.";

/// Who a person of the room is to this player's user.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::app) struct Trust {
    /// How the two stand, by the link's last word.
    pub(super) standing: Standing,
    pub(super) known: Known,
    /// What came of the last word on it, until the user says another.
    pub(super) news: Option<News>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::app) enum Known {
    #[default]
    Stranger,
    /// A trusted friend, and what it is called here.
    Friend(String),
    /// Nobody the user trusts, under a name that looks like this friend's.
    Alike(String),
}

/// What the user may say to a person, in the menu of their row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Offer {
    Say(Word),
    /// The friend is to be trusted no longer, which is asked about first.
    Remove(FriendId),
}

impl Offer {
    pub(in crate::app) const fn label(self) -> &'static str {
        match self {
            Self::Say(Word::Trust) => "Trust",
            Self::Say(Word::No) => "No",
            Self::Say(Word::TakeBack) => "Take back your yes",
            Self::Say(Word::End) | Self::Remove(_) => "Stop trusting",
        }
    }
}

/// What is said of a person under their row, but for that they are a friend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum Remark {
    /// Something to be careful about.
    Beware(String),
    Says(String),
}

impl Trust {
    pub(super) fn new(standing: Standing) -> Self {
        Self {
            standing,
            ..Self::default()
        }
    }

    /// The friend this person proved to be, while the user trusts it.
    pub(super) fn friend(&self) -> Option<FriendId> {
        let known = matches!(self.known, Known::Friend(_));
        self.standing.friend.filter(|_| known).map(|friend| friend.id())
    }

    /// Whether the person is a trusted friend, and proved it.
    pub(in crate::app) fn is_friend(&self) -> bool {
        self.friend().is_some()
    }

    /// What the person is called here, who calls itself `name`.
    pub(super) fn called<'a>(&'a self, name: &'a str) -> &'a str {
        match &self.known {
            Known::Friend(called) => called,
            Known::Stranger | Known::Alike(_) => name,
        }
    }

    /// What the user may say, the person having been let in: nothing to one
    /// whose player knows of no trust.
    pub(in crate::app) fn offers(&self) -> Vec<Offer> {
        // A friend here already: taking back a yes to them would end it as
        // well, and says so.
        if let Some(friend) = self.friend() {
            return vec![Offer::Remove(friend)];
        }
        let word = if self.standing.wished {
            // Asked, both answers are in a row of their own.
            None
        } else if self.standing.waiting {
            Some(Word::TakeBack)
        } else if self.standing.friend.is_none() && self.standing.knows {
            Some(Word::Trust)
        } else {
            None
        };
        word.map(Offer::Say).into_iter().collect()
    }

    /// What the person, called `name`, asks: to be trusted. One who is a
    /// friend here already let go of this user and thought better of it.
    pub(in crate::app) fn asks(&self, name: &str) -> Option<String> {
        self.standing.wished.then(|| match self.friend() {
            Some(_) => format!(
                "{name} wants the two of you to trust each other again. If you say no, they stay on \
                 your list of trusted friends."
            ),
            None => format!("{name} wants the two of you to trust each other. {MEANS}"),
        })
    }

    /// What is said of the person, called `name`, under their row, a line
    /// each: first that they are not who they sound like, whatever else
    /// there is to say.
    pub(in crate::app) fn remarks(&self, name: &str) -> Vec<Remark> {
        let beware = match &self.known {
            Known::Alike(friend) => {
                Some(Remark::Beware(format!("Not recognized as your trusted friend {friend}.")))
            }
            Known::Friend(_) | Known::Stranger => None,
        };
        let says = if self.standing.waiting {
            Some(format!("You asked to trust each other. No answer yet. {MEANS}"))
        } else {
            self.news.and_then(|news| said(news, name))
        };
        beware.into_iter().chain(says.map(Remark::Says)).collect()
    }
}

/// What came of trusting `name`, as the user is told; nothing where the row
/// shows it by itself.
fn said(news: News, name: &str) -> Option<String> {
    Some(match news {
        News::Recognised(_) | News::Wished | News::Trusted(_) => return None,
        News::Declined => format!("{name} said no to trusting each other."),
        News::Ended(_) => format!("{name} stopped trusting you. You are no longer trusted friends."),
        News::Full => format!("You have {MOST_FRIENDS} trusted friends already, which is the most there can be."),
        News::Unkept => {
            format!("You do not trust each other: {name} took it back, or it could not be saved.")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_is_offered_what_the_two_can_say_next() {
        let offers = |knows, wished, waiting| {
            let standing = Standing { knows, friend: None, wished, waiting };
            Trust::new(standing).offers()
        };
        assert_eq!(offers(false, false, false), []);
        assert_eq!(offers(true, false, false), [Offer::Say(Word::Trust)]);
        assert_eq!(offers(true, false, true), [Offer::Say(Word::TakeBack)]);
        // Asked, both answers are beside the question.
        assert_eq!(offers(true, true, false), []);
        let asked = Trust::new(Standing { knows: true, wished: true, ..Standing::default() });
        assert_eq!(asked.asks("Ada").unwrap(), format!("Ada wants the two of you to trust each other. {MEANS}"));

        let ada = crate::platform::room::friends::test_friend(1, "Ada").id;
        let mut friend = Trust::new(Standing {
            knows: true,
            friend: Some(crate::platform::room::friends::Proven::test(ada)),
            ..Standing::default()
        });
        // Not while the user's list does not have it.
        assert!(!friend.is_friend());
        friend.known = Known::Friend("Ada".to_owned());
        assert_eq!(friend.offers(), [Offer::Remove(ada)]);
        friend.standing.wished = true;
        assert!(friend.asks("Ada").unwrap().contains("stay on your list"));
        (friend.standing.wished, friend.standing.waiting) = (false, true);
        assert_eq!(friend.offers(), [Offer::Remove(ada)]);
    }

    #[test]
    fn who_only_sounds_like_a_friend_is_said_so_whatever_else_there_is_to_say() {
        let mut eve = Trust::new(Standing { knows: true, waiting: true, ..Standing::default() });
        eve.known = Known::Alike("Ada".to_owned());
        let beware = Remark::Beware("Not recognized as your trusted friend Ada.".to_owned());
        let asked = format!("You asked to trust each other. No answer yet. {MEANS}");
        assert_eq!(eve.remarks("Ada"), [beware.clone(), Remark::Says(asked)]);
        eve.standing.waiting = false;
        for news in [News::Declined, News::Unkept, News::Full] {
            eve.news = Some(news);
            assert_eq!(eve.remarks("Ada")[0], beware);
            assert_eq!(eve.remarks("Ada").len(), 2);
        }
        let Remark::Says(unkept) = &Trust { news: Some(News::Unkept), ..Trust::default() }.remarks("Ada")[0]
        else {
            panic!("a warning");
        };
        assert!(unkept.contains("Ada took it back, or"), "{unkept}");
    }
}
