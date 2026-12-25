//! Two players and a third, in one process: over lines no connection made
//! where what is said is all that matters, and over endpoints of this
//! computer alone where the connection does.

use std::time::Instant;

use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMode, SecretKey};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;

use super::super::{test_invite, SECRET_LENGTH};
use super::proof::Kind;
use super::*;

const SECRET: [u8; SECRET_LENGTH] = [0x5e; SECRET_LENGTH];

/// One install.
struct Player {
    book: Book,
    folder: TempDir,
}

impl Player {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        Self {
            book: Book::open(folder.path().join("keys")),
            folder,
        }
    }

    fn id(&self) -> FriendId {
        FriendId(*self.book.me().unwrap().key().public().as_bytes())
    }

    fn knows(&self, other: &Self) -> bool {
        self.book.get(other.id()).is_some()
    }
}

/// The two ends of a new line to the room, the host's first, with the guest
/// still outside.
fn outside(line: u8, host: &Player, guest: &Player) -> (Meeting, Meeting) {
    let (at_host, at_guest) = Line::pair(line, Place::Room(&SECRET));
    // What each hears the other is called: the guest hears it as it is let
    // in.
    let host = Meeting::new(host.book.clone(), at_host, "Sam");
    let guest = Meeting::new(guest.book.clone(), at_guest, "");
    (host, guest)
}

/// As `outside`, once the guest was let in.
fn meet(line: u8, host: &Player, guest: &Player) -> (Together, Together) {
    let (host, guest) = outside(line, host, guest);
    (host.let_in("Sam"), guest.let_in("Ada"))
}

/// Either end, before or after the guest was let in.
trait Hears {
    fn hears(&mut self, letter: &str) -> Said;
}

impl Hears for Meeting {
    fn hears(&mut self, letter: &str) -> Said {
        self.hear(letter)
    }
}

impl Hears for Together {
    fn hears(&mut self, letter: &str) -> Said {
        self.hear(letter)
    }
}

/// Passes on what one end said, and every answer, until nothing is left:
/// the news on either side, the one's first.
fn pass(said: Said, one: &mut impl Hears, other: &mut impl Hears) -> (Vec<News>, Vec<News>) {
    let (mut news, mut others) = (Vec::from_iter(said.news), Vec::new());
    let mut letters: Vec<(bool, String)> =
        said.letters.into_iter().map(|letter| (true, letter)).collect();
    while !letters.is_empty() {
        let (to_other, letter) = letters.remove(0);
        let said = if to_other { other.hears(&letter) } else { one.hears(&letter) };
        if to_other { &mut others } else { &mut news }.extend(said.news);
        letters.extend(said.letters.into_iter().map(|letter| (!to_other, letter)));
    }
    (news, others)
}

/// Has the two trust each other, over a line of its own.
fn befriend(host: &Player, guest: &Player) {
    let (mut at_host, mut at_guest) = meet(200, host, guest);
    pass(at_host.trust(), &mut at_host, &mut at_guest);
    pass(at_guest.trust(), &mut at_guest, &mut at_host);
    assert!(host.knows(guest) && guest.knows(host));
}

/// Has the guest greet the host: the news of the host and the guest.
fn greet(host: &mut Meeting, guest: &mut Meeting) -> (Vec<News>, Vec<News>) {
    let greeting = guest.greeting();
    let Some(known) = host.greeted(&greeting) else {
        return (Vec::new(), Vec::new());
    };
    pass(
        Said {
            letters: vec![known],
            news: None,
        },
        host,
        guest,
    )
}

#[test]
fn both_say_yes_and_are_friends_who_know_each_other_in_another_room() {
    let (ada, sam) = (Player::new(), Player::new());
    let (mut at_ada, mut at_sam) = outside(1, &ada, &sam);
    assert_eq!(greet(&mut at_ada, &mut at_sam), (vec![], vec![]));
    let (mut at_ada, mut at_sam) = (at_ada.let_in("Sam"), at_sam.let_in("Ada"));

    let news = pass(at_sam.trust(), &mut at_sam, &mut at_ada);
    assert_eq!(news, (vec![], vec![News::Wished]));
    let news = pass(at_ada.trust(), &mut at_ada, &mut at_sam);
    assert_eq!(news, (vec![News::Trusted(Proven::test(sam.id()))], vec![News::Trusted(Proven::test(ada.id()))]));
    assert_eq!(ada.book.friends()[0].name, "Sam");
    assert_eq!(sam.book.friends()[0].name, "Ada");
    assert_eq!(at_ada.friend().map(Proven::id), Some(sam.id()));
    // It is said once.
    assert_eq!(at_ada.trust(), Said::default());

    // Either may be the host of the next room.
    let (mut at_sam, mut at_ada) = outside(2, &sam, &ada);
    let news = greet(&mut at_sam, &mut at_ada);
    assert_eq!(news, (vec![News::Recognised(Proven::test(ada.id()))], vec![News::Recognised(Proven::test(sam.id()))]));
}

#[test]
fn both_may_say_yes_at_the_same_moment() {
    let (ada, sam) = (Player::new(), Player::new());
    let (mut at_ada, mut at_sam) = meet(1, &ada, &sam);
    // Each says it before it hears of the other.
    let (from_ada, from_sam) = (at_ada.trust(), at_sam.trust());
    let sams = at_ada.hear(&from_sam.letters[0]);
    let adas = at_sam.hear(&from_ada.letters[0]);
    assert_eq!((sams.news, adas.news), (None, None));
    let (_, to_sam) = pass(sams, &mut at_ada, &mut at_sam);
    let (_, to_ada) = pass(adas, &mut at_sam, &mut at_ada);
    assert_eq!(to_ada, [News::Trusted(Proven::test(sam.id()))]);
    assert_eq!(to_sam, [News::Trusted(Proven::test(ada.id()))]);
    assert!(ada.knows(&sam) && sam.knows(&ada));
}

