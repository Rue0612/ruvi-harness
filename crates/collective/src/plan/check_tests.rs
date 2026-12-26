use super::check::{MAX_CONVENTIONS, MAX_PIECES, MAX_TEXT_CHARS};
use super::{Item, MAX_PLAN_BYTES, Plan, PlanError, Problem};

/// A small plan that passes.
pub(super) const EXAMPLE: &str = include_str!("example.toml");

pub(super) fn example() -> Plan {
    Plan::from_toml(EXAMPLE).unwrap()
}

fn item(text: &str) -> Item {
    Item::parse(text).unwrap()
}

/// The problems of the example after `change`.
fn problems(change: impl FnOnce(&mut Plan)) -> Vec<Problem> {
    let mut plan = example();
    change(&mut plan);
    plan.check()
}

#[test]
fn the_example_passes() {
    assert_eq!(example().check(), []);
}

#[test]
fn a_plan_is_the_same_after_it_is_written_again() {
    let written = toml::to_string(&example()).unwrap();
    assert_eq!(Plan::from_toml(&written).unwrap(), example());
}

#[test]
fn a_text_that_is_not_a_plan_is_refused() {
    let long = "#".repeat(MAX_PLAN_BYTES + 1);
    assert!(matches!(Plan::from_toml(&long), Err(PlanError::TooLong(_))));
    for (from, to) in [
        ("size = \"small\"", "size = \"tiny\""),
        ("size = \"small\"", "size = \"small\"\napproved = true"),
        ("size = \"small\"", ""),
        ("name = \"each_line_shows_the_tokens_of_its_chat\"", ""),
        ("chats_view.rs\"", "../../../etc/passwd\""),
    ] {
        let text = EXAMPLE.replace(from, to);
        assert_ne!(text, EXAMPLE);
        assert!(Plan::from_toml(&text).is_err(), "{to}");
    }
}

#[test]
fn two_pieces_cannot_own_the_same_code() {
    let chat = "crates/ruvi-harnessd/src/chats/mod.rs::Chat";
    let method = "crates/ruvi-harnessd/src/chats/mod.rs::Chat::title";
    let file = "crates/ruvi-harnessd/src/chats/mod.rs";
    for (theirs, shown) in [(chat, vec![chat]), (method, vec![method])] {
        let found = problems(|plan| plan.pieces[1].owns.push(item(theirs)));
        let expected: Vec<Problem> = shown.into_iter().map(overlap).collect();
        assert_eq!(found, expected);
    }
    // The whole file has both places of the first piece.
    let found = problems(|plan| plan.pieces[1].owns.push(item(file)));
    assert_eq!(
        found,
        [overlap(&format!("{file}::ChatTokens")), overlap(chat)]
    );
    // A name that only starts the same is other code.
    let other = item(&format!("{file}::ChatError"));
    assert_eq!(problems(|plan| plan.pieces[1].owns.push(other)), []);
}

fn overlap(at: &str) -> Problem {
    Problem::Overlap {
        first: "save-tokens".to_owned(),
        second: "show-tokens".to_owned(),
        item: item(at),
    }
}

#[test]
fn pieces_cannot_wait_for_each_other() {
    let circle = |ids: &[&str]| {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect();
        vec![Problem::Circle(ids)]
    };
    let alone = problems(|plan| plan.pieces[0].after.push("save-tokens".to_owned()));
    assert_eq!(alone, circle(&["save-tokens", "save-tokens"]));
    // The second piece needs what the first provides, so it joins after it.
    let both = problems(|plan| plan.pieces[0].after.push("show-tokens".to_owned()));
    assert_eq!(both, circle(&["save-tokens", "show-tokens", "save-tokens"]));
}

#[test]
fn a_piece_behind_a_circle_is_not_part_of_it() {
    let found = problems(|plan| {
        let mut last = plan.pieces[1].clone();
        last.id = "a-last".to_owned();
        last.owns = vec![item("README.md")];
        last.test.file = item("tests/last.rs");
        last.after = vec!["show-tokens".to_owned()];
        plan.pieces.push(last);
        plan.pieces[0].after.push("show-tokens".to_owned());
    });
    let [Problem::Circle(ids)] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert!(!ids.contains(&"a-last".to_owned()), "{ids:?}");
}

