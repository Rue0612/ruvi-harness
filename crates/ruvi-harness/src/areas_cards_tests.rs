use ruvi_harnessd::Partner;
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
        goals: None,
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
        (WITH, "w"),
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

/// Ruvi refuses the whole screen for a longer hint in a card's menu.
#[test]
fn a_long_team_name_stays_within_what_a_menu_takes() {
    let told = json!([{ "name": "n".repeat(60), "paths": ["src"] }]);
    let mut draft = Draft::new(Vec::new());
    draft.replace(serde_json::from_value(told).unwrap());
    let map = map(&draft, None);
    let mut actions = map["nodes"][1]["actions"].as_array().unwrap().iter();
    let rename = actions.find(|action| action["id"] == RENAME).unwrap();
    let hint = rename["placeholder"].as_str().unwrap();
    assert!(hint.starts_with("nnn"), "{hint}");
    assert_eq!(hint.chars().count(), 48);
}

#[test]
fn while_choosing_a_team_nothing_else_works() {
    let draft = draft();
    let whole = Picking::Join(2);
    let choosing = map(&draft, Some(&whole));
    assert_eq!(actions(&choosing, 0), [(CANCEL, "c")]);
    assert_eq!(actions(&choosing, 1), [(PICK, "-"), (CANCEL, "c")]);
    assert_eq!(actions(&choosing, 2), [(CANCEL, "c")], "not with itself");
    assert_eq!(choosing["nodes"][2]["card"]["status"]["text"], "this one");
    assert_eq!(choosing["summary"][0]["text"], "Join Host with which team?");

    let some = Picking::Send {
        from: 1,
        paths: ["src/app".to_owned()].into(),
    };
    let summary = map(&draft, Some(&some))["summary"][0]["text"].clone();
    assert_eq!(summary, "Send 1 path of App to which team?");
}

/// Confirmed teams are a list: each with its files and goals, idle ones too.
#[test]
fn confirmed_teams_are_listed_with_their_goals() {
    let told = json!([
        { "id": "area-1", "name": "App", "paths": ["src/app"] },
        { "id": "area-2", "name": "Host", "paths": ["src/host"] },
    ]);
    let draft = Draft::new(serde_json::from_value(told).unwrap());
    let goals = Goals::from([("area-1".to_owned(), 7)]);
    let shown = Shown {
        project: "demo",
        draft: &draft,
        counts: None,
        picking: None,
        note: None,
        keys: &TeamKeys::default(),
        goals: Some(&goals),
    };
    let map = shown.map();
    let text = |at: usize, line: usize| map["nodes"][at]["card"]["lines"][line][0]["text"].clone();
    assert_eq!(text(0, 0), "2 teams");
    assert_eq!(text(0, 1), "1 with work");
    assert_eq!(text(1, 1), "7 goals");
    assert_eq!(text(2, 1), "no goal");
    let first = map["summary"].as_array().unwrap().iter();
    let first: String = first.filter_map(|span| span["text"].as_str()).collect();
    assert_eq!(first, "demo › all teams   2 teams");
}

#[test]
fn a_team_of_two_projects_names_the_other() {
    let mut draft = draft();
    let with = |team: Option<&str>| Partner {
        project: "ruvi-harness-00ff".to_owned(),
        team: team.map(str::to_owned),
    };
    draft.share(1, Some(with(None)));
    let map = self::map(&draft, None);
    let lines = |at: usize| {
        map["nodes"][at]["card"]["lines"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert_eq!(lines(1)[2][0]["text"], "with ruvi-harness");
    assert_eq!(lines(2).len(), 2);
    assert!(actions(&map, 1).contains(&(WITH, "w")));

    let picking = Picking::Share(Offer {
        with: with(Some("area-4")),
        team: "Code map".to_owned(),
    });
    let map = self::map(&draft, Some(&picking));
    let asks = "Which team works on Code map of ruvi-harness?";
    assert_eq!(map["summary"][0]["text"], asks);
    assert_eq!(actions(&map, 1), [(PICK, "-"), (CANCEL, "c")]);
}