#[test]
fn trust_one_side_gave_alone_is_no_trust_and_tells_no_key() {
    let (ada, sam) = (Player::new(), Player::new());
    let (mut at_ada, mut at_sam) = meet(1, &ada, &sam);
    let wish = at_ada.trust();
    assert_eq!(wish.letters, ["wish"]);
    pass(wish, &mut at_ada, &mut at_sam);
    assert!(ada.book.is_empty() && sam.book.is_empty());

    // Not even a card makes a friend of who did not say yes: neither one
    // whose user was asked and has not answered,
    let (line, _) = Line::pair(1, Place::Room(&SECRET));
    let me = ada.book.me().unwrap();
    let card = format!(
        "card {} {} {}",
        crate::hex(&ada.id().0),
        crate::hex(&[7; 32]),
        crate::hex(&line.sign(me.key(), Kind::Card([7; 32]), None))
    );
    assert_eq!(at_sam.hear(&card), Said::default());
    // nor one whose user was never asked.
    let (_, mut unasked) = meet(1, &ada, &sam);
    assert_eq!(unasked.hear(&card), Said::default());
    assert!(sam.book.is_empty());

    // Turned down, it is told, and the other is not asked over and over.
    let no = at_sam.decline();
    assert_eq!(pass(no, &mut at_sam, &mut at_ada), (vec![], vec![News::Declined]));
    let again = at_ada.trust();
    assert_eq!(pass(again, &mut at_ada, &mut at_sam), (vec![], vec![]));
    assert!(ada.book.is_empty() && sam.book.is_empty());
    // Should its user think better of it, that yes still stands.
    pass(at_sam.trust(), &mut at_sam, &mut at_ada);
    assert!(ada.knows(&sam) && sam.knows(&ada));
}

#[test]
fn a_yes_is_taken_back_for_as_long_as_the_other_holds_its_card_back() {
    let (ada, eve) = (Player::new(), Player::new());
    let (mut at_ada, mut at_eve) = meet(1, &ada, &eve);
    let yes = at_ada.trust();
    // Eve says yes, keeps her card, and has Ada's.
    let mut held_back = at_eve.trust().letters;
    let wish = held_back.remove(0);
    let card = at_ada.hear(&wish).letters.remove(0);
    let _ = at_eve.hear(&yes.letters[0]).letters.into_iter().map(|letter| held_back.push(letter));
    let _ = at_eve.hear(&card);

    assert_eq!(at_ada.decline().letters, ["gone"]);
    for letter in &held_back {
        assert_eq!(at_ada.hear(letter), Said::default());
    }
    assert!(ada.book.is_empty());
    // And one who kept her already lets go too.
    let _ = at_eve.hear("gone");
    assert!(eve.book.is_empty());
}

#[test]
fn removing_a_friend_takes_back_a_yes_it_had_not_answered() {
    let (ada, eve) = (Player::new(), Player::new());
    befriend(&ada, &eve);
    let known = || {
        let (mut at_ada, mut at_eve) = outside(2, &ada, &eve);
        greet(&mut at_ada, &mut at_eve);
        (at_ada.let_in("Eve"), at_eve.let_in("Ada"))
    };
    let (mut at_ada, mut at_eve) = known();
    // Eve asks once more, is told yes, and keeps her card.
    let [wish, card] = asks_anew(&mut at_eve);
    assert_eq!(at_ada.hear(&wish).news, Some(News::Wished));
    assert_eq!(at_ada.trust().letters.len(), 2);

    ada.book.remove(eve.id());
    assert_eq!(at_ada.hear(&card).letters, ["gone"]);
    assert!(ada.book.is_empty());
    assert_eq!(at_ada.hear(&card), Said::default());
    // A yes said after that is a new one, and says so.
    let (mut at_ada, mut at_eve) = {
        befriend(&ada, &eve);
        known()
    };
    let _ = at_ada.hear(&asks_anew(&mut at_eve)[0]);
    let _ = at_ada.trust();
    ada.book.remove(eve.id());
    assert_eq!(at_ada.trust().letters, ["gone", "wish"]);
    assert!(ada.book.is_empty());
}

/// The wish and the card of one that is a friend and says yes anew, as it
/// does that lost its list.
fn asks_anew(one: &mut Together) -> [String; 2] {
    let _ = one.hear("wish");
    one.trust().letters.try_into().unwrap()
}

#[test]
fn a_yes_can_be_taken_back_until_the_two_trust_each_other() {
    let (ada, eve) = (Player::new(), Player::new());
    let (mut at_ada, mut at_eve) = meet(1, &ada, &eve);
    let wish = at_ada.trust().letters;
    // Eve says yes and holds back what would make them friends.
    let _ = at_eve.hear(&wish[0]);
    let mut yes = at_eve.trust().letters;
    let card = yes.pop().unwrap();
    for letter in &yes {
        let _ = at_ada.hear(letter);
    }
    assert!(at_ada.standing().waiting);
    assert_eq!(at_ada.say(Word::TakeBack).letters, ["gone"]);
    assert_eq!(at_ada.standing(), Standing { knows: true, ..Standing::default() });
    assert_eq!(at_ada.hear(&card), Said::default());
    assert!(ada.book.is_empty());
}

#[test]
fn a_no_that_crosses_a_yes_leaves_nothing_behind_on_either_side() {
    let (ada, sam) = (Player::new(), Player::new());
    let (mut at_ada, mut at_sam) = meet(1, &ada, &sam);
    let wish = at_ada.trust();
    let _ = at_sam.hear(&wish.letters[0]);
    // Ada takes it back as Sam says yes.
    let (no, yes) = (at_ada.decline(), at_sam.trust());
    let mut answers = at_sam.hear(&no.letters[0]);
    assert_eq!(answers.news, Some(News::Declined));
    for letter in yes.letters.iter().chain(&std::mem::take(&mut answers.letters)) {
        let said = at_ada.hear(letter);
        assert_eq!(said.letters, Vec::<String>::new());
    }
    assert!(ada.book.is_empty() && sam.book.is_empty());
    // Either may start over.
    pass(at_sam.trust(), &mut at_sam, &mut at_ada);
    pass(at_ada.trust(), &mut at_ada, &mut at_sam);
    assert!(ada.knows(&sam) && sam.knows(&ada));
}

