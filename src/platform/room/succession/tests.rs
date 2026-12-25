//! Whole rooms, played through second by second: each player a [`Room`] with
//! clocks of its own, and between them a network that loses, repeats and
//! holds up what is said, or is cut in two. At every moment of every one of
//! them there is one host at most.

use super::*;

/// A generator of numbers that look random and are the same every time.
struct Chance(u64);

impl Chance {
    fn below(&mut self, most: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut n = self.0;
        n = (n ^ (n >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        n = (n ^ (n >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (n ^ (n >> 31)) % most
    }

    fn one_in(&mut self, many: u64) -> bool {
        self.below(many) == 0
    }
}

fn member(id: MemberId) -> Member {
    Member {
        id,
        standby: Standby([u8::try_from(id).unwrap(); 32]),
        trusted: false,
        able: true,
    }
}

/// One player, and what is around it.
struct Player {
    /// None while its app does not run, or for one from before all this.
    room: Option<Room>,
    /// Its steady clock, in milliseconds, how fast it goes in thousandths,
    /// and how far the one on the wall is ahead.
    steady: u64,
    pace: u64,
    ahead: u64,
    asleep: bool,
    /// What its user says when asked to host; none, and it says nothing.
    says: Option<bool>,
    news: Vec<News>,
    /// What it has on disk.
    kept: Option<Kept>,
    /// Which part of the network it is in.
    part: u8,
}

impl Player {
    fn now(&self) -> Moment {
        Moment {
            steady: Duration::from_millis(self.steady),
            wall: Duration::from_millis(self.steady + self.ahead + 1_000_000),
        }
    }

    fn hosts(&self) -> bool {
        !self.asleep && self.room.as_ref().is_some_and(|room| room.hosts(self.now()))
    }
}

/// What is on its way: when it comes, from whom, to whom.
type Letter = (u64, MemberId, MemberId, Word);

struct World {
    players: Vec<Player>,
    letters: Vec<Letter>,
    at: u64,
    chance: Chance,
    /// Of how many letters one is lost, and one comes twice; how long one is
    /// on its way at most.
    loses: u64,
    repeats: u64,
    slow: u64,
    /// All that was told, when and to whom.
    log: Vec<(u64, MemberId, News)>,
}

const STEP: u64 = 250;

impl World {
    /// A room of these, hosted by the first, that has settled.
    fn of(members: &[Member]) -> Self {
        let mut world = Self {
            players: Vec::new(),
            letters: Vec::new(),
            at: 0,
            chance: Chance(1),
            loses: u64::MAX,
            repeats: u64::MAX,
            slow: 50,
            log: Vec::new(),
        };
        for member in members {
            world.comes(*member);
            world.run(1);
        }
        world.run(5);
        world
    }

    fn plain(many: u64) -> Self {
        Self::of(&(0..many).map(member).collect::<Vec<_>>())
    }

    /// Lets a player in, whose number is the next one.
    fn comes(&mut self, member: Member) {
        let id = usize::try_from(member.id).unwrap();
        assert_eq!(id, self.players.len());
        let mut player = Player {
            room: None,
            steady: 7_000 * member.id,
            pace: 1000,
            ahead: 0,
            asleep: false,
            says: Some(true),
            news: Vec::new(),
            kept: None,
            part: 0,
        };
        if id == 0 {
            player.room = Some(Room::opened(member, player.now()));
        } else {
            let host = self.host().expect("somebody lets it in");
            self.tell(host, Input::Joined(member));
            let roster = self.room(host).roster().clone();
            if member.able {
                player.room = Some(Room::entered(member.id, roster, player.now()));
            }
        }
        self.players.push(player);
    }

    fn room(&self, id: MemberId) -> &Room {
        self.players[usize::try_from(id).unwrap()].room.as_ref().unwrap()
    }

    fn player(&mut self, id: MemberId) -> &mut Player {
        &mut self.players[usize::try_from(id).unwrap()]
    }

    fn hosts(&self) -> Vec<MemberId> {
        (0..).zip(&self.players).filter(|(_, player)| player.hosts()).map(|(id, _)| id).collect()
    }

    fn host(&self) -> Option<MemberId> {
        self.hosts().first().copied()
    }

    fn tell(&mut self, id: MemberId, input: Input) {
        let player = self.player(id);
        let now = player.now();
        if player.asleep {
            return;
        }
        let Some(room) = &mut player.room else { return };
        let step = room.step(now, input);
        player.kept = room.kept();
        player.news.extend(&step.news);
        let answers = step.news.contains(&News::AskMe) || step.news.contains(&News::OfferedMe);
        let says = player.says.filter(|_| answers);
        for news in step.news {
            self.log.push((self.at, id, news));
        }
        for (to, word) in step.says {
            if self.chance.one_in(self.loses) {
                continue;
            }
            for _ in 0..=u64::from(self.chance.one_in(self.repeats)) {
                let comes = self.at + 1 + self.chance.below(self.slow);
                self.letters.push((comes, id, to, word.clone()));
            }
        }
        if let Some(says) = says {
            self.tell(id, Input::Answers(says));
        }
        self.check();
    }

    fn check(&self) {
        let hosts = self.hosts();
        assert!(hosts.len() <= 1, "at {} ms {hosts:?} all host: {:#?}", self.at, self.log);
    }

    /// Goes on for so many seconds.
    fn run(&mut self, seconds: u64) {
        for _ in 0..seconds * 1000 / STEP {
            self.moment();
        }
    }

    /// Goes on for as long as it takes everyone to do something once.
    fn moment(&mut self) {
        self.at += STEP;
        for player in &mut self.players {
            let passed = STEP * player.pace / 1000;
            if player.asleep {
                player.ahead += passed;
            } else {
                player.steady += passed;
            }
        }
        // Before anything is done, as what a player does goes by it.
        self.check();
        let mut come: Vec<Letter> = self.letters.extract_if(.., |letter| letter.0 <= self.at).collect();
        come.sort_by_key(|letter| letter.0);
        for (_, from, to, word) in come {
            let is_known = usize::try_from(to).is_ok_and(|to| to < self.players.len());
            if is_known && self.player(from).part == self.player(to).part {
                self.tell(to, Input::Said(from, word));
            }
        }
        for id in 0..self.players.len() {
            self.tell(u64::try_from(id).unwrap(), Input::Tick);
        }
    }

    /// Goes on until it holds: after how many seconds.
    fn until(&mut self, most: u64, holds: impl Fn(&Self) -> bool) -> u64 {
        for seconds in 0..most {
            if holds(self) {
                return seconds;
            }
            self.run(1);
        }
        panic!("not within {most} s: {:#?}", self.log);
    }

    /// The app of the player goes without a word.
    fn dies(&mut self, id: MemberId) {
        self.player(id).room = None;
    }

    /// Its app starts again with what it has on disk.
    fn starts(&mut self, id: MemberId) {
        let player = self.player(id);
        let kept = player.kept.clone().expect("it hosted");
        player.room = Some(Room::reopened(kept, player.now()));
        // Every line to it is a new one.
        for other in (0..self.players.len()).filter_map(|other| u64::try_from(other).ok()) {
            if other != id {
                self.tell(other, Input::Connected(id));
                self.tell(id, Input::Connected(other));
            }
        }
    }

    /// The network is cut: these are apart from the others.
    fn cut(&mut self, apart: &[MemberId]) {
        for id in apart {
            self.player(*id).part = 1;
        }
    }

    fn mend(&mut self) {
        for player in &mut self.players {
            player.part = 0;
        }
    }

    fn follow(&self, host: MemberId, guests: &[MemberId]) -> bool {
        self.hosts() == [host]
            && guests.iter().all(|guest| {
                let room = self.room(*guest);
                matches!(room.state, State::Follows { waiting: false, .. })
                    && room.followed.is_some_and(|followed| followed.host == host)
                    && room.roster() == self.room(host).roster()
            })
    }

    fn all_over(&self, those: &[MemberId]) -> bool {
        those.iter().all(|id| self.room(*id).is_over())
    }

    fn heard(&self, id: MemberId, news: News) -> usize {
        self.players[usize::try_from(id).unwrap()].news.iter().filter(|had| **had == news).count()
    }
}

#[test]
fn a_room_that_nothing_happens_to_has_the_host_it_had() {
    let mut world = World::plain(6);
    world.run(300);
    assert!(world.follow(0, &[1, 2, 3, 4, 5]));
    assert_eq!(world.log, []);
    assert_eq!(world.room(0).roster().members.len(), 6);
}

#[test]
fn a_host_that_is_gone_is_waited_for_a_minute_and_the_next_in_line_is_asked() {
    let mut world = World::plain(4);
    world.dies(0);
    world.run(58);
    assert_eq!(world.host(), None);
    assert_eq!(world.heard(1, News::AskMe), 0);
    assert!((1..4).all(|id| world.heard(id, News::Waiting(0)) == 1));
    let took = world.until(20, |world| world.follow(1, &[2, 3]));
    assert!(took <= 10, "{took}");
    assert_eq!(world.heard(1, News::AskMe), 1);
    assert_eq!((world.heard(2, News::AskMe), world.heard(3, News::AskMe)), (0, 0));
    // The one that is gone leaves the roster, and the room goes on.
    world.run(60);
    assert!(world.follow(1, &[2, 3]));
    let ids = |world: &World, of| {
        world.room(of).roster().members.iter().map(|member| member.id).collect::<Vec<_>>()
    };
    assert_eq!(ids(&world, 3), [1, 2, 3]);
    // And on again: two of three are enough.
    world.dies(1);
    world.until(100, |world| world.follow(2, &[3]));
}

#[test]
fn trusted_friends_come_first_and_then_who_came_first() {
    let mut members: Vec<Member> = (0..6).map(member).collect();
    members[3].trusted = true;
    members[4].trusted = true;
    let mut world = World::of(&members);
    assert_eq!(world.room(5).roster().line(), [3, 4, 1, 2, 5]);
    // One is a friend no more, and another became one.
    world.tell(0, Input::Trusts(3, false));
    world.tell(0, Input::Trusts(5, true));
    world.run(10);
    assert_eq!(world.room(1).roster().line(), [4, 5, 1, 2, 3]);
    world.dies(0);
    world.until(90, |world| world.follow(4, &[1, 2, 3, 5]));
}

#[test]
fn a_host_that_is_back_within_the_minute_goes_on_and_nobody_was_asked() {
    let mut world = World::plain(4);
    for away in [10, 30, 55] {
        world.cut(&[0]);
        world.run(away);
        world.mend();
        world.until(5, |world| world.follow(0, &[1, 2, 3]));
    }
    assert!((1..4).all(|id| world.heard(id, News::AskMe) == 0));
}

#[test]
fn a_host_out_of_reach_of_most_stops_before_another_may_begin_and_comes_back_as_a_guest() {
    let mut world = World::plain(5);
    world.cut(&[0, 1]);
    let stopped = world.until(60, |world| world.host().is_none());
    assert!((40..=50).contains(&stopped), "{stopped}");
    assert_eq!(world.heard(0, News::Paused), 1);
    let took = stopped + world.until(90, |world| world.host() == Some(2));
    assert!(took >= 60, "{took}");
    world.mend();
    world.until(30, |world| world.follow(2, &[0, 1, 3, 4]));
    assert_eq!(world.heard(0, News::Follows(2)), 1);
    world.run(120);
    assert!(world.follow(2, &[0, 1, 3, 4]));
}

#[test]
fn of_two_halves_neither_has_a_host_that_the_other_has_too() {
    // The half with the host goes on with it; the other is too few.
    let mut world = World::plain(4);
    world.cut(&[2, 3]);
    world.run(200);
    assert_eq!(world.hosts(), [0]);
    assert!(world.follow(0, &[1]));
    world.until(600, |world| world.all_over(&[2, 3]));
    assert_eq!(world.heard(2, News::AskMe), 0);

    // Without the host in it the larger part has one, the smaller has none.
    let mut world = World::plain(7);
    world.dies(0);
    world.cut(&[1, 2]);
    world.until(200, |world| world.follow(3, &[4, 5, 6]));
    world.until(900, |world| world.all_over(&[1, 2]));
    assert_eq!(world.heard(1, News::AskMe), 0);
}

#[test]
fn a_room_of_two_closes_and_one_of_three_does_not() {
    let mut world = World::plain(2);
    world.dies(0);
    let took = world.until(70, |world| world.all_over(&[1]));
    assert!(took >= 58, "{took}");
    assert_eq!(world.heard(1, News::AskMe), 0);

    // The host alone goes on, and may let others in.
    let mut world = World::plain(2);
    world.dies(1);
    world.run(200);
    assert_eq!(world.hosts(), [0]);
    assert_eq!(world.room(0).roster().members.len(), 1);

    let mut world = World::plain(3);
    world.dies(0);
    world.until(90, |world| world.follow(1, &[2]));
}

#[test]
fn a_next_host_that_is_gone_says_no_or_says_nothing_is_passed_over() {
    let mut world = World::plain(7);
    world.dies(0);
    world.dies(1);
    world.player(2).says = Some(false);
    world.player(3).says = None;
    let took = world.until(400, |world| world.follow(4, &[2, 3, 5, 6]));
    // A minute for the host, one for who said nothing, and a while for who
    // was not there.
    assert!((140..=190).contains(&took), "{took}");
    assert_eq!(world.heard(5, News::Asking(3)), 1);
    assert_eq!((world.heard(3, News::AskMe), world.heard(3, News::AskNoMore)), (1, 1));

    // Late, an answer is none.
    world.tell(3, Input::Answers(true));
    world.run(10);
    assert!(world.follow(4, &[2, 3, 5, 6]));
}

#[test]
fn when_nobody_wants_to_host_the_room_is_over_for_everyone() {
    let mut world = World::plain(5);
    for id in 1..5 {
        world.player(id).says = Some(false);
    }
    world.dies(0);
    world.until(200, |world| world.all_over(&[1, 2, 3, 4]));
    assert!((1..5).all(|id| world.heard(id, News::AskMe) == 1 && world.heard(id, News::Over) == 1));
}

#[test]
fn the_next_host_that_goes_as_it_is_asked_or_right_after_its_yes_is_passed_over() {
    let mut world = World::plain(5);
    world.player(1).says = None;
    world.dies(0);
    world.until(90, |world| world.heard(1, News::AskMe) == 1);
    world.dies(1);
    world.until(60, |world| world.heard(2, News::AskMe) == 1);

    // Its yes was heard by some, who follow it: they are not free at once,
    // and there is a host in the end.
    let mut world = World::plain(6);
    world.player(1).says = None;
    world.dies(0);
    world.until(90, |world| world.heard(1, News::AskMe) == 1);
    world.tell(1, Input::Answers(true));
    world.dies(1);
    world.until(300, |world| world.follow(2, &[3, 4, 5]));
}

#[test]
fn a_host_gives_its_room_away_at_once_and_stays_in_it() {
    // In a room of two as well: both are there.
    for many in [2, 3, 6] {
        let mut world = World::plain(many);
        let to = many - 1;
        let guests: Vec<MemberId> = (0..to).collect();
        world.tell(0, Input::Offers(Some(to)));
        let took = world.until(20, |world| world.follow(to, &guests));
        assert!(took <= 10, "{took}");
        assert_eq!(world.heard(to, News::OfferedMe), 1);
        assert!((0..many).all(|id| world.heard(id, News::AskMe) == 0), "{:?}", world.log);
        // And back again.
        world.tell(to, Input::Offers(Some(0)));
        let guests: Vec<MemberId> = (1..many).collect();
        world.until(20, |world| world.follow(0, &guests));
    }
}

#[test]
fn a_room_that_is_not_taken_stays_with_its_host() {
    let mut world = World::plain(3);
    world.player(1).says = Some(false);
    world.tell(0, Input::Offers(Some(1)));
    world.run(10);
    assert_eq!(world.heard(0, News::NotTaken(1)), 1);
    world.player(1).says = None;
    world.tell(0, Input::Offers(Some(1)));
    world.run(70);
    assert_eq!(world.heard(0, News::NotTaken(1)), 2);
    // Too late: it is not offered any more.
    world.tell(1, Input::Answers(true));
    world.run(5);
    assert!(world.follow(0, &[1, 2]));
}

#[test]
fn a_host_takes_the_room_back_from_one_that_said_yes_and_is_gone() {
    let mut world = World::plain(4);
    world.player(1).says = None;
    world.tell(0, Input::Offers(Some(1)));
    world.run(4);
    world.tell(1, Input::Answers(true));
    world.dies(1);
    let took = world.until(60, |world| world.follow(0, &[2, 3]));
    assert!(took <= 40, "{took}");
    assert_eq!(world.heard(0, News::AskMe), 0);
}

#[test]
fn a_host_whose_app_was_cut_short_goes_on_with_its_room_or_finds_who_has_it() {
    let mut world = World::plain(4);
    world.dies(0);
    world.run(20);
    world.starts(0);
    assert_eq!(world.host(), None, "not before the others answer");
    world.until(5, |world| world.follow(0, &[1, 2, 3]));

    world.dies(0);
    world.until(90, |world| world.follow(1, &[2, 3]));
    world.starts(0);
    world.until(60, |world| world.follow(1, &[0, 2, 3]));
    assert_eq!(world.heard(0, News::Follows(1)), 1);
}

#[test]
fn a_host_that_slept_is_none_from_the_moment_it_wakes() {
    let mut world = World::plain(4);
    world.player(0).asleep = true;
    world.until(90, |world| world.follow(1, &[2, 3]));
    // Every moment of it is checked: also the first, before it does anything.
    world.player(0).asleep = false;
    world.check();
    world.until(60, |world| world.follow(1, &[0, 2, 3]));

    // Asleep for a moment, it goes on.
    world.player(1).asleep = true;
    world.run(20);
    world.player(1).asleep = false;
    world.until(5, |world| world.follow(1, &[0, 2, 3]));
}

#[test]
fn a_guest_that_slept_or_lost_its_line_finds_the_room_again() {
    let mut world = World::plain(5);
    world.player(4).asleep = true;
    world.run(100);
    assert_eq!(world.room(0).roster().members.len(), 4);
    world.player(4).asleep = false;
    world.until(10, |world| world.follow(0, &[1, 2, 3, 4]));

    // The host changed meanwhile, and it was in the room to the last.
    world.player(4).asleep = true;
    world.run(3);
    world.dies(0);
    world.until(100, |world| world.follow(1, &[2, 3]));
    world.player(4).asleep = false;
    world.until(120, |world| world.follow(1, &[2, 3, 4]));
}

#[test]
fn players_from_before_all_this_count_and_neither_host_nor_choose() {
    let old = |id| Member {
        able: false,
        ..member(id)
    };
    // The host is not paused for not hearing of them.
    let mut world = World::of(&[member(0), old(1), old(2), old(3), member(4)]);
    world.run(200);
    assert!(world.follow(0, &[4]));
    world.dies(0);
    world.until(70, |world| world.all_over(&[4]));

    // Three of five.
    let mut world = World::of(&[member(0), old(1), member(2), member(3), member(4)]);
    world.dies(0);
    world.until(90, |world| world.follow(2, &[3, 4]));
    assert!(world.room(3).roster().get(1).is_some());
    // The room is offered to none of them.
    world.tell(2, Input::Offers(Some(1)));
    world.run(5);
    assert!(world.follow(2, &[3, 4]));
}

#[test]
fn one_who_was_put_out_is_not_in_the_room_and_not_known_again() {
    let mut world = World::plain(4);
    world.tell(0, Input::Left { id: 1, put_out: true });
    world.run(5);
    assert_eq!(world.room(2).roster().line(), [2, 3]);
    assert_eq!(world.room(0).who(member(1).standby), None);
    world.tell(0, Input::Left { id: 2, put_out: false });
    world.run(1);
    assert_eq!(world.room(0).who(member(2).standby), Some(2));
}

#[test]
fn whoever_says_it_hosts_is_not_believed_while_the_host_is_heard() {
    let mut world = World::plain(3);
    let claim = |elected| Word::Pulse {
        number: 1,
        term: 9,
        host: 2,
        elected,
        base: Stamp { term: 9, number: 9 },
        roster: None,
        offered: false,
    };
    for elected in [true, false] {
        world.tell(0, Input::Said(2, claim(elected)));
        world.tell(1, Input::Said(2, claim(elected)));
        world.run(3);
        assert!(world.follow(0, &[1, 2]));
    }
    // Nor does one speak for another, or of a term there is none of.
    world.cut(&[0]);
    world.run(10);
    world.tell(1, Input::Said(0, claim(true)));
    let Word::Pulse { number, host, base, .. } = claim(true) else { unreachable!() };
    let far = Word::Pulse {
        number,
        term: u64::MAX,
        host,
        elected: true,
        base,
        roster: None,
        offered: false,
    };
    world.tell(1, Input::Said(2, far));
    world.mend();
    world.until(5, |world| world.follow(0, &[1, 2]));
}

#[test]
fn a_room_goes_on_when_every_third_word_is_lost() {
    for seed in 0..40 {
        let mut world = World::plain(5);
        world.chance = Chance(seed);
        (world.loses, world.repeats, world.slow) = (3, 4, 1500);
        world.run(120);
        assert!(world.follow(0, &[1, 2, 3, 4]) || world.host() == Some(0), "{seed}");
        world.dies(0);
        world.until(200, |world| world.hosts() == [1]);
        world.until(60, |world| world.follow(1, &[2, 3, 4]));
        world.tell(1, Input::Offers(Some(3)));
        world.until(60, |world| world.follow(3, &[1, 2, 4]));
    }
}

#[test]
fn who_followed_one_that_was_about_to_host_helps_no_other_to_before_its_promise_is_over() {
    let mut members: Vec<Member> = (0..5).map(member).collect();
    // The one that follows is next in line itself.
    (members[1].trusted, members[3].trusted) = (true, true);
    let mut world = World::of(&members);
    world.cut(&[0, 4]);
    while world.hosts() != [1] {
        world.moment();
    }
    // It hears no more: that the one it followed hosts by now.
    world.cut(&[3]);
    assert!(matches!(world.room(3).state, State::Searches(_)));
    // With the host before and one more it would be more than half.
    world.run(35);
    assert_eq!(world.hosts(), [1]);
    world.until(120, |world| world.host() == Some(3) || world.host() == Some(4));
}

#[test]
fn whoever_knows_a_later_roster_follows_none_that_goes_by_an_earlier_one() {
    let mut world = World::plain(4);
    world.dies(0);
    world.run(55);
    let now = |world: &World| {
        let Moment { steady, wall } = world.players[2].now();
        let more = Duration::from_secs(20);
        Moment { steady: steady + more, wall: wall + more }
    };
    let last = world.room(2).roster().stamp;
    let claim = |number| Word::Pulse {
        number: 1,
        term: 2,
        host: 1,
        elected: false,
        base: Stamp { number, ..last },
        roster: None,
        offered: false,
    };
    let at = now(&world);
    let room = world.player(2).room.as_mut().unwrap();
    let step = room.step(at, Input::Said(1, claim(last.number - 1)));
    let to_it: Vec<&Word> = step.says.iter().filter(|(to, _)| *to == 1).map(|(_, word)| word).collect();
    assert!(to_it.iter().any(|word| matches!(word, Word::Later { .. })), "{to_it:?}");
    assert!(!to_it.iter().any(|word| matches!(word, Word::Heard { term: 2, .. })), "{to_it:?}");
    let step = room.step(at, Input::Said(1, claim(last.number)));
    assert!(step.says.iter().any(|(_, word)| matches!(word, Word::Heard { term: 2, .. })));
}

#[test]
fn a_roster_changes_again_only_once_enough_have_the_last_one() {
    let mut world = World::plain(5);
    let number = |world: &World| world.room(0).roster().stamp.number;
    let before = number(&world);
    world.cut(&[0]);
    for id in [1, 2, 3] {
        world.tell(0, Input::Left { id, put_out: false });
    }
    world.run(20);
    assert_eq!(number(&world), before + 1);
    world.mend();
    world.until(10, |world| world.room(0).roster().members.len() == 2);
    assert_eq!(number(&world), before + 3);
}

#[test]
fn a_roster_is_taken_from_nobody_but_the_host_while_there_is_one() {
    let mut world = World::plain(3);
    let mut forged = world.room(1).roster().clone();
    forged.stamp.number = 900;
    forged.members.retain(|member| member.id == 2);
    let words = [
        Word::With { term: 1, roster: forged.clone() },
        Word::Later { term: 1, roster: forged.clone() },
        Word::Stands { how: Stand::Asked, roster: forged },
    ];
    for word in words {
        for to in [0, 1] {
            world.tell(to, Input::Said(2, word.clone()));
        }
    }
    world.run(5);
    assert!(world.follow(0, &[1, 2]));
    assert_eq!(world.room(1).roster().members.len(), 3);
}

/// Anything that may happen, in any order, again and again: there is one host
/// at most at every moment ([`World::check`]), and whoever is left together in
/// peace has one in the end or none at all.
fn play(seeds: std::ops::Range<u64>) {
    let (mut led, mut changed) = (0, 0);
    let rooms = seeds.end - seeds.start;
    for seed in seeds {
        let mut chance = Chance(seed);
        let mut many = 2 + chance.below(6);
        let mut world = World::plain(many);
        world.chance = Chance(seed + 1_000_000);
        world.loses = 2 + chance.below(20);
        world.repeats = 2 + chance.below(20);
        world.slow = 1 + chance.below(9_000);
        for id in 0..many {
            let player = world.player(id);
            player.pace = 960 + chance.below(80);
            let says = [Some(true), Some(true), Some(false), None];
            player.says = says[usize::try_from(chance.below(4)).unwrap()];
        }
        for _ in 0..30 {
            let id = chance.below(many);
            let host = world.host();
            match chance.below(11) {
                0 | 1 => world.player(id).part = u8::try_from(chance.below(3)).unwrap(),
                2 => world.mend(),
                3 => world.player(id).asleep = true,
                4 | 5 => (0..many).for_each(|id| world.player(id).asleep = false),
                6 if host == Some(id) => {
                    world.dies(id);
                    world.run(chance.below(100));
                    world.starts(id);
                }
                7 => {
                    if let Some(host) = host {
                        world.tell(host, Input::Offers(Some(id)));
                    }
                }
                8 => {
                    if let Some(host) = host.filter(|_| many < 12) {
                        let part = world.player(host).part;
                        let able = !chance.one_in(4);
                        world.comes(Member { able, ..member(many) });
                        world.player(many).part = part;
                        many += 1;
                    }
                }
                9 => {
                    if let Some(host) = host {
                        world.tell(host, Input::Left { id, put_out: false });
                    }
                }
                _ => {}
            }
            // Often two things at once.
            world.run(chance.below(2) * chance.below(60));
        }
        world.mend();
        (0..many).for_each(|id| world.player(id).asleep = false);
        (world.loses, world.repeats, world.slow) = (u64::MAX, u64::MAX, 50);
        let settled = |world: &World| {
            world.players.iter().all(|player| {
                player.room.as_ref().is_none_or(|room| match &room.state {
                    State::Over => true,
                    State::Leads(lead) => lead.elected && lead.paused.is_none(),
                    State::Follows { waiting, .. } => !waiting,
                    State::Searches(_) => false,
                })
            })
        };
        world.run(20);
        world.until(3000, settled);
        led += u64::try_from(world.hosts().len()).unwrap();
        changed += u64::from(world.log.iter().any(|(_, _, news)| *news == News::Hosts));
    }
    // The play is one in which something happens.
    assert!(2 * led > rooms, "most rooms have a host in the end: {led}");
    assert!(2 * changed > rooms, "most rooms change hands: {changed}");
}

#[test]
fn whatever_happens_there_is_never_more_than_one_host() {
    play(0..60);
}

#[test]
#[ignore = "takes minutes: many more rooms than the ones played every time"]
fn whatever_happens_there_is_never_more_than_one_host_in_many_rooms() {
    play(1_000..4_000);
}
