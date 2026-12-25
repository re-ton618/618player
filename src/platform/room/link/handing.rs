//! What a room's link does so that the room goes on when its host does not:
//! it runs this player's end of [`succession`], keeps a line to whomever that
//! is to reach, and passes on what it has to say. Who hosts is decided there
//! and nowhere here.
//!
//! **One key for a room.** A player has one endpoint from when it opens or
//! joins a room until it leaves, under a key made for that. It is the key it
//! is looked for under once there is no host ([`Standby`]): its own host saw
//! it proved as it was let in, and every member reads it in the roster.
//!
//! **Two ways to talk.** What members say to each other about hosting goes
//! between the other frames of the room's connection where there is one, and
//! over a line of its own ([`ALPN`]) where there is none. Such a line carries
//! those words alone, and is taken only from a member that proves to be one,
//! for as long as it is one.
//!
//! **What members learn of each other by it.** The roster has every member's
//! key for this room, by which its addresses can be looked up, as a guest
//! could look up its host's before; and the order they are asked in to host,
//! which begins with whom the host trusts, though it does not say why. With
//! it come the host's next songs, what each guest may queue, and marks of who
//! was put out, which tell only somebody who has that friend in their own
//! list who it is.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use iroh::endpoint::{ConnectOptions, Connection, Incoming, RecvStream, SendStream, VarInt};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use tokio::sync::mpsc::{channel, unbounded_channel, Receiver, Sender, UnboundedReceiver, UnboundedSender};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

use super::super::succession::{
    Input, Member, MemberId, Moment, News, Room, Roster, Standby, Word,
};
use super::super::wire::Frame;
use super::super::{note, KEY_LENGTH};
use super::trust::coming;
use super::{read_frames, ASK_TIME, FRAMES_WAITING, MOST_ADMITTING, MOST_ASK, REFUSED};

/// What two members speak that are in no room's connection with each other.
pub(super) const ALPN: &[u8] = b"618player/room/hosts/1";
/// Why a member closes one: there is another to the same member.
const ANOTHER: u32 = 20;

/// How often time is told to the room, and lines that are missing are looked
/// for; and how long one has to come about.
const TICK: Duration = Duration::from_millis(500);
const DIAL_TIME: Duration = Duration::from_secs(5);
/// The words that wait to be sent to one member, at most: they are said again
/// until they had their effect, and none is missed that is late.
const WORDS_WAITING: usize = 16;

/// Where the members of a room are found.
#[derive(Debug, Clone)]
pub(super) enum Places {
    /// By n0's lookup, in which every endpoint of a room's stands.
    Lookup,
    /// By a folder on this computer, for working on the app: a file a player,
    /// named by its key, with where it is.
    Folder(PathBuf),
}

impl Places {
    pub(super) fn at(&self, id: EndpointId) -> EndpointAddr {
        let addr = EndpointAddr::new(id);
        match self {
            Self::Lookup => addr,
            Self::Folder(folder) => {
                let told = std::fs::read_to_string(folder.join(id.to_string())).ok();
                let at = told.and_then(|told| told.trim().parse::<SocketAddr>().ok());
                at.map_or(addr.clone(), |at| addr.with_ip_addr(at))
            }
        }
    }

    /// Has the others find this player.
    pub(super) fn tell(&self, endpoint: &Endpoint) {
        let Self::Folder(folder) = self else { return };
        let at = endpoint.bound_sockets().into_iter().find(SocketAddr::is_ipv4);
        let told = at.map(|at| SocketAddr::from(([127, 0, 0, 1], at.port())));
        let written = told.map(|told| {
            std::fs::create_dir_all(folder)?;
            std::fs::write(folder.join(endpoint.id().to_string()), told.to_string())
        });
        if let Some(Err(error)) = written {
            note(format_args!("this player is not told of: {error}"));
        }
    }
}

/// What time it is by the clocks [`succession`](super::super::succession)
/// goes by.
struct Clocks {
    since: Instant,
    through: Duration,
}

impl Clocks {
    fn now() -> Self {
        Self {
            since: Instant::now(),
            through: through_sleep(),
        }
    }

