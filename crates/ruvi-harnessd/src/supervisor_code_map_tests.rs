use super::*;

const COMMIT: &str = "0101010101010101010101010101010101010101";
const DAYS: u32 = 30;

fn last_seen(dir: &Path, days: u32) -> LastSeen {
    LastSeen {
        dir: SharedDir::new(dir),
        name: "p.json".to_owned(),
        days,
    }
}

fn at(days: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(days * DAY_SECS)
}

#[test]
fn only_the_last_commit_is_kept_and_it_expires() {
    let tmp = tempfile::tempdir().unwrap();
    let seen = last_seen(tmp.path(), DAYS);
    assert_eq!(seen.load(at(0)), None);
    seen.save("older", at(1)).unwrap();
    seen.save(COMMIT, at(2)).unwrap();
    let text = std::fs::read_to_string(tmp.path().join("p.json")).unwrap();
    assert!(text.contains(COMMIT) && !text.contains("older"), "{text}");
    let last_day = 2 + u64::from(DAYS);
    assert_eq!(seen.load(at(last_day)).as_deref(), Some(COMMIT));
    assert_eq!(seen.load(at(last_day + 1)), None);
    assert!(!tmp.path().join("p.json").exists());
}

/// Nobody has to open the map again for that.
#[test]
fn an_old_commit_goes_by_itself_and_the_places_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let there = |name: &str| tmp.path().join(name).exists();
    last_seen(tmp.path(), DAYS).save(COMMIT, at(1)).unwrap();
    std::fs::write(tmp.path().join("p.places.json"), "{}").unwrap();
    forget_old(tmp.path(), DAYS, at(1 + u64::from(DAYS)));
    assert!(there("p.json"));
    forget_old(tmp.path(), DAYS, at(2 + u64::from(DAYS)));
    assert!(!there("p.json") && there("p.places.json"));
}

/// `code_map_days = 0`: nothing is written, and what was there goes.
#[test]
fn zero_days_keep_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    last_seen(tmp.path(), DAYS).save(COMMIT, at(1)).unwrap();
    let off = last_seen(tmp.path(), 0);
    assert_eq!(off.load(at(1)), None);
    off.save(COMMIT, at(1)).unwrap();
    assert!(!tmp.path().join("p.json").exists());
}

#[test]
fn a_damaged_file_counts_as_none() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("p.json"), "{").unwrap();
    let seen = last_seen(tmp.path(), DAYS);
    assert_eq!(seen.load(at(1)), None);
    seen.save(COMMIT, at(1)).unwrap();
    assert_eq!(seen.load(at(1)).as_deref(), Some(COMMIT));
}

#[test]
fn a_part_is_for_what_its_file_says_first() {
    for (text, said) in [
        (
            "//! Chats kept on disk, so one can go on after its agent\n//! ended (decision `0024`). More.\n",
            Some("Chats kept on disk, so one can go on after its agent ended"),
        ),
        (
            "\n//! What [`graph.rs`] draws: a card for each part.\n",
            Some("What graph.rs draws"),
        ),
        ("//! `app`: runs it all.\n", Some("Runs it all")),
        ("//! Parts\n//!\n//! Never this.\n", Some("Parts")),
        ("use std::fs;\n//! Not at the top.\n", None),
        ("//!\n", None),
        ("", None),
    ] {
        assert_eq!(first_sentence(text).as_deref(), said, "{text}");
    }
    // It comes from the repository, so nothing in it may hide.
    let hidden = first_sentence("//! Safe\u{202e}text\n").unwrap();
    assert_eq!(hidden, "Safe\\u202etext");
    let long = format!("//! {}\n", "word ".repeat(100));
    assert!(first_sentence(&long).unwrap().chars().count() <= MAX_ABOUT);
}
