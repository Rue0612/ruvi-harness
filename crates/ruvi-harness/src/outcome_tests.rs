//! How a review's end reaches its chat and its agent.

use std::path::PathBuf;

use ruvi_harnessd::chats::messages::Block;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::json;
use tokio::sync::mpsc;

use super::*;
use crate::news::News;

const REVIEW: u64 = 5;

fn target() -> Target {
    Target {
        id: "a-1".to_owned(),
        project_root: PathBuf::from("/project"),
        socket: PathBuf::from("/nowhere.sock").into(),
    }
}

/// A fake Ruvi that answers every call and keeps the chat's blocks.
#[derive(Default)]
struct Shown {
    blocks: BTreeMap<u64, String>,
    waiting: Vec<u64>,
}

struct Tab {
    host: Host,
    rx: mpsc::UnboundedReceiver<Value>,
    shown: Shown,
}

impl Tab {
    fn open() -> (Self, Feed) {
        let (tx, rx) = mpsc::unbounded_channel();
        let host = Host::new(tx);
        let feed = Feed::new(host.clone(), 1, News::default());
        let shown = Shown::default();
        (Self { host, rx, shown }, feed)
    }

    /// Takes the next `calls` calls.
    async fn take(&mut self, calls: usize) -> &Shown {
        for _ in 0..calls {
            let call = self.rx.recv().await.unwrap();
            self.host
                .complete(&json!({ "jsonrpc": "2.0", "id": call["id"], "result": null }));
            let (params, shown) = (&call["params"], &mut self.shown);
            let text = |value: &Value| value["text"].as_str().unwrap().to_owned();
            match call["method"].as_str().unwrap() {
                "chat/append" => {
                    let block = &params["blocks"][0];
                    shown
                        .blocks
                        .insert(block["id"].as_u64().unwrap(), text(block));
                }
                "chat/update" => {
                    let block = params["block"].as_u64().unwrap();
                    shown.blocks.insert(block, text(params));
                }
                "chat/pending" => {
                    shown.waiting = serde_json::from_value(params["blocks"].clone()).unwrap();
                }
                other => panic!("{other}"),
            }
        }
        assert!(self.rx.is_empty(), "more calls than expected");
        &self.shown
    }
}

fn rejected(review: u64, reason: &str) -> Value {
    json!({
        "review": review,
        "decision": "partial",
        "applied": [{
            "path": "/project/src/lib.rs",
            "acceptedHunks": 1,
            "rejectedHunks": 1,
            "rejectionReasons": [{ "baseLine": 3, "baseLines": 1, "reason": reason }],
        }],
    })
}

/// A review waits in its chat until it ends. Its reasons then wait there
/// and go with every message until a turn that carried them succeeds.
#[tokio::test]
async fn reasons_wait_until_a_turn_that_carried_them_succeeds() {
    let (outcomes, (mut tab, feed)) = (Outcomes::default(), Tab::open());
    outcomes.opened(REVIEW, &target(), &feed, "Review 5 · 1 file".to_owned());
    assert_eq!(tab.take(2).await.waiting, [1]);
    let needs = || outcomes.needs().into_iter().map(|(_, what)| what);
    assert_eq!(needs().collect::<Vec<_>>(), ["review 5"]);
    outcomes.resolved(rejected(REVIEW, "keep the old doc"));
    let shown = tab.take(3).await;
    assert_eq!(shown.waiting, [2]);
    assert_eq!(needs().collect::<Vec<_>>(), [SEND_REASONS]);
    assert_eq!(
        shown.blocks[&2],
        format!(
            "Review 5 ended: partial\nsrc/lib.rs: 1 accepted, 1 rejected\n  \
             line 3: keep the old doc\n{REASONS_WAIT}"
        )
    );

    let feedback = outcomes.feedback(&target()).unwrap();
    assert_eq!(
        feedback.text,
        format!("{FEEDBACK_HEADER}\n- src/lib.rs, line 3: keep the old doc\n\n")
    );
    // The turn failed: the next message carries them again.
    assert_eq!(outcomes.feedback(&target()).as_ref(), Some(&feedback));

    outcomes.delivered(&feedback);
    let shown = tab.take(2).await;
    assert_eq!(shown.waiting, [] as [u64; 0]);
    assert!(shown.blocks[&2].ends_with("Your reasons were sent"));
    assert_eq!(outcomes.feedback(&target()), None);
    assert_eq!(needs().count(), 0);
}

/// What the explanation cost stays below the review when its files change.
#[tokio::test]
async fn the_cost_of_the_explanation_stays_in_the_chat() {
    let (outcomes, (mut tab, feed)) = (Outcomes::default(), Tab::open());
    outcomes.opened(REVIEW, &target(), &feed, "Review 5 · 1 file".to_owned());
    outcomes.explained(REVIEW, Some("Explained by the agent · 7 tok".to_owned()));
    outcomes.updated(REVIEW, "Review 5 · 2 files".to_owned());
    assert_eq!(
        tab.take(4).await.blocks[&1],
        "Review 5 · 2 files\nExplained by the agent · 7 tok"
    );
}

