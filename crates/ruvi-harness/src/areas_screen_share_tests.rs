//! A team of two projects, against a fake Ruvi and a fake daemon.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ruvi_harnessd::Partner;
use ruvi_harnessd::worktrees::project_key;

use super::*;
use crate::areas_share::{CHOOSE, Offer};
use crate::other_ruvis_said::{Said, There};

const ASKS: u64 = 12;
/// The first line of an offer that does something.
const FIRST: usize = 4;

impl Rig {
    /// Takes the window that asks, and chooses `line` in it.
    async fn answers(&mut self, line: usize) -> Value {
        let window = self
            .ruvi
            .take(methods::UI_OPEN, &json!({ "view": ASKS }))
            .await;
        // The view is known once the screen has the answer.
        let params = json!({ "view": ASKS, "action": CHOOSE, "line": line });
        while !self.screen.key(&self.ruvi.host, &params) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let closed = self.ruvi.take(methods::UI_CLOSE, &Value::Null).await;
        assert_eq!(closed["view"], ASKS);
        window
    }
}

fn offer() -> Offer {
    Offer {
        with: Partner {
            project: "ruvi-00ff".to_owned(),
            team: Some("area-7".to_owned()),
        },
        team: "Code map".to_owned(),
    }
}

fn last_line(map: &Value, node: usize) -> Value {
    let lines = map["nodes"][node]["card"]["lines"].as_array().unwrap();
    lines.last().unwrap()[0]["text"].clone()
}

#[tokio::test]
async fn a_team_gets_one_of_the_open_projects() {
    let mut rig = Rig::new();
    fake(rig.dir.path(), &answers());
    rig.open().await;
    rig.press("team-1", WITH, "");
    let told = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert!(
        told["message"]
            .as_str()
            .unwrap()
            .starts_with("open the other")
    );

    let sockets = rig.dir.path().join("windows");
    let (here, there) = (OtherRuvis::default(), OtherRuvis::default());
    there.say(Said::new(Some(Path::new("/p/words")), There::default()));
    here.start(&sockets).unwrap();
    there.start(&sockets).unwrap();
    let start = Instant::now();
    while here.projects(None).is_empty() {
        assert!(start.elapsed() < Duration::from_secs(10), "it is told");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.screen.with(|state| state.source.others = here.clone());
    rig.press("team-1", WITH, "");
    let window = rig.answers(0).await;
    assert_eq!(window["title"], "App works with which project?");
    let map = rig.update().await;
    assert_eq!(last_line(&map, 1), "with words");
    let with = rig
        .screen
        .with(|state| state.draft.wanted()[0]["with"].clone());
    let key = project_key(&PathBuf::from("/p/words"));
    assert_eq!(with.unwrap(), json!({ "project": key, "team": null }));
    here.close();
    there.close();
}

#[tokio::test]
async fn an_offer_makes_a_team_that_counts_after_the_yes() {
    let mut rig = Rig::new();
    let asked = fake(rig.dir.path(), &answers());
    rig.open().await;
    let (screen, host) = (rig.screen.clone(), rig.ruvi.host.clone());
    let source = source(rig.dir.path());
    tokio::spawn(async move { screen.share(&host, source, offer()).await });
    // The screen was open, so Ruvi goes to it.
    rig.goes_to().await;
    let window = rig.answers(FIRST).await;
    assert_eq!(window["title"], "ruvi shares the team Code map");
    let map = rig.update().await;
    assert_eq!(titles(&map), ["demo", "App", "Host", "Code map"]);
    assert_eq!(last_line(&map, 3), "with ruvi");
    let asked = asked.lock().unwrap();
    assert!(!asked.iter().any(|method| method == "team/set_areas"));
}

#[tokio::test]
async fn an_offer_can_go_to_a_team_that_is_here() {
    let mut rig = Rig::new();
    fake(rig.dir.path(), &answers());
    rig.open().await;
    let (screen, host) = (rig.screen.clone(), rig.ruvi.host.clone());
    let source = source(rig.dir.path());
    tokio::spawn(async move { screen.share(&host, source, offer()).await });
    rig.goes_to().await;
    rig.answers(FIRST + 1).await;
    let map = rig.update().await;
    let asks = "Which team works on Code map of ruvi?";
    assert_eq!(map["summary"][0]["text"], asks);
    rig.press("team-2", PICK, "");
    let map = rig.update().await;
    assert_eq!(last_line(&map, 2), "with ruvi");
}
