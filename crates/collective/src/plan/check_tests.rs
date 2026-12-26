use super::check::{MAX_CONVENTIONS, MAX_TASKS, MAX_TEXT_CHARS};
use super::{Item, MAX_PLAN_BYTES, Plan, PlanError, Problem};

const EXAMPLE: &str = Plan::EXAMPLE;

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
fn two_tasks_cannot_own_the_same_code() {
    let chat = "crates/ruvi-harnessd/src/chats/mod.rs::Chat";
    let method = "crates/ruvi-harnessd/src/chats/mod.rs::Chat::title";
    let file = "crates/ruvi-harnessd/src/chats/mod.rs";
    for (theirs, shown) in [(chat, vec![chat]), (method, vec![method])] {
        let found = problems(|plan| plan.tasks[1].owns.push(item(theirs)));
        let expected: Vec<Problem> = shown.into_iter().map(overlap).collect();
        assert_eq!(found, expected);
    }
    // The whole file has both places of the first task.
    let found = problems(|plan| plan.tasks[1].owns.push(item(file)));
    assert_eq!(
        found,
        [overlap(&format!("{file}::ChatTokens")), overlap(chat)]
    );
    // A name that only starts the same is other code.
    let other = item(&format!("{file}::ChatError"));
    assert_eq!(problems(|plan| plan.tasks[1].owns.push(other)), []);
}

/// They never run at once, and the later one starts from the accepted work.
#[test]
fn a_task_may_own_the_code_of_one_it_comes_after() {
    let view = item("crates/ruvi-harness/src/chats_view.rs");
    let with_last = |after: &str| {
        problems(|plan| {
            let mut last = plan.tasks[0].clone();
            last.id = "count-lines".to_owned();
            last.provides.clear();
            last.test.file = item("tests/count_lines.rs");
            last.after = vec![after.to_owned()];
            plan.tasks[1].after = vec!["save-tokens".to_owned()];
            // It shares code with both.
            last.owns.push(view);
            plan.tasks.push(last);
        })
    };
    // Also after the first one, through the second.
    assert_eq!(with_last("show-tokens"), []);
}

#[test]
fn two_tasks_after_the_same_one_cannot_share_code() {
    let found = problems(|plan| {
        let mut last = plan.tasks[1].clone();
        last.id = "count-lines".to_owned();
        last.test.file = item("tests/count_lines.rs");
        plan.tasks[1].after = vec!["save-tokens".to_owned()];
        last.after = vec!["save-tokens".to_owned()];
        plan.tasks.push(last);
    });
    let [Problem::Overlap { first, second, .. }] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert_eq!([first, second], ["show-tokens", "count-lines"]);
}

/// Needing a contract does not make a task wait, so both would run at once.
#[test]
fn needing_a_contract_is_not_coming_after() {
    let shared = "crates/ruvi-harnessd/src/supervisor_chats.rs";
    let found = problems(|plan| plan.tasks[1].owns.push(item(shared)));
    assert_eq!(found, [overlap(shared)]);
}

#[test]
fn a_later_task_keeps_the_contracts_in_the_code_it_owns() {
    let mut plan = example();
    let names = |plan: &Plan, at: usize| -> Vec<String> {
        let kept = plan.contracts_kept_by(&plan.tasks[at]);
        kept.iter().map(|c| c.name.clone()).collect()
    };
    let mut last = plan.tasks[0].clone();
    last.id = "count-lines".to_owned();
    last.provides.clear();
    last.after = vec!["save-tokens".to_owned()];
    plan.tasks.push(last);
    assert_eq!(names(&plan, 0), ["ChatTokens"], "writes it");
    assert_eq!(names(&plan, 1), [""; 0], "does not own its code");
    assert_eq!(names(&plan, 2), ["ChatTokens"], "changes its code later");

    // The one that goes first can't keep what nobody wrote yet.
    plan.tasks[2].after.clear();
    plan.tasks[0].after = vec!["count-lines".to_owned()];
    assert_eq!(names(&plan, 2), [""; 0]);
}

fn overlap(at: &str) -> Problem {
    Problem::Overlap {
        first: "save-tokens".to_owned(),
        second: "show-tokens".to_owned(),
        item: item(at),
    }
}

#[test]
fn tasks_cannot_wait_for_each_other() {
    let circle = |ids: &[&str]| {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect();
        vec![Problem::Circle(ids)]
    };
    let alone = problems(|plan| plan.tasks[0].after.push("save-tokens".to_owned()));
    assert_eq!(alone, circle(&["save-tokens", "save-tokens"]));
    // The second task needs what the first provides, so it joins after it.
    let both = problems(|plan| plan.tasks[0].after.push("show-tokens".to_owned()));
    assert_eq!(both, circle(&["save-tokens", "show-tokens", "save-tokens"]));
}

