//! A run that nobody waits for any more is stopped.

use super::*;

impl Fixture {
    /// The next stop, before any other run starts.
    async fn stopped(&mut self) -> Value {
        self.stopping().await.0
    }

    /// Like [`Self::stopped`], but the daemon answers the stop only once the
    /// sender is dropped.
    async fn stopping(&mut self) -> (Value, std::sync::mpsc::Sender<()>) {
        loop {
            match self.calls.recv().await.unwrap() {
                Call::Stop(params, answer) => return (params, answer),
                Call::Saved => {}
                Call::Proofs(_) | Call::Words(_) => panic!("nothing was stopped"),
            }
        }
    }

    /// Waits until `review` is to be joined again. That comes once the daemon
    /// saved how far the user is, so it could also come in the middle of the
    /// next run, which would then start over.
    async fn outdated(&self, review: u64) {
        while self.reviews.tests.current(review).unwrap().1 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

/// What the daemon answers of a run that was stopped.
fn cut_short() -> Value {
    untested()
}

#[tokio::test]
async fn a_review_that_ends_stops_its_tests() {
    let mut fx = Fixture::new();
    fx.open("a", 1).await;
    let going = fx.asked(1).await;
    assert_ne!(going.run, "");
    fx.end(1, 0);
    assert_eq!(fx.stopped().await, json!({ "run": going.run }));
    going.answer.send(cut_short()).unwrap();
    fx.quiet().await;
}

/// The agent's next review waits for the place of the one that ended.
#[tokio::test]
async fn the_next_review_starts_when_the_one_before_is_stopped() {
    let mut fx = Fixture::new();
    fx.open("a", 1).await;
    let going = fx.asked(1).await;
    fx.open("a", 2).await;
    fx.end(1, 0);
    fx.stopped().await;
    fx.outdated(2).await;
    going.answer.send(cut_short()).unwrap();
    let next = fx.asked(2).await;
    assert_ne!(next.run, going.run);
    next.answer.send(green()).unwrap();
    assert_eq!(
        fx.updated(2).await["upsertNodes"].as_array().unwrap().len(),
        3
    );
}

#[tokio::test]
async fn a_closed_map_stops_its_tests() {
    let mut fx = Fixture::new();
    fx.open("a", 1).await;
    let going = fx.asked(1).await;
    fx.reviews.tests.closed(&json!({ "flow": 1 }));
    assert_eq!(fx.stopped().await, json!({ "run": going.run }));
    going.answer.send(cut_short()).unwrap();
    fx.quiet().await;
}

/// The map opens again before the stopped run answers: what that run says is
/// not shown on it, and it gets tests of its own.
#[tokio::test]
async fn a_map_that_opens_again_is_tested_again() {
    let mut fx = Fixture::new();
    fx.open("a", 1).await;
    let going = fx.asked(1).await;
    fx.reviews.tests.closed(&json!({ "flow": 1 }));
    fx.stopped().await;
    let nodes = (Vec::new(), Vec::new());
    fx.reviews.tests.mapped(&fx.host, 1, &json!(1), nodes);
    going.answer.send(cut_short()).unwrap();
    fx.asked(1).await.answer.send(green()).unwrap();
    let shown = fx.updated(1).await;
    assert_eq!(shown["upsertNodes"].as_array().unwrap().len(), 3);
    fx.quiet().await;
}

/// Only the daemon can tell whether the files that changed matter to the run,
/// so it gets the review with the stop.
#[tokio::test]
async fn changed_files_stop_what_tests_the_old_ones() {
    let mut fx = Fixture::new();
    fx.open("b", 1).await;
    let going = fx.asked(1).await;
    fx.open("a", 2).await;
    fx.asked(2).await.answer.send(green()).unwrap();
    fx.updated(2).await;
    fx.end(2, 1);
    let stop = fx.stopped().await;
    assert_eq!(stop["run"], going.run);
    assert_eq!(stop["unless"]["head"], "head-1");
    assert_eq!(stop["unless"]["open"], json!([]));
    going.answer.send(cut_short()).unwrap();
    fx.asked(1).await.answer.send(green()).unwrap();
    fx.updated(1).await;
    fx.quiet().await;
}

/// The daemon may answer the stop after the next run ended, which tested the
/// files as they are.
#[tokio::test]
async fn a_late_answer_to_a_stop_tests_nothing_twice() {
    let mut fx = Fixture::new();
    fx.open("b", 1).await;
    let going = fx.asked(1).await;
    fx.open_ready(&[("a", 2)]).await;
    fx.end(2, 1);
    let (_, answer) = fx.stopping().await;
    going.answer.send(cut_short()).unwrap();
    fx.prove_green(1).await;
    fx.quiet().await;
    drop(answer);
    fx.quiet().await;
}
