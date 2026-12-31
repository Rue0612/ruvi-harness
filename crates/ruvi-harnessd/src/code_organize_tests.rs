//! Tests for the question about the folders of the code map and the check
//! of its answer.

use collective::cartography::parts::Part;

use super::*;

fn parts() -> Parts {
    let part = |(name, needs): (&str, &[&str])| {
        let part = Part {
            files: vec![format!("src/{name}.rs")],
            needs: needs.iter().map(|need| (*need).to_owned()).collect(),
            ..Part::default()
        };
        (name.to_owned(), part)
    };
    let all: [(&str, &[&str]); 4] = [
        ("chats", &["disk"]),
        ("disk", &[]),
        ("git", &["disk"]),
        ("main", &["chats", "git"]),
    ];
    all.into_iter().map(part).collect()
}

fn held(folders: &[(&str, &[&str])]) -> Folders {
    let one = |(name, parts): &(&str, &[&str])| {
        let parts = parts.iter().map(|part| (*part).to_owned()).collect();
        ((*name).to_owned(), parts)
    };
    folders.iter().map(one).collect()
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn the_question_has_every_part_with_its_facts() {
    let about = HashMap::from([("src/git.rs".to_owned(), "Reads\nGit".to_owned())]);
    let now = held(&[("saved", &["disk", "git"])]);
    let text = question(&parts(), &about, &now, None);
    assert!(text.starts_with(QUESTION_START) && text.contains(BY_JOB));
    let listed: Vec<&str> = text.lines().rev().take(4).collect();
    assert_eq!(
        listed,
        [
            "main | file src/main.rs | uses chats, git",
            "git | file src/git.rs | Reads Git | uses disk | now in saved",
            "disk | file src/disk.rs | now in saved",
            "chats | file src/chats.rs | uses disk",
        ]
    );
    let asked = question(&parts(), &about, &now, Some("by who\ntouches my files"));
    assert!(asked.contains("\"by who touches my files\"") && !asked.contains(BY_JOB));
}

#[test]
fn an_answer_with_every_part_once_makes_the_folders() {
    let answer = "Here are the folders:\n\n- `Saved work/`: `chats`, disk\n**git**: git\n-: main\n";
    let made = held(&[("Saved work", &["chats", "disk"]), ("git", &["git"])]);
    assert_eq!(folders_of(answer, &parts()), Ok(made));
}

#[test]
fn an_answer_that_is_not_faithful_to_the_code_is_refused_whole() {
    let long = "a name that is much too long: chats, disk, git, main";
    let many: Vec<String> = (0..=MAX_FOLDERS)
        .map(|at| format!("f{at}: p{at}"))
        .collect();
    let many = many.join(
        "
",
    );
    let many_parts: Parts = (0..=MAX_FOLDERS)
        .map(|at| (format!("p{at}"), Part::default()))
        .collect();
    assert_eq!(folders_of(&many, &many_parts), Err(Problem::TooMany));
    for (answer, problem) in [
        ("I can't do that.", Problem::Empty),
        ("-: chats, disk, git, main", Problem::Empty),
        ("a: chats, disk", Problem::Missing(names(&["git", "main"]))),
        (
            "a: chats, disk, git, main, web",
            Problem::Unknown(names(&["web"])),
        ),
        (
            "a: chats, disk\nb: git, main, disk",
            Problem::Twice(names(&["disk"])),
        ),
        (
            long,
            Problem::Names(names(&["a name that is much too long"])),
        ),
        (
            "\u{1b}[31m: chats, disk, git, main",
            Problem::Names(names(&["\u{1b}[31m"])),
        ),
    ] {
        assert_eq!(folders_of(answer, &parts()), Err(problem), "{answer}");
    }
}

/// The agent wrote those names, so they are shown with care.
#[test]
fn a_problem_names_a_few_parts_in_one_line() {
    let many = names(&["a", "b", "c\u{1b}[2J", "d", "e", "f", "g"]);
    let said = Problem::Unknown(many).to_string();
    assert!(said.ends_with("d, e and 2 more"), "{said}");
    assert!(!said.contains('\u{1b}'), "{said}");
}

#[test]
fn what_is_kept_has_each_part_once_and_readable_names() {
    assert_eq!(check(&held(&[("a", &["x"]), ("b", &["y"])])), Ok(()));
    let twice = held(&[("a", &["x"]), ("b", &["x"])]);
    assert_eq!(check(&twice), Err(Problem::Twice(names(&["x"]))));
    for name in [
        "",
        " ",
        "a\nb",
        "a\u{202e}b",
        &"x".repeat(MAX_KEPT_NAME + 1),
    ] {
        let folders = held(&[(name, &["x"])]);
        assert_eq!(check(&folders), Err(Problem::Names(names(&[name]))));
    }
}
