use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use super::*;

const GRACE: Duration = Duration::from_millis(150);
/// Long enough for a wrong end to show.
const WATCH: Duration = Duration::from_millis(600);
const LONGEST: Duration = Duration::from_secs(20);

#[derive(Clone, Default)]
struct FakeTeams {
    goes_on: Arc<AtomicBool>,
    only_here: Arc<AtomicUsize>,
}

impl Teams for FakeTeams {
    fn can_go_on(&self) -> bool {
        self.goes_on.load(Ordering::Acquire)
    }

    fn only_here(&self) -> usize {
        self.only_here.load(Ordering::Acquire)
    }
}

struct Daemon {
    life: Lifetime,
    teams: FakeTeams,
    ended: Receiver<Leaving>,
}

impl Daemon {
    fn new(ends_unused: bool) -> Self {
        let (life, teams) = (Lifetime::new(Arc::default()), FakeTeams::default());
        let (tell, ended) = channel();
        let (waits, its) = (life.clone(), teams.clone());
        thread::spawn(move || tell.send(waits.wait_for_end(&its, ends_unused, GRACE)));
        Self { life, teams, ended }
    }

    fn stays(&self) {
        assert!(self.ended.recv_timeout(WATCH).is_err(), "it left");
    }

    fn leaves(&self, why: Leaving) {
        assert_eq!(self.ended.recv_timeout(LONGEST), Ok(why));
    }
}

#[test]
fn a_retire_waits_for_what_runs_and_takes_no_new_turn() {
    for kind in [
        Kind::Turn,
        Kind::SignIn,
        Kind::Proof,
        Kind::Quick,
        Kind::Login,
    ] {
        let daemon = Daemon::new(false);
        let _ruvi = daemon.life.attach().unwrap();
        let runs = daemon.life.enter(kind).unwrap();
        assert_eq!(daemon.life.waiting_for(&daemon.teams), None);
        assert!(daemon.life.retire(false));
        assert_eq!(daemon.life.waiting_for(&daemon.teams), Some(1));
        assert!(daemon.life.enter(Kind::Turn).is_none());
        assert!(!daemon.life.takes_turns());
        // Saving a chat and answering a question still work.
        drop(daemon.life.enter(Kind::Quick).unwrap());
        daemon.stays();
        drop(runs);
        daemon.leaves(Leaving::Retired);
        for kind in [Kind::Turn, Kind::Quick, Kind::Watch] {
            assert!(daemon.life.enter(kind).is_none(), "{kind:?}");
        }
        assert!(daemon.life.attach().is_none());
    }
}

/// Who only looks at the daemon must not keep it.
#[test]
fn a_retire_does_not_wait_for_who_watches() {
    let daemon = Daemon::new(false);
    let _ruvi = daemon.life.attach().unwrap();
    let _watches = daemon.life.enter(Kind::Watch).unwrap();
    assert!(daemon.life.retire(false));
    daemon.leaves(Leaving::Retired);
}

/// An agent that hangs keeps a retire waiting for as long as the user wants.
#[test]
fn a_restart_now_waits_for_nothing() {
    let daemon = Daemon::new(false);
    let _ruvi = daemon.life.attach().unwrap();
    let _hangs = daemon.life.enter(Kind::Turn).unwrap();
    assert!(daemon.life.retire(false));
    daemon.stays();
    assert!(daemon.life.retire(true));
    daemon.leaves(Leaving::Retired);
}

/// Nobody would start the next daemon, so agents go on in this one.
#[test]
fn a_retire_is_dropped_when_the_last_ruvi_closes() {
    let daemon = Daemon::new(false);
    assert!(!daemon.life.retire(false), "no Ruvi is open");
    let [first, last] = [(); 2].map(|()| daemon.life.attach().unwrap());
    let turn = daemon.life.enter(Kind::Turn).unwrap();
    assert!(daemon.life.retire(false));
    drop(first);
    assert!(!daemon.life.takes_turns());

    let (tell, may) = channel();
    let life = daemon.life.clone();
    thread::spawn(move || tell.send(life.wait_for_turn().is_some()));
    assert!(may.recv_timeout(WATCH).is_err(), "it waits");
    drop(last);
    assert_eq!(may.recv_timeout(LONGEST), Ok(true));
    assert!(daemon.life.takes_turns());
    drop(turn);
    daemon.stays();
}

#[test]
fn who_waits_for_a_turn_hears_that_the_daemon_left() {
    let daemon = Daemon::new(false);
    let _ruvi = daemon.life.attach().unwrap();
    let _turn = daemon.life.enter(Kind::Turn).unwrap();
    assert!(daemon.life.retire(false));
    let (tell, may) = channel();
    let life = daemon.life.clone();
    thread::spawn(move || tell.send(life.wait_for_turn().is_some()));
    daemon.life.stop();
    assert_eq!(may.recv_timeout(LONGEST), Ok(false));
    daemon.leaves(Leaving::Stopped);
}