#[test]
fn whoever_waits_outside_can_ask_for_no_trust() {
    let (ada, eve) = (Player::new(), Player::new());
    let (mut at_ada, _) = outside(1, &ada, &eve);
    let (_, mut hostile) = meet(1, &ada, &eve);
    for letter in hostile.trust().letters.iter().map(String::as_str).chain(["no", "gone"]) {
        assert_eq!(at_ada.hear(letter), Said::default());
    }
    // Let in, it did not ask yet: Ada's yes is hers alone.
    let mut at_ada = at_ada.let_in("Eve");
    assert_eq!(at_ada.trust().letters, ["wish"]);
}

#[test]
fn a_guest_that_greets_again_says_the_same() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let (mut at_ada, mut at_sam) = outside(2, &ada, &sam);
    let greeting = at_sam.greeting();
    assert_eq!(at_sam.greeting(), greeting);
    greet(&mut at_ada, &mut at_sam);
    assert_eq!(at_sam.friend().map(Proven::id), Some(ada.id()));
    assert_eq!(at_sam.greeting(), greeting);
    assert_eq!(at_sam.friend().map(Proven::id), Some(ada.id()));
}

#[test]
fn who_is_let_go_of_in_the_list_is_no_friend_in_the_room_either() {
    let (ada, sam) = (Player::new(), Player::new());
    let (mut at_ada, mut at_sam) = meet(1, &ada, &sam);
    pass(at_ada.trust(), &mut at_ada, &mut at_sam);
    pass(at_sam.trust(), &mut at_sam, &mut at_ada);
    assert!(at_ada.friend().is_some());
    ada.book.remove(sam.id());
    assert_eq!(at_ada.friend(), None);
    // Both may trust each other anew, though Sam did not hear of it.
    assert!(at_sam.friend().is_some());
    let before = sam.book.get(ada.id()).unwrap();
    let (_, news) = pass(at_ada.trust(), &mut at_ada, &mut at_sam);
    assert_eq!(news, [], "it was asked once already");
    assert!(at_sam.standing().wished);
    let news = pass(at_sam.trust(), &mut at_sam, &mut at_ada);
    assert_eq!(news.0, [News::Trusted(Proven::test(ada.id()))]);
    let (at_ada, at_sam) = (ada.book.get(sam.id()).unwrap(), sam.book.get(ada.id()).unwrap());
    assert!(at_ada.pair == at_sam.pair && at_sam.pair != before.pair);
}

#[test]
fn a_friend_is_kept_by_the_name_it_was_trusted_by() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let (at_host, at_guest) = Line::pair(5, Place::Room(&SECRET));
    let mut host = Meeting::new(ada.book.clone(), at_host, "Alex");
    let mut guest = Meeting::new(sam.book.clone(), at_guest, "");
    greet(&mut host, &mut guest);
    let friend = ada.book.friends().remove(0);
    assert_eq!((friend.name, friend.claims), ("Sam".to_owned(), Some("Alex".to_owned())));
    // A guest hears what its host is called as it is let in.
    let _ = guest.let_in("Alexa");
    assert_eq!(sam.book.friends()[0].claims.as_deref(), Some("Alexa"));
}

#[test]
fn a_friend_is_trusted_anew_though_there_are_as_many_as_there_may_be() {
    let (ada, sam) = (Player::new(), Player::new());
    for n in 1..64 {
        let id = FriendId(*SecretKey::from_bytes(&[n; 32]).public().as_bytes());
        let _ = ada.id();
        ada.book.add(id, [n; 32], "Ada").unwrap();
    }
    befriend(&ada, &sam);
    // Sam's list was lost, its key was not: the two are strangers again.
    sam.book.remove(ada.id());
    befriend(&ada, &sam);
    assert_eq!(ada.book.friends().len(), 64);
    assert!(ada.book.get(sam.id()).unwrap().pair == sam.book.get(ada.id()).unwrap().pair);
    // One more is told that there is no room, and lets go too.
    let eve = Player::new();
    let (mut at_ada, mut at_eve) = meet(3, &ada, &eve);
    pass(at_eve.trust(), &mut at_eve, &mut at_ada);
    let (news, _) = pass(at_ada.trust(), &mut at_ada, &mut at_eve);
    assert!(news.contains(&News::Full), "{news:?}");
    assert!(!ada.knows(&eve) && !eve.knows(&ada));
}

#[test]
fn one_who_passes_on_halves_makes_no_two_friendships_one() {
    // Eve has Ada and Sam each trust her with the other's half in place of
    // one of her own.
    let (ada, sam, eve) = (Player::new(), Player::new(), Player::new());
    let hers = eve.book.me().unwrap();
    let mut halves: [[u8; 32]; 2] = [[0; 32]; 2];
    let (at_ada, to_ada) = Line::pair(1, Place::Room(&SECRET));
    let (to_sam, at_sam) = Line::pair(2, Place::Room(&SECRET));
    let mut ada_side = Meeting::new(ada.book.clone(), at_ada, "Eve").let_in("Eve");
    let mut sam_side = Meeting::new(sam.book.clone(), at_sam, "Eve").let_in("Eve");
    for (half, side) in halves.iter_mut().zip([&mut ada_side, &mut sam_side]) {
        let _ = side.trust();
        let card = side.hear("wish").letters.remove(0);
        *half = super::super::unhex(card.split(' ').nth(2).unwrap()).unwrap();
    }
    let card = |line: &Line, half: [u8; 32]| {
        let signature = line.sign(hers.key(), Kind::Card(half), None);
        format!("card {} {} {}", crate::hex(&eve.id().0), crate::hex(&half), crate::hex(&signature))
    };
    let _ = ada_side.hear(&card(&to_ada, halves[1]));
    let _ = sam_side.hear(&card(&to_sam, halves[0]));
    let (at_ada, at_sam) = (ada.book.get(eve.id()).unwrap(), sam.book.get(eve.id()).unwrap());
    assert!(at_ada.pair != at_sam.pair);
}

