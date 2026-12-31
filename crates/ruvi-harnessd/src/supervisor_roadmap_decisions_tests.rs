use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;

use collective::roadmap::DECISIONS_DIR;
use serde_json::{Value, json};

use super::super::tests::Fixture;
use super::{MAX_LISTED, MAX_NAMES, MAX_START_BYTES};
use crate::supervisor::INVALID_PARAMS;

impl Fixture {
    /// The project's directory of decisions, which is made.
    fn decisions(&self) -> PathBuf {
        let dir = self.tmp.path().join("one").join(DECISIONS_DIR);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn list(&self) -> Result<Value, (i64, String)> {
        self.ask("one", "roadmap/decisions", json!({}))
    }
}

fn titles(list: &Value) -> Vec<&str> {
    let all = list["decisions"].as_array().unwrap().iter();
    all.map(|one| one["title"].as_str().unwrap()).collect()
}

#[test]
fn the_decisions_are_listed_newest_first() {
    let all = Fixture::new();
    assert_eq!(all.list().unwrap(), json!({ "decisions": [], "more": 0 }));
    let dir = all.decisions();
    for (file, text) in [
        ("README.md", "# Not one"),
        ("0009-nine.md", "# 0009. Nine\n\nIts text stays there."),
        ("0010-ten.md", "# 0010. Ten"),
        ("10-also-ten.md", "no heading"),
    ] {
        fs::write(dir.join(file), text).unwrap();
    }
    fs::create_dir(dir.join("0011-a-directory.md")).unwrap();
    let one = |number: &str, title: &str, file: &str| {
        let path = format!("{DECISIONS_DIR}/{file}");
        json!({ "number": number, "title": title, "path": path })
    };
    let expected = [
        one("10", "also ten", "10-also-ten.md"),
        one("0010", "Ten", "0010-ten.md"),
        one("0009", "Nine", "0009-nine.md"),
    ];
    let list = all.list().unwrap();
    assert_eq!(list, json!({ "decisions": expected, "more": 0 }));
}

/// A repository can have a link to any file of the user's.
#[test]
fn no_decision_is_read_through_a_link() {
    let all = Fixture::new();
    let dir = all.decisions();
    let outside = all.tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("0001-key.md"), "# a secret").unwrap();
    symlink(outside.join("0001-key.md"), dir.join("0002-link.md")).unwrap();
    let pipe = Command::new("mkfifo")
        .arg(dir.join("0003-pipe.md"))
        .status();
    assert!(pipe.unwrap().success());
    fs::write(dir.join("0004-plain.md"), "# Plain").unwrap();
    assert_eq!(titles(&all.list().unwrap()), ["Plain"]);

    fs::remove_dir_all(&dir).unwrap();
    symlink(&outside, &dir).unwrap();
    let (code, why) = all.list().unwrap_err();
    assert_eq!(code, INVALID_PARAMS);
    assert!(why.contains("it is a link"), "{why}");
}

#[test]
fn only_the_start_of_a_file_is_read() {
    let all = Fixture::new();
    let dir = all.decisions();
    let late = format!(
        "{}\n# Late",
        "a".repeat(usize::try_from(MAX_START_BYTES).unwrap())
    );
    fs::write(dir.join("0001-too-late.md"), late).unwrap();
    // It says that it is huge, and has nothing after its title.
    let huge = fs::File::create(dir.join("0002-huge.md")).unwrap();
    huge.set_len(1 << 40).unwrap();
    fs::write(dir.join("0003-hidden.md"), "# a\u{202e}b").unwrap();
    let list = all.list().unwrap();
    assert_eq!(titles(&list), ["a\\u202eb", "huge", "too late"]);
}

#[test]
fn a_long_list_keeps_the_newest_and_says_how_many_are_left() {
    let all = Fixture::new();
    let dir = all.decisions();
    for number in 0..MAX_LISTED + 2 {
        fs::write(dir.join(format!("{number:04}-a.md")), "").unwrap();
    }
    let list = all.list().unwrap();
    assert_eq!(list["more"], 2);
    let decisions = list["decisions"].as_array().unwrap();
    assert_eq!(decisions.len(), MAX_LISTED);
    assert_eq!(decisions[0]["number"], format!("{:04}", MAX_LISTED + 1));
}

#[test]
fn a_directory_with_too_many_names_is_refused() {
    let all = Fixture::new();
    let dir = all.decisions();
    for number in 0..=MAX_NAMES {
        fs::write(dir.join(number.to_string()), "").unwrap();
    }
    let (code, why) = all.list().unwrap_err();
    assert_eq!(code, INVALID_PARAMS);
    assert!(why.contains(&MAX_NAMES.to_string()), "{why}");
}