#[test]
fn a_task_behind_a_circle_is_not_part_of_it() {
    let found = problems(|plan| {
        let mut last = plan.tasks[1].clone();
        last.id = "a-last".to_owned();
        last.owns = vec![item("README.md")];
        last.test.file = item("tests/last.rs");
        last.after = vec!["show-tokens".to_owned()];
        plan.tasks.push(last);
        plan.tasks[0].after.push("show-tokens".to_owned());
    });
    let [Problem::Circle(ids)] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert!(!ids.contains(&"a-last".to_owned()), "{ids:?}");
}

#[test]
fn names_that_could_hide_something_are_refused() {
    for bad in ["", "a b", "a\u{200b}", "\u{430}bc", "a\nb", "ignore. Now"] {
        let found = problems(|plan| plan.tasks[0].id = bad.to_owned());
        assert!(
            matches!(found.as_slice(), [Problem::Name { .. }]),
            "{bad:?}"
        );
    }
    let found = problems(|plan| plan.tasks[1].needs.push("x\u{202e}".to_owned()));
    let shown = found[0].to_string();
    assert!(shown.is_ascii() && shown.contains("\\u{202e}"), "{shown}");
}

#[test]
fn every_name_is_in_the_plan_once() {
    let found = problems(|plan| plan.tasks[1].after.push("tests".to_owned()));
    assert!(matches!(
        found.as_slice(),
        [Problem::Unknown { what: "task", .. }]
    ));
    let found = problems(|plan| plan.tasks[1].id = "save-tokens".to_owned());
    assert!(matches!(found[0], Problem::SameName { what: "tasks", .. }));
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
    let none = problems(|plan| plan.tasks[0].provides.clear());
    assert_eq!(
        none,
        [Problem::Providers {
            name: name(),
            count: 0
        }]
    );
    let two = problems(|plan| plan.tasks[1].provides.push(name()));
    assert_eq!(
        two,
        [Problem::Providers {
            name: name(),
            count: 2
        }]
    );
    let unused = problems(|plan| plan.tasks[1].needs.clear());
    assert_eq!(unused, [Problem::Unused(name())]);
    let outside = problems(|plan| {
        plan.tasks[0].owns.remove(0);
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
    let place = problems(|plan| plan.tasks[0].test.file = item("src/lib.rs"));
    assert_eq!(place, [Problem::TestPlace("save-tokens".to_owned())]);
    let owned = problems(|plan| {
        let test = plan.tasks[0].test.file.clone();
        plan.tasks[0].owns.push(test);
    });
    assert!(matches!(owned.as_slice(), [Problem::TestShared { .. }]));
    let same = problems(|plan| {
        plan.tasks[1].test.file = plan.tasks[0].test.file.clone();
    });
    assert!(matches!(same.as_slice(), [Problem::TestShared { .. }]));
    let missing = problems(|plan| plan.tasks[0].test.name = "a_chat_adds".to_owned());
    assert!(matches!(missing.as_slice(), [Problem::TestMissing { .. }]));
}

#[test]
fn a_plan_too_long_to_read_is_refused() {
    let text = problems(|plan| plan.goal = "a".repeat(MAX_TEXT_CHARS + 1));
    assert!(matches!(text.as_slice(), [Problem::Length { .. }]));
    let blank = problems(|plan| plan.tasks[0].goal = " \n".to_owned());
    assert!(matches!(blank.as_slice(), [Problem::Length { .. }]));
    let conventions = problems(|plan| {
        plan.conventions = vec!["Short".to_owned(); MAX_CONVENTIONS + 1];
    });
    assert!(matches!(conventions.as_slice(), [Problem::TooMany { .. }]));
    let tasks = problems(|plan| {
        plan.tasks = vec![plan.tasks[0].clone(); MAX_TASKS + 1];
    });
    assert!(matches!(tasks.as_slice(), [Problem::TooMany { .. }]));
    assert_eq!(problems(|plan| plan.tasks.clear())[0], Problem::Empty);
}

#[test]
fn every_problem_is_told_at_once() {
    let found = problems(|plan| {
        plan.tasks[1].needs.clear();
        plan.tasks[1].owns.clear();
    });
    assert_eq!(found.len(), 2, "{found:?}");
}
