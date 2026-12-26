use serde_json::json;

use super::*;
use crate::areas_draft::Told;

fn draft() -> Draft {
    let told = json!([
        { "name": "App", "paths": ["src/app", "src/config"] },
        { "name": "Host", "paths": ["crates/protocols/src/plugin/host"] },
        { "name": "Docs", "paths": [] },
    ]);
    let told: Vec<Told> = serde_json::from_value(told).unwrap();
    let mut draft = Draft::new(Vec::new());
    draft.replace(told);
    draft
}

fn map(draft: &Draft, picking: Option<&Picking>) -> Value {
    let counts = Counts {
        areas: vec![vec![2, 7], vec![1], vec![]],
        none: 3,
    };
    let shown = Shown {
        project: "demo",
        draft,
        counts: Some(&counts),
        picking,
        note: Some("renamed"),
        keys: &TeamKeys::default(),
    };
    shown.map()
}

/// The actions of card `at`, each with its key.
fn actions(map: &Value, at: usize) -> Vec<(&str, &str)> {
    let actions = map["nodes"][at]["actions"].as_array().unwrap();
    let text = |action: &'_ Value, field: &str| action[field].as_str().map(str::len);
    assert!(actions.iter().all(|action| text(action, "label") > Some(0)));
    let pair = |action| {
        let action: &Value = action;
        (
            action["id"].as_str().unwrap(),
            action["key"].as_str().unwrap_or("-"),
        )
    };
    actions.iter().map(pair).collect()
}

#[test]
fn a_card_says_what_a_team_has() {
    let map = map(&draft(), None);
    let line =
        |node: usize, line: usize| map["nodes"][node]["card"]["lines"][line][0]["text"].clone();
    assert_eq!(line(1, 0), "9 files");
    assert_eq!(line(1, 1), "src/config +1", "the largest one first");
    assert_eq!(line(2, 0), "1 file");
    assert_eq!(line(2, 1), "…ocols/src/plugin/host");
    assert_eq!(line(3, 1), "no folder yet");
    assert_eq!(line(0, 0), "no team counts yet");
    assert_eq!(line(0, 1), "3 files in no team");
    assert_eq!(line(0, 2), "Needs you: y to use these");
    assert_eq!(map["nodes"][1]["card"]["status"]["text"], "draft");
    assert_eq!(
        map["nodes"][1]["card"]["place"],
        json!({ "column": 0, "row": -1 })
    );
    assert_eq!(map["summary"][1]["text"], "   renamed");
    assert_eq!(map["edges"].as_array().unwrap().len(), 3);
}

#[test]
fn the_first_action_is_what_enter_does() {
    let map = map(&draft(), None);
    let of_all = [(ACCEPT, "y"), (NEW, "n"), (UNDO, "u"), (SUGGEST, "S")];
    let of_team = [
        (OPEN, "-"),
        (RENAME, "r"),
        (JOIN, "J"),
        (ADD, "p"),
        (REMOVE, "x"),
    ];
    assert_eq!(actions(&map, 0), of_all);
    assert_eq!(actions(&map, 1), [&of_team[..], &of_all].concat());
    let asks = |action: &Value| action["input"] == json!(true);
    let asking = map["nodes"][1]["actions"].as_array().unwrap().iter();
    let asking: Vec<&Value> = asking.filter(|a| asks(a)).map(|a| &a["id"]).collect();
    assert_eq!(asking, [RENAME, ADD, NEW]);
}

#[test]
fn while_choosing_a_team_nothing_else_works() {
    let draft = draft();
    let whole = Picking {
        from: 2,
        paths: None,
    };
    let choosing = map(&draft, Some(&whole));
    assert_eq!(actions(&choosing, 0), [(CANCEL, "c")]);
    assert_eq!(actions(&choosing, 1), [(PICK, "-"), (CANCEL, "c")]);
    assert_eq!(actions(&choosing, 2), [(CANCEL, "c")], "not with itself");
    assert_eq!(choosing["nodes"][2]["card"]["status"]["text"], "this one");
    assert_eq!(choosing["summary"][0]["text"], "Join Host with which team?");

    let some = Picking {
        from: 1,
        paths: Some(["src/app".to_owned()].into()),
    };
    let summary = map(&draft, Some(&some))["summary"][0]["text"].clone();
    assert_eq!(summary, "Send 1 path of App to which team?");
}
