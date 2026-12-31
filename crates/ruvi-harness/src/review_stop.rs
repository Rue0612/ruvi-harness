//! Stops the tests of a review that nobody waits for any more
//! (`docs/test-proofs-design.md` §7).

use ruvi_harnessd::client::ClientError;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::chat::Target;
use crate::chat_history::writer;
use crate::daemon::DaemonClient;
use crate::review_proofs::{OpenedReview, asks};

/// Daemon method that stops a `review/proofs` or a `review/mutants`.
const PROOFS_STOP: &str = "review/proofs_stop";

/// The name of a new run, which no other run has.
pub(crate) fn new_run() -> String {
    writer()
}

/// Stops `run`: its review ended, or its map is closed.
pub(crate) fn stop(target: &Target, run: &str) {
    // The daemon keeps the stop when the run is not there yet. If the daemon
    // is gone, so is the run.
    let _stopping = send(target, json!({ "run": run }));
}

/// Stops `run` of `opened` unless it tests the files as they are now.
pub(crate) async fn stop_if_outdated(host: &Host, opened: &OpenedReview, run: &str) {
    let stopped = match asks(host, opened).await {
        Ok(review) => send(&opened.work.target, json!({ "run": run, "unless": review }))
            .await
            .map_err(|err| err.to_string())
            .and_then(|answer| answer.map_err(|err| err.to_string())),
        Err(why) => Err(why),
    };
    if let Err(why) = stopped {
        // It ends by itself, and what it shows is not used.
        let review = opened.review;
        eprintln!("ruvi-harness: the tests of review {review} go on: {why}");
    }
}

fn send(target: &Target, params: Value) -> JoinHandle<Result<Value, ClientError>> {
    let socket = target.socket.clone();
    tokio::task::spawn_blocking(move || DaemonClient::new(socket).call(PROOFS_STOP, &params))
}
