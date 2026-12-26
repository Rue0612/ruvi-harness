use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::areas::{AreaError, Areas, WantedArea, count_files, take_place};

fn wanted(areas: Value) -> Vec<WantedArea> {
    serde_json::from_value(areas).unwrap()
}

fn change(areas: &Areas, to: Value) -> Result<Areas, AreaError> {
    areas.changed(wanted(to), &BTreeSet::new(), BTreeSet::new())
}

fn two() -> Areas {
    let to = json!([
        { "name": "Interface", "paths": ["crates/tui", "src/main.rs"] },
        { "name": "Language server", "paths": ["crates/lsp", "crates/tui/src/hover.rs"] },
    ]);
    change(&Areas::default(), to).unwrap()
}

fn places(areas: &Areas) -> Vec<(&str, &str, u32)> {
    let list = areas.list().iter();
    list.map(|a| (a.id.as_str(), a.name.as_str(), a.place))
        .collect()
}

#[test]
fn a_file_is_of_the_area_that_names_it_closest() {
    let areas = two();
    let of = |path| areas.of(path).map(|area| area.name.as_str());
    assert_eq!(of("crates/tui/src/tabs.rs"), Some("Interface"));
    assert_eq!(of("crates/tui/src/hover.rs"), Some("Language server"));
    assert_eq!(of("src/main.rs"), Some("Interface"));
    assert_eq!(of("crates/tui2/src/lib.rs"), None, "only whole names count");
    assert_eq!(of("README.md"), None);
}

#[test]
fn an_area_that_stays_keeps_its_id_and_place() {
    let areas = two();
    assert_eq!(
        places(&areas),
        [("area-1", "Interface", 1), ("area-2", "Language server", 2)]
    );
    let to = json!([{ "name": "Chat" }, { "id": "area-2", "name": "LSP" }]);
    let areas = change(&areas, to).unwrap();
    assert_eq!(
        places(&areas),
        [("area-3", "Chat", 1), ("area-2", "LSP", 2)],
        "the free place is taken, the id is new"
    );
}

#[test]
fn a_new_area_takes_no_place_of_another_card() {
    let taken = BTreeSet::from([1, 3]);
    let to = wanted(json!([{ "name": "A" }, { "name": "B" }]));
    let areas = Areas::default()
        .changed(to, &BTreeSet::new(), taken)
        .unwrap();
    assert_eq!(places(&areas), [("area-1", "A", 2), ("area-2", "B", 4)]);
    let mut taken = BTreeSet::new();
    assert_eq!((take_place(&mut taken), take_place(&mut taken)), (1, 2));
}

#[test]
fn an_area_with_a_goal_cannot_go() {
    let areas = two();
    let in_use = BTreeSet::from(["area-1".to_owned()]);
    let gone = areas.changed(Vec::new(), &in_use, BTreeSet::new());
    assert_eq!(gone, Err(AreaError::InUse("Interface".to_owned())));
    let renamed = wanted(json!([{ "id": "area-1", "name": "Screens" }]));
    areas.changed(renamed, &in_use, BTreeSet::new()).unwrap();
}

#[test]
fn wrong_areas_are_refused() {
    let areas = two();
    let error = |to| change(&areas, to).unwrap_err();
    for name in ["", " a", &"a".repeat(41)] {
        assert_eq!(error(json!([{ "name": name }])), AreaError::Name);
    }
    let same = json!([{ "name": "Chat" }, { "name": "chat" }]);
    assert_eq!(error(same), AreaError::SameName("chat".to_owned()));
    let same = json!([{ "name": "A", "paths": ["src"] }, { "name": "B", "paths": ["src"] }]);
    assert!(matches!(error(same), AreaError::SamePath(_)));
    let symbol = json!([{ "name": "A", "paths": ["src/a.rs::A"] }]);
    assert!(matches!(error(symbol), AreaError::Symbol(_)));
    assert_eq!(
        error(json!([{ "id": "area-9", "name": "A" }])),
        AreaError::Unknown
    );
    let twice = json!([{ "id": "area-1", "name": "A" }, { "id": "area-1", "name": "B" }]);
    assert_eq!(error(twice), AreaError::Unknown);
    let many: Vec<Value> = (0..41).map(|n| json!({ "name": format!("{n}") })).collect();
    assert_eq!(error(json!(many)), AreaError::TooMany);
    let outside = json!([{ "name": "A", "paths": ["../x"] }]);
    serde_json::from_value::<Vec<WantedArea>>(outside).unwrap_err();
}

#[test]
fn each_file_counts_once_in_the_closest_path() {
    let areas = wanted(json!([
        { "name": "Interface", "paths": ["crates/tui", "src/main.rs"] },
        { "name": "Language server", "paths": ["crates/lsp", "crates/tui/src/hover.rs"] },
        { "name": "Empty" },
    ]));
    let files = [
        "README.md",
        "crates/tui/Cargo.toml",
        "crates/tui/src/hover.rs",
        "crates/tui/src/tabs.rs",
        "crates/tui2/src/lib.rs",
        "src/main.rs",
    ];
    let counts = count_files(&areas, files).unwrap();
    assert_eq!(counts.areas, [vec![2, 1], vec![0, 1], vec![]]);
    assert_eq!(counts.none, 2);

    let same = wanted(json!([{ "name": "A" }, { "name": "a" }]));
    let err = count_files(&same, []).unwrap_err();
    assert_eq!(err, AreaError::SameName("a".to_owned()));
}
