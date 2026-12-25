//! What a sync adds to the playlists of the side it goes to. A playlist of
//! the same name there gets the songs it lacks at its end, in the order
//! they have here, and keeps every other song where it is; one there is
//! none of is made. A song that is not on that side comes along only when
//! it is sent as well.
//!
//! A playlist that fills itself goes as its rules, whole: one of the same
//! rules there is it, whatever it is called, and beside another of its name
//! it gets the name of the device it comes from behind its own.

use std::collections::{HashMap, HashSet};

use sha2::{Digest, Sha256};

use super::{Item, There};

/// What a playlist fills itself by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Rules {
    Told(String),
    /// They stay on their side, which tells only what they are known by
    /// ([`mark`]): enough to see that the other side has the same.
    Kept(String),
}

/// What rules are known by where they are not told themselves.
pub(crate) fn mark(rules: &str) -> String {
    crate::hex(&Sha256::digest(rules))
}

impl Rules {
    fn mark(&self) -> String {
        match self {
            Self::Told(rules) => mark(rules),
            Self::Kept(mark) => mark.clone(),
        }
    }
}

/// The marks of the playlists of `lists` that fill themselves.
fn marks(lists: &[Listed]) -> HashSet<String> {
    lists.iter().filter_map(|list| Some(list.rules.as_ref()?.mark())).collect()
}

fn is_kept(list: &Listed) -> bool {
    matches!(list.rules, Some(Rules::Kept(_)))
}

/// How many playlists of `from` that fill themselves `into` has not and does
/// not get either, as their rules stay where they are.
pub(crate) fn kept(from: &[Listed], into: &[Listed]) -> usize {
    if !from.iter().any(is_kept) {
        return 0;
    }
    let there = marks(into);
    let kept = from.iter().filter_map(|list| match &list.rules {
        Some(Rules::Kept(mark)) => Some(mark),
        _ => None,
    });
    kept.filter(|mark| !there.contains(*mark)).count()
}

/// A playlist as one side tells it: its songs by their places in that
/// side's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) name: String,
    pub(crate) songs: Vec<usize>,
    /// What it fills itself by; its songs are not told then.
    pub(crate) rules: Option<Rules>,
}

/// What one playlist gains on the side the sync goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Addition {
    /// The playlist it is of, by its place in the list of the side it
    /// comes from.
    pub(crate) from: usize,
    pub(crate) name: String,
    /// The playlist it goes to the end of, by its place in that side's
    /// list; none when one is to be made.
    pub(crate) onto: Option<usize>,
    pub(crate) songs: Vec<Item>,
    /// What it is made with, if it fills itself.
    pub(crate) rules: Option<String>,
    /// The songs that stay behind, as they are neither there nor sent.
    pub(crate) left: usize,
}

/// What `into` gains from `from`: for each playlist of `from` that has
/// something `into` has not. `there` is what the side of `into` has of the
/// songs of `from`, and `back` the other way round; `goes` tells which
/// songs of `from` are sent, and `device` is what the device they are of is
/// called.
pub(crate) fn additions(
    device: &str,
    from: &[Listed],
    into: &[Listed],
    there: &[There],
    back: &[There],
    goes: impl Fn(usize) -> bool,
) -> Vec<Addition> {
    // Two of one name on a side are told apart by their order.
    let by_hand = numbered(into).into_iter().zip(into).zip(0..);
    let names: HashMap<(String, usize), usize> =
        by_hand.filter(|((_, list), _)| list.rules.is_none()).map(|((name, _), at)| (name, at)).collect();
    // Worked out only for the sake of rules that were not told.
    let kept = if into.iter().any(is_kept) { marks(into) } else { HashSet::new() };
    let mut additions = Vec::new();
    for (at, (list, name)) in from.iter().zip(numbered(from)).enumerate() {
        if let Some(rules) = &list.rules {
            let is_there = into.iter().any(|there| there.rules.as_ref() == Some(rules));
            if let Rules::Told(text) = rules
                && !is_there
                && (kept.is_empty() || !kept.contains(&mark(text)))
            {
                let is_taken = into.iter().any(|there| is_called(&there.name, &list.name));
                additions.push(Addition {
                    from: at,
                    name: if is_taken { format!("{} ({device})", list.name) } else { list.name.clone() },
                    onto: None,
                    songs: Vec::new(),
                    rules: Some(text.clone()),
                    left: 0,
                });
            }
            continue;
        }
        let onto = names.get(&name).copied();
        let held = onto.map(|at| into[at].songs.as_slice()).unwrap_or_default();
        // A song counts as held in whatever copy of it the playlist has.
        let held_here: HashSet<usize> =
            held.iter().filter_map(|&song| back.get(song)?.same()).collect();
        let mut taken: HashSet<Item> = held.iter().map(|&song| Item::There(song)).collect();
        let mut addition = Addition {
            from: at,
            name: list.name.clone(),
            onto,
            songs: Vec::new(),
            rules: None,
            left: 0,
        };
        let mut told = HashSet::new();
        for &song in &list.songs {
            let Some(&has) = there.get(song) else {
                continue;
            };
            if held_here.contains(&song) || !told.insert(song) {
                continue;
            }
            match Item::of(song, has, &goes) {
                Some(item) if taken.insert(item) => addition.songs.push(item),
                Some(_) => {}
                None => addition.left += 1,
            }
        }
        if !addition.songs.is_empty() || addition.left > 0 {
            additions.push(addition);
        }
    }
    additions
}