#[test]
fn what_is_logged_of_a_card_has_no_secret() {
    let (ada, sam) = (Player::new(), Player::new());
    let (mut at_ada, mut at_sam) = meet(1, &ada, &sam);
    let _ = at_ada.hear(&at_sam.trust().letters[0]);
    let said = at_ada.trust();
    let half = said.letters[1].split(' ').nth(2).unwrap().to_owned();
    assert!(!format!("{said:?} {at_ada:?}").contains(&half));
}

#[test]
fn no_friend_has_this_player_dial_an_address_of_its_choosing() {
    let relay = |url: &str| iroh::TransportAddr::Relay(url.parse().unwrap());
    let known: Vec<iroh::RelayUrl> = RelayMode::Default.relay_map().urls();
    let ours = iroh::TransportAddr::Relay(known[0].clone());
    let written = [
        relay("http://192.168.1.1/"),
        relay("https://relay.example.com/"),
        iroh::TransportAddr::Ip("192.168.1.1:80".parse().unwrap()),
        ours.clone(),
    ];
    assert_eq!(door::dialed(written.iter()).into_iter().collect::<Vec<_>>(), [ours]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lookup_that_does_not_answer_holds_nobody_up_for_long() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = Board::lookup_at(&format!("http://{}", silent.local_addr().unwrap())).unwrap();
    let sign = SecretKey::from_bytes(&[3; 32]);
    let told = timeout(Duration::from_secs(12), at.tell(&sign, None)).await;
    assert!(told.expect("it is given up").is_err());
}

#[test]
fn trust_taken_back_is_gone_for_both_and_what_was_known_by_it_is_not() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let (mut at_ada, mut at_sam) = outside(2, &ada, &sam);
    greet(&mut at_ada, &mut at_sam);
    let (mut at_ada, mut at_sam) = (at_ada.let_in("Sam"), at_sam.let_in("Ada"));
    let gone = at_sam.end();
    assert_eq!(pass(gone, &mut at_sam, &mut at_ada), (vec![], vec![News::Ended(sam.id())]));
    assert!(ada.book.is_empty() && sam.book.is_empty());

    // Taken back while the other is away, that one still has it, and it is
    // worth nothing.
    befriend(&ada, &sam);
    assert!(ada.book.remove(sam.id()));
    for (host, guest) in [(&ada, &sam), (&sam, &ada)] {
        let (mut at_host, mut at_guest) = outside(3, host, guest);
        assert_eq!(greet(&mut at_host, &mut at_guest), (vec![], vec![]));
    }
    // One who is no friend cannot end anything.
    let (mut at_ada, _) = meet(4, &ada, &sam);
    assert_eq!(at_ada.hear("gone"), Said::default());
    assert!(sam.knows(&ada));
}

#[test]
fn trust_taken_back_between_an_answer_and_its_proof_counts() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let (mut at_ada, mut at_sam) = outside(2, &ada, &sam);
    let known = at_ada.greeted(&at_sam.greeting()).unwrap();
    let proof = at_sam.hear(&known).letters.remove(0);
    ada.book.remove(sam.id());
    assert_eq!(at_ada.hear(&proof), Said::default());
    assert_eq!(at_ada.friend(), None);
}

#[test]
fn what_was_said_in_one_room_proves_nothing_in_another() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let (mut at_ada, mut at_sam) = outside(2, &ada, &sam);
    let greeting = at_sam.greeting();
    let known = at_ada.greeted(&greeting).unwrap();
    let proof = at_sam.hear(&known).letters.remove(0);

    // Another connection: nothing of the greeting is a friend's.
    let (mut later, _) = outside(3, &ada, &sam);
    assert_eq!(later.greeted(&greeting), None);
    let (mut later, mut guest) = outside(3, &ada, &sam);
    // Its greeting answered, the proof of the one before is none.
    let _ = later.greeted(&guest.greeting()).unwrap();
    assert_eq!(later.hear(&proof), Said::default());
    assert_eq!(later.friend(), None);
    // Nor is there a second try over the same line.
    assert_eq!(later.greeted(&guest.greeting()), None);
    // And an answer of the line before is none to a guest.
    assert_eq!(guest.hear(&known), Said::default());

    // On its own line it holds, once.
    assert_eq!(at_ada.hear(&proof).news, Some(News::Recognised(Proven::test(sam.id()))));
    assert_eq!(at_ada.hear(&proof), Said::default());
}

#[test]
fn a_proof_holds_for_one_line_one_end_one_place_and_the_two_it_names() {
    let (ada, sam, eve) = (Player::new(), Player::new(), Player::new());
    let key = sam.book.me().unwrap();
    let (at_host, at_guest) = Line::pair(1, Place::Room(&SECRET));
    let to = Some(ada.id());
    let proof = at_guest.sign(key.key(), Kind::Known, to);
    let holds = |line: &Line, by, kind, to| line.proves(by, kind, to, &proof);
    assert!(holds(&at_host, sam.id(), Kind::Known, to));

    // Another install's, or shown to another; not for what it was made for.
    assert!(!holds(&at_host, eve.id(), Kind::Known, to));
    assert!(!holds(&at_host, sam.id(), Kind::Known, Some(eve.id())));
    assert!(!holds(&at_host, sam.id(), Kind::Known, None));
    assert!(!holds(&at_host, sam.id(), Kind::Card([0; 32]), to));
    // Sent back to who made it.
    assert!(!holds(&at_guest, sam.id(), Kind::Known, to));
    // Another connection, room, door, host and guest.
    let others = [
        Line::pair(2, Place::Room(&SECRET)).0,
        Line::pair(1, Place::Room(&[1; SECRET_LENGTH])).0,
        Line::pair(1, Place::Door).0,
        Line::pair(1, Place::Room(&SECRET)).0.between([9; 32], [2; 32]),
        Line::pair(1, Place::Room(&SECRET)).0.between([1; 32], [9; 32]),
    ];
    for line in others {
        assert!(!holds(&line, sam.id(), Kind::Known, to));
    }
    // One bit of it.
    let mut other = proof;
    other[40] ^= 1;
    assert!(!at_host.proves(sam.id(), Kind::Known, to, &other));
    // A card's half of the secret is signed with it.
    let card = at_guest.sign(key.key(), Kind::Card([1; 32]), None);
    assert!(at_host.proves(sam.id(), Kind::Card([1; 32]), None, &card));
    assert!(!at_host.proves(sam.id(), Kind::Card([2; 32]), None, &card));
}

