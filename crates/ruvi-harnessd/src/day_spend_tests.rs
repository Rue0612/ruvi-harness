use std::fs;
use std::path::Path;
use std::thread;

use super::*;

const TODAY: &str = "2026-12-27";
const TOMORROW: &str = "2026-12-28";

/// A service of its own: it shares only the file with others.
fn service(dir: &Path) -> DaySpend {
    DaySpend::new(&SharedDir::new(dir))
}

fn spent(day: &str, tokens: u64, cost_micros: u64) -> Spent {
    Spent {
        day: day.to_owned(),
        tokens,
        cached_tokens: 0,
        cost_micros,
    }
}

#[test]
fn closing_ruvi_keeps_the_count_and_a_new_day_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let first = service(dir.path());
    first.add(Amount::new(2, 1));
    assert!(
        !first.starts(TODAY).unwrap(),
        "the first day clears nothing"
    );
    first.add(Amount::new(5, 4));

    let again = service(dir.path());
    assert_eq!(again.now(), spent(TODAY, 7, 5));
    assert!(!again.starts(TODAY).unwrap());
    assert!(!again.starts("2026-12-26").unwrap(), "the clock went back");
    assert_eq!(again.now(), spent(TODAY, 7, 5));
    assert!(again.starts(TOMORROW).unwrap());
    assert_eq!(service(dir.path()).now(), spent(TOMORROW, 0, 0));
}

#[test]
fn what_all_services_spend_is_one_count() {
    const SERVICES: u64 = 4;
    const TURNS: u64 = 20;
    let dir = tempfile::tempdir().unwrap();
    thread::scope(|scope| {
        for _ in 0..SERVICES {
            scope.spawn(|| {
                let own = service(dir.path());
                for _ in 0..TURNS {
                    own.add(Amount::new(3, 2));
                }
            });
        }
    });
    let all = SERVICES * TURNS;
    assert_eq!(service(dir.path()).now(), spent("", all * 3, all * 2));
}

#[test]
fn a_new_day_that_one_service_starts_is_new_for_all() {
    let dir = tempfile::tempdir().unwrap();
    let (one, other) = (service(dir.path()), service(dir.path()));
    one.starts(TODAY).unwrap();
    other.add(Amount::new(9, 9));
    assert!(one.starts(TOMORROW).unwrap());
    assert!(!other.starts(TOMORROW).unwrap(), "once");
    other.add(Amount::new(1, 0));
    assert_eq!(one.now(), spent(TOMORROW, 1, 0));
}

/// A limit must not open because a file went.
#[test]
fn a_count_that_is_deleted_or_damaged_never_goes_down() {
    const DAMAGED: [&str; 3] = ["", "{", r#"{"day":"x","tokens":0,"costMicros":0}"#];
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(SPEND_FILE);
    let own = service(dir.path());
    own.starts(TODAY).unwrap();
    own.add(Amount::new(7, 5));
    fs::remove_file(&file).unwrap();
    assert_eq!(own.now(), spent(TODAY, 7, 5));
    assert_eq!(own.sure().unwrap(), spent(TODAY, 7, 5));
    for damaged in DAMAGED {
        fs::write(&file, damaged).unwrap();
        assert_eq!(own.now(), spent(TODAY, 7, 5));
        // Others may have spent more, so no service goes by what it knows.
        for service in [&own, &service(dir.path())] {
            let why = service.sure().unwrap_err().to_string();
            assert!(
                why.contains(SPEND_FILE) && why.contains("delete it"),
                "{why}"
            );
            assert!(service.starts(TOMORROW).is_err());
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), damaged, "it stays");
    }
    own.add(Amount::new(1, 0));
    assert_eq!(own.now(), spent(TODAY, 8, 5));
    fs::remove_file(&file).unwrap();
    own.keep().unwrap();
    assert_eq!(service(dir.path()).now(), spent(TODAY, 8, 5));
}

#[test]
fn what_can_not_be_written_counts_and_is_written_later() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("shared");
    fs::write(&dir, "in the way").unwrap();
    let own = service(&dir);
    own.add(Amount::new(7, 5));
    assert_eq!(own.now(), spent("", 7, 5));
    assert!(own.keep().is_err());
    assert!(own.starts(TODAY).is_err());
    fs::remove_file(&dir).unwrap();
    service(&dir).add(Amount::new(1, 1));
    assert_eq!(own.now(), spent("", 8, 6));
    own.keep().unwrap();
    assert_eq!(service(&dir).now(), spent("", 8, 6));
    assert_eq!(own.now(), spent("", 8, 6), "counted once");
}

/// On a full disk the lock works and the file can't be written. Each service
/// would spend up to the limit alone.
#[test]
fn what_the_others_can_not_hear_is_no_sure_count() {
    let dir = tempfile::tempdir().unwrap();
    let in_the_way = dir.path().join(format!("{SPEND_FILE}.new"));
    fs::create_dir(&in_the_way).unwrap();
    let own = service(dir.path());
    own.add(Amount::new(7, 5));
    assert_eq!(own.now(), spent("", 7, 5));
    assert!(own.sure().is_err());
    fs::remove_dir(&in_the_way).unwrap();
    assert_eq!(own.sure().unwrap(), spent("", 7, 5));
    assert_eq!(service(dir.path()).sure().unwrap(), spent("", 7, 5));
}

#[test]
fn days_are_dates() {
    for (days, date) in [
        (0, "1970-01-01"),
        (59, "1970-03-01"),
        (11_016, "2000-02-29"),
        (20_814, "2026-12-27"),
        (20_818, "2026-12-31"),
        (20_819, "2027-01-01"),
    ] {
        assert_eq!(utc_day(days), date);
    }
    assert!(is_day(&today()));
    assert!(!is_day("27/12/2026") && !is_day(""));
}

/// Tokens read again from a cache are kept apart, also on disk, and a file
/// from before they were counted still reads.
#[test]
fn cached_tokens_are_counted_apart() {
    let dir = tempfile::tempdir().unwrap();
    let one = service(dir.path());
    one.starts(TODAY).unwrap();
    let old = format!(r#"{{"day":"{TODAY}","tokens":7,"costMicros":5}}"#);
    fs::write(dir.path().join(SPEND_FILE), old).unwrap();
    assert_eq!(one.now(), spent(TODAY, 7, 5));

    let only_cached = Amount {
        cached_tokens: 90,
        ..Amount::default()
    };
    one.add(only_cached);
    let expected = Spent {
        cached_tokens: 90,
        ..spent(TODAY, 7, 5)
    };
    assert_eq!(service(dir.path()).now(), expected);
}