    fn moment(&self) -> Moment {
        Moment {
            steady: self.since.elapsed(),
            through: through_sleep().saturating_sub(self.through),
        }
    }
}

/// A clock that goes on while the computer sleeps.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn through_sleep() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: it writes the one `timespec` it is given, which is this one.
    let read = unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time) };
    match (read, u64::try_from(time.tv_sec), u32::try_from(time.tv_nsec)) {
        (0, Ok(seconds), Ok(nanos)) => Duration::new(seconds, nanos),
        _ => Duration::ZERO,
    }
}

/// The wall's: the best there is elsewhere.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn through_sleep() -> Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
}

/// A line to a member that carries nothing but words.
struct Line {
    says: Sender<Word>,
    connection: Connection,
    /// Who made it: of two between the same members, the one of the lower
    /// number's is kept by both.
    by: MemberId,
}

struct Inner {
    room: Room,
    clocks: Clocks,
    /// The words for the members this player has a room's connection with.
    rooms: HashMap<MemberId, (u64, Sender<Word>)>,
    lines: HashMap<MemberId, Line>,
    dialing: HashSet<MemberId>,
    /// Members this player put out: known for as long as it takes to make
    /// that so, and let into nothing.
    put_out: HashSet<MemberId>,
    /// This player is in the room no more: nothing answers for it.
    left: bool,
}

/// This player's end of a room that others can host on.
pub(super) struct Handing {
    pub(super) me: MemberId,
    inner: Mutex<Inner>,
    news: UnboundedSender<News>,
    /// The highest number any member of the room was given yet.
    given: AtomicU64,
    /// Tells the connections of this player's room apart.
    rooms: AtomicU64,
    /// The host closed the room, which is why it is over.
    closed: AtomicBool,
}

/// The hold of a room's connection on the words for its member: they go
/// nowhere else until it is dropped.
pub(super) struct Hold {
    handing: Arc<Handing>,
    member: MemberId,
    number: u64,
    pub(super) words: Receiver<Word>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut inner = self.handing.inner();
        if inner.rooms.get(&self.member).is_some_and(|(number, _)| *number == self.number) {
            inner.rooms.remove(&self.member);
        }
    }
}

impl Handing {
    /// Of a room `me` just opened.
    pub(super) fn opened(me: Member) -> (Arc<Self>, UnboundedReceiver<News>) {
        let clocks = Clocks::now();
        let room = Room::opened(me, clocks.moment());
        Self::of(me.id, room, clocks)
    }

    /// Of a room `me` was let into, whose host told `roster`.
    pub(super) fn entered(me: MemberId, roster: Roster) -> (Arc<Self>, UnboundedReceiver<News>) {
        let clocks = Clocks::now();
        let room = Room::entered(me, roster, clocks.moment());
        Self::of(me, room, clocks)
    }

