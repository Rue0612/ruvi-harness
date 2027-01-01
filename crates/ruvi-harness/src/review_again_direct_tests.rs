//! A pull request that nobody reads first: what has to end well before Ruvi
//! is told that it may ask the user.

use super::*;
use crate::chat_feed::Feed;
use crate::news::News;
use crate::review_proofs::problems_node;

const REVIEW: u64 = 1;
const SECRET: &str = "a.rs has what looks like a secret";

/// An open review of a pull request that waits for `direct`.
async fn asked_for(direct: Direct) -> Fixture {
    let mut fx = Fixture::new();
    fx.direct = direct;
    shown(&mut fx).await;
    fx
}

/// Opens the review, which its chat shows.
async fn shown(fx: &mut Fixture) {
    let target = Target {
        id: "a".to_owned(),
        project_root: fx.dir.path().to_path_buf(),
        socket: fx.dir.path().join(DEFAULT_SOCKET_NAME).into(),
    };
    let (tx, _) = unbounded_channel();
    let feed = Feed::new(Host::new(tx), 1, News::default());
    let text = "Review 1 · 1 file".to_owned();
    fx.reviews.outcomes.opened(REVIEW, &target, &feed, text);
    fx.open("a", REVIEW).await;
}

impl Fixture {
    /// The next check for secrets.
    async fn checks(&mut self) -> (Value, std::sync::mpsc::Sender<Value>) {
        match self.calls.recv().await.unwrap() {
            Call::Secrets(params, answer) => (params, answer),
            _ => panic!("no check for secrets"),
        }
    }

    /// What Ruvi was told of the pull request so far, in order.
    async fn told(&mut self) -> Vec<Value> {
        tokio::time::sleep(QUIET).await;
        let next = || self.pulls.try_recv().ok();
        let told = std::iter::from_fn(next);
        told.map(|told| told["pullRequest"].clone()).collect()
    }

    /// Ruvi never heard of the direct way, and the chat says `why`.
    async fn has_to_be_read(&mut self, why: &str) {
        let told = self.told().await;
        assert!(told.iter().all(|pull| pull["direct"].is_null()), "{told:?}");
        let said = self.reviews.outcomes.said(REVIEW);
        let line = format!("No pull request before you read this review: {why}");
        assert!(said.ends_with(&line), "{said}");
    }

    async fn ends_with(&mut self, tests: Value) {
        self.asked(REVIEW).await.answer.send(tests).unwrap();
        self.updated(REVIEW).await;
    }
}

/// All that leaves is checked, and it is the last thing that Ruvi is told.
#[tokio::test]
async fn ruvi_may_ask_once_the_tests_ended_and_no_secret_is_in_it() {
    let mut fx = asked_for(Direct::AfterTests).await;
    fx.reviews.tests.direct_waits(REVIEW, true);
    let said = fx.reviews.outcomes.said(REVIEW);
    assert!(said.ends_with("Ruvi asks you when the tests end"), "{said}");
    fx.ends_with(green()).await;
    let (params, answer) = fx.checks().await;
    let file = json!({ "path": "a.rs", "before": OLD, "after": NEW });
    assert_eq!(params["files"], json!([file]));
    assert_eq!(params["id"], "a");
    let text = params["text"].as_str().unwrap();
    assert!(text.contains("t · Red→Green"), "{text}");
    let told = fx.told().await;
    assert!(told.iter().all(|pull| pull["direct"].is_null()), "{told:?}");

    answer.send(json!({ "found": [] })).unwrap();
    let told = fx.told().await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["direct"], true);
    let body = told[0]["body"].as_array().unwrap();
    let lines: Vec<&str> = body.iter().filter_map(|p| p["text"].as_str()).collect();
    assert_eq!(lines.join("\n"), text, "what was checked is what was sent");
    let said = fx.reviews.outcomes.said(REVIEW);
    assert!(said.ends_with("no known secret is in it"), "{said}");
}

#[tokio::test]
async fn a_secret_means_that_the_user_reads_it() {
    let mut fx = asked_for(Direct::AfterTests).await;
    fx.ends_with(green()).await;
    let (_, answer) = fx.checks().await;
    answer.send(json!({ "found": ["a.rs"] })).unwrap();
    fx.has_to_be_read(SECRET).await;
}

/// An older daemon, or one that failed, checked nothing.
#[tokio::test]
async fn without_an_answer_the_user_reads_it() {
    let mut fx = asked_for(Direct::AfterTests).await;
    fx.ends_with(green()).await;
    let (_, answer) = fx.checks().await;
    answer.send(json!({})).unwrap();
    fx.has_to_be_read("the check for secrets gave no answer")
        .await;
}

