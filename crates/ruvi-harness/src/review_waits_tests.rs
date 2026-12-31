use std::time::Duration;

use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;

use super::*;
use crate::other_ruvis::OtherRuvis;
use crate::test_daemon::fake;

fn agent(id: &str, state: &str) -> OnMap {
    let agent = json!({ "id": id, "repoRoot": "/p", "worktree": "/wt", "state": state });
    serde_json::from_value(agent).unwrap()
}

fn open(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|&id| id.to_owned()).collect()
}

async fn until(what: impl Fn() -> bool) {
    let looks = async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), looks)
        .await
        .expect("it comes");
}

/// Each look costs the daemon some git, so only what can change the answer
/// brings one.
#[tokio::test]
async fn the_daemon_is_asked_again_only_after_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let chats = json!({ "chats": [{ "id": "c-1", "title": "Fix\nit" }, { "id": "c-2" }] });
    let asked = fake(dir.path(), &[("chat/waiting", chats)]);
    let place = Place {
        root: Some("/p".into()),
        data_dir: dir.path().to_owned(),
        socket: dir.path().join(DEFAULT_SOCKET_NAME).into(),
        others: OtherRuvis::default(),
    };
    let (waits, news) = (ReviewWaits::default(), News::default());
    let mut heard = news.listen();
    let following = tokio::spawn(waits.clone().follow(place, news));
    let times = || asked.lock().unwrap().len();

    waits.saw(None::<std::iter::Empty<_>>, open(&[]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(times(), 0, "no daemon answers yet");

    let works = [agent("c-3", "working")];
    waits.saw(Some(works.iter()), open(&[]));
    heard.changed().await.unwrap();
    let items: Vec<_> = waits.list().iter().map(ToReview::item).collect();
    assert_eq!((&*items[0].kind, &*items[0].place), ("review", "c-1"));
    assert_eq!(items[0].text, "Fix it");
    assert_eq!(items[1].text, "work to review");
    assert_eq!(waits.find(&items[1].id).unwrap().id, "c-2");
    assert_eq!(waits.find("c-2"), None);
    waits.saw(Some(works.iter()), open(&[]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(times(), 1, "nothing changed");

    // Its turn ended.
    waits.saw(Some([agent("c-3", "idle")].iter()), open(&[]));
    until(|| times() == 2).await;
    waits.deleted("c-1");
    assert!(waits.list().iter().all(|one| one.id != "c-1"));
    until(|| times() == 3).await;
    following.abort();
}

#[test]
fn a_chat_with_a_tab_shows_its_own_review() {
    let waits = ReviewWaits::default();
    let one = |id: &str| ToReview {
        id: id.to_owned(),
        title: None,
    };
    *waits.lock() = vec![one("c-1"), one("c-2")];
    waits.saw(Some(std::iter::empty()), open(&["c-1"]));
    assert_eq!(waits.list(), [one("c-2")]);
}
