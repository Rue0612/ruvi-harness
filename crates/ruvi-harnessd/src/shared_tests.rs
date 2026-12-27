use std::os::unix::fs::symlink;
use std::thread;

use super::*;

const NAME: &str = "value.json";
const SERVICES: usize = 4;
const CHANGES: usize = 25;

fn value(dir: &Path) -> SharedValue<usize> {
    SharedValue::new(&SharedDir::new(dir), NAME)
}

/// Each `SharedValue` here is another service: they share only the file.
#[test]
fn no_change_of_another_service_is_lost() {
    let tmp = tempfile::tempdir().unwrap();
    thread::scope(|scope| {
        for _ in 0..SERVICES {
            scope.spawn(|| {
                let value = value(tmp.path());
                for _ in 0..CHANGES {
                    value.change(|n| *n += 1).unwrap();
                }
            });
        }
    });
    assert_eq!(value(tmp.path()).get(), SERVICES * CHANGES);
}

#[test]
fn a_change_reaches_the_others_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let (here, there) = (value(tmp.path()), value(tmp.path()));
    assert_eq!(there.get(), 0);
    here.change(|n| *n = 7).unwrap();
    assert_eq!(there.get(), 7);
}

#[test]
fn a_damaged_file_says_what_it_said_last() {
    let tmp = tempfile::tempdir().unwrap();
    let value = value(tmp.path());
    value.change(|n| *n = 7).unwrap();
    let too_long = "7".repeat(usize::try_from(MAX_BYTES).unwrap() + 1);
    for damaged in ["{", "", &too_long] {
        fs::write(tmp.path().join(NAME), damaged).unwrap();
        assert_eq!(value.get(), 7);
    }
    // One that never read it can't tell, and leaves it alone.
    let new = super::tests::value(tmp.path());
    let why = new.sure().unwrap_err().to_string();
    assert!(why.contains(NAME) && why.contains("delete it"), "{why}");
    assert!(new.change(|n| *n += 1).is_err());

    assert_eq!(value.sure().unwrap(), 7);
    value.change(|n| *n += 1).unwrap();
    assert_eq!(new.sure().unwrap(), 8);
}

/// A service that was taken over can put anything here.
#[test]
fn nothing_goes_through_a_link_or_waits_for_a_pipe() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("shared");
    let own = tmp.path().join("own.txt");
    fs::create_dir(&dir).unwrap();
    fs::write(&own, "5").unwrap();
    symlink(&own, dir.join(NAME)).unwrap();
    symlink(&own, dir.join(format!("{NAME}{NEW_SUFFIX}"))).unwrap();
    let linked = value(&dir);
    assert_eq!(linked.get(), 0);
    assert!(linked.change(|n| *n = 9).is_err());
    fs::remove_file(dir.join(NAME)).unwrap();
    linked.change(|n| *n = 9).unwrap();
    assert_eq!(fs::read_to_string(&own).unwrap(), "5");
    assert_eq!(linked.get(), 9);

    fs::remove_file(dir.join(LOCK_FILE)).unwrap();
    symlink(&own, dir.join(LOCK_FILE)).unwrap();
    assert!(linked.change(|n| *n = 1).is_err());

    #[cfg(target_os = "linux")]
    {
        fs::remove_file(dir.join(NAME)).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(dir.join(NAME))
            .status();
        assert!(made.unwrap().success());
        assert_eq!(linked.get(), 9);
    }
}

/// Two would write at once if a deleted lock still counted.
#[test]
fn a_deleted_lock_lets_only_one_change() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = SharedDir::new(tmp.path());
    let held = dir.change().unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    let waits = dir.clone();
    let waiting = thread::spawn(move || {
        let _changing = waits.change().unwrap();
        tell.send(()).unwrap();
    });
    // It waits on the old file, which goes. It must not take that one.
    thread::sleep(Duration::from_millis(100));
    fs::remove_file(tmp.path().join(LOCK_FILE)).unwrap();
    let next = dir.change().unwrap();
    drop(held);
    assert!(told.recv_timeout(Duration::from_millis(200)).is_err());
    drop(next);
    waiting.join().unwrap();
}