#[test]
fn a_card_with_anothers_key_makes_no_friend() {
    let (ada, sam, eve) = (Player::new(), Player::new(), Player::new());
    let (mut at_ada, mut at_eve) = meet(1, &ada, &eve);
    pass(at_ada.trust(), &mut at_ada, &mut at_eve);
    let mut said = at_eve.trust().letters;
    let card = said.pop().unwrap();
    let forged = card.replace(&crate::hex(&eve.id().0), &crate::hex(&sam.id().0));
    assert_ne!(card, forged);
    assert_eq!(at_ada.hear(&said[0]).news, None);
    let heard = at_ada.hear(&forged);
    assert_eq!((heard.letters, heard.news), (vec!["gone".to_owned()], Some(News::Unkept)));
    assert!(ada.book.is_empty());
    // Nor does a player become its own friend.
    let (mut one, mut other) = meet(1, &ada, &ada);
    pass(one.trust(), &mut one, &mut other);
    pass(other.trust(), &mut other, &mut one);
    assert!(ada.book.is_empty());
}

#[test]
fn a_stranger_learns_nothing_of_a_greeting_and_gets_no_answer() {
    let (ada, sam, eve) = (Player::new(), Player::new(), Player::new());
    befriend(&ada, &sam);
    befriend(&eve, &Player::new());
    let (mut at_eve, mut at_sam) = outside(2, &eve, &sam);
    let with_friends = at_sam.greeting();
    assert_eq!(at_eve.greeted(&with_friends), None);
    let (_, mut lonely) = outside(2, &eve, &Player::new());
    assert_eq!(lonely.greeting().len(), with_friends.len());
    assert!(with_friends.len() < 2_100, "it fits what a guest asks with");

    // Whatever a stranger greets with, a host that has friends is as silent
    // as one that has none.
    for greeting in ["", "00", &"0".repeat(2048), &"é".repeat(1024), &"0".repeat(1 << 20)] {
        let (mut at_ada, _) = outside(3, &ada, &eve);
        assert_eq!(at_ada.greeted(greeting), None);
    }
    // And one who makes an answer up is told no more.
    let (_, mut at_sam) = outside(4, &eve, &sam);
    let _ = at_sam.greeting();
    let known = format!("known {} {}", "0".repeat(32), "0".repeat(128));
    assert_eq!(at_sam.hear(&known), Said::default());
}

#[test]
fn a_friend_whose_key_changed_is_a_stranger_until_trusted_anew() {
    let (ada, mut sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let before = sam.id();
    let keys = sam.folder.path().join("keys");
    // Only the key: its list is there still.
    sam.book = Book::open(sam.folder.path().join("elsewhere"));
    std::fs::remove_file(keys.join("friends-v1.txt")).unwrap();
    sam.book = Book::open(keys);
    assert_ne!(sam.id(), before);
    let (mut at_ada, mut at_sam) = outside(2, &ada, &sam);
    assert_eq!(greet(&mut at_ada, &mut at_sam), (vec![], vec![]));

    // One who has the secret of the two and not the key does not pass.
    let kept = ada.book.get(before).unwrap();
    let thief = Player::new();
    let (at_host, at_guest) = Line::pair(3, Place::Room(&SECRET));
    let mut host = Meeting::new(ada.book.clone(), at_host, "Sam");
    let tag = at_guest.tag(Role::Guest, &kept.pair, before, ada.id());
    assert!(host.greeted(&crate::hex(&tag)).is_some());
    let forged = at_guest.sign(thief.book.me().unwrap().key(), Kind::Known, Some(ada.id()));
    assert_eq!(host.hear(&format!("proof {}", crate::hex(&forged))), Said::default());
    assert_eq!(host.friend(), None);

    befriend(&ada, &sam);
    assert_eq!(ada.book.friends().len(), 2, "the one before is its user's to remove");
}

#[test]
fn letters_that_are_none_are_passed_over_at_any_time() {
    let (ada, sam) = (Player::new(), Player::new());
    let letters = [
        "", " ", "no", "gone", "wish now", "known", "known 00 00", "proof", "proof zz", "card",
        "card a b c", "card a b c d", "later", "\u{0}",
    ];
    for ours in [false, true] {
        for letter in letters {
            let (mut at_ada, _) = meet(1, &ada, &sam);
            if ours {
                let _ = at_ada.trust();
            }
            let said = at_ada.hear(letter);
            let told_no = ours && letter == "no";
            assert_eq!(said.news, told_no.then_some(News::Declined), "{letter:?}");
            assert_eq!(said.letters.len(), usize::from(told_no), "{letter:?}");
        }
    }
    assert!(ada.book.is_empty());
}

// Over connections.

async fn endpoint(alpn: &[u8]) -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .alpns(vec![alpn.to_vec()])
        .bind()
        .await
        .unwrap()
}