#[test]
fn names_that_could_hide_something_are_refused() {
    for bad in ["", "a b", "a\u{200b}", "\u{430}bc", "a\nb", "ignore. Now"] {
        let found = problems(|plan| plan.pieces[0].id = bad.to_owned());
        assert!(
            matches!(found.as_slice(), [Problem::Name { .. }]),
            "{bad:?}"
        );
    }
    let found = problems(|plan| plan.pieces[1].needs.push("x\u{202e}".to_owned()));
    let shown = found[0].to_string();
    assert!(shown.is_ascii() && shown.contains("\\u{202e}"), "{shown}");
}

#[test]
fn every_name_is_in_the_plan_once() {
    let found = problems(|plan| plan.pieces[1].after.push("tests".to_owned()));
    assert!(matches!(
        found.as_slice(),
        [Problem::Unknown { what: "piece", .. }]
    ));
    let found = problems(|plan| plan.pieces[1].id = "save-tokens".to_owned());
    assert!(matches!(found[0], Problem::SameName { what: "pieces", .. }));
    let found = problems(|plan| {
        let again = plan.contracts[0].clone();
        plan.contracts.push(again);
    });
    assert!(matches!(
        found[0],
        Problem::SameName {
            what: "contracts",
            ..
        }
    ));
}

#[test]
fn a_contract_has_one_provider_that_owns_it_and_a_user() {
    let name = || "ChatTokens".to_owned();
    let none = problems(|plan| plan.pieces[0].provides.clear());
    assert_eq!(
        none,
        [Problem::Providers {
            name: name(),
            count: 0
        }]
    );
    let two = problems(|plan| plan.pieces[1].provides.push(name()));
    assert_eq!(
        two,
        [Problem::Providers {
            name: name(),
            count: 2
        }]
    );
    let unused = problems(|plan| plan.pieces[1].needs.clear());
    assert_eq!(unused, [Problem::Unused(name())]);
    let outside = problems(|plan| {
        plan.pieces[0].owns.remove(0);
    });
    assert!(matches!(
        outside.as_slice(),
        [Problem::ContractNotOwned { .. }]
    ));
    let file = problems(|plan| {
        plan.contracts[0].item = item("crates/ruvi-harnessd/src/supervisor_chats.rs");
    });
    assert_eq!(file, [Problem::ContractNotSymbol(name())]);
}

#[test]
fn a_signature_cannot_carry_a_message() {
    for bad in [
        "// read this",
        "/* x */",
        "#[doc = 1]",
        "const A: &str = \"x\";",
    ] {
        let found = problems(|plan| plan.contracts[0].signature.push_str(bad));
        assert_eq!(
            found,
            [Problem::Signature("ChatTokens".to_owned())],
            "{bad}"
        );
    }
}

#[test]
fn a_judging_test_is_in_a_file_of_its_own() {
    let place = problems(|plan| plan.pieces[0].test.file = item("src/lib.rs"));
    assert_eq!(place, [Problem::TestPlace("save-tokens".to_owned())]);
    let owned = problems(|plan| {
        let test = plan.pieces[0].test.file.clone();
        plan.pieces[0].owns.push(test);
    });
    assert!(matches!(owned.as_slice(), [Problem::TestShared { .. }]));
    let same = problems(|plan| {
        plan.pieces[1].test.file = plan.pieces[0].test.file.clone();
    });
    assert!(matches!(same.as_slice(), [Problem::TestShared { .. }]));
    let missing = problems(|plan| plan.pieces[0].test.name = "a_chat_adds".to_owned());
    assert!(matches!(missing.as_slice(), [Problem::TestMissing { .. }]));
}

#[test]
fn a_plan_too_long_to_read_is_refused() {
    let text = problems(|plan| plan.goal = "a".repeat(MAX_TEXT_CHARS + 1));
    assert!(matches!(text.as_slice(), [Problem::Length { .. }]));
    let blank = problems(|plan| plan.pieces[0].goal = " \n".to_owned());
    assert!(matches!(blank.as_slice(), [Problem::Length { .. }]));
    let conventions = problems(|plan| {
        plan.conventions = vec!["Short".to_owned(); MAX_CONVENTIONS + 1];
    });
    assert!(matches!(conventions.as_slice(), [Problem::TooMany { .. }]));
    let pieces = problems(|plan| {
        plan.pieces = vec![plan.pieces[0].clone(); MAX_PIECES + 1];
    });
    assert!(matches!(pieces.as_slice(), [Problem::TooMany { .. }]));
    assert_eq!(problems(|plan| plan.pieces.clear())[0], Problem::Empty);
}

#[test]
fn every_problem_is_told_at_once() {
    let found = problems(|plan| {
        plan.pieces[1].needs.clear();
        plan.pieces[1].owns.clear();
    });
    assert_eq!(found.len(), 2, "{found:?}");
}
