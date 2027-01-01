//! Ruvis that tell each other, in one process.

use std::io::Read;
use std::time::Instant;

use ruvi_harness_sandbox::unix_socket;

use super::*;
use crate::agents_map_cards::State as Does;
use crate::other_ruvis_said::{Agent, Kind, Waits};

/// More than any of this takes.
const LONG: Duration = Duration::from_secs(20);

fn said(project: &str, agent: &str) -> Said {
    let agent = Agent {
        id: agent.to_owned(),
        state: Does::Idle,
        task: None,
        now: None,
        goal: None,
        team: None,
    };
    let what = There {
        agents: vec![agent],
        ..There::default()
    };
    Said::new(Some(Path::new(project)), what)
}

/// A Ruvi of a test, which closes with it.
struct Ruvi(OtherRuvis);

impl Ruvi {
    fn open(dir: &Path, project: &str) -> Self {
        let ruvi = Self(OtherRuvis::default());
        ruvi.0.say(said(project, "c-1"));
        ruvi.0.start(dir).unwrap();
        ruvi
    }

    /// Waits until what it heard is about `projects`.
    fn hears(&self, projects: &[&str]) {
        let start = Instant::now();
        loop {
            let heard: Vec<_> = self.0.projects(None).into_keys().collect();
            if heard == projects.iter().map(PathBuf::from).collect::<Vec<_>>() {
                return;
            }
            assert!(start.elapsed() < LONG, "{heard:?}, not {projects:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Ruvi {
    fn drop(&mut self) {
        self.0.close();
    }
}

fn socket(dir: &Path, slot: usize) -> PathBuf {
    dir.join(format!("{slot}.sock"))
}

#[test]
fn every_ruvi_hears_the_others_and_what_changes() {
    let dir = tempfile::tempdir().unwrap();
    let first = Ruvi::open(dir.path(), "/a");
    first.hears(&[]);
    let second = Ruvi::open(dir.path(), "/b");
    let third = Ruvi::open(dir.path(), "/c");
    first.hears(&["/b", "/c"]);
    second.hears(&["/a", "/c"]);
    third.hears(&["/a", "/b"]);

    let mut news = first.0.news.listen();
    news.mark_unchanged();
    second.0.say(said("/b", "c-9"));
    let start = Instant::now();
    while first.0.projects(None)[Path::new("/b")].agents[0].id != "c-9" {
        assert!(start.elapsed() < LONG);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(news.has_changed().unwrap(), "so that the screens show it");

    drop(second);
    first.hears(&["/c"]);
    third.hears(&["/a"]);
}

/// Nothing of what is said is on the disk.
#[test]
fn only_empty_files_are_on_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let windows = dir.path().join("windows");
    let (first, second) = (Ruvi::open(&windows, "/a"), Ruvi::open(&windows, "/b"));
    first.hears(&["/b"]);
    second.hears(&["/a"]);
    let mode = std::fs::metadata(&windows).unwrap().permissions();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
        0o700
    );
    for entry in std::fs::read_dir(&windows).unwrap() {
        assert_eq!(entry.unwrap().metadata().unwrap().len(), 0);
    }
}

/// One that was killed leaves its socket, and its place is for the next.
#[test]
fn what_a_killed_ruvi_left_is_cleared_and_a_live_one_kept() {
    let dir = tempfile::tempdir().unwrap();
    drop(unix_socket::bind(&socket(dir.path(), 0)).unwrap());
    let first = Ruvi::open(dir.path(), "/a");
    let second = Ruvi::open(dir.path(), "/b");
    assert!(socket(dir.path(), 1).exists());
    first.hears(&["/b"]);
    drop(first);
    assert!(!socket(dir.path(), 0).exists());
    second.hears(&[]);
    let third = Ruvi::open(dir.path(), "/c");
    second.hears(&["/c"]);
    third.hears(&["/b"]);
}

#[test]
fn there_is_a_most_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let held: Vec<_> = (0..MOST_RUVIS)
        .map(|slot| {
            let file = File::create(dir.path().join(format!("{slot}.lock"))).unwrap();
            FileLock::take(file).unwrap()
        })
        .collect();
    let ruvi = OtherRuvis::default();
    let err = ruvi.start(dir.path()).unwrap_err();
    assert!(err.to_string().contains("32 Ruvis"), "{err}");
    drop(held);
    ruvi.start(dir.path()).unwrap();
    ruvi.close();
}

/// One that reads nothing, as when it is stopped, holds up nobody, and is
/// told again once it goes on.
#[test]
fn a_stopped_ruvi_holds_up_nobody() {
    let dir = tempfile::tempdir().unwrap();
    let stopped = unix_socket::bind(&socket(dir.path(), 7)).unwrap();
    let first = Ruvi::open(dir.path(), "/a");
    // It hears nothing before it says something: it may be stopped already.
    let (mut held, _) = stopped.accept().unwrap();
    held.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    assert!(held.read(&mut [0]).is_err());
    held.set_read_timeout(None).unwrap();
    let mut hello = said("/d", "c-1");
    hello.slot = 7;
    held.write_all(&hello.line().unwrap()).unwrap();
    let second = Ruvi::open(dir.path(), "/b");
    let pending = Waits {
        kind: Kind::Plan,
        text: "x".repeat(256),
        place: "y".repeat(256),
        agent: None,
        goal: None,
    };
    let start = Instant::now();
    for turn in 0..60 {
        let mut long = said("/a", &format!("c-{turn}"));
        long.pending = vec![pending.clone(); 64];
        first.0.say(long);
        std::thread::sleep(Duration::from_millis(10));
    }
    while second.0.projects(None)[Path::new("/a")].agents[0].id != "c-59" {
        assert!(start.elapsed() < LONG);
        std::thread::sleep(Duration::from_millis(5));
    }
    // The first lets go of it, and tells it again once that is possible.
    let knows = |ruvi: &Ruvi| {
        let state = ruvi.0.lock();
        state.peers.values().any(|peer| peer.slot == Some(7))
    };
    while knows(&first) {
        assert!(start.elapsed() < LONG);
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = held.read_to_end(&mut Vec::new());
    loop {
        let (mut again, _) = stopped.accept().unwrap();
        // The second is a Ruvi that goes here for the first time.
        if again.write_all(&hello.line().unwrap()).is_err() {
            continue;
        }
        let mut line = String::new();
        BufReader::new(again).read_line(&mut line).unwrap();
        let said = Said::read(line.as_bytes()).unwrap();
        if said.project.as_deref() == Some(Path::new("/a")) {
            assert_eq!(said.agents[0].id, "c-59");
            return;
        }
    }
}

/// What isn't a message is no news, and too much of it ends the talk.
#[test]
fn nonsense_says_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let ruvi = Ruvi::open(dir.path(), "/a");
    let mut odd = unix_socket::connect(&socket(dir.path(), 0)).unwrap();
    odd.write_all(&said("/b", "c-1").line().unwrap()).unwrap();
    ruvi.hears(&["/b"]);
    odd.write_all(b"{\"method\":\"agent/list\"}\n").unwrap();
    ruvi.hears(&[]);
    odd.write_all(&said("/b", "c-1").line().unwrap()).unwrap();
    ruvi.hears(&["/b"]);
    let flood = vec![b' '; MAX_MESSAGE + 2];
    let _ = odd.write_all(&flood);
    ruvi.hears(&[]);
    // It gets what every Ruvi gets, and then the end.
    let mut got = Vec::new();
    let _ = odd.read_to_end(&mut got);
    assert!(Said::read(&got).is_some());
}

/// As when a cleaner deleted a lock file, or put something else there.
#[test]
fn an_odd_place_is_passed_over() {
    let dir = tempfile::tempdir().unwrap();
    let first = Ruvi::open(dir.path(), "/a");
    std::fs::remove_file(dir.path().join("0.lock")).unwrap();
    std::fs::write(dir.path().join("1.sock"), "").unwrap();
    let second = Ruvi::open(dir.path(), "/b");
    assert!(socket(dir.path(), 2).exists());
    first.hears(&["/b"]);
    second.hears(&["/a"]);
}
