use std::sync::LazyLock;

use super::*;

fn part(name: &str, needs: &[&str], changed: &[&str]) -> Value {
    let changed = changed
        .iter()
        .map(|name| json!({ "name": name, "change": "changed" }));
    json!({
        "name": name, "about": format!("What {name} is for"),
        "file": format!("app/src/{name}.rs"), "place": [1, 2], "needs": needs,
        "changed": changed.collect::<Vec<_>>(), "titles": [], "moreTitles": 0,
    })
}

fn code() -> Code {
    let app = [
        part("alone", &[], &[]),
        part("cli", &["core", "disk"], &["main"]),
        part("core", &["disk", "cli", "log"], &["run"]),
        part("disk", &[], &[]),
        part("log", &[], &["say"]),
    ];
    let tool = [part("a", &[], &[]), part("b", &[], &[])];
    let programs = [
        json!({ "dir": "tool", "folders": {}, "parts": tool }),
        json!({ "dir": "crates/app", "folders": {}, "parts": app }),
    ];
    serde_json::from_value(json!({ "commit": "c", "programs": programs })).unwrap()
}

/// `old/` has nothing the code has, and `cli` is in two.
fn in_folders() -> Code {
    let mut code = code();
    let folder = |name: &str, parts: &[&str]| {
        let parts = parts.iter().map(|part| (*part).to_owned()).collect();
        (name.to_owned(), parts)
    };
    let program = code.first().unwrap();
    code.programs[program].folders = [
        folder("storage", &["log", "disk", "cli"]),
        folder("old", &["gone"]),
        folder("front", &["cli"]),
    ]
    .into();
    code
}

fn shown(code: &Code) -> Shown<'_> {
    static KEYS: LazyLock<KeysConfig> = LazyLock::new(KeysConfig::default);
    Shown {
        project: "demo",
        code,
        program: code.first().unwrap(),
        suggested_by: None,
        keys: &KEYS,
    }
}

fn card<'a>(map: &'a Value, title: &str) -> &'a Value {
    let mut nodes = map["nodes"].as_array().unwrap().iter();
    nodes.find(|node| node["title"] == title).unwrap()
}

#[test]
fn it_opens_on_the_program_with_the_most_changes() {
    let code = code();
    let map = shown(&code).map();
    assert_eq!(map["summary"][0]["text"], "app");
    assert_eq!(map["nodes"].as_array().unwrap().len(), 5);
    assert_eq!(map["folders"], json!([]));
}

#[test]
fn a_card_has_a_name_and_a_dot_when_it_changed() {
    let code = code();
    let map = shown(&code).map();
    let changed = &card(&map, "core")["card"];
    assert_eq!(changed["status"]["text"], CHANGED);
    assert_eq!(changed["place"], json!({ "column": 1, "row": 2 }));
    assert_eq!(changed["lines"], Value::Null);
    assert_eq!(card(&map, "disk")["card"]["status"], Value::Null);
}

#[test]
fn folders_come_from_the_user_and_hold_only_parts_there_are() {
    let code = in_folders();
    let map = shown(&code).map();
    assert_eq!(map["folders"], json!(["folder-0", "folder-1"]));
    let front = card(&map, "front/");
    assert_eq!(front["card"]["status"]["text"], CHANGED);
    assert_eq!(card(&map, "cli")["card"]["folder"], front["id"], "only one");
    assert_eq!(card(&map, "disk")["card"]["folder"], "folder-1");
    assert_eq!(card(&map, "core")["card"]["folder"], Value::Null);
}

#[test]
fn rows_have_one_way_links_first_and_in_each_what_changed() {
    let code = code();
    let map = shown(&code).map();
    let id = |title| card(&map, title)["id"].clone();
    let edges = map["edges"].as_array().unwrap().iter();
    let used = edges.filter(|edge| edge["from"] == id("core"));
    let used: Vec<_> = used.map(|edge| edge["to"].clone()).collect();
    assert_eq!(used, [id("log"), id("disk"), id("cli")]);
}

#[test]
fn next_goes_through_the_folders_in_order_and_round() {
    let code = in_folders();
    let shown = shown(&code);
    let map = shown.map();
    let id = |title| card(&map, title)["id"].as_str().unwrap().to_owned();
    let mut at = id("front/");
    for title in ["cli", "log", "core", "cli"] {
        at = shown.next_changed(&at).unwrap();
        assert_eq!(at, id(title));
    }
    assert_eq!(shown.next_changed(&id("storage/")).unwrap(), id("log"));
}

#[test]
fn the_menu_opens_the_file_and_the_other_programs() {
    let code = code();
    let map = shown(&code).map();
    let actions = card(&map, "core")["actions"].as_array().unwrap();
    let labels: Vec<_> = actions
        .iter()
        .map(|a| a["label"].as_str().unwrap())
        .collect();
    assert_eq!(
        labels,
        ["open the file", "next ● changed", "organize", "tool"]
    );
    let card_id = card(&map, "core")["id"].as_str().unwrap();
    assert_eq!(shown(&code).file_of(card_id), Some("app/src/core.rs"));
    assert_eq!(shown(&code).file_of("folder-0"), None);
    let tool = Shown {
        program: 0,
        ..shown(&code)
    };
    let map = tool.map();
    let actions = card(&map, "a")["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 3, "nothing changed here: {actions:?}");
    assert_eq!(tool.next_changed("part-0"), None);
}

/// Nothing else gets in the way of the answer.
#[test]
fn suggested_folders_can_be_kept_made_again_or_undone() {
    let code = in_folders();
    let mut shown = shown(&code);
    shown.suggested_by = Some("some-agent");
    let map = shown.map();
    let can = |title: &str| {
        let actions = card(&map, title)["actions"].as_array().unwrap().iter();
        actions
            .map(|action| action["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(can("front/"), [KEEP, ORGANIZE, BACK]);
}