    fn of(me: MemberId, room: Room, clocks: Clocks) -> (Arc<Self>, UnboundedReceiver<News>) {
        let (news, hears) = unbounded_channel();
        let highest = room.roster().members.iter().map(|member| member.id).max();
        let handing = Self {
            me,
            given: AtomicU64::new(highest.unwrap_or(me).max(me)),
            inner: Mutex::new(Inner {
                room,
                clocks,
                rooms: HashMap::new(),
                lines: HashMap::new(),
                dialing: HashSet::new(),
                put_out: HashSet::new(),
                left: false,
            }),
            news,
            rooms: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        };
        (Arc::new(handing), hears)
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes `input` in, says what comes of it and tells the link its news:
    /// whether it was taken.
    pub(super) fn step(&self, input: Input) -> bool {
        let closes = matches!(input, Input::Said(_, Word::Closed { .. }));
        let mut inner = self.inner();
        let now = inner.clocks.moment();
        let step = inner.room.step(now, input);
        for (to, word) in step.says {
            // What cannot be sent now is said again by itself.
            if let Some((_, says)) = inner.rooms.get(&to) {
                let _ = says.try_send(word);
            } else if let Some(line) = inner.lines.get(&to) {
                let _ = line.says.try_send(word);
            }
        }
        if closes && step.news.contains(&News::Over) {
            self.closed.store(true, Ordering::Relaxed);
        }
        // Before anyone else's step: it is told in the order it came about.
        for news in step.news {
            let _ = self.news.send(news);
        }
        !step.refused
    }

    /// Whether this player hosts at this moment: asked before anything is
    /// done as one, and not remembered.
    pub(super) fn hosts(&self) -> bool {
        let inner = self.inner();
        inner.room.hosts(inner.clocks.moment())
    }

    /// Whether the room is over as its host closed it.
    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    pub(super) fn roster(&self) -> Roster {
        self.inner().room.roster().clone()
    }

    /// Who the room's host is, or was last.
    pub(super) fn host(&self) -> MemberId {
        self.inner().room.roster().host()
    }

    pub(super) fn key_of(&self, member: MemberId) -> Option<EndpointId> {
        let inner = self.inner();
        let key = inner.room.roster().get(member)?.standby;
        EndpointId::from_bytes(&key.0).ok()
    }

    pub(super) fn who(&self, key: EndpointId) -> Option<MemberId> {
        self.inner().room.who(Standby(*key.as_bytes()))
    }

    /// The member is out of the room for good.
    pub(super) fn puts_out(&self, member: MemberId) {
        self.inner().put_out.insert(member);
    }

    pub(super) fn is_put_out(&self, member: MemberId) -> bool {
        self.inner().put_out.contains(&member)
    }

    /// A number no member had yet.
    pub(super) fn next_member(&self) -> MemberId {
        self.given.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub(super) fn given(&self) -> MemberId {
        self.given.load(Ordering::Relaxed)
    }

    /// The host gave out numbers up to this one.
    pub(super) fn is_given(&self, highest: MemberId) {
        self.given.fetch_max(highest, Ordering::Relaxed);
    }

    /// Has the words for `member` go over a room's connection from here on.
    pub(super) fn holds(self: &Arc<Self>, member: MemberId) -> Hold {
        let (says, words) = channel(WORDS_WAITING);
        let number = self.rooms.fetch_add(1, Ordering::Relaxed);
        self.inner().rooms.insert(member, (number, says));
        Hold {
            handing: Arc::clone(self),
            member,
            number,
            words,
        }
    }

    /// Whom there is to be a line to and is none: they are dialed now.
    fn misses(&self) -> Vec<(MemberId, EndpointId)> {
        let mut inner = self.inner();
        let reaches = inner.room.reaches();
        let mut missing = Vec::new();
        for id in reaches {
            let has = inner.rooms.contains_key(&id)
                || inner.lines.contains_key(&id)
                || inner.dialing.contains(&id);
            let key = inner.room.roster().get(id).map(|member| member.standby.0);
            let key = key.and_then(|key| EndpointId::from_bytes(&key).ok());
            if let Some(key) = key.filter(|_| !has) {
                inner.dialing.insert(id);
                missing.push((id, key));
            }
        }
        missing
    }

    /// Keeps the line, when it is the one to keep of two: what is said to the
    /// member is sent on it then.
    fn keeps(&self, member: MemberId, by: MemberId, connection: &Connection) -> Option<Receiver<Word>> {
        let mut inner = self.inner();
        if inner.left {
            return None;
        }
        let kept = inner.lines.get(&member);
        if kept.is_some_and(|line| line.by < by && line.connection.close_reason().is_none()) {
            return None;
        }
        let (says, words) = channel(WORDS_WAITING);
        let line = Line {
            says,
            connection: connection.clone(),
            by,
        };
        if let Some(before) = inner.lines.insert(member, line) {
            before.connection.close(VarInt::from_u32(ANOTHER), b"another");
        }
        Some(words)
    }

    /// Closes the lines to who is not in the room any more, or not under that
    /// key: what they say counts for nothing.
    fn parts(&self) {
        let mut inner = self.inner();
        let Inner { room, lines, .. } = &mut *inner;
        let is_in = |line: &Line| room.who(standby(line.connection.remote_id()));
        for (_, line) in lines.extract_if(|member, line| is_in(line) != Some(*member)) {
            line.connection.close(VarInt::from_u32(REFUSED), b"refused");
        }
    }

    /// Has no line to anybody from here on: one that is no longer in the room
    /// and answered on would count as there.
    pub(super) fn leaves(&self) {
        let mut inner = self.inner();
        inner.left = true;
        for (_, line) in inner.lines.drain() {
            line.connection.close(VarInt::from_u32(0), b"");
        }
    }

    fn ends(&self, member: MemberId, connection: &Connection) {
        let mut inner = self.inner();
        let ended = |line: &Line| line.connection.stable_id() == connection.stable_id();
        if inner.lines.get(&member).is_some_and(ended) {
            inner.lines.remove(&member);
        }
    }
}

/// Whoever connects to a room, once it is told who may.
pub(super) type Arrival = (Connection, OwnedSemaphorePermit);

/// Takes in who connects to `endpoint`: to this player's room, which goes to
/// `arrivals`, and members that look for each other.
pub(super) async fn takes_in(
    endpoint: Endpoint,
    handing: Arc<Handing>,
    arrivals: Arc<Mutex<Option<UnboundedSender<Arrival>>>>,
) {
    let admitting = Arc::new(Semaphore::new(MOST_ADMITTING));
    while let Some(incoming) = endpoint.accept().await {
        // A guest that has its host is looked for by nobody.
        let hosts = arrivals.lock().unwrap_or_else(PoisonError::into_inner).is_some();
        if !hosts && !handing.inner().room.is_looked_for() {
            incoming.refuse();
            continue;
        }
        let Ok(permit) = Arc::clone(&admitting).try_acquire_owned() else {
            note("a connection was refused: too many show the invite at once");
            incoming.refuse();
            continue;
        };
        let (handing, arrivals) = (Arc::clone(&handing), Arc::clone(&arrivals));
        tokio::spawn(async move {
            let Some(connection) = shakes_hands(incoming).await else { return };
            if connection.alpn() == ALPN {
                drop(permit);
                match handing.who(connection.remote_id()) {
                    Some(member) => talks(handing, connection, member, None).await,
                    None => connection.close(VarInt::from_u32(REFUSED), b"refused"),
                }
                return;
            }
            let to = arrivals.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let taken = to.is_some_and(|to| to.send((connection.clone(), permit)).is_ok());
            if !taken {
                connection.close(VarInt::from_u32(super::NOT_HOST), b"no host");
            }
        });
    }
}

async fn shakes_hands(incoming: Incoming) -> Option<Connection> {
    match timeout(ASK_TIME, incoming).await {
        Ok(Ok(connection)) => Some(connection),
        Ok(Err(error)) => {
            note(format_args!("a connection came to nothing: its handshake failed: {error}"));
            None
        }
        Err(_) => {
            note(format_args!("a connection came to nothing within {ASK_TIME:?}"));
            None
        }
    }
}

/// Tells the room that time goes by, and has a line to everyone it is to
/// reach.
pub(super) async fn goes_on(endpoint: Endpoint, handing: Arc<Handing>, places: Places) {
    let mut ticks = tokio::time::interval(TICK);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        handing.step(Input::Tick);
        handing.parts();
        for (member, key) in handing.misses() {
            let (endpoint, handing) = (endpoint.clone(), Arc::clone(&handing));
            let at = places.at(key);
            tokio::spawn(async move {
                let line = timeout(DIAL_TIME, async {
                    let options = ConnectOptions::new().with_transport_config(super::host_transport());
                    let connecting = endpoint.connect_with_opts(at, ALPN, options).await.ok()?;
                    let connection = connecting.await.ok()?;
                    let streams = connection.open_bi().await.ok()?;
                    Some((connection, streams))
                });
                let line = line.await.ok().flatten();
                handing.inner().dialing.remove(&member);
                if let Some((connection, streams)) = line {
                    talks(handing, connection, member, Some(streams)).await;
                }
            });
        }
    }
}

/// Carries a line to `member` until it ends: made by this player when it has
/// its `streams`, and else by the member, which opens them.
async fn talks(
    handing: Arc<Handing>,
    connection: Connection,
    member: MemberId,
    streams: Option<(SendStream, RecvStream)>,
) {
    let by = if streams.is_some() { handing.me } else { member };
    let Some(mut words) = handing.keeps(member, by, &connection) else {
        connection.close(VarInt::from_u32(ANOTHER), b"another");
        return;
    };
    let streams = match streams {
        Some(streams) => Some(streams),
        None => timeout(ASK_TIME, connection.accept_bi()).await.ok().and_then(Result::ok),
    };
    if let Some((mut send, recv)) = streams {
        // The other end hears of the stream by what is said on it.
        let hello = send.write_all(&Frame::Hello.written()).await;
        let (told, mut frames) = channel(FRAMES_WAITING);
        let reading = tokio::spawn(read_frames(coming(recv, MOST_ASK), MOST_ASK, told));
        while hello.is_ok() {
            tokio::select! {
                word = words.recv() => {
                    let Some(word) = word else { break };
                    if send.write_all(&Frame::Hand(word).written()).await.is_err() {
                        break;
                    }
                }
                frame = frames.recv() => {
                    let Some(frame) = frame else { break };
                    // It may have been put out since.
                    if handing.who(connection.remote_id()) != Some(member) {
                        break;
                    }
                    if let Some(Frame::Hand(word)) = Frame::read(&frame) {
                        handing.step(Input::Said(member, word));
                    }
                }
            }
        }
        reading.abort();
    }
    handing.ends(member, &connection);
    connection.close(VarInt::from_u32(0), b"");
}

/// The key of an endpoint, as a roster has it.
pub(super) fn standby(key: EndpointId) -> Standby {
    let key: [u8; KEY_LENGTH] = *key.as_bytes();
    Standby(key)
}

#[cfg(test)]
mod tests {
    use iroh::endpoint::{presets, ConnectionError};
    use iroh::RelayMode;

