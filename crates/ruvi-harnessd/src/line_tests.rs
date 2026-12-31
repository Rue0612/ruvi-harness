//! Tests for the line for places: its order, inside one service and between
//! two, and who leaves it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, Scope};

use super::*;
use crate::places::PLACES_DIR;
use crate::shared::SharedDir;

const KIND: LeaseKind = LeaseKind::Command;
const SOON: Duration = Duration::from_secs(20);

/// The line of one service.
struct Service {
    line: Line,
    places: Places,
}

impl Service {
    fn new(shared: &Path) -> Self {
        Self {
            line: Line::default(),
            places: Places::new(&SharedDir::new(shared)),
        }
    }

    fn waiting(&self) -> usize {
        self.line.lock().turns.len()
    }

    /// `task` waits on a thread of `scope`. It says so once it has its place,
    /// and gives that back at once.
    fn joins<'s>(
        &'s self,
        scope: &'s Scope<'s, '_>,
        (task, review): (&'static str, bool),
        got: &Sender<&'static str>,
    ) {
        let (before, got) = (self.waiting(), got.clone());
        scope.spawn(move || {
            let place = self
                .line
                .wait(&self.places, &one_place(task, review), &Stays);
            got.send(task).unwrap();
            drop(place.unwrap());
            self.line.look_again();
        });
        until(|| self.waiting() > before);
        // The next one comes at a later time.
        thread::sleep(Duration::from_millis(5));
    }
}

fn one_place(task: &str, review: bool) -> Wanted<'_> {
    Wanted {
        kind: KIND,
        max: 1,
        task,
        review,
    }
}

struct Stays;

impl Waiter for Stays {
    fn left(&self) -> bool {
        false
    }
    fn waits(&self) -> Option<Waits<'_>> {
        None
    }
}

struct Stoppable<'a>(&'a AtomicBool);

impl Waiter for Stoppable<'_> {
    fn left(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    fn waits(&self) -> Option<Waits<'_>> {
        None
    }
}

fn until(done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < SOON, "it never came");
        thread::sleep(Duration::from_millis(2));
    }
}

fn tickets(shared: &Path) -> usize {
    let names = std::fs::read_dir(shared.join(PLACES_DIR)).unwrap();
    let names = names.map(|entry| entry.unwrap().file_name());
    names
        .filter(|name| name.to_string_lossy().starts_with("waits-"))
        .count()
}

fn order(got: &Receiver<&'static str>, many: usize) -> Vec<&'static str> {
    (0..many).map(|_| got.recv_timeout(SOON).unwrap()).collect()
}

/// The first one goes first, and a review before all agents.
#[test]
fn the_first_goes_first_and_a_review_before() {
    let tmp = tempfile::tempdir().unwrap();
    let service = Service::new(tmp.path());
    let held = service.places.take(KIND, 1).unwrap();
    let (got, gets) = mpsc::channel();
    thread::scope(|scope| {
        service.joins(scope, ("one", false), &got);
        service.joins(scope, ("two", false), &got);
        service.joins(scope, ("three", false), &got);
        service.joins(scope, ("review", true), &got);
        drop(held);
        assert_eq!(order(&gets, 4), ["review", "one", "two", "three"]);
    });
    assert_eq!((service.waiting(), tickets(tmp.path())), (0, 0));
}

/// The services of two projects share one line.
#[test]
fn the_line_is_one_for_all_projects() {
    let tmp = tempfile::tempdir().unwrap();
    let (one, two) = (Service::new(tmp.path()), Service::new(tmp.path()));
    let held = one.places.take(KIND, 1).unwrap();
    let (got, gets) = mpsc::channel();
    thread::scope(|scope| {
        one.joins(scope, ("one", false), &got);
        until(|| tickets(tmp.path()) == 1);
        two.joins(scope, ("two", false), &got);
        until(|| tickets(tmp.path()) == 2);
        two.joins(scope, ("review", true), &got);
        until(|| tickets(tmp.path()) == 3);
        drop(held);
        assert_eq!(order(&gets, 3), ["review", "one", "two"]);
    });
    assert_eq!(tickets(tmp.path()), 0);
}

/// Whoever is stopped leaves at once, and the next one goes on.
#[test]
fn a_stopped_one_leaves_the_line() {
    let tmp = tempfile::tempdir().unwrap();
    let service = Service::new(tmp.path());
    let held = service.places.take(KIND, 1).unwrap();
    let stopped = AtomicBool::new(false);
    let (got, gets) = mpsc::channel();
    thread::scope(|scope| {
        let first = scope.spawn(|| {
            let who = Stoppable(&stopped);
            let wanted = one_place("first", false);
            service.line.wait(&service.places, &wanted, &who)
        });
        until(|| tickets(tmp.path()) == 1);
        service.joins(scope, ("second", false), &got);
        stopped.store(true, Ordering::Release);
        assert!(matches!(first.join().unwrap(), Err(Left::Stopped)));
        assert_eq!(service.waiting(), 1);
        drop(held);
        assert_eq!(order(&gets, 1), ["second"]);
    });
    assert_eq!(tickets(tmp.path()), 0);
}

/// A service that died leaves its ticket, which holds nobody back.
#[test]
fn a_ticket_that_nobody_holds_does_not_count() {
    let tmp = tempfile::tempdir().unwrap();
    let service = Service::new(tmp.path());
    drop(service.places.take(KIND, 1).unwrap());
    let ticket = tmp.path().join(PLACES_DIR).join("waits-command-1-0");
    std::fs::write(&ticket, "").unwrap();
    let wanted = one_place("task", false);
    let place = service.line.wait(&service.places, &wanted, &Stays);
    assert!(place.is_ok());
    assert!(!ticket.exists());
}

/// A task that was sent away and calls again has its turn of before.
#[test]
fn who_comes_back_keeps_its_turn() {
    let line = Line::default();
    let task = one_place("task", false);
    let first = line.enter(&task);
    let came = first.turn.0;
    line.sends_away(&first, &task);
    drop(first);
    thread::sleep(Duration::from_millis(5));
    let other = line.enter(&one_place("other", false));
    let back = line.enter(&task);
    assert_eq!(back.turn.0, came);
    assert!(line.may_look(&back, 1) && !line.may_look(&other, 1));
    drop(back);
    let again = line.enter(&task);
    assert!(again.turn.0 > came, "only once");
}

/// A build that waits holds back no small command.
#[test]
fn each_kind_has_its_own_line() {
    let tmp = tempfile::tempdir().unwrap();
    let service = Service::new(tmp.path());
    let held = service.places.take(KIND, 1).unwrap();
    let (got, gets) = mpsc::channel();
    thread::scope(|scope| {
        service.joins(scope, ("build", false), &got);
        let small = Wanted {
            kind: LeaseKind::Small,
            ..one_place("git", false)
        };
        assert!(service.line.wait(&service.places, &small, &Stays).is_ok());
        drop(held);
        assert_eq!(order(&gets, 1), ["build"]);
    });
}
