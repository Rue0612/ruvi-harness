use std::path::PathBuf;

use super::*;
use crate::areas_draft::Draft;
use crate::other_ruvis_said::{Team as Said, There};

const COLUMNS: u16 = 40;

fn partner(project: &str, team: Option<&str>) -> Partner {
    Partner {
        project: project_key(project.as_ref()),
        team: team.map(str::to_owned),
    }
}

/// A project that is open in another Ruvi, with its teams.
fn open(project: &str, teams: &[(&str, Option<Partner>)]) -> (PathBuf, There) {
    let team = |(id, with): &(&str, Option<Partner>)| Said {
        id: (*id).to_owned(),
        name: format!("Team of {id}"),
        with: with.clone(),
    };
    let there = There {
        teams: teams.iter().map(team).collect(),
        ..There::default()
    };
    (project.into(), there)
}

fn text(asks: &mut Asks) -> Vec<String> {
    let lines = asks.render().lines.into_iter();
    let line = |line: Vec<Span>| line.into_iter().map(|span| span.text).collect();
    lines.map(line).collect()
}

fn team(with: Option<Partner>) -> Team {
    let mut draft = Draft::default();
    let card = draft.create("Code map");
    draft.share(card, with);
    draft.team(card).unwrap().clone()
}

#[test]
fn only_a_team_that_nobody_answered_is_offered() {
    let own = partner("/p/ruvi", None);
    let others = Others::from([
        open(
            "/p/harness",
            &[
                ("area-1", Some(own.clone())),
                ("area-2", None),
                ("area-3", Some(partner("/q/ruvi", None))),
                // It is the other half of a team here.
                ("area-4", Some(partner("/p/ruvi", Some("area-1")))),
            ],
        ),
        open("/p/words", &[]),
    ]);
    let offered = offers(&others, &own.project, &[]);
    let harness = partner("/p/harness", Some("area-1"));
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].with, harness);
    assert_eq!(offered[0].team, "Team of area-1");

    let area = serde_json::json!({ "repoRoot": "/p/ruvi", "id": "area-1", "name": "Map",
        "place": 1, "with": harness });
    let here: Area = serde_json::from_value(area).unwrap();
    assert_eq!(offers(&others, &own.project, &[&here]), []);
}

#[test]
fn the_window_lists_the_open_projects() {
    let others = Others::from([open("/p/harness", &[]), open("/p/words", &[])]);
    let mut asks = Asks::which(&team(None), "ruvi", &others).unwrap();
    assert_eq!(asks.title, "Code map works with which project?");
    assert_eq!(
        text(&mut asks),
        ["harness    open", "words      open", "only ruvi  as now"]
    );
    asks.set_cols(Some(COLUMNS));
    let wide = |line: &String| fit::width(line) == usize::from(COLUMNS);
    assert!(text(&mut asks).iter().all(wide));
    let words = Some(partner("/p/words", None));
    assert_eq!(asks.choice(1), Some(&Choice::With(1, words)));
    assert_eq!(asks.choice(2), Some(&Choice::With(1, None)));
}

/// Choosing the project that a team has already changes nothing.
#[test]
fn the_project_it_has_keeps_the_team_there() {
    let joined = Some(partner("/p/words", Some("area-2")));
    let others = Others::from([open("/p/words", &[])]);
    let mut asks = Asks::which(&team(joined.clone()), "ruvi", &others).unwrap();
    assert_eq!(text(&mut asks), ["words      as now", "only ruvi  "]);
    assert_eq!(asks.choice(0), Some(&Choice::With(1, joined.clone())));

    let mut closed = Asks::which(&team(joined), "ruvi", &Others::new()).unwrap();
    assert_eq!(text(&mut closed)[0], "words      not open");
    assert!(Asks::which(&team(None), "ruvi", &Others::new()).is_none());
}

#[test]
fn an_offer_can_be_a_new_team_or_one_that_is_here() {
    let offer = Offer {
        with: partner("/p/ruvi", Some("area-1")),
        team: "Code map".to_owned(),
    };
    let mut other = team(None);
    "Files".clone_into(&mut other.name);
    let mut asks = Asks::share(&offer, &[other]);
    assert_eq!(asks.title, "ruvi shares the team Code map");
    let first = MEANS.len() + 1;
    let view = asks.render();
    assert_eq!(view.cursor, Some(first));
    assert_eq!(view.selectable, Some((first..first + 3).collect()));
    assert_eq!(
        asks.choice(first),
        Some(&Choice::New(offer.clone(), "Code map".to_owned()))
    );
    assert_eq!(asks.choice(first + 1), Some(&Choice::Pick(offer.clone())));
    assert_eq!(asks.choice(first + 2), Some(&Choice::NotNow));

    let asks = Asks::share(&offer, &[]);
    assert_eq!(asks.choice(first + 1), Some(&Choice::NotNow), "none to use");

    let asks = Asks::share(&offer, &[team(None)]);
    let free = "Code map of ruvi".to_owned();
    assert_eq!(asks.choice(first), Some(&Choice::New(offer.clone(), free)));
}
