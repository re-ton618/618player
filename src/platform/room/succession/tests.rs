//! Whole rooms, played through second by second: each player a [`Room`] with
//! clocks of its own, and between them a network that loses, repeats and
//! holds up what is said, and has lines only where a player reaches for
//! another that lets it in. At every moment of every one of them there is one
//! host at most.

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
        standby: key(id),
        trusted: false,
        able: true,
    }
}

fn key(id: MemberId) -> Standby {
    Standby([u8::try_from(id).unwrap(); 32])
}

/// One player, and what is around it.
struct Player {
    /// None while its app does not run, or for one from before all this.
    room: Option<Room>,
    /// Its steady clock, in milliseconds, how fast it goes in thousandths,
    /// and how far the one that counts sleep is ahead.
    steady: u64,
    pace: u64,
    ahead: i64,
    asleep: bool,
    /// What its user says when asked to host; none, and it says nothing.
    says: Option<bool>,
    /// How many milliseconds that takes.
    takes: u64,
    news: Vec<News>,
    /// Which part of the network it is in.
    part: u8,
}

impl Player {
    fn now(&self) -> Moment {
        Moment {
            steady: Duration::from_millis(self.steady),
            through: Duration::from_millis(
                (self.steady + 100_000_000).saturating_add_signed(self.ahead),
            ),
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
    /// What users are about to answer: when, and who.
    answers: Vec<(u64, MemberId, bool)>,
    /// The pairs between whom the network is down, and the lines there are,
    /// or are being opened, since when; the lower number first.
    down: BTreeSet<(MemberId, MemberId)>,
    lines: BTreeMap<(MemberId, MemberId), u64>,
    /// Since when the players of a pair could reach each other all the time.
    together: BTreeMap<(MemberId, MemberId), u64>,
    /// Whether rooms are judged for being over: the network is good enough
    /// where it is up at all.
    judges: bool,
    /// Every two have a line where the network is up, whoever reaches for
    /// whom: lines may stay for longer than they are wanted.
    open: bool,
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
/// How long it takes to open a line.
const OPENS: u64 = 500;

fn pair(one: MemberId, other: MemberId) -> (MemberId, MemberId) {
    (one.min(other), one.max(other))
}

impl World {
    /// A room of these, hosted by the first, that has settled.
    fn of(members: &[Member]) -> Self {
        let mut world = Self {
            players: Vec::new(),
            letters: Vec::new(),
            answers: Vec::new(),
            down: BTreeSet::new(),
            lines: BTreeMap::new(),
            together: BTreeMap::new(),
            judges: true,
            open: false,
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
            takes: 0,
            news: Vec::new(),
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
        let host = self.host();
        self.players.push(player);
        if let Some(host) = host.filter(|_| member.able) {
            self.lines.insert(pair(host, member.id), 0);
        }
    }

    /// Takes the network between two down, or up again.
    fn link(&mut self, one: MemberId, others: &[MemberId], up: bool) {
        for other in others {
            if up {
                self.down.remove(&pair(one, *other));
            } else {
                self.down.insert(pair(one, *other));
            }
        }
    }

    fn all(&self) -> std::ops::Range<MemberId> {
        0..u64::try_from(self.players.len()).unwrap()
    }

    fn runs(&self, id: MemberId) -> Option<&Room> {
        let player = &self.players[usize::try_from(id).unwrap()];
        player.room.as_ref().filter(|_| !player.asleep)
    }

    fn is_up(&self, one: MemberId, other: MemberId) -> bool {
        let part = |id| self.players[usize::try_from(id).unwrap()].part;
        part(one) == part(other) && !self.down.contains(&pair(one, other))
    }

    /// Whether `one` opens or keeps a line to `other`, or would.
    fn reaches(&self, one: MemberId, other: MemberId) -> bool {
        self.runs(one).is_some_and(|room| room.reaches().contains(&other))
    }

    /// Whether `other` lets `one` in: the first host is found under the key
    /// of the room as well.
    fn lets_in(&self, one: MemberId, other: MemberId) -> bool {
        self.runs(other).is_some_and(|room| {
            (other == 0 || room.is_looked_for()) && room.who(key(one)) == Some(one)
        })
    }

    /// Lines come and go with what the players reach for.
    fn connects(&mut self) {
        for other in self.all() {
            for one in 0..other {
                let up = self.is_up(one, other);
                let runs = self.runs(one).is_some_and(|room| !room.is_over())
                    && self.runs(other).is_some_and(|room| !room.is_over());
                if up && runs {
                    self.together.entry((one, other)).or_insert(self.at);
                } else {
                    self.together.remove(&(one, other));
                }
                let (there, back) = (self.reaches(one, other), self.reaches(other, one));
                // One who sleeps for a moment keeps its lines.
                let apps = [one, other].map(|id| self.player(id).room.is_some());
                if !up || apps != [true, true] || (runs && !there && !back) {
                    self.lines.remove(&(one, other));
                } else if (there && self.lets_in(one, other))
                    || (back && self.lets_in(other, one))
                {
                    self.lines.entry((one, other)).or_insert(self.at + OPENS);
                }
            }
        }
    }

    fn is_line(&self, one: MemberId, other: MemberId) -> bool {
        (self.open && self.is_up(one, other))
            || self.lines.get(&pair(one, other)).is_some_and(|since| *since <= self.at)
    }

    /// That a room is over for a player is right only when it had not enough
    /// others with it for long, or nobody of them wanted to host.
    fn judge(&self, id: MemberId) {
        const LONG: u64 = 150_000;
        let long = |one, other| {
            one == other
                || self.together.get(&pair(one, other)).is_some_and(|since| self.at >= since + LONG)
        };
        let room = self.room(id);
        let mut with: Vec<MemberId> = Vec::new();
        for member in room.roster().members.iter().filter(|member| member.able) {
            let runs = self.runs(member.id).is_some();
            if runs && long(id, member.id) && with.iter().all(|other| long(*other, member.id)) {
                with.push(member.id);
            }
        }
        // What counts is the last roster any of them has; and one who was put
        // out while it was away finds nobody who knows it.
        let rosters = with.iter().chain([&id]).map(|id| self.room(*id).roster());
        let last = rosters.max_by_key(|roster| roster.stamp).unwrap();
        with.retain(|id| last.get(*id).is_some());
        if !with.contains(&id) {
            return;
        }
        let wants = |id: &MemberId| self.players[usize::try_from(*id).unwrap()].says == Some(true);
        assert!(
            2 * with.len() <= last.members.len() || !with.iter().any(wants),
            "at {} ms the room is over for {id}, and {with:?} were there: {:#?}",
            self.at,
            self.log
        );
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

    /// Whether it was taken.
    fn tell(&mut self, id: MemberId, input: Input) -> bool {
        let player = self.player(id);
        let now = player.now();
        if player.asleep {
            return false;
        }
        let Some(room) = &mut player.room else { return false };
        let step = room.step(now, input);
        player.news.extend(&step.news);
        let answers = step.news.contains(&News::AskMe) || step.news.contains(&News::OfferedMe);
        let says = player.says.filter(|_| answers).map(|says| (player.takes, says));
        let (taken, over) = (!step.refused, step.news.contains(&News::Over));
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
        if let Some((takes, says)) = says {
            self.answers.push((self.at + takes, id, says));
        }
        if over && self.judges {
            self.judge(id);
        }
        self.check();
        taken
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
                player.ahead += i64::try_from(passed).unwrap();
            } else {
                player.steady += passed;
            }
        }
        // Before anything is done, as what a player does goes by it.
        self.check();
        self.connects();
        let come = self.letters.extract_if(.., |letter| letter.0 <= self.at);
        let mut come: Vec<Letter> = come.collect();
        come.sort_by_key(|letter| letter.0);
        for (_, from, to, word) in come {
            let is_known = usize::try_from(to).is_ok_and(|to| to < self.players.len());
            if is_known && self.is_line(from, to) {
                self.tell(to, Input::Said(from, word));
            }
        }
        let due: Vec<_> = self.answers.extract_if(.., |answer| answer.0 <= self.at).collect();
        for (_, id, says) in due {
            self.tell(id, Input::Answers(says));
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

    /// The user closes the room, or leaves it: who has a line hears it.
    fn closes(&mut self, id: MemberId) {
        let room = self.runs(id);
        if room.is_some_and(|room| room.is_host() || room.is_own()) {
            // The room is over for all, and rightly.
            self.judges = false;
        }
        self.tell(id, Input::Closes);
        let says: Vec<Letter> = self.letters.extract_if(.., |letter| letter.1 == id).collect();
        self.dies(id);
        for (_, _, to, word) in says {
            if usize::try_from(to).unwrap() < self.players.len() && self.is_line(id, to) {
                self.tell(to, Input::Said(id, word));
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
        self.down.clear();
        for player in &mut self.players {
            player.part = 0;
        }
    }

    fn follow(&self, host: MemberId, guests: &[MemberId]) -> bool {
        self.hosts() == [host]
            && guests.iter().all(|guest| {
                let room = self.room(*guest);
                matches!(room.state, State::Follows(Follow { waiting: false, .. }))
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
        world.until(10, |world| world.follow(0, &[1, 2, 3]));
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

/// The host hosted all the time: it was not told anything else, and did so at
/// every moment.
fn always_hosts(world: &mut World, seconds: u64) {
    for _ in 0..seconds {
        world.run(1);
        assert_eq!(world.hosts(), [0]);
    }
    assert_eq!((world.heard(0, News::Paused), world.heard(0, News::GoesOn)), (0, 0));
}

#[test]
fn a_host_notices_nothing_of_guests_who_could_not_elect_another() {
    // The only guest; one of two; one of three; two of four, one by one.
    for (many, gone) in [(2, vec![1]), (3, vec![2]), (4, vec![1]), (5, vec![1, 4])] {
        for quiet in [30, 0] {
            let mut world = World::plain(many);
            for id in &gone {
                world.dies(*id);
                always_hosts(&mut world, quiet);
            }
            always_hosts(&mut world, 200);
        }
        // Nor of any number that said they leave, all at once.
        let mut world = World::plain(many);
        (1..many).for_each(|id| world.closes(id));
        always_hosts(&mut world, 200);
        assert_eq!(world.room(0).roster().members.len(), 1);
    }
}

#[test]
fn a_room_whose_guests_all_lost_their_network_is_as_before_once_they_are_back() {
    // With one that never comes back, also the first in line.
    let rooms = [(3, None), (5, None), (5, Some(3)), (5, Some(1)), (4, None), (7, Some(2))];
    for (many, lost) in rooms {
        for away in [50, 80, 120, 300, 550] {
            let mut world = World::plain(many);
            // Each is alone.
            for id in 1..many {
                world.player(id).part = u8::try_from(id).unwrap();
            }
            world.run(away);
            assert!((1..many).all(|id| world.heard(id, News::AskMe) == 0));
            assert_eq!(world.heard(0, News::Paused), 1);
            assert_eq!(world.host(), None);
            // They come one after another.
            let back: Vec<MemberId> = (1..many).filter(|id| Some(*id) != lost).collect();
            for id in &back {
                world.player(*id).part = 0;
                world.run(3);
            }
            let took = world.until(60, |world| world.follow(0, &back));
            assert!(took <= 20, "{many} {away}: {took}");
            assert!((0..many).all(|id| world.heard(id, News::AskMe) == 0));
            assert!((0..many).all(|id| world.heard(id, News::Over) == 0));
            always_follows(&mut world, &back);
        }
    }
}

/// From here on the room has the host it had, and nothing more happens to it.
fn always_follows(world: &mut World, guests: &[MemberId]) {
    let told = world.log.len();
    world.run(150);
    assert!(world.follow(0, guests));
    let more: Vec<_> =
        world.log[told..].iter().filter(|(_, id, _)| *id == 0 || guests.contains(id)).collect();
    assert!(more.is_empty(), "{more:?}");
}

#[test]
fn a_host_that_is_back_goes_before_one_who_is_being_asked() {
    let mut world = World::plain(5);
    world.player(1).says = None;
    world.cut(&[0]);
    world.until(100, |world| world.heard(1, News::AskMe) == 1);
    // It let everyone go by now.
    world.run(25);
    assert!(matches!(&world.room(0).state, State::Searches(search) if search.own));
    world.mend();
    world.until(20, |world| world.follow(0, &[1, 2, 3, 4]));
    assert_eq!(world.heard(1, News::AskNoMore), 1);
    assert_eq!(world.heard(1, News::Hosts), 0);
}

#[test]
fn a_host_that_only_some_reach_keeps_nobody_from_having_another() {
    let mut world = World::plain(5);
    world.cut(&[0, 1]);
    // Too few with each other too, for as long as it takes the host to let go.
    world.player(4).part = 2;
    world.run(100);
    assert_eq!(world.host(), None);
    // The one that reached the host reaches the others now, and not the host.
    world.player(1).part = 0;
    world.until(120, |world| world.follow(1, &[2, 3]));
    world.mend();
    world.until(90, |world| world.follow(1, &[0, 2, 3, 4]));
}

#[test]
fn of_two_halves_neither_has_a_host_that_the_other_has_too() {
    // The half with the host goes on with it; the other is too few.
    let mut world = World::plain(4);
    world.cut(&[2, 3]);
    world.run(200);
    assert_eq!(world.hosts(), [0]);
    assert!(world.follow(0, &[1]));
    world.until(700, |world| world.all_over(&[2, 3]));
    assert_eq!(world.heard(2, News::AskMe), 0);

    // Without the host in it the larger part has one, the smaller has none.
    let mut world = World::plain(7);
    world.dies(0);
    world.cut(&[1, 2]);
    world.until(200, |world| world.follow(3, &[4, 5, 6]));
    world.until(700, |world| world.all_over(&[1, 2]));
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
    assert!(!world.tell(3, Input::Answers(true)));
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
    let took = world.until(200, |world| world.all_over(&[1, 2, 3, 4]));
    // The host might have come back.
    assert!(took >= 115, "{took}");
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
        assert_eq!((world.heard(to, News::OfferedMe), world.heard(to, News::Hosts)), (1, 1));
        assert_eq!((world.heard(0, News::Gave(to)), world.heard(0, News::Follows(to))), (1, 1));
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
fn an_offer_goes_with_the_guest_it_was_made_to() {
    let mut world = World::plain(3);
    world.player(1).says = None;
    world.tell(0, Input::Offers(Some(1)));
    world.run(20);
    assert_eq!(world.heard(0, News::Vanished(1)), 0, "it is there, and may take a minute");
    world.dies(1);
    world.run(10);
    assert_eq!((world.heard(0, News::Vanished(1)), world.heard(0, News::NotTaken(1))), (1, 0));
    // Another can have it at once.
    world.tell(0, Input::Offers(Some(2)));
    world.until(20, |world| world.host() == Some(2));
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
    assert!(!world.tell(2, Input::Offers(Some(1))));
    world.run(5);
    assert!(world.follow(2, &[3, 4]));
}

#[test]
fn one_who_was_put_out_is_not_in_the_room_and_not_known_again() {
    let mut world = World::plain(4);
    world.tell(0, Input::Left { id: 1 });
    world.run(5);
    assert_eq!(world.room(2).roster().line(), [2, 3]);
    assert_eq!(world.room(0).who(member(1).standby), None);
    // One that is only gone is.
    world.player(2).asleep = true;
    world.run(100);
    assert_eq!(world.room(2).roster().line(), [2, 3], "asleep, it heard of nothing");
    assert_eq!(world.room(3).roster().line(), [3]);
    assert_eq!(world.room(0).who(member(2).standby), Some(2));
}

#[test]
fn whoever_says_it_hosts_is_not_believed_while_the_host_is_heard() {
    let mut world = World::plain(3);
    let later = |round| Term { round, host: 2 };
    let claim = |term, hosts| Word::Pulse {
        number: 1,
        term,
        hosts,
        base: Stamp { term, number: 9 },
        roster: None,
        offer: None,
    };
    for elected in [true, false] {
        world.tell(0, Input::Said(2, claim(later(9), elected)));
        world.tell(1, Input::Said(2, claim(later(9), elected)));
        world.run(3);
        assert!(world.follow(0, &[1, 2]));
    }
    // Nor does one speak for another, or of a term there is none of.
    world.cut(&[0]);
    world.run(10);
    world.tell(1, Input::Said(0, claim(later(12), true)));
    world.tell(1, Input::Said(2, claim(later(u64::MAX), true)));
    world.mend();
    world.until(5, |world| world.follow(0, &[1, 2]));
}

/// Whether there is exactly this host, and everyone else whose player runs
/// follows it.
fn is_one_room(world: &World, host: MemberId) -> bool {
    let guests: Vec<MemberId> =
        world.all().filter(|id| *id != host && world.runs(*id).is_some()).collect();
    world.follow(host, &guests)
}

#[test]
fn a_try_to_host_that_failed_leaves_no_roster_that_others_are_elected_by() {
    let mut world = World::plain(3);
    world.open = true;
    (1..3).for_each(|id| world.player(id).says = None);
    world.link(0, &[1, 2], false);
    world.run(65);
    world.link(0, &[2], true);
    world.until(10, |world| world.host() == Some(0));
    world.tell(1, Input::Answers(true));
    world.run(4);
    world.comes(member(3));
    world.link(3, &[1, 2], false);
    world.run(20);
    world.link(0, &[2], false);
    world.run(63);
    world.tell(2, Input::Answers(true));
    world.run(250);
    // The host has the one that reaches it, or the others have one of theirs:
    // that there were never two is checked at every moment.
    assert_eq!(world.hosts().len(), 1, "{:#?}", world.log);
}

#[test]
fn what_a_new_guest_promised_counts_from_when_it_joined() {
    let mut world = World::plain(4);
    world.open = true;
    world.link(0, &[1, 2, 3], false);
    world.link(1, &[2, 3], false);
    world.tell(0, Input::Trusts(1, true));
    world.moment();
    world.moment();
    world.comes(member(4));
    world.moment();
    world.link(4, &[0, 1], false);
    world.run(37);
    world.link(0, &[1], true);
    world.run(3);
    world.moment();
    world.moment();
    world.link(0, &[1], false);
    world.run(16);
    world.link(1, &[2, 3, 4], true);
    world.run(3);
    world.moment();
    world.moment();
    world.link(1, &[2, 3, 4], false);
    world.run(300);
    // The new one never was in a roster that reached it.
    world.mend();
    world.until(60, |world| (0..4).any(|host| {
        let guests: Vec<MemberId> = (0..4).filter(|id| *id != host).collect();
        world.follow(host, &guests)
    }));
}

#[test]
fn guests_who_leave_together_do_not_take_the_room_with_them() {
    let mut world = World::plain(3);
    world.closes(1);
    world.closes(2);
    world.run(200);
    assert!(is_one_room(&world, 0));

    let mut world = World::plain(5);
    (1..4).for_each(|id| world.closes(id));
    world.run(200);
    assert!(is_one_room(&world, 0));
    assert_eq!(world.room(4).roster().members.len(), 2);
}

#[test]
fn a_room_is_not_given_away_when_too_many_are_from_before_all_this() {
    let old = |id| Member {
        able: false,
        ..member(id)
    };
    let mut world = World::of(&[member(0), member(1), old(2), old(3)]);
    world.tell(0, Input::Offers(Some(1)));
    world.run(200);
    assert!(is_one_room(&world, 0));
}

#[test]
fn a_room_is_not_given_away_when_too_many_are_out_of_reach() {
    let mut world = World::plain(4);
    world.cut(&[2, 3]);
    world.run(6);
    world.tell(0, Input::Offers(Some(1)));
    world.run(200);
    assert!(world.follow(0, &[1]));
}

#[test]
fn a_room_is_given_away_with_every_change_that_was_made() {
    let mut world = World::plain(5);
    world.tell(0, Input::Offers(Some(1)));
    world.tell(0, Input::Left { id: 2 });
    world.dies(2);
    world.tell(0, Input::Trusts(4, true));
    world.comes(member(5));
    world.tell(0, Input::Left { id: 3 });
    world.dies(3);
    world.until(20, |world| is_one_room(world, 1));
    let ids = |member: &Member| (member.id, member.trusted);
    let members: Vec<_> = world.room(1).roster().members.iter().map(ids).collect();
    assert_eq!(members, [(0, false), (1, false), (4, true), (5, false)]);
}

#[test]
fn a_host_may_give_its_room_away_and_go_though_the_next_did_not_hear_it() {
    let mut world = World::plain(5);
    world.tell(0, Input::Offers(Some(3)));
    while world.host().is_some() {
        world.moment();
    }
    world.link(0, &[3], false);
    world.run(1);
    world.dies(0);
    world.until(150, |world| world.host().is_some_and(|host| is_one_room(world, host)));
}

#[test]
fn guests_who_know_another_line_each_still_find_a_host() {
    let mut world = World::plain(3);
    world.link(0, &[1], false);
    world.tell(0, Input::Trusts(2, true));
    world.run(2);
    world.dies(0);
    world.until(150, |world| world.host().is_some_and(|host| is_one_room(world, host)));
}

#[test]
fn a_player_with_the_key_of_another_is_not_let_in_and_the_next_one_is() {
    let mut world = World::plain(3);
    let twice = Member {
        standby: key(1),
        ..member(90)
    };
    world.tell(0, Input::Joined(twice));
    world.comes(member(3));
    world.until(10, |world| is_one_room(world, 0));
    assert_eq!(world.room(3).roster().members.len(), 4);
}

#[test]
fn a_host_whose_line_was_bad_has_its_room_back_from_guests_who_do_not_want_it() {
    let mut world = World::plain(4);
    (1..4).for_each(|id| {
        world.player(id).says = Some(false);
        world.player(id).takes = 5_000;
    });
    world.cut(&[0]);
    world.run(80);
    world.mend();
    world.until(30, |world| is_one_room(world, 0));

    // And from those who were alone and would have it.
    let mut world = World::plain(4);
    (1..4).for_each(|id| world.player(id).part = u8::try_from(id).unwrap());
    world.run(100);
    world.mend();
    world.until(30, |world| is_one_room(world, 0));
}

#[test]
fn one_whose_try_to_host_failed_is_a_guest_again_of_the_host_that_is_back() {
    let mut world = World::plain(4);
    world.player(1).says = None;
    world.link(0, &[1, 2, 3], false);
    world.run(62);
    world.link(0, &[2, 3], true);
    while world.host().is_none() {
        world.moment();
    }
    world.tell(1, Input::Answers(true));
    world.run(3);
    world.link(0, &[1], true);
    world.until(60, |world| is_one_room(world, 0));
    world.run(100);
    assert!(is_one_room(&world, 0));
}

#[test]
fn who_followed_one_that_failed_reaches_it_until_it_is_let_go() {
    let mut world = World::plain(5);
    world.dies(0);
    world.player(1).says = None;
    world.until(90, |world| world.heard(1, News::AskMe) == 1);
    world.link(1, &[3, 4], false);
    world.tell(1, Input::Answers(true));
    // One follows it, and does not hear that it is free.
    world.until(10, |world| world.room(2).followed.is_some_and(|followed| followed.host == 1));
    world.link(1, &[2], false);
    world.run(20);
    let mut reached = world.room(2).reaches();
    assert!(reached.contains(&1), "{reached:?}");
    let many = reached.len();
    reached.sort_unstable();
    reached.dedup();
    assert_eq!(reached.len(), many);
    // Once it does it helps another at once.
    world.link(1, &[2], true);
    world.until(15, |world| world.room(2).is_free() || world.host().is_some());
    world.until(60, |world| world.host() == Some(2) || world.host() == Some(1));
}

#[test]
fn a_host_counts_every_little_sleep_and_one_that_a_clock_set_back_follows() {
    for (naps, back) in [(1_900, 0), (0, 90_000)] {
        let mut world = World::plain(4);
        world.cut(&[0]);
        let player = world.player(0);
        if back > 0 {
            // Set back; then it sleeps for as long.
            player.ahead -= back;
            let now = player.now();
            player.room.as_mut().unwrap().step(now, Input::Tick);
            player.ahead += back;
            assert!(!player.hosts(), "it slept for longer than any promise holds");
            continue;
        }
        for second in 1..=45_u64 {
            player.steady += 1000;
            player.ahead += naps;
            let now = player.now();
            let hosts = player.hosts();
            player.room.as_mut().unwrap().step(now, Input::Tick);
            assert!(!hosts || second * 2_900 <= 45_000, "{second}");
        }
    }
}

#[test]
fn a_roster_that_a_guest_made_up_is_gone_when_the_host_is_back() {
    let mut world = World::plain(4);
    world.cut(&[0]);
    world.run(62);
    let made_up = made_up(world.room(3).roster());
    for id in [1, 2] {
        world.tell(id, Input::Said(3, made_up.clone()));
    }
    world.mend();
    world.until(60, |world| world.host().is_some_and(|host| is_one_room(world, host)));
    world.comes(member(4));
    world.until(10, |world| world.host().is_some_and(|host| is_one_room(world, host)));
    assert!(world.room(1).roster().get(4).is_some());
}

#[test]
fn a_guest_that_asks_for_a_host_all_the_time_does_not_stop_the_one_there_is() {
    let mut world = World::plain(4);
    let word = asks(world.room(3).roster());
    for _ in 0..80 * 1000 / STEP {
        for _ in 0..100 {
            world.tell(0, Input::Said(3, word.clone()));
        }
        world.letters.retain(|letter| letter.2 != 3);
        assert!(world.letters.len() < 50, "nobody else is told of it");
        world.moment();
        assert_eq!(world.hosts(), [0]);
    }
}

#[test]
fn a_room_offered_again_right_after_a_no_is_asked_about_again() {
    let mut world = World::plain(3);
    world.player(1).says = None;
    world.tell(0, Input::Offers(Some(1)));
    world.run(3);
    world.tell(1, Input::Answers(false));
    while world.heard(0, News::NotTaken(1)) == 0 {
        world.moment();
    }
    world.tell(0, Input::Offers(Some(1)));
    world.run(3);
    assert_eq!(world.heard(1, News::OfferedMe), 2);
    assert_eq!(world.heard(0, News::NotTaken(1)), 1);
    world.tell(1, Input::Answers(true));
    world.until(20, |world| is_one_room(world, 1));
}

#[test]
fn a_room_offered_to_one_who_leaves_is_offered_no_more() {
    let mut world = World::plain(3);
    world.player(1).says = None;
    world.tell(0, Input::Offers(Some(1)));
    world.run(3);
    world.closes(1);
    world.run(1);
    assert_eq!(world.heard(0, News::NotTaken(1)), 1);
}

#[test]
fn one_whom_the_new_host_never_knew_is_told_that_the_room_is_over_for_it() {
    let mut world = World::plain(5);
    world.player(4).asleep = true;
    world.run(100);
    world.dies(0);
    world.until(100, |world| world.follow(1, &[2, 3]));
    world.player(4).asleep = false;
    world.until(700, |world| world.all_over(&[4]));
    assert_eq!(world.heard(4, News::AskMe), 0);
}

#[test]
fn whoever_was_silent_for_long_keeps_its_place_in_line() {
    let mut world = World::plain(4);
    world.player(1).asleep = true;
    world.run(100);
    assert_eq!(world.room(3).roster().line(), [2, 3]);
    world.player(1).asleep = false;
    world.until(15, |world| is_one_room(world, 0));
    assert_eq!(world.room(3).roster().line(), [1, 2, 3]);
}

/// A roster of only one player, which it says is a much later one.
fn made_up(roster: &Roster) -> Word {
    let mut made_up = roster.clone();
    let term = Term { round: 50, host: 3 };
    made_up.stamp.term = term;
    Word::With {
        term,
        how: Stand::Looks,
        refused: Vec::new(),
        roster: made_up,
    }
}

fn asks(roster: &Roster) -> Word {
    Word::With {
        term: roster.stamp.term,
        how: Stand::Looks,
        refused: Vec::new(),
        roster: roster.clone(),
    }
}

#[test]
fn an_offer_that_is_taken_back_is_no_question_any_more() {
    let mut world = World::plain(3);
    world.player(1).says = None;
    world.tell(0, Input::Offers(Some(1)));
    world.run(3);
    world.tell(0, Input::Offers(None));
    world.run(3);
    assert_eq!(world.heard(1, News::OfferedNoMore), 1);
    assert!(!world.tell(1, Input::Answers(true)));
    world.run(10);
    assert!(is_one_room(&world, 0));
}

#[test]
fn what_is_only_a_hosts_to_say_is_refused_from_a_guest_and_so_is_what_means_nothing() {
    let mut world = World::plain(3);
    let hosts = [
        Input::Joined(member(3)),
        Input::Left { id: 2 },
        Input::Trusts(2, true),
        Input::Offers(Some(2)),
        Input::Answers(true),
    ];
    for input in hosts {
        assert!(!world.tell(1, input));
    }
    let nothing = [
        // The number and the key of one that is there.
        Input::Joined(Member { standby: key(9), ..member(2) }),
        Input::Joined(Member { standby: key(2), ..member(9) }),
        Input::Left { id: 0 },
        Input::Left { id: 7 },
        Input::Trusts(7, true),
        Input::Offers(Some(7)),
        Input::Answers(true),
    ];
    for input in nothing {
        assert!(!world.tell(0, input));
    }
    world.run(5);
    assert_eq!(world.room(2).roster().members.len(), 3);
}

#[test]
fn a_try_to_host_makes_a_roster_only_once_it_is_elected() {
    let mut world = World::plain(3);
    world.player(1).says = None;
    world.dies(0);
    world.until(90, |world| world.heard(1, News::AskMe) == 1);
    let last = world.room(1).roster().stamp;
    // One hears it, and it does not hear that.
    world.tell(1, Input::Answers(true));
    let claim = world.letters.iter().find_map(|(_, from, to, word)| {
        ((*from, *to) == (1, 2) && matches!(word, Word::Pulse { .. })).then(|| word.clone())
    });
    world.link(1, &[2], false);
    world.tell(2, Input::Said(1, claim.expect("it says so at once")));
    for _ in 0..80 {
        world.moment();
        assert_eq!([1, 2].map(|id| world.room(id).roster().stamp), [last, last]);
    }

    // And whoever hears that there is a later one in the term before goes by
    // that, and begins anew.
    let room = world.player(1).room.as_mut().unwrap();
    assert!(matches!(&room.state, State::Leads(_) | State::Searches(_)));
    world.link(1, &[2], true);
    while !matches!(world.room(1).state, State::Leads(_)) {
        world.moment();
    }
    let mut later = world.room(1).roster().clone();
    later.stamp.number += 1;
    let word = Word::Later {
        term: later.stamp.term,
        roster: later.clone(),
    };
    world.tell(1, Input::Said(2, word));
    assert_eq!(world.room(1).roster(), &later);
}

#[test]
fn a_guest_that_joined_long_before_it_is_in_the_roster_counts_from_when_it_joined() {
    let mut world = World::plain(3);
    // A change that nobody hears of, so that none is made after it.
    world.cut(&[0]);
    world.tell(0, Input::Trusts(1, true));
    world.moment();
    world.comes(member(3));
    world.player(3).part = 2;
    world.run(30);
    assert_eq!(world.room(0).roster().members.len(), 3);
    world.player(1).part = 1;
    world.until(5, |world| world.room(0).roster().members.len() == 4);
    let State::Leads(lead) = &world.room(0).state else { panic!("it hosts") };
    let age = world.room(0).awake() - lead.answered[&3];
    assert!(age >= Duration::from_secs(30), "{age:?}");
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
        // It may be that too few were heard of just then.
        while world.host() == Some(1) {
            world.tell(1, Input::Offers(Some(3)));
            world.run(20);
            assert!(world.at < 1_000_000, "{:#?}", world.log);
        }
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
    // It is the host before that has the room, with those two.
    world.until(120, |world| world.host() == Some(0));
}

#[test]
fn whoever_knows_a_later_roster_follows_none_that_goes_by_an_earlier_one() {
    let mut world = World::plain(4);
    world.dies(0);
    world.run(55);
    let now = |world: &World| {
        let Moment { steady, through } = world.players[2].now();
        let more = Duration::from_secs(20);
        Moment {
            steady: steady + more,
            through: through + more,
        }
    };
    let last = world.room(2).roster().stamp;
    let its = Term { round: 2, host: 1 };
    let claim = |number| Word::Pulse {
        number: 1,
        term: its,
        hosts: false,
        base: Stamp { number, ..last },
        roster: None,
        offer: None,
    };
    let at = now(&world);
    let room = world.player(2).room.as_mut().unwrap();
    let step = room.step(at, Input::Said(1, claim(last.number - 1)));
    let follows = |word: &Word| matches!(word, Word::Heard { term, .. } if *term == its);
    let to_it = step.says.iter().filter(|(to, _)| *to == 1);
    let to_it: Vec<&Word> = to_it.map(|(_, word)| word).collect();
    assert!(to_it.iter().any(|word| matches!(word, Word::Later { .. })), "{to_it:?}");
    assert!(!to_it.iter().any(|word| follows(word)), "{to_it:?}");
    let step = room.step(at, Input::Said(1, claim(last.number)));
    assert!(step.says.iter().any(|(_, word)| follows(word)));
}

#[test]
fn a_roster_changes_again_only_once_enough_have_the_last_one() {
    let mut world = World::plain(5);
    let number = |world: &World| world.room(0).roster().stamp.number;
    let before = number(&world);
    world.cut(&[0]);
    for id in [1, 2, 3] {
        world.tell(0, Input::Left { id });
    }
    world.run(20);
    assert_eq!(number(&world), before + 1);
    world.mend();
    world.until(10, |world| world.room(0).roster().members.len() == 2);
    assert_eq!(number(&world), before + 3);
}

#[test]
fn a_host_counts_whom_it_put_out_for_as_long_as_the_others_have_not_heard_it() {
    let mut world = World::plain(5);
    world.cut(&[0, 1]);
    // By the roster without it two of four are missing, which would be fine;
    // the three out of reach go by the one before, and have a host.
    world.tell(0, Input::Left { id: 2 });
    let stopped = world.until(60, |world| world.host().is_none());
    assert!((40..=50).contains(&stopped), "{stopped}");
    world.until(60, |world| world.follow(2, &[3, 4]));
}

#[test]
fn one_that_is_elected_hosts_only_once_enough_go_by_its_roster() {
    let mut world = World::plain(4);
    world.cut(&[0]);
    // One more, of whom only the host knows: with those two and one of the
    // others there are three of five.
    world.comes(member(4));
    world.cut(&[4]);
    let is_followed = |world: &World| match &world.room(1).state {
        State::Leads(lead) => lead.answered.contains_key(&3),
        _ => false,
    };
    while !is_followed(&world) {
        world.moment();
        assert!(world.at < 100_000);
    }
    // The next host has three of four, one of whom hears no more of it.
    world.cut(&[3]);
    world.until(150, |world| world.host() == Some(0));
    world.run(100);
    assert!(world.follow(0, &[3, 4]));
}

#[test]
fn of_two_who_both_said_yes_one_hosts() {
    // Each at the same time as the other, in rooms where neither has more
    // than half without the other or the last one.
    for (one, other) in [(1, 2), (1, 3), (3, 4)] {
        let mut world = World::plain(6);
        world.player(1).says = None;
        world.dies(0);
        world.until(90, |world| world.heard(1, News::AskMe) == 1);
        for id in [one, other] {
            let room = world.player(id).room.as_mut().unwrap();
            let State::Searches(search) = &mut room.state else { panic!("no host") };
            search.agreed = true;
        }
        world.until(60, |world| world.host() == Some(one) || world.host() == Some(other));
    }
}

#[test]
fn a_word_of_a_host_from_long_ago_makes_nobody_follow_it_again() {
    let mut world = World::plain(4);
    let roster = world.room(0).roster().clone();
    world.dies(0);
    world.until(90, |world| world.follow(1, &[2, 3]));
    world.dies(1);
    world.until(90, |world| matches!(world.room(3).state, State::Searches(_)));
    let old = Word::Pulse {
        number: 900,
        term: roster.stamp.term,
        hosts: true,
        base: roster.stamp,
        roster: Some(roster),
        offer: None,
    };
    world.tell(3, Input::Said(0, old));
    assert!(matches!(world.room(3).state, State::Searches(_)));
    assert_eq!(world.room(3).roster().host(), 1);
}

#[test]
fn a_roster_is_taken_from_nobody_but_the_host_while_there_is_one() {
    let mut world = World::plain(3);
    let mut forged = world.room(1).roster().clone();
    forged.stamp.number = 900;
    forged.members.retain(|member| member.id != 0);
    let words = [
        Word::With {
            term: forged.stamp.term,
            how: Stand::Asked,
            refused: vec![0, 1],
            roster: forged.clone(),
        },
        Word::Later {
            term: forged.stamp.term,
            roster: forged,
        },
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

/// Everyone but the host is alone, and that one with those who are with it.
fn scatters(world: &mut World, with_host: &[MemberId]) {
    for id in world.all().filter(|id| *id != 0 && !with_host.contains(id)) {
        world.player(id).part = u8::try_from(id).unwrap();
    }
}

#[test]
fn whom_a_host_put_out_stays_out_though_the_room_stood_still_meanwhile() {
    let mut world = World::plain(5);
    scatters(&mut world, &[1, 2]);
    for id in [1, 2] {
        world.tell(0, Input::Left { id });
        world.dies(id);
    }
    world.until(60, |world| world.heard(0, News::Paused) == 1);
    world.mend();
    world.until(40, |world| world.follow(0, &[3, 4]));
    world.run(10);
    let ids: Vec<_> = world.room(4).roster().members.iter().map(|member| member.id).collect();
    assert_eq!(ids, [0, 3, 4]);
    assert_eq!([1, 2].map(|id| world.room(0).who(key(id))), [None, None]);
}

#[test]
fn one_let_in_just_before_the_room_stands_still_is_in_it_once_it_goes_on() {
    let mut world = World::plain(3);
    scatters(&mut world, &[]);
    world.run(20);
    world.comes(member(3));
    world.run(400);
    assert_eq!((world.host(), world.heard(0, News::Paused)), (None, 1));
    assert_eq!(world.heard(3, News::StandsStill(0)), 1);
    world.mend();
    world.until(40, |world| world.follow(0, &[1, 2, 3]));
    assert!(world.room(1).roster().get(3).is_some());
    assert_eq!(world.heard(3, News::Over), 0);
}

#[test]
fn a_host_closes_its_room_for_everybody_also_while_it_stands_still() {
    let mut world = World::plain(4);
    world.closes(0);
    assert!(world.all_over(&[1, 2, 3]));

    let mut world = World::plain(6);
    scatters(&mut world, &[1]);
    // Who is with it knows how it is, and waits for as long as it does.
    world.run(900);
    assert_eq!((world.heard(1, News::StandsStill(0)), world.heard(1, News::Over)), (1, 0));
    world.closes(0);
    assert!(world.all_over(&[1]));

    // Whoever gave it away only leaves, and so does a guest.
    let mut world = World::plain(5);
    world.tell(0, Input::Offers(Some(1)));
    while world.host().is_some() {
        world.moment();
    }
    world.closes(0);
    world.closes(4);
    world.until(20, |world| world.follow(1, &[2, 3]));
}

#[test]
fn a_host_that_puts_everyone_out_goes_on_alone_once_they_heard_it() {
    // Both at once; or one, right after the other was gone.
    for crashed in [false, true] {
        let mut world = World::plain(3);
        if crashed {
            world.dies(1);
            world.run(3);
        }
        for id in [1, 2] {
            world.tell(0, Input::Left { id });
        }
        for id in [1, 2].into_iter().filter(|id| !crashed || *id == 2) {
            world.closes(id);
        }
        always_hosts(&mut world, 200);
        assert_eq!(world.room(0).roster().members.len(), 1);
    }
}

#[test]
fn one_that_says_for_ever_that_it_is_asked_keeps_nobody_else_from_it() {
    let mut world = World::plain(5);
    let word = Word::With {
        term: world.room(1).term,
        how: Stand::Asked,
        refused: Vec::new(),
        roster: world.room(1).roster().clone(),
    };
    world.dies(0);
    world.dies(1);
    let mut took = 0;
    while world.host() != Some(2) {
        for id in 2..5 {
            world.tell(id, Input::Said(1, word.clone()));
        }
        world.run(1);
        took += 1;
        assert!(took < 200, "{:#?}", world.log);
    }
}

#[test]
fn a_made_up_roster_does_not_end_the_room_for_a_host_that_it_leaves_out() {
    let mut world = World::plain(4);
    scatters(&mut world, &[]);
    world.run(60);
    let mut roster = world.room(0).roster().clone();
    roster.members.remove(0);
    let term = Term { round: 50, host: 1 };
    roster.stamp.term = term;
    for how in [Stand::Looks, Stand::Over] {
        let roster = roster.clone();
        for id in 1..4 {
            let (refused, roster) = (Vec::new(), roster.clone());
            world.tell(0, Input::Said(id, Word::With { term, how, refused, roster }));
        }
    }
    // They might have followed another, and be over for that.
    world.run(200);
    assert_eq!((world.host(), world.heard(0, News::Over)), (None, 0));
    world.mend();
    world.until(40, |world| world.follow(0, &[1, 2, 3]));
}

#[test]
fn a_host_after_whom_there_was_another_needs_more_than_half_again() {
    let mut world = World::plain(4);
    scatters(&mut world, &[]);
    world.run(60);
    let mut roster = world.room(0).roster().clone();
    let term = Term { round: 2, host: 1 };
    roster.stamp = Stamp { term, number: 1 };
    for id in 1..4 {
        let (how, refused, roster) = (Stand::Looks, Vec::new(), roster.clone());
        world.tell(0, Input::Said(id, Word::With { term, how, refused, roster }));
    }
    // It tries, and two of four follow: the other two may have their host.
    let heard = |room: &Room| Word::Heard {
        number: room.number,
        term: room.term,
        has: roster.stamp,
        takes: None,
    };
    let word = heard(world.room(0));
    world.tell(0, Input::Said(3, word));
    let State::Leads(lead) = &world.room(0).state else { panic!("it tries") };
    assert!(lead.answered.contains_key(&3) && !world.room(0).is_host());
    let word = heard(world.room(0));
    world.tell(0, Input::Said(2, word));
    let State::Leads(lead) = &world.room(0).state else { panic!("it tries") };
    assert!(matches!(lead.stage, Stage::Spreads(_)));
}

#[test]
fn a_host_goes_on_with_as_many_as_leave_too_few_for_another() {
    let mut world = World::plain(4);
    scatters(&mut world, &[]);
    world.run(100);
    world.player(1).part = 0;
    world.until(20, |world| world.follow(0, &[1]));
    assert_eq!(world.heard(0, News::GoesOn), 1);

    // Or alone, when it hears that the room is over for everyone else.
    let mut world = World::plain(4);
    world.open = true;
    scatters(&mut world, &[]);
    world.run(800);
    assert!(world.all_over(&[1, 2, 3]));
    assert_eq!(world.host(), None);
    world.mend();
    world.until(20, |world| world.host() == Some(0));
    world.run(10);
    assert_eq!(world.room(0).roster().members.len(), 1);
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
        // Over a network that loses most, or takes longer than anyone waits,
        // a room may be lost.
        world.judges = world.loses >= 8 && world.slow <= 1_500;
        world.open = chance.one_in(3);
        for id in 0..many {
            let player = world.player(id);
            player.pace = 960 + chance.below(80);
            let says = [Some(true), Some(true), Some(false), None];
            player.says = says[usize::try_from(chance.below(4)).unwrap()];
            player.takes = chance.below(2) * chance.below(50_000);
        }
        for _ in 0..30 {
            let id = chance.below(many);
            let host = world.host();
            let other = chance.below(many);
            match chance.below(18) {
                0 => world.player(id).part = u8::try_from(chance.below(3)).unwrap(),
                1 | 2 => world.link(id, &[other], chance.one_in(3)),
                3 => (0..many).for_each(|other| world.link(id, &[other], chance.one_in(2))),
                4 => world.mend(),
                5 => world.player(id).asleep = true,
                6 | 7 => (0..many).for_each(|id| world.player(id).asleep = false),
                8 if host == Some(id) && chance.one_in(2) => {
                    // Its user closes the room, or it is cut short.
                    if chance.one_in(3) {
                        world.closes(id);
                    } else {
                        world.dies(id);
                    }
                }
                // Set back, or on: noticed, as it does not sleep.
                9 if !world.player(id).asleep => {
                    world.player(id).ahead -= i64::try_from(chance.below(90_000)).unwrap() - 20_000;
                    world.tell(id, Input::Tick);
                }
                10 => world.player(id).says = chance.one_in(2).then_some(true),
                _ => {}
            }
            if let Some(host) = world.host() {
                match chance.below(12) {
                    0 | 1 => {
                        world.tell(host, Input::Offers(Some(id)));
                    }
                    2 | 3 if many < 12 => {
                        let part = world.player(host).part;
                        let able = !chance.one_in(4);
                        world.comes(Member { able, ..member(many) });
                        world.player(many).part = part;
                        // It may lose its line at once.
                        world.link(host, &[many], !chance.one_in(3));
                        many += 1;
                    }
                    4 => {
                        // Whoever hears of it says so, or only goes.
                        let hears = world.is_line(host, id);
                        if world.tell(host, Input::Left { id }) && hears {
                            if chance.one_in(2) {
                                world.closes(id);
                            } else {
                                world.dies(id);
                            }
                        }
                    }
                    5 if host != id => world.closes(id),
                    6 => {
                        world.tell(host, Input::Trusts(id, chance.one_in(2)));
                    }
                    // Gives the room away and goes.
                    7 if chance.one_in(2) => {
                        world.tell(host, Input::Offers(Some(id)));
                        world.run(chance.below(8));
                        if world.host().is_some_and(|now| now != host) || chance.one_in(2) {
                            world.dies(host);
                        }
                    }
                    _ => {}
                }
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
                    State::Leads(lead) => matches!(lead.stage, Stage::Hosts),
                    State::Follows(follow) => !follow.waiting,
                    // A host whose guests are gone waits for them, and those
                    // it has wait with it.
                    State::Searches(search) => {
                        search.own || search.has_host(&room.roster, room.now())
                    }
                })
            })
        };
        world.run(200);
        world.until(1000, settled);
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
    // Two who both said yes, once and again at the same time.
    play(1871..1872);
}

#[test]
#[ignore = "takes minutes: many more rooms than the ones played every time"]
fn whatever_happens_there_is_never_more_than_one_host_in_many_rooms() {
    play(1_000..4_000);
}
