//! Where the files a room sends are while this player is in it: a folder
//! of this run's, under the system's place for what an app can make again
//! (not its temporary one, which is memory on many a Linux). A room's
//! files go when the room is left or ends and when the app goes; what a
//! run that was killed left behind goes at the next launch, told from the
//! folder of a player that still runs by the lock each run holds on its
//! own.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The file a run holds locked in its folder for as long as it lives.
const LOCK: &str = "lock";
/// How old a folder without a lock is before it is taken for abandoned:
/// a run makes its folder a moment before it locks it.
const UNLOCKED_FOR: Duration = Duration::from_secs(60);
/// How often a folder that does not go is tried again, and how many times:
/// on Windows a file goes only once nothing has it open.
const TRIES: u32 = 10;
const TRY_PAUSE: Duration = Duration::from_millis(200);

/// What this run's folder is called, and the lock the run holds on it
/// once it has made it.
static NAME: OnceLock<String> = OnceLock::new();
static HELD: OnceLock<Option<File>> = OnceLock::new();

/// How many rooms an app may open and join before the next in the same
/// process: a phone's process outlives the app the user swipes away, and the
/// rooms of the one they open then must not go by the numbers, and so by the
/// folders, of the last one's.
const SESSIONS: u64 = 1 << 32;
/// The number the rooms of the app that started last count from.
static FIRST: AtomicU64 = AtomicU64::new(0);

/// Where every run's folder is: found once, as every row of a list asks
/// whether its file is under it each time the model changes. What the
/// platform says at the first question holds for the run, and it has
/// said by then: nothing asks before the store is made (its rows, its
/// effects and the sweep it starts), and the root calls
/// `platform::init`, the one place a phone's cache folder is set,
/// before it makes the store.
static ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
    crate::platform::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/room")
});

/// Where every run's folder is.
pub(super) fn root() -> &'static Path {
    &ROOT
}

/// This run's folder: named by what no other run is.
fn run() -> PathBuf {
    let name = NAME.get_or_init(|| {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        format!("{}-{:x}", std::process::id(), since.as_nanos())
    });
    root().join(name)
}

/// Makes `folder` and locks it: the lock is held while what this returns
/// is. Where a folder says who may open it, this one is its user's alone:
/// what a room sends is nobody else's to read, or to put there.
fn make_run(folder: &Path) -> std::io::Result<File> {
    fs::create_dir_all(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    let lock = File::create(folder.join(LOCK))?;
    lock.try_lock().map_err(std::io::Error::other)?;
    Ok(lock)
}

/// Makes this run's folder and holds it for as long as the app runs:
/// before the first file of a room is put in it.
pub(super) fn hold() {
    HELD.get_or_init(|| {
        make_run(&run())
            .inspect_err(|error| eprintln!("No folder for a room's files: {error}"))
            .ok()
    });
}

/// Where the files of the room `session` names go: a folder of its own
/// in this run's, which the room's link makes.
pub(super) fn folder(session: u64) -> PathBuf {
    run().join(session.to_string())
}

/// Removes a room's files, trying again for a moment where something
/// still has one of them open.
pub(super) fn clear(folder: &Path) {
    for _ in 0..TRIES {
        match fs::remove_dir_all(folder) {
            Ok(()) => return,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => std::thread::sleep(TRY_PAUSE),
        }
    }
    eprintln!("A room's files are still there: {}", folder.display());
}

/// What the rooms of an app that starts count on from: another number for
/// each in this process.
pub(super) fn first_session() -> u64 {
    FIRST.fetch_add(SESSIONS, Ordering::Relaxed) + SESSIONS
}

/// Removes what the runs before this one left behind: every folder whose
/// run is gone; and, in this run's own, the rooms of the apps before the one
/// that starts now. Called once, as the app starts.
pub(super) fn sweep() {
    sweep_under(root(), Some(&run()));
    sweep_rooms(&run(), FIRST.load(Ordering::Relaxed));
}

/// Removes the rooms in a run's folder that count from before `first`.
fn sweep_rooms(run: &Path, first: u64) {
    let Ok(rooms) = fs::read_dir(run) else {
        return;
    };
    for room in rooms.flatten() {
        let session = room.file_name().to_str().and_then(|name| name.parse::<u64>().ok());
        if session.is_some_and(|session| session < first) {
            let _ = fs::remove_dir_all(room.path());
        }
    }
}

fn sweep_under(root: &Path, own: Option<&Path>) {
    let Ok(folders) = fs::read_dir(root) else {
        return;
    };
    for folder in folders.flatten().map(|folder| folder.path()) {
        if Some(folder.as_path()) != own && abandoned(&folder) {
            let _ = fs::remove_dir_all(&folder);
        }
    }
}

/// Whether the run a folder is of is gone: nothing holds its lock, or it
/// never had one and is not just being made.
fn abandoned(folder: &Path) -> bool {
    match File::open(folder.join(LOCK)) {
        // The lock goes with this handle.
        Ok(lock) => lock.try_lock().is_ok(),
        Err(_) => fs::metadata(folder)
            .and_then(|folder| folder.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_none_or(|age| age >= UNLOCKED_FOR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_of_an_app_opened_again_in_the_same_process_have_folders_of_their_own() {
        let (last, now) = (first_session(), first_session());
        assert!(now > last);
        // However many rooms the last one was in.
        assert_ne!(folder(last + 1), folder(now + 1));

        let run = tempfile::tempdir().unwrap();
        fs::write(run.path().join(LOCK), "").unwrap();
        for session in [last + 1, last + 2, now, now + 1] {
            let room = run.path().join(session.to_string());
            fs::create_dir(&room).unwrap();
            fs::write(room.join("1"), "song").unwrap();
        }
        sweep_rooms(run.path(), now);
        let mut left: Vec<String> = fs::read_dir(run.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let mut kept = vec![now.to_string(), (now + 1).to_string(), LOCK.to_owned()];
        kept.sort();
        assert_eq!(left, kept);
    }

    #[test]
    fn what_a_run_that_is_gone_left_is_swept_and_a_running_ones_is_not() {
        let root = tempfile::tempdir().unwrap();
        let (own, other) = (root.path().join("1-a"), root.path().join("2-b"));
        let _own_lock = make_run(&own).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let mode = fs::metadata(&own).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        let other_lock = make_run(&other).unwrap();
        for folder in [&own, &other] {
            fs::create_dir_all(folder.join("3")).unwrap();
            fs::write(folder.join("3/1"), b"a track").unwrap();
        }
        // A folder a run is only just making has no lock yet.
        let making = root.path().join("making");
        fs::create_dir_all(&making).unwrap();

        // Another player still runs: its files stay, and so do this one's.
        sweep_under(root.path(), Some(&own));
        assert!(own.join("3/1").exists() && other.join("3/1").exists() && making.exists());

        // Killed, it holds its lock no more: its files go at the next
        // launch of any player.
        drop(other_lock);
        sweep_under(root.path(), Some(&own));
        assert!(own.join("3/1").exists() && making.exists());
        assert!(!other.exists());

        // A room's files go when it is left, and it is no matter when
        // there are none.
        clear(&own.join("3"));
        clear(&own.join("3"));
        assert!(own.exists() && !own.join("3").exists());
    }
}