#[tokio::test]
async fn a_test_that_failed_or_did_not_run_means_that_the_user_reads_it() {
    let mut failed = green();
    failed["nodes"][2]["kind"] = json!("risk");
    let mut stopped = green();
    let problem = problems_node(&["no space left".to_owned()]);
    stopped["nodes"].as_array_mut().unwrap().push(problem);
    for (tests, why) in [
        (failed, "a check did not pass"),
        (stopped, "some tests could not run"),
    ] {
        let mut fx = asked_for(Direct::AfterTests).await;
        fx.ends_with(tests).await;
        fx.has_to_be_read(why).await;
        fx.quiet().await;
    }
}

/// The pull request would lack it, and nobody would know.
#[tokio::test]
async fn work_that_is_not_all_in_the_review_is_read() {
    let mut fx = Fixture::new();
    fx.direct = Direct::AfterTests;
    std::fs::write(fx.dir.path().join("b.rs"), "mine\n").unwrap();
    fx.more = vec![json!({ "path": "b.rs", "baseSha256": text_sha256(OLD), "delete": true })];
    shown(&mut fx).await;
    fx.ends_with(green()).await;
    fx.has_to_be_read("a part of the work is not in it").await;
}

#[tokio::test]
async fn without_a_map_or_once_it_is_closed_the_user_reads_it() {
    let mut fx = asked_for(Direct::AfterTests).await;
    fx.reviews.tests.has_no_map(REVIEW, "no room");
    fx.has_to_be_read("nothing was tested").await;
    let asked = fx.asked(REVIEW).await;
    fx.reviews.tests.closed(&json!({ "flow": REVIEW }));
    asked.answer.send(green()).unwrap();
    fx.has_to_be_read("its map was closed before the tests ended")
        .await;
}

/// The user's files changed while the daemon looked at the old ones. The new
/// ones are tested and checked too before Ruvi may ask.
#[tokio::test]
async fn what_changed_during_the_check_is_checked_again() {
    let mut fx = asked_for(Direct::AfterTests).await;
    fx.ends_with(green()).await;
    let (_, old) = fx.checks().await;
    std::fs::write(fx.dir.path().join("a.rs"), MOVED).unwrap();
    fx.reviews.tests.again(&fx.host, &[REVIEW]);
    old.send(json!({ "found": [] })).unwrap();
    let update = fx.joined(REVIEW).await;
    assert!(update["params"]["pullRequest"]["direct"].is_null());
    let told = fx.told().await;
    assert!(told.iter().all(|pull| pull["direct"].is_null()), "{told:?}");
    fx.reply_ok(&update);
    // Its map, then its tests.
    fx.updated(REVIEW).await;
    fx.updated(REVIEW).await;
    fx.ends_with(green()).await;
    let (params, answer) = fx.checks().await;
    assert_eq!(params["files"][0]["after"], JOINED);
    answer.send(json!({ "found": [] })).unwrap();
    let told = fx.told().await;
    assert_eq!(told.last().unwrap()["direct"], true, "{told:?}");
}

/// The title is part of what leaves, so it has to be there first.
#[tokio::test]
async fn the_agents_title_and_text_come_first() {
    let mut fx = asked_for(Direct::AfterWords).await;
    fx.reviews.tests.explain(&fx.host, REVIEW, false);
    // Both are asked at once, so either can come first.
    let calls = (fx.calls.recv().await, fx.calls.recv().await);
    let ((Some(Call::Proofs(first)), Some(Call::Words(words)))
    | (Some(Call::Words(words)), Some(Call::Proofs(first)))) = calls
    else {
        panic!("not tested, or the agent was not asked");
    };
    first.answer.send(green()).unwrap();
    fx.updated(REVIEW).await;
    fx.quiet().await;
    let text = json!({ "pull-request-title": "Louder", "pull-request-text": "Why." });
    let answer = json!({ "words": text, "turnUsage": null });
    words.answer.send(answer).unwrap();
    let (params, answer) = fx.checks().await;
    assert_eq!(params["title"], "Louder");
    answer.send(json!({ "found": [] })).unwrap();
    let told = fx.told().await;
    assert_eq!(told.last().unwrap()["direct"], true, "{told:?}");
}

/// Nobody asked for it, so nothing is checked and nothing is said.
#[tokio::test]
async fn a_normal_review_stays_one() {
    let mut fx = asked_for(Direct::No).await;
    fx.reviews.tests.direct_waits(REVIEW, true);
    fx.reviews.tests.has_no_map(REVIEW, "no room");
    fx.ends_with(green()).await;
    fx.quiet().await;
    assert_eq!(fx.reviews.outcomes.said(REVIEW), "Review 1 · 1 file");
    let told = fx.told().await;
    assert!(told.iter().all(|pull| pull["direct"].is_null()), "{told:?}");
}