/// Reasons given while a turn runs were not in its message, so they stay.
#[tokio::test]
async fn reasons_given_during_a_turn_stay() {
    let (outcomes, (_tab, feed)) = (Outcomes::default(), Tab::open());
    for review in [REVIEW, REVIEW + 1] {
        outcomes.opened(review, &target(), &feed, String::new());
    }
    outcomes.resolved(rejected(REVIEW, "first"));
    let sent = outcomes.feedback(&target()).unwrap();
    outcomes.resolved(rejected(REVIEW + 1, "second"));
    outcomes.delivered(&sent);
    let next = outcomes.feedback(&target()).unwrap().text;
    assert!(next.contains("second") && !next.contains("first"), "{next}");
}

/// A cancelled review says so and sends the agent nothing; a review no
/// chat waits for, or a malformed notification, is ignored.
#[tokio::test]
async fn cancelled_and_unknown_reviews_send_nothing_to_the_agent() {
    let (outcomes, (mut tab, feed)) = (Outcomes::default(), Tab::open());
    outcomes.opened(REVIEW, &target(), &feed, String::new());
    outcomes.resolved(json!({ "review": REVIEW + 1, "decision": "rejected" }));
    outcomes.resolved(json!({ "review": "five" }));
    assert_eq!(tab.take(2).await.waiting, [1]);
    outcomes.resolved(json!({ "review": REVIEW, "decision": "rejected", "applied": [] }));
    let shown = tab.take(2).await;
    assert_eq!(shown.waiting, [] as [u64; 0]);
    assert_eq!(shown.blocks[&2], "Review 5 closed, nothing applied");
    assert_eq!(outcomes.feedback(&target()), None);
}

/// A chat opened again on the same agent shows what still waits; another
/// agent's does not.
#[tokio::test]
async fn a_new_chat_shows_what_still_waits() {
    let (outcomes, (_old_tab, old)) = (Outcomes::default(), Tab::open());
    outcomes.opened(REVIEW, &target(), &old, "open".to_owned());
    outcomes.opened(REVIEW + 1, &target(), &old, "ended".to_owned());
    outcomes.resolved(rejected(REVIEW + 1, "why"));

    let (mut other_tab, other) = Tab::open();
    let stranger = Target {
        id: "b-1".to_owned(),
        ..target()
    };
    outcomes.reopened(&stranger, &other);
    assert_eq!(other_tab.take(0).await.blocks.len(), 0);

    let (mut tab, feed) = Tab::open();
    outcomes.reopened(&target(), &feed);
    let shown = tab.take(4).await;
    assert_eq!(shown.waiting, [1, 2]);
    assert_eq!(shown.blocks[&1], "open");
    assert_eq!(feed.opens(1), Some(Opens::Review(REVIEW)));
    outcomes.resolved(json!({ "review": REVIEW, "decision": "accepted" }));
    assert_eq!(tab.take(2).await.waiting, [2]);
}

/// A saved chat has the block already, so what waits is not shown twice.
/// Reasons that no Ruvi has any more were never sent.
#[tokio::test]
async fn what_waits_is_shown_once_in_a_saved_chat() {
    let saver = crate::chat_history::Saver::new(Tab::open().0.host);
    let block = |feed: &Feed, id: u64, text: &str| {
        let (writer, block) = feed.origin(id).unwrap();
        let (kind, text) = ("review".to_owned(), text.to_owned());
        Block {
            writer,
            block,
            kind,
            text,
            names: None,
            at: None,
        }
    };
    let (outcomes, (_old_tab, old)) = (Outcomes::default(), Tab::open());
    let old = old.saved(saver.clone(), target(), Vec::new());
    outcomes.opened(REVIEW, &target(), &old, "open".to_owned());
    let lost = format!("Review 4 ended: partial\n{REASONS_WAIT}");
    let history = vec![block(&old, 99, &lost), block(&old, 1, "open")];

    let (mut tab, feed) = Tab::open();
    let feed = feed.saved(saver, target(), history);
    outcomes.reopened(&target(), &feed);
    let calls = [tab.rx.recv().await.unwrap()];
    assert_eq!(calls[0]["params"]["blocks"].as_array().unwrap().len(), 2);
    tab.host
        .complete(&json!({ "id": calls[0]["id"], "result": null }));
    let shown = tab.take(2).await;
    assert_eq!(shown.waiting, [2]);
    assert_eq!(
        shown.blocks[&1],
        format!("Review 4 ended: partial\n{REASONS_LOST}")
    );
    assert_eq!(feed.opens(2), Some(Opens::Review(REVIEW)));
}

/// A file that went to the trash says so, in place of a count.
#[test]
fn a_deleted_file_is_named_as_deleted() {
    let resolved = json!({
        "review": REVIEW,
        "decision": "accepted",
        "applied": [{
            "path": "/project/src/old.rs",
            "deleted": true,
            "acceptedHunks": 1,
            "rejectedHunks": 0,
        }],
    });
    let resolved: Resolved = serde_json::from_value(resolved).unwrap();
    assert_eq!(
        summary(&resolved, Path::new("/project")),
        format!("Review 5 ended: accepted\nsrc/old.rs: {DELETED}")
    );
}

