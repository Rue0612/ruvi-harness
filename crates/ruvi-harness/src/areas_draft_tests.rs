use serde_json::json;

use super::*;

fn told(name: &str, paths: &[&str]) -> Told {
    Told {
        id: None,
        name: name.to_owned(),
        paths: paths.iter().map(|&path| path.to_owned()).collect(),
        place: None,
        with: None,
    }
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|&path| path.to_owned()).collect()
}

/// A suggestion of three teams: cards 1, 2 and 3.
fn suggested() -> Draft {
    let mut draft = Draft::new(Vec::new());
    draft.replace(vec![
        told("Host", &["host"]),
        told("Plugins", &["plugins", "sdk"]),
        told("App", &["app", "config", "watch"]),
    ]);
    draft
}

fn teams(draft: &Draft) -> Vec<(&str, Vec<&str>, u32)> {
    let paths = |team: &'_ Team| team.paths.len();
    assert!(draft.teams.iter().all(|team| paths(team) < 10));
    let teams = draft.teams.iter();
    teams
        .map(|team| {
            let paths = team.paths.iter().map(String::as_str).collect();
            (team.name.as_str(), paths, team.place)
        })
        .collect()
}

#[test]
fn joining_keeps_the_place_of_each_team_that_stays() {
    let mut draft = suggested();
    draft.join(1, 2);
    let joined = vec![
        ("Plugins", vec!["plugins", "sdk", "host"], 2),
        ("App", vec!["app", "config", "watch"], 3),
    ];
    assert_eq!(teams(&draft), joined);
    draft.join(2, 2);
    assert_eq!(teams(&draft), joined, "a team with itself");

    let new = draft.create(" Docs ");
    assert_eq!(teams(&draft)[0], ("Docs", vec![], 1), "the free place");
    assert_eq!(new, 4, "a card never comes back");
}

#[test]
fn paths_move_leave_and_make_new_teams() {
    let mut draft = suggested();
    let new = draft.split(3, &set(&["config", "watch"]));
    assert_eq!(teams(&draft)[2].1, ["app"]);
    assert_eq!(teams(&draft)[3], ("Team 1", vec!["config", "watch"], 4));
    let other = draft.split(new, &set(&["watch"]));
    assert_eq!(draft.team(other).unwrap().name, "Team 2");

    draft.send(new, &set(&["config"]), 1);
    assert_eq!(teams(&draft)[0].1, ["host", "config"]);
    draft.take_out(1, &set(&["host"]));
    assert_eq!(teams(&draft)[0].1, ["config"]);
    draft.add_path(2, "./config/");
    assert_eq!(teams(&draft)[0].1, [""; 0], "a path has one team");
    assert_eq!(teams(&draft)[1].1, ["plugins", "sdk", "config"]);
}

#[test]
fn each_change_can_be_undone_in_one_step() {
    let changes: [fn(&mut Draft); 8] = [
        |draft| draft.rename(1, "Other"),
        |draft| draft.join(1, 2),
        |draft| draft.remove(2),
        |draft| draft.send(3, &set(&["app"]), 1),
        |draft| draft.add_path(1, "sdk"),
        |draft| draft.take_out(3, &set(&["app"])),
        |draft| draft.replace(Vec::new()),
        |draft| {
            draft.split(3, &set(&["app"]));
        },
    ];
    for (at, change) in changes.into_iter().enumerate() {
        let mut draft = suggested();
        let before = draft.teams.clone();
        change(&mut draft);
        assert_ne!(draft.teams, before, "change {at}");
        assert!(draft.undo());
        assert_eq!(draft.teams, before, "change {at}");
    }
    assert!(!Draft::default().undo());
}

#[test]
fn only_a_yes_makes_the_teams_count() {
    let mut draft = suggested();
    assert!(draft.is_changed() && draft.teams.iter().all(|team| draft.is_draft(team)));
    let mut answer = vec![told("Host", &[]), told("Plugins", &[]), told("App", &[])];
    for (number, told) in (5..).zip(&mut answer) {
        told.id = Some(format!("area-{number}"));
        told.place = Some(number);
    }
    draft.confirm(answer);
    assert!(!draft.is_changed() && !draft.can_undo());
    assert_eq!((draft.confirmed(), teams(&draft)[0].2), (3, 5));

    draft.rename(2, "Extensions");
    let of = |card| draft.is_draft(draft.team(card).unwrap());
    assert_eq!((of(1), of(2)), (false, true));
    let sent = &draft.wanted()[1];
    let expected = json!({
        "id": "area-6",
        "name": "Extensions",
        "paths": ["plugins", "sdk"],
        "with": null,
    });
    assert_eq!(sent, &expected, "the daemon knows it is the same team");
}

#[test]
fn the_other_project_of_a_team_stays_through_changes() {
    let with = || {
        Some(Partner {
            project: "ruvi-0a1b".to_owned(),
            team: Some("area-2".to_owned()),
        })
    };
    let shared = Told {
        id: Some("area-1".to_owned()),
        with: with(),
        ..told("Code map", &["map"])
    };
    let mut draft = Draft::new(vec![shared, told("Chat", &["chat"])]);
    draft.rename(1, "Map");
    let wanted = draft.wanted();
    assert_eq!(wanted[0]["with"], json!(with()));
    assert_eq!(wanted[1]["with"], json!(null));
    draft.join(1, 2);
    assert_eq!(draft.teams[0].with, with(), "joining does not drop it");
    draft.undo();
    assert_eq!(draft.teams[1].with, None);
}
