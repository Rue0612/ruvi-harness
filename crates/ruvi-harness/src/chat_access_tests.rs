//! What an agent asked access for in its chat, against a fake Ruvi and
//! daemon.

use serde_json::{Value, json};

use super::super::asks::tests::Rig;
use super::*;
use crate::access_rows::ITS_WORDS;

const VIEW: u64 = 5;

fn show(rig: &Rig, requests: &[&str]) {
    let access = |request: &&str| json!({ "id": "c-5", "repoRoot": rig.root, "request": request, "why": request });
    let access: Vec<_> = requests.iter().map(access).collect();
    let teams = serde_json::from_value(json!({ "access": access })).unwrap();
    rig.chats.show_access(&rig.ruvi.host, &teams);
}

fn answers(rig: &Rig) -> Vec<Value> {
    let asked = rig.asked.lock().unwrap();
    let its = asked
        .iter()
        .filter(|call| call["method"] == "access/answer");
    its.map(|call| call["params"].clone()).collect()
}

/// Picks "Write the command", and waits for the window.
async fn open_window(rig: &mut Rig) {
    let question = rig.until(methods::UI_CONFIRM).await;
    assert_eq!(question["params"]["title"], "c-5 asks for access");
    let said = question["params"]["message"].as_str().unwrap();
    assert_eq!(said, format!("{ITS_WORDS}\n“icons”"));
    assert_eq!(question["params"].get("approveId"), None);
    rig.ruvi.answer(&question, &json!({ "choice": WRITE }));
    let window = rig.until(methods::UI_OPEN).await;
    rig.ruvi.answer(&window, &json!({ "view": VIEW }));
    while !rig
        .chats
        .access
        .key(&rig.ruvi.host, &json!({ "view": VIEW, "action": "" }))
    {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn the_user_writes_the_command_in_a_window() {
    let mut rig = Rig::new(true).await;
    show(&rig, &["icons"]);
    open_window(&mut rig).await;
    // The same list again asks nothing twice.
    show(&rig, &["icons"]);
    let text = json!({ "view": VIEW, "text": "./gen.sh" });
    assert!(rig.chats.access.submitted(&rig.ruvi.host, &text));
    for _ in 0..2 {
        let page = rig.until(methods::UI_UPDATE).await;
        rig.ruvi.answer(&page, &Value::Null);
    }
    let once = json!({ "view": VIEW, "action": "once", "line": 0 });
    while answers(&rig).is_empty() {
        rig.chats.access.key(&rig.ruvi.host, &once);
        let page = rig.until(methods::UI_UPDATE).await;
        rig.ruvi.answer(&page, &Value::Null);
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let update = rig.until(methods::CHAT_UPDATE).await;
    let said = "c-5 asks for access\n“icons”\nYou allowed once: ./gen.sh";
    assert_eq!(update["params"]["text"], format!("{said}\n{NEXT}"));
    assert_eq!(answers(&rig)[0]["allow"]["command"], "./gen.sh");
}

#[tokio::test]
async fn closing_the_window_asks_again() {
    let mut rig = Rig::new(true).await;
    show(&rig, &["icons"]);
    open_window(&mut rig).await;
    rig.chats.access.closed(&json!({ "view": VIEW }));
    let again = rig.until(methods::UI_CONFIRM).await;
    assert_eq!(answers(&rig), [] as [Value; 0]);
    rig.ruvi.answer(&again, &json!({ "choice": DENY }));
    let update = rig.until(methods::CHAT_UPDATE).await;
    let said = format!("c-5 asks for access\n“icons”\n{DENIED}");
    assert_eq!(update["params"]["text"], said);
    assert_eq!(answers(&rig)[0]["allow"], Value::Null);
}

#[tokio::test]
async fn a_request_that_is_over_closes_its_window() {
    let mut rig = Rig::new(true).await;
    show(&rig, &["icons"]);
    let block = rig.chats.asking(&rig.target(), "icons").unwrap().1;
    assert!(block.is_some(), "the pending list goes to it");
    open_window(&mut rig).await;
    show(&rig, &[]);
    let close = rig.until(methods::UI_CLOSE).await;
    rig.ruvi.answer(&close, &Value::Null);
    let update = rig.until(methods::CHAT_UPDATE).await;
    let said = format!("c-5 asks for access\n“icons”\n{OVER}");
    assert_eq!(update["params"]["text"], said);
    assert_eq!(answers(&rig), [] as [Value; 0]);
}

/// The question about a changed file says which command, and quotes nobody.
#[tokio::test]
async fn a_changed_command_asks_to_look() {
    let mut rig = Rig::new(true).await;
    let access = json!({
        "id": "c-5", "repoRoot": rig.root, "request": "r", "why": "", "command": "./gen.sh"
    });
    let teams = serde_json::from_value(json!({ "access": [access] })).unwrap();
    rig.chats.show_access(&rig.ruvi.host, &teams);
    let question = rig.until(methods::UI_CONFIRM).await;
    assert_eq!(
        question["params"]["title"],
        "A command you allowed has changed"
    );
    let said = question["params"]["message"].as_str().unwrap();
    assert!(
        said.starts_with("./gen.sh\n") && !said.contains(ITS_WORDS),
        "{said}"
    );
    assert_eq!(question["params"]["choices"][0]["label"], "See the change");
    assert_eq!(question["params"].get("approveId"), None);
}