/// The chat says where the code is when it is not in the user's files.
#[tokio::test]
async fn a_review_that_went_to_a_pull_request_says_where_the_code_is() {
    let (outcomes, (mut tab, feed)) = (Outcomes::default(), Tab::open());
    outcomes.opened(REVIEW, &target(), &feed, "Review 5 · 2 files".to_owned());
    tab.take(2).await;
    outcomes.resolved(json!({
        "review": REVIEW,
        "decision": "accepted",
        "applied": [
            { "path": "/project/a.rs", "acceptedHunks": 1, "rejectedHunks": 0, "text": "a\n" },
            { "path": "/project/b.rs", "acceptedHunks": 1, "rejectedHunks": 0, "deleted": true },
        ],
        "pullRequest": { "repository": "o/n", "base": "main", "branch": "ruvi/louder",
            "commit": "c-1", "ticket": "t-1" },
    }));
    assert_eq!(
        tab.take(2).await.blocks[&2],
        "Review 5 ended: accepted\na.rs: 1 accepted, 0 rejected\nb.rs: deleted\n\
         The accepted code is in the branch ruvi/louder of o/n, for a pull request. \
         Your files did not change."
    );
}

fn sent(review: u64) -> Value {
    json!({
        "review": review, "decision": "accepted",
        "applied": [{ "path": "/project/a.rs", "acceptedHunks": 1, "rejectedHunks": 0 }],
        "pullRequest": { "repository": "o/n", "branch": "ruvi/louder" },
    })
}

fn opened_there(review: u64, branch: &str) -> Value {
    json!({ "review": review, "repository": "o/n", "branch": branch, "number": 7,
        "url": "https://github.com/o/n/pull/7" })
}

/// Ruvi's plugin opens it after the review ended (Ruvi's decision 0161).
#[tokio::test]
async fn the_number_of_the_pull_request_comes_after_its_review() {
    let (outcomes, (mut tab, feed)) = (Outcomes::default(), Tab::open());
    outcomes.opened(REVIEW, &target(), &feed, "Review 5 · 1 file".to_owned());
    outcomes.resolved(sent(REVIEW));
    tab.take(4).await;
    outcomes.pull_opened(&opened_there(REVIEW + 1, "ruvi/louder"));
    outcomes.pull_opened(&opened_there(REVIEW, "ruvi/other"));
    outcomes.pull_opened(&opened_there(REVIEW, "ruvi/louder"));
    assert_eq!(
        tab.take(1).await.blocks[&3],
        "Pull request #7: https://github.com/o/n/pull/7"
    );
    outcomes.pull_opened(&opened_there(REVIEW, "ruvi/louder"));
    tab.take(0).await;
}

/// The chat may close and open again while GitHub is asked.
#[tokio::test]
async fn the_number_goes_to_the_chat_as_it_is_open_now() {
    let (outcomes, (mut tab, feed)) = (Outcomes::default(), Tab::open());
    outcomes.opened(REVIEW, &target(), &feed, "Review 5 · 1 file".to_owned());
    outcomes.resolved(sent(REVIEW));
    tab.take(4).await;
    let (mut again, feed) = Tab::open();
    outcomes.reopened(&target(), &feed);
    outcomes.pull_opened(&opened_there(REVIEW, "ruvi/louder"));
    assert!(again.take(1).await.blocks[&1].starts_with("Pull request #7"));
    tab.take(0).await;
}

/// Nobody read it, so nothing says that it was accepted.
#[test]
fn a_review_that_went_out_unread_says_so() {
    let ended = json!({
        "review": REVIEW, "decision": "accepted",
        "applied": [{ "path": "/project/a.rs", "acceptedHunks": 1, "rejectedHunks": 0 }],
        "pullRequest": { "repository": "o/n", "branch": "ruvi/louder", "unread": true },
    });
    let said = summary(
        &serde_json::from_value(ended).unwrap(),
        &target().project_root,
    );
    assert_eq!(
        said,
        "Review 5 ended: sent unread\na.rs\n\
         The code is in the branch ruvi/louder of o/n, for a pull request. \
         Your files did not change. \
         You did not read it here: read it on GitHub before you merge it."
    );
}

/// A review that had nothing left to apply counts nothing, whatever its
/// decision.
#[test]
fn a_review_that_applied_nothing_says_so() {
    let applied = |accepted: usize| {
        let file =
            json!({ "path": "/project/a.rs", "acceptedHunks": accepted, "rejectedHunks": 0 });
        let ended = json!({ "review": REVIEW, "decision": "accepted", "applied": [file] });
        summary(
            &serde_json::from_value(ended).unwrap(),
            &target().project_root,
        )
    };
    assert_eq!(applied(0), "Review 5 closed, nothing applied");
    assert!(applied(1).starts_with("Review 5 ended: accepted\n"));
}