/// With nothing kept on disk, a new daemon could not go on.
#[test]
fn a_retire_waits_for_what_is_only_in_memory() {
    let daemon = Daemon::new(false);
    let _ruvi = daemon.life.attach().unwrap();
    daemon.teams.only_here.store(2, Ordering::Release);
    assert!(daemon.life.retire(false));
    assert_eq!(daemon.life.waiting_for(&daemon.teams), Some(2));
    daemon.stays();
    daemon.teams.only_here.store(0, Ordering::Release);
    daemon.leaves(Leaving::Retired);
}

#[test]
fn an_unused_daemon_leaves_after_the_last_ruvi_and_the_last_work() {
    let daemon = Daemon::new(true);
    let ruvi = daemon.life.attach().unwrap();
    daemon.stays();
    let turn = daemon.life.enter(Kind::Turn).unwrap();
    drop(ruvi);
    daemon.stays();
    daemon.teams.goes_on.store(true, Ordering::Release);
    drop(turn);
    daemon.stays();
    daemon.teams.goes_on.store(false, Ordering::Release);
    daemon.leaves(Leaving::Unused);
}

#[test]
fn a_sign_in_that_was_left_open_keeps_no_daemon() {
    let daemon = Daemon::new(true);
    let _sign_in = daemon.life.enter(Kind::SignIn).unwrap();
    let _watches = daemon.life.enter(Kind::Watch).unwrap();
    daemon.leaves(Leaving::Unused);
}

#[test]
fn without_the_flag_an_unused_daemon_stays() {
    Daemon::new(false).stays();
}

/// The moment nobody may miss: a Ruvi that attached always has a daemon that
/// stays, and one that could not knows that it has to start another.
#[test]
fn no_ruvi_attaches_to_a_daemon_that_leaves() {
    for _ in 0..50 {
        let (life, teams) = (Lifetime::new(Arc::default()), FakeTeams::default());
        let grace = Duration::from_millis(2);
        let (tell, ended) = channel();
        let waits = life.clone();
        thread::spawn(move || tell.send(waits.wait_for_end(&teams, true, grace)));
        thread::sleep(grace);
        if let Some(ruvi) = life.attach() {
            assert!(ended.recv_timeout(grace * 10).is_err());
            drop(ruvi);
        }
        assert_eq!(ended.recv_timeout(LONGEST), Ok(Leaving::Unused));
    }
}

#[test]
fn a_drain_waits_for_its_kinds_only() {
    let life = Lifetime::new(Arc::default());
    let _turn = life.enter(Kind::Turn).unwrap();
    let start = Instant::now();
    life.drain(&[Kind::Quick], LONGEST);
    assert!(start.elapsed() < LONGEST / 2);
    let start = Instant::now();
    life.drain(&[Kind::Turn], GRACE);
    assert!(start.elapsed() >= GRACE);
}

/// A client that asks again and again what the agents do, and never attached.
#[test]
fn who_looks_all_the_time_keeps_no_daemon() {
    let daemon = Daemon::new(true);
    let start = Instant::now();
    while daemon.ended.try_recv().is_err() {
        drop(daemon.life.enter(Kind::Watch));
        assert!(start.elapsed() < LONGEST, "it stays");
        thread::sleep(GRACE / 10);
    }
}

/// Each open agent renews its login again and again.
#[test]
fn renewed_logins_keep_no_daemon() {
    let daemon = Daemon::new(true);
    let start = Instant::now();
    while daemon.ended.try_recv().is_err() {
        assert!(start.elapsed() < LONGEST, "it stays");
        drop(daemon.life.enter(Kind::Login));
        thread::sleep(GRACE / 10);
    }
}

#[test]
fn a_turn_is_heard_when_it_starts_and_when_it_ends() {
    let life = Lifetime::new(Arc::default());
    let (tell, heard) = channel();
    let waits = life.clone();
    thread::spawn(move || {
        for working in [true, false] {
            waits.wait_until_working(working);
            tell.send(working).unwrap();
        }
    });
    assert!(heard.recv_timeout(WATCH).is_err(), "nothing runs yet");
    let _quick = life.enter(Kind::Quick).unwrap();
    let turn = life.enter(Kind::Turn).unwrap();
    assert_eq!(heard.recv_timeout(LONGEST), Ok(true));
    drop(turn);
    assert_eq!(heard.recv_timeout(LONGEST), Ok(false));
}