/// The two ends of a connection to a room, as the ends see it.
async fn connected(host: &Endpoint, guest: &Endpoint) -> (Line, Line) {
    let accepting = async { host.accept().await.unwrap().await.unwrap() };
    let (at_host, at_guest) = tokio::join!(accepting, guest.connect(host.addr(), b"test"));
    let at_guest = at_guest.unwrap();
    (
        Line::of(&at_host, host.id(), Role::Host, Place::Room(&SECRET)).unwrap(),
        Line::of(&at_guest, guest.id(), Role::Guest, Place::Room(&SECRET)).unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_in_the_middle_cannot_pass_a_friend_off_as_itself() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let (ada_end, sam_end, eve_end) =
        (endpoint(b"test").await, endpoint(b"test").await, endpoint(b"test").await);

    // Straight to each other they know each other.
    let (at_ada, at_sam) = connected(&ada_end, &sam_end).await;
    let mut host = Meeting::new(ada.book.clone(), at_ada, "Sam");
    let mut guest = Meeting::new(sam.book.clone(), at_sam, "");
    let (news, _) = greet(&mut host, &mut guest);
    assert_eq!(news, [News::Recognised(Proven::test(sam.id()))]);

    // Sam is a guest of Eve's, who is one of Ada's and passes on all that
    // is said: what Sam says is over another connection than Ada's.
    let (_, sam_to_eve) = connected(&eve_end, &sam_end).await;
    let (ada_to_eve, _) = connected(&ada_end, &eve_end).await;
    let mut host = Meeting::new(ada.book.clone(), ada_to_eve, "Sam");
    let mut guest = Meeting::new(sam.book.clone(), sam_to_eve, "");
    assert_eq!(host.greeted(&guest.greeting()), None);

    // The same two over another connection: nothing of the first holds.
    let (_, first) = connected(&ada_end, &sam_end).await;
    let (second, own) = connected(&ada_end, &sam_end).await;
    let key = sam.book.me().unwrap();
    let to = Some(ada.id());
    let proof = |line: &Line| line.sign(key.key(), Kind::Known, to);
    assert!(second.proves(sam.id(), Kind::Known, to, &proof(&own)));
    assert!(!second.proves(sam.id(), Kind::Known, to, &proof(&first)));
}

/// A player's thread, whose door and looks stay on this computer.
struct Side {
    friends: Friends,
    events: UnboundedReceiver<Event>,
}

impl Side {
    fn new(player: Player, board: &std::path::Path) -> Self {
        let (tell, events) = unbounded_channel();
        let Player { book, folder } = player;
        drop(book);
        let board = board.to_owned();
        let keys = folder.path().join("keys");
        let friends = Friends::spawn_at(keys, move || Ok(Board::Folder(board.clone())), move |event| {
            // The folder lasts as long as the thread.
            let _ = &folder;
            tell.send(event).is_ok()
        });
        Self { friends, events }
    }

    async fn heard(&mut self) -> Event {
        timeout(Duration::from_secs(40), self.events.recv()).await.expect("told in time").unwrap()
    }

    /// Tells nothing for as long.
    async fn is_silent(&mut self, long: Duration) -> bool {
        timeout(long, self.events.recv()).await.is_err()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_friend_sees_a_room_that_is_open_and_shown_and_that_it_is_closed() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let (ada_id, sam_id) = (ada.id(), sam.id());
    let board = tempfile::tempdir().unwrap();
    let mut ada = Side::new(ada, board.path());
    let mut sam = Side::new(sam, board.path());
    assert!(matches!(ada.heard().await, Event::Friends { friends, .. } if friends[0].id == sam_id));
    assert!(matches!(sam.heard().await, Event::Friends { friends, .. } if friends[0].id == ada_id));

    ada.friends.send(Command::Show(Some(test_invite())));
    until(|| written(board.path()).iter().any(|said| said.contains("door1"))).await;
    // Nothing that stands there tells whose it is, or the invite.
    let said = written(board.path()).concat();
    for told in [test_invite().to_string(), crate::hex(&ada_id.0), crate::hex(&sam_id.0)] {
        assert!(!said.contains(&told));
    }
    sam.friends.send(Command::Look(true));
    let open = Event::Open {
        friend: ada_id,
        invite: test_invite(),
    };
    assert_eq!(sam.heard().await, open);

    ada.friends.send(Command::Show(None));
    ada.friends.wait_until_hidden();
    assert!(written(board.path()).iter().all(|said| said.contains("none")));
    // Looked at anew, as an app that comes to the front does.
    sam.friends.send(Command::Look(false));
    sam.friends.send(Command::Look(true));
    assert!(sam.is_silent(Duration::from_secs(14)).await);
}

/// Passes on what comes for `door`, from whom it comes and back, and holds it
/// for `slow` whenever nothing came for a while: where it is reached.
async fn passes_on(door: std::net::SocketAddr, slow: Duration) -> std::net::SocketAddr {
    let outside = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let inside = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = outside.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut from, mut last) = (None, None::<Instant>);
        let (mut out, mut back) = ([0; 2048], [0; 2048]);
        loop {
            tokio::select! {
                Ok((many, who)) = outside.recv_from(&mut out) => {
                    if last.is_none_or(|last| last.elapsed() > Duration::from_secs(1)) {
                        tokio::time::sleep(slow).await;
                    }
                    (from, last) = (Some(who), Some(Instant::now()));
                    let _ = inside.send_to(&out[..many], door).await;
                }
                Ok((many, _)) = inside.recv_from(&mut back) => {
                    if let Some(from) = from {
                        let _ = outside.send_to(&back[..many], from).await;
                    }
                }
            }
        }
    });
    at
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_on_screen_is_gone_within_ten_seconds_and_stays_while_its_door_is_only_slow() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let ada_id = ada.id();
    let sign = sam.book.get(ada_id).unwrap().sign_of(ada_id).public().to_z32();
    let (told, seen) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let ada = Side::new(ada, told.path());
    ada.friends.send(Command::Show(Some(test_invite())));
    until(|| written(told.path()).iter().any(|said| said.contains("door1"))).await;
    // Her door is reached another way, which takes its time.
    let said = std::fs::read_to_string(told.path().join(&sign)).unwrap();
    let is_address = |line: &&str| line.starts_with("addr=");
    let door = said.lines().find(is_address).unwrap().trim_start_matches("addr=").to_owned();
    let slow = passes_on(door.parse().unwrap(), Duration::from_millis(2500)).await;
    let board = seen.path().join(&sign);
    std::fs::write(&board, said.replace(&door, &slow.to_string())).unwrap();

    let mut sam = Side::new(sam, seen.path());
    let _ = sam.heard().await;
    sam.friends.send(Command::Look(true));
    assert!(matches!(sam.heard().await, Event::Open { .. }));
    // Nothing more is read of where the door is: it says there is none.
    std::fs::remove_file(&board).unwrap();
    sam.friends.send(Command::Near(true));
    assert!(sam.is_silent(Duration::from_secs(20)).await);

    ada.friends.send(Command::Show(None));
    let closed = Instant::now();
    assert_eq!(sam.heard().await, Event::Shut(ada_id));
    assert!(closed.elapsed() < Duration::from_secs(10), "{:?}", closed.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn who_was_let_go_of_finds_no_door_and_gets_nothing_at_one_it_knows() {
    let (ada, sam, eve) = (Player::new(), Player::new(), Player::new());
    befriend(&ada, &sam);
    befriend(&ada, &eve);
    let board = tempfile::tempdir().unwrap();
    let at = Board::Folder(board.path().to_owned());
    let friend = sam.book.get(ada.id()).unwrap();
    let sign = friend.sign_of(ada.id()).public();
    let door = door::Open::start(test_invite(), ada.book.clone(), at.clone(), door::Left::new());
    until(|| written(board.path()).len() == 2).await;
    let door::Told::Door(there) = at.ask(sign).await else {
        panic!("no door is told of");
    };
    let endpoint = at.endpoint(false).await.unwrap();
    let handed = door::knock(&endpoint, there.clone(), &friend, &sam.book).await;
    assert_eq!(handed, Some(test_invite()));

    ada.book.remove(sam.id());
    // From this moment it is a stranger, though it still knows the way,
    assert_eq!(door::knock(&endpoint, there.clone(), &friend, &sam.book).await, None);
    // and soon where it looked nothing stands.
    let mut told = door::Told::Unknown;
    for _ in 0..200 {
        told = at.ask(sign).await;
        if told == door::Told::Nothing {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(told, door::Told::Nothing);
    // Another friend's stands as it did.
    let friend = eve.book.get(ada.id()).unwrap();
    assert!(matches!(at.ask(friend.sign_of(ada.id()).public()).await, door::Told::Door(_)));
    assert!(door::knock(&endpoint, there, &friend, &eve.book).await.is_some());
    door.shut(Shut::ForGood).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn once_a_friend_is_let_go_of_the_room_has_another_door() {
    let (ada, sam, eve) = (Player::new(), Player::new(), Player::new());
    befriend(&ada, &sam);
    befriend(&ada, &eve);
    let (ada_id, eve_id) = (ada.id(), eve.id());
    let board = tempfile::tempdir().unwrap();
    let at = Board::Folder(board.path().to_owned());
    let sams = sam.book.get(ada_id).unwrap();
    let eves = eve.book.get(ada_id).unwrap().sign_of(ada_id).public();
    let mut ada = Side::new(ada, board.path());
    let _ = ada.heard().await;
    ada.friends.send(Command::Show(Some(test_invite())));
    until(|| written(board.path()).len() == 2).await;
    let there = async |sign| match at.ask(sign).await {
        door::Told::Door(there) => Some(there),
        _ => None,
    };
    let first = there(eves).await.unwrap();

    ada.friends.send(Command::Remove(eve_id));
    let sign = sams.sign_of(ada_id).public();
    let mut second = there(sign).await;
    for _ in 0..500 {
        if second.as_ref().is_some_and(|second| second.id != first.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        second = there(sign).await;
    }
    let second = second.unwrap();
    assert_ne!(second.id, first.id);
    assert_eq!(there(eves).await, None);
    let endpoint = at.endpoint(false).await.unwrap();
    assert_eq!(door::knock(&endpoint, second, &sams, &sam.book).await, Some(test_invite()));
    // At the first nobody answers, whoever it is.
    assert_eq!(door::knock(&endpoint, first, &sams, &sam.book).await, None);
    ada.friends.send(Command::Show(None));
    ada.friends.wait_until_hidden();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_at_the_door_is_told_the_same_whatever_it_says() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let board = tempfile::tempdir().unwrap();
    let at = Board::Folder(board.path().to_owned());
    let door = door::Open::start(test_invite(), ada.book.clone(), at.clone(), door::Left::new());
    until(|| written(board.path()).len() == 1).await;
    let friend = sam.book.get(ada.id()).unwrap();
    let door::Told::Door(there) = at.ask(friend.sign_of(ada.id()).public()).await else {
        panic!("no door is told of");
    };
    // Its key is neither the room's nor the install's.
    assert_ne!(*there.id.as_bytes(), ada.id().0);
    assert!(!test_invite().to_string().contains(&crate::hex(there.id.as_bytes())));

    let endpoint = at.endpoint(false).await.unwrap();
    let mut ends = Vec::new();
    for said in ["wish", &"0".repeat(32), "proof 00", &"0".repeat(500), &"0".repeat(600)] {
        let connection = endpoint.connect(there.clone(), b"618player/friends/1").await.unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        let mut letter = u16::try_from(said.len()).unwrap().to_be_bytes().to_vec();
        letter.extend(said.bytes());
        send.write_all(&letter).await.unwrap();
        // The door goes with its stream, or a moment after it.
        let answer = recv.read_to_end(64).await.unwrap_or_default();
        assert!(answer.is_empty(), "it answers nothing");
        ends.push(connection.closed().await.to_string());
    }
    assert!(ends.windows(2).all(|two| two[0] == two[1]), "{ends:?}");
    door.shut(Shut::ForGood).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_door_that_is_not_the_friends_is_not_believed() {
    // Eve knows where Ada's friends look, and stands there herself.
    let (ada, sam, eve) = (Player::new(), Player::new(), Player::new());
    befriend(&ada, &sam);
    befriend(&eve, &Player::new());
    let board = tempfile::tempdir().unwrap();
    let at = Board::Folder(board.path().to_owned());
    let door = door::Open::start(test_invite(), eve.book.clone(), at.clone(), door::Left::new());
    until(|| written(board.path()).len() == 1).await;
    let path = std::fs::read_dir(board.path()).unwrap().next().unwrap().unwrap().path();
    let friend = sam.book.get(ada.id()).unwrap();
    let sign = friend.sign_of(ada.id()).public();
    std::fs::copy(path, board.path().join(sign.to_z32())).unwrap();

    let door::Told::Door(there) = at.ask(sign).await else {
        panic!("no door is told of");
    };
    let endpoint = at.endpoint(false).await.unwrap();
    assert_eq!(door::knock(&endpoint, there, &friend, &sam.book).await, None);
    door.shut(Shut::ForGood).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_friend_that_is_gone_without_a_word_costs_a_moment_and_is_not_shown() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let board = tempfile::tempdir().unwrap();
    let at = Board::Folder(board.path().to_owned());
    let friend = sam.book.get(ada.id()).unwrap();
    let sign = friend.sign_of(ada.id()).public();
    // Never seen.
    assert_eq!(at.ask(sign).await, door::Told::Nothing);
    // Told of, and not there: a computer that lost its power.
    let gone = SecretKey::from_bytes(&[3; 32]).public();
    let said = format!("addr=127.0.0.1:9\nuser-data=door1 {}", gone.to_z32());
    std::fs::write(board.path().join(sign.to_z32()), said).unwrap();
    let door::Told::Door(there) = at.ask(sign).await else {
        panic!("no door is told of");
    };
    let endpoint = at.endpoint(false).await.unwrap();
    let started = Instant::now();
    assert_eq!(door::knock(&endpoint, there, &friend, &sam.book).await, None);
    assert!(started.elapsed() < Duration::from_secs(12));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removal_is_written_down_before_anything_else_is_done() {
    let (ada, sam, eve) = (Player::new(), Player::new(), Player::new());
    befriend(&ada, &sam);
    befriend(&ada, &eve);
    let (sam_id, eve_id) = (sam.id(), eve.id());
    let list = ada.folder.path().join("keys/friends-list-v1.txt");
    let board = tempfile::tempdir().unwrap();
    let ada = Side::new(ada, board.path());
    ada.friends.send(Command::Show(Some(test_invite())));
    ada.friends.send(Command::Look(true));
    for id in [sam_id, eve_id] {
        ada.friends.send(Command::Remove(id));
        let written = std::fs::read_to_string(&list).unwrap();
        assert!(!written.contains(&crate::hex(&id.0)));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_closes_while_its_door_moves_leaves_no_name_standing() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let board = tempfile::tempdir().unwrap();
    let at = Board::Folder(board.path().to_owned());
    let door = door::Open::start(test_invite(), ada.book.clone(), at.clone(), door::Left::new());
    until(|| written(board.path()).iter().any(|said| said.contains("door1"))).await;
    let left = door.shut(Shut::Moved).await;
    assert_eq!(left.len(), 1);
    assert!(written(board.path())[0].contains("door1"));
    // The next one is closed before it is open.
    let next = door::Open::start(test_invite(), ada.book.clone(), at, left);
    assert!(next.shut(Shut::ForGood).await.is_empty());
    assert!(written(board.path())[0].contains("none"));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_told_and_nothing_runs_without_friends_or_anything_to_tell() {
    let board = tempfile::tempdir().unwrap();
    let mut alone = Side::new(Player::new(), &board.path().join("alone"));
    assert_eq!(alone.heard().await, Event::Friends {
            friends: Vec::new(),
            unwritten: Vec::new(),
        });
    alone.friends.send(Command::Show(Some(test_invite())));
    alone.friends.send(Command::Look(true));
    assert!(alone.is_silent(Duration::from_millis(500)).await);
    alone.friends.wait_until_hidden();
    assert!(!board.path().join("alone").exists());

    // With a friend, and its room shown to nobody.
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let mut ada = Side::new(ada, &board.path().join("hidden"));
    let _ = ada.heard().await;
    ada.friends.send(Command::Show(None));
    assert!(ada.is_silent(Duration::from_millis(500)).await);
    assert!(!board.path().join("hidden").exists());
}

/// The whole way, as two players go it: the lookup and the relays are n0's.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the network: n0's lookup and its relays"]
async fn a_friend_is_found_over_the_network_and_no_longer_once_it_hides() {
    let (ada, sam) = (Player::new(), Player::new());
    befriend(&ada, &sam);
    let at = Board::n0().unwrap();
    let friend = sam.book.get(ada.id()).unwrap();
    let sign = friend.sign_of(ada.id()).public();
    let told = async |wanted: bool| {
        for _ in 0..60 {
            let told = at.ask(sign).await;
            if matches!(told, door::Told::Door(_)) == wanted {
                return told;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        panic!("the lookup never says so: {:?}", at.ask(sign).await);
    };
    told(false).await;
    let door = door::Open::start(test_invite(), ada.book.clone(), at.clone(), door::Left::new());
    let door::Told::Door(there) = told(true).await else {
        unreachable!()
    };
    let endpoint = at.endpoint(false).await.unwrap();
    let handed = door::knock(&endpoint, there, &friend, &sam.book).await;
    assert_eq!(handed, Some(test_invite()));
    door.shut(Shut::ForGood).await;
    assert_eq!(told(false).await, door::Told::Nothing);
}

fn written(board: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(board) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_none())
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect()
}

async fn until(holds: impl Fn() -> bool) {
    for _ in 0..1000 {
        if holds() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("it never came to that");
}