    use super::super::super::succession::{Stamp, Term};
    use super::*;

    async fn local() -> Endpoint {
        let builder = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled);
        builder.alpns(vec![ALPN.to_vec()]).bind().await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_line_ends_with_the_member_that_is_put_out() {
        let [host, me, other] = [local().await, local().await, local().await];
        let member = |id, endpoint: &Endpoint| Member {
            id,
            standby: standby(endpoint.id()),
            trusted: false,
            able: true,
        };
        let term = Term { round: 1, host: 0 };
        let mut roster = Roster {
            stamp: Stamp { term, number: 1 },
            members: vec![member(0, &host), member(1, &me), member(2, &other)],
        };
        let (handing, _news) = Handing::entered(1, roster.clone());
        let at = me.addr();
        let taking = tokio::spawn({
            // The endpoint is there until its last word went out.
            let (handing, me) = (Arc::clone(&handing), me.clone());
            async move {
                let connection = me.accept().await.unwrap().await.unwrap();
                talks(handing, connection, 2, None).await;
            }
        });
        let connection = other.connect(at, ALPN).await.unwrap();
        let (mut send, _recv) = connection.open_bi().await.unwrap();
        send.write_all(&Frame::Hello.written()).await.unwrap();
        timeout(ASK_TIME, async {
            while handing.inner().lines.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        handing.parts();
        assert_eq!(handing.inner().lines.len(), 1);

        roster.members.pop();
        roster.stamp.number += 1;
        let base = roster.stamp;
        let pulse = Word::Pulse {
            number: 1,
            term,
            hosts: true,
            base,
            roster: Some(roster),
            offer: None,
        };
        handing.step(Input::Said(0, pulse));
        handing.parts();
        let closed = timeout(ASK_TIME, connection.closed()).await.unwrap();
        assert!(matches!(closed, ConnectionError::ApplicationClosed(_)), "{closed:?}");
        timeout(ASK_TIME, taking).await.unwrap().unwrap();
        assert!(handing.inner().lines.is_empty());
    }
}