fn is_called(one: &str, other: &str) -> bool {
    one.trim().to_lowercase() == other.trim().to_lowercase()
}

/// What each playlist is known by on both sides: its name, however it is
/// written, and how many of that name come before it, among those that fill
/// themselves or among those that do not.
fn numbered(lists: &[Listed]) -> Vec<(String, usize)> {
    let mut before: HashMap<(String, bool), usize> = HashMap::new();
    let number = |list: &Listed| {
        let name = list.name.trim().to_lowercase();
        let count = before.entry((name.clone(), list.rules.is_some())).or_default();
        *count += 1;
        (name, *count)
    };
    lists.iter().map(number).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(name: &str, songs: &[usize]) -> Listed {
        Listed {
            name: name.to_owned(),
            songs: songs.to_vec(),
            rules: None,
        }
    }

    const NONE: fn(usize) -> bool = |_| false;
    const ALL: fn(usize) -> bool = |_| true;

    #[test]
    fn a_playlist_of_the_same_name_gets_what_it_lacks_at_its_end() {
        // The other side has the first four songs, in another order.
        let there = [There::Has(3), There::Has(2), There::Has(1), There::Has(0), There::Lacks];
        let back = [There::Has(3), There::Has(2), There::Has(1), There::Has(0)];
        let ours = [list("Road Trip", &[0, 1, 2, 3])];
        let theirs = [list("Chill", &[0]), list(" road trip", &[1, 3])];
        let added = additions("Phone", &ours, &theirs, &there, &back, NONE);
        let expected = Addition {
            from: 0,
            name: "Road Trip".to_owned(),
            onto: Some(1),
            songs: vec![Item::There(2), Item::There(0)],
            rules: None,
            left: 0,
        };
        assert_eq!(added, [expected]);
        // The other way: "Chill" is made here, and nothing else is new.
        let added = additions("Phone", &theirs, &ours, &back, &there, NONE);
        assert_eq!(added.len(), 1);
        assert_eq!((added[0].name.as_str(), added[0].onto), ("Chill", None));
        assert_eq!(added[0].songs, [Item::There(3)]);

        // Once it is done there is nothing to do.
        let theirs = [list("Chill", &[0]), list("road trip", &[1, 3, 2, 0])];
        let ours = [ours[0].clone(), list("Chill", &[3])];
        assert!(additions("Phone", &ours, &theirs, &there, &back, ALL).is_empty());
        assert!(additions("Phone", &theirs, &ours, &back, &there, ALL).is_empty());
    }

    #[test]
    fn a_song_that_is_not_there_comes_along_only_when_it_is_sent() {
        let there = [
            There::Lacks,
            There::Has(0),
            There::Lacks,
            There::Apart { at: 1, sure: false },
            There::Apart { at: 2, sure: true },
        ];
        let back = [There::Has(1), There::Apart { at: 3, sure: false }, There::Apart { at: 4, sure: true }];
        let ours = [list("Mix", &[0, 1, 2, 3, 4])];
        let added = |goes: fn(usize) -> bool| additions("Phone", &ours, &[], &there, &back, goes).remove(0);
        let some = added(|song| song == 2);
        assert_eq!(some.songs, [Item::There(0), Item::Comes(2), Item::There(2)]);
        assert_eq!(some.left, 2);
        // A version that is there anyway is the one the playlist gets, also
        // when this one is sent beside it.
        let all = added(ALL);
        let expected =
            [Item::Comes(0), Item::There(0), Item::Comes(2), Item::Comes(3), Item::There(2)];
        assert_eq!((all.songs.as_slice(), all.left), (&expected[..], 0));

        // One of which nothing can go is told of, with no song.
        let added = additions("Phone", &[list("New", &[0])], &[], &there, &back, NONE);
        assert_eq!((added[0].songs.len(), added[0].left), (0, 1));
        assert!(additions("Phone", &[list("Empty", &[])], &[], &there, &back, ALL).is_empty());
    }

    #[test]
    fn a_copy_stands_for_the_song_on_either_side() {
        // Of two copies here the better goes, for the playlist of the other.
        let there = [There::Twice(1), There::Lacks];
        let added = additions("Phone", &[list("Mix", &[0, 1])], &[], &there, &[], |song| song == 1);
        assert_eq!((added[0].songs.as_slice(), added[0].left), (&[Item::Comes(1)][..], 0));
        let added = additions("Phone", &[list("Mix", &[0])], &[], &there, &[], NONE);
        assert_eq!((added[0].songs.len(), added[0].left), (0, 1));

        // The playlist there has the song in another copy than the one this
        // side's is matched with: it does not get it twice.
        let there = [There::Has(0)];
        let back = [There::Has(0), There::Apart { at: 0, sure: true }];
        let (ours, theirs) = ([list("Mix", &[0])], [list("Mix", &[1])]);
        assert!(additions("Phone", &ours, &theirs, &there, &back, ALL).is_empty());
    }

    #[test]
    fn playlists_of_one_name_are_told_apart_by_their_order() {
        let there = [There::Has(0), There::Has(1)];
        let both = [list("Mix", &[0]), list("Mix", &[1])];
        assert!(additions("Phone", &both, &both, &there, &there, ALL).is_empty());
        let added = additions("Phone", &both, &both[..1], &there, &there, ALL);
        assert_eq!(added.len(), 1);
        assert_eq!((added[0].onto, added[0].songs.as_slice()), (None, &[Item::There(1)][..]));
    }

    #[test]
    fn a_playlist_that_fills_itself_goes_as_its_rules_beside_any_of_its_name() {
        let smart = |name: &str, rules: &str| Listed { rules: Some(Rules::Told(rules.to_owned())), ..list(name, &[]) };
        let added = |from: &[Listed], into: &[Listed]| {
            let added = additions("Phone", from, into, &[There::Has(0)], &[There::Has(0)], ALL);
            added.into_iter().map(|list| (list.name, list.onto, list.rules)).collect::<Vec<_>>()
        };
        let made = |name: &str, rules: &str| (name.to_owned(), None, Some(rules.to_owned()));
        assert_eq!(added(&[smart("Loved", "a")], &[]), [made("Loved", "a")]);
        assert_eq!(added(&[smart("Loved", "a")], &[smart("loved", "b")]), [made("Loved (Phone)", "a")]);
        assert_eq!(added(&[smart("Loved", "a")], &[list("Loved", &[0])]), [made("Loved (Phone)", "a")]);
        // Once it is there, by whatever name, it does not come again: not
        // from here, nor what came from there back to it.
        let ours = [smart("Loved", "a"), smart("Loved (Computer)", "b")];
        let theirs = [smart("Loved", "b"), smart("Loved (Phone)", "a")];
        assert!(added(&ours, &theirs).is_empty() && added(&theirs, &ours).is_empty());
        // One that is filled by hand never goes onto one that is not.
        let hand = added(&[list("Loved", &[0])], &[smart("Loved", "b")]);
        assert_eq!(hand, [("Loved".to_owned(), None, None)]);
        assert!(added(&[list("Loved", &[0])], &[smart("Loved", "b"), list("Loved", &[0])]).is_empty());
    }

    #[test]
    fn rules_that_stay_on_their_side_are_known_there_and_are_not_made_twice() {
        let list = |rules: Rules| Listed { rules: Some(rules), ..list("Loved", &[]) };
        let (told, stays) = (list(Rules::Told("a".to_owned())), list(Rules::Kept(mark("a"))));
        let added = |from: &Listed, into: &[Listed]| {
            additions("Phone", std::slice::from_ref(from), into, &[], &[], ALL).len()
        };
        assert_eq!((added(&stays, &[]), kept(std::slice::from_ref(&stays), &[])), (0, 1));
        // The other side has the same, told or not: nothing is left out.
        for there in [&told, &stays] {
            let there = std::slice::from_ref(there);
            assert_eq!((added(&stays, there), kept(std::slice::from_ref(&stays), there)), (0, 0));
        }
        assert_eq!(added(&told, std::slice::from_ref(&stays)), 0);
        assert_eq!(added(&list(Rules::Told("b".to_owned())), &[stays]), 1);
    }

    #[test]
    fn a_song_that_is_in_no_list_is_passed_over() {
        let there = [There::Has(9)];
        let added = additions("Phone", &[list("Mix", &[7, 0, 0])], &[list("mix", &[8])], &there, &[], ALL);
        assert_eq!(added[0].songs, [Item::There(9)]);
    }
}
