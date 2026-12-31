//! Root can read everything, so these prove nothing when it runs them.

use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::time::Instant;

use super::super::tests::{Fixture, fixture, run_git};
use super::super::{AgentWorktree, Identity, WorktreeError, WorktreeStore};
use super::*;
use crate::git::Late;

fn set(path: &Path, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn identity() -> Identity {
    Identity {
        name: "t".to_owned(),
        email: "t@example.invalid".to_owned(),
    }
}

/// An agent with work in a new directory and in one of the project, both
/// closed with `mode`.
fn closed_agent(mode: u32) -> (Fixture, WorktreeStore, AgentWorktree) {
    let fx = fixture();
    fs::create_dir(fx.repo.join("src")).unwrap();
    fs::write(fx.repo.join("src/t.txt"), "one\n").unwrap();
    run_git(&fx.repo, &["add", "--all"]);
    run_git(&fx.repo, &["commit", "--quiet", "-m", "src"]);
    let store = WorktreeStore::open(&fx.repo, &fx.data).unwrap();
    let agent = store.create("claude").unwrap();
    fs::write(agent.path.join("src/t.txt"), "work\n").unwrap();
    fs::create_dir(agent.path.join("new")).unwrap();
    fs::write(agent.path.join("new/file"), "work\n").unwrap();
    for name in ["src", "new"] {
        set(&agent.path.join(name), mode);
    }
    (fx, store, agent)
}

#[test]
fn work_in_a_closed_directory_is_not_removed() {
    for mode in [0o000, 0o444, 0o300] {
        let (_fx, store, agent) = closed_agent(mode);
        let removed = store.remove(&agent.id, false);
        assert!(matches!(removed, Err(WorktreeError::Dirty(_))), "{mode:o}");
        assert!(store.clean(&agent).is_err());
        let text = fs::read_to_string(agent.path.join("new/file")).unwrap();
        assert_eq!(text, "work\n");
    }
}

#[test]
fn work_in_a_closed_directory_is_committed() {
    for mode in [0o000, 0o444, 0o300] {
        let (fx, store, agent) = closed_agent(mode);
        assert!(
            store
                .checkpoint(&agent.id, "m", &identity())
                .unwrap()
                .is_some()
        );
        for file in ["src/t.txt", "new/file"] {
            let name = format!("{}:{file}", agent.branch);
            assert_eq!(run_git(&fx.own(), &["show", &name]), "work", "{mode:o}");
        }
    }
}

#[test]
fn only_what_is_in_the_directory_is_opened() {
    let tmp = tempfile::tempdir().unwrap();
    let (outside, dir) = (tmp.path().join("outside"), tmp.path().join("dir"));
    fs::create_dir_all(dir.join("a/b")).unwrap();
    fs::create_dir(&outside).unwrap();
    for file in [outside.join("file"), dir.join("a/b/file")] {
        fs::write(&file, "x").unwrap();
        set(&file, 0o100);
    }
    set(&outside, 0o500);
    symlink(&outside, dir.join("a/b/link")).unwrap();
    symlink(outside.join("file"), dir.join("a/file")).unwrap();
    symlink(&outside, tmp.path().join("top")).unwrap();
    for closed in [dir.join("a/b"), dir.join("a"), dir.clone()] {
        set(&closed, 0o000);
    }

    open(&dir).unwrap();
    open(&tmp.path().join("top")).unwrap();

    assert_eq!(mode_of(&dir.join("a/b")), 0o700);
    assert_eq!(mode_of(&dir.join("a/b/file")), 0o500);
    assert_eq!(mode_of(&outside), 0o500);
    set(&outside, 0o700);
    assert_eq!(mode_of(&outside.join("file")), 0o100);
}

/// The link can't be deleted, and what it leads to is not touched.
#[test]
fn a_link_that_can_not_be_deleted_is_not_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let (outside, base) = (tmp.path().join("outside"), tmp.path().join("base"));
    fs::create_dir_all(outside.join("in")).unwrap();
    fs::create_dir(&base).unwrap();
    set(&outside.join("in"), 0o750);
    set(&outside, 0o750);
    symlink(&outside, base.join("link")).unwrap();
    set(&base, 0o500);
    let _ = delete(&base.join("link"));
    set(&base, 0o700);
    assert_eq!(mode_of(&outside), 0o750);
    assert_eq!(mode_of(&outside.join("in")), 0o750);
}

/// Makes `count` directories inside one another in `root`, with a file in the last.
fn deep(root: &Path, name: &str, count: usize) {
    use rustix::fs::{mkdirat, open};

    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut dir = open(root, flags, Mode::empty()).unwrap();
    for _ in 0..count {
        mkdirat(&dir, name, Mode::RWXU).unwrap();
        dir = openat(&dir, name, flags, Mode::empty()).unwrap();
    }
    let create = OFlags::WRONLY | OFlags::CREATE | OFlags::CLOEXEC;
    openat(&dir, "file", create, Mode::RUSR).unwrap();
}

/// Git can't open such a long path, and only warns.
#[test]
fn work_too_deep_for_git_is_not_removed() {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, &fx.data).unwrap();
    let agent = store.create("claude").unwrap();
    let name = "d".repeat(250);
    deep(&agent.path, &name, 18);
    assert!(store.remove(&agent.id, false).is_err());
    assert!(store.clean(&agent).is_err());
    assert!(agent.path.join(&name).exists());
    store.remove(&agent.id, true).unwrap();
    assert_eq!(fs::read_dir(store.base()).unwrap().count(), 0);
}

/// More of them than files this process may have open.
#[test]
fn a_very_deep_directory_with_a_closed_one_is_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("dir");
    fs::create_dir_all(dir.join(format!("{DEEP_PREFIX}1/taken"))).unwrap();
    deep(&dir, "d", 20_000);
    fs::create_dir_all(dir.join("closed/in")).unwrap();
    set(&dir.join("d/d/d"), 0o000);
    set(&dir.join("closed"), 0o000);
    delete(&dir).unwrap();
    assert!(!dir.exists());
}

#[test]
fn a_closed_file_is_committed() {
    let (fx, store, agent) = closed_agent(0o700);
    set(&agent.path.join("src/t.txt"), 0o000);
    set(&agent.path.join("new/file"), 0o000);
    store.checkpoint(&agent.id, "m", &identity()).unwrap();
    for file in ["src/t.txt", "new/file"] {
        let name = format!("{}:{file}", agent.branch);
        assert_eq!(run_git(&fx.own(), &["show", &name]), "work");
    }
}

/// Git does without its rules, as in a project of the user's.
#[test]
fn a_link_named_as_a_file_of_rules_stops_nothing() {
    let (_fx, store, agent) = closed_agent(0o700);
    symlink("nowhere", agent.path.join("new/.gitignore")).unwrap();
    assert!(
        store
            .checkpoint(&agent.id, "m", &identity())
            .unwrap()
            .is_some()
    );
    assert!(!store.is_dirty(&agent).unwrap());
}

#[test]
fn only_errors_of_the_system_are_errors() {
    let said = "warning: could not open directory 'a/': File name too long\n\
        src/t.txt: Permission denied\n\
        warning: unable to access 'a/.gitignore': Permission denied\n\
        warning: could not open directory 'a/': No such file or directory\n\
        warning: in the working copy of 'a', LF will be replaced by CRLF\n\
        x is not a valid attribute name: .gitattributes:1\n";
    let found: Vec<_> = errors(said).collect();
    assert_eq!(found, said.lines().take(4).collect::<Vec<_>>());
}

/// Git never looks into a repository inside the worktree, nor says so.
#[test]
fn work_in_a_nested_repository_is_not_removed() {
    let hide: [fn(&Path); 3] = [
        |_| {},
        |nested| fs::rename(nested.join(".git"), nested.join("moved")).unwrap(),
        |nested| set(nested, 0o000),
    ];
    for hide in hide {
        let (_fx, store, agent) = closed_agent(0o700);
        let nested = agent.path.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("file"), "x").unwrap();
        run_git(&nested, &["init", "--quiet"]);
        run_git(&nested, &["add", "--all"]);
        run_git(&nested, &["commit", "--quiet", "-m", "nested"]);
        store.checkpoint(&agent.id, "m", &identity()).unwrap();
        fs::write(nested.join("new"), "work").unwrap();
        hide(&nested);
        let removed = store.remove(&agent.id, false);
        assert!(matches!(removed, Err(WorktreeError::Dirty(_))));
        assert!(nested.exists());
    }
}

/// A test could hide them there from the next proof.
#[test]
fn a_scratch_worktree_keeps_no_file_in_a_closed_directory() {
    let (fx, store, _agent) = closed_agent(0o700);
    let dir = fx.data.join("scratch");
    for mode in [0o000, 0o300, 0o500] {
        store
            .prepare_scratch(&dir, &store.head().unwrap(), None)
            .unwrap();
        fs::write(dir.join("src/planted"), "x").unwrap();
        set(&dir.join("src"), mode);
        store
            .prepare_scratch(&dir, &store.head().unwrap(), None)
            .unwrap();
        assert!(!dir.join("src/planted").exists(), "{mode:o}");
        assert!(dir.join("src/t.txt").exists());
    }
}

/// What git says of a directory has its name, which the agent chose.
#[test]
fn no_name_hides_work() {
    let gone = "a: No such file or directory\nx";
    let rules = "a: No such file or directory\nwarning: unable to access 'x";
    let long = "d".repeat(250);
    for (top, name, count) in [(gone, &*long, 18), (rules, "d", MAX_DEPTH + 10)] {
        let fx = fixture();
        let store = WorktreeStore::open(&fx.repo, &fx.data).unwrap();
        let agent = store.create("claude").unwrap();
        let top = agent.path.join(top);
        fs::create_dir(&top).unwrap();
        deep(&top, name, count);
        if count > MAX_DEPTH {
            set(&top.join(vec!["d"; count].join("/")), 0o000);
        }
        assert!(store.remove(&agent.id, false).is_err());
        assert!(top.exists());
        // Only root can read all of it.
        let made = store.checkpoint(&agent.id, "m", &identity());
        assert!(!matches!(made, Ok(None)));
    }
}

/// Its rules can be what makes a file count.
#[test]
fn work_that_only_a_closed_file_of_rules_shows_is_not_removed() {
    for count in [1, MAX_DEPTH + 10] {
        let (_fx, store, agent) = closed_agent(0o700);
        let rules = "*.log\n.gitignore\n!/.gitignore\n";
        fs::write(agent.path.join(".gitignore"), rules).unwrap();
        store.checkpoint(&agent.id, "m", &identity()).unwrap();
        let own = store.common_dir().to_string_lossy();
        run_git(
            &store.repo_root,
            &["pull", "--quiet", "--ff-only", &own, &agent.branch],
        );
        deep(&agent.path, "d", count);
        let last = agent.path.join(vec!["d"; count].join("/"));
        fs::remove_file(last.join("file")).unwrap();
        fs::write(last.join("keep.log"), "work").unwrap();
        fs::write(last.join(".gitignore"), "!keep.log").unwrap();
        set(&last.join(".gitignore"), 0o000);
        assert!(store.remove(&agent.id, false).is_err());
        assert!(last.join("keep.log").exists());
    }
}

#[test]
fn two_can_delete_the_same_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("dir");
    fs::create_dir(&dir).unwrap();
    deep(&dir, "d", MAX_DEPTH * 3);
    for number in 0..200 {
        fs::create_dir_all(dir.join(format!("{number}/a/b"))).unwrap();
        fs::write(dir.join(format!("{number}/a/file")), "x").unwrap();
    }
    std::thread::scope(|scope| {
        let all = [(); 4].map(|()| scope.spawn(|| delete(&dir)));
        for one in all {
            one.join().unwrap().unwrap();
        }
    });
    assert!(!dir.exists());
}

/// Git goes on without such rules at once, so the tree needs not be opened.
#[test]
fn a_link_named_as_a_file_of_rules_stops_no_deep_tree() {
    let (_fx, store, agent) = closed_agent(0o700);
    deep(&agent.path, "d", MAX_DEPTH + 10);
    symlink("nowhere", agent.path.join(".gitignore")).unwrap();
    symlink(".gitignore", agent.path.join("new/.gitignore")).unwrap();
    let made = store.checkpoint(&agent.id, "m", &identity()).unwrap();
    assert!(made.is_some() && !store.is_dirty(&agent).unwrap());
}

/// The agent closes a directory again each time it was opened.
#[test]
fn what_git_says_of_a_name_excuses_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let texts = [
        "warning: could not open directory 'x: No such file or directory\n\
         warning: unable to access '/': Permission denied\n",
        "warning: could not open directory 'x': No such file or directory\n\
         /': Permission denied\n",
        "warning: could not open directory 'x\n\
         warning: unable to access 'a': Too many levels of symbolic links\n\
         /': Permission denied\n",
    ];
    for text in texts {
        let read = reading_all(tmp.path(), || Ok((Vec::new(), text.to_owned())));
        assert!(read.is_err(), "{text}");
    }
    let texts = [
        "warning: unable to access '/home/a/.config/git/ignore': Permission denied\n",
        "warning: could not open directory 'gone/': No such file or directory\n",
    ];
    for text in texts {
        reading_all(tmp.path(), || Ok((Vec::new(), text.to_owned()))).unwrap();
    }
}

/// Such as another user's, which git has no need to read.
#[test]
fn what_can_not_be_opened_stops_nothing_that_git_can_read() {
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("work");
    for name in ["a\nb", "z\nz"] {
        fs::create_dir(tmp.path().join(name)).unwrap();
    }
    fs::create_dir(&work).unwrap();
    set(&work, 0o000);
    let closed = || Ok((Vec::new(), "work: Permission denied\n".to_owned()));
    let read = reading_all(tmp.path(), || match mode_of(&work) {
        0 => closed(),
        _ => Ok((b"all".to_vec(), String::new())),
    });
    assert_eq!(read.unwrap(), b"all");
    // Without its end, which git cuts off when it is too long.
    let cut = || Ok((Vec::new(), format!("{NO_RULES}{}", "d".repeat(4000))));
    assert!(reading_all(tmp.path(), cut).is_err());
}

/// A build can still run there.
#[test]
fn files_that_come_and_go_stop_nothing() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let (_fx, store, agent) = closed_agent(0o700);
    // Makes git say each time that it could not read something.
    symlink("nowhere", agent.path.join(".gitignore")).unwrap();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                for number in 0..20 {
                    let dir = agent.path.join(format!("t{number}"));
                    fs::create_dir(&dir).unwrap();
                    fs::write(dir.join("file"), "x").unwrap();
                    fs::remove_dir_all(dir).unwrap();
                }
            }
        });
        let failed = (0..30).filter_map(|_| store.changed_paths(&agent.id).err());
        let failed = failed.map(|err| err.to_string()).collect::<Vec<_>>();
        stop.store(true, Ordering::Relaxed);
        assert!(failed.is_empty(), "{failed:?}");
    });
}

#[test]
fn what_a_link_names_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let (tree, other) = (tmp.path().join("tree"), tmp.path().join("other"));
    fs::create_dir_all(tree.join("in")).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(other.join("file"), "x").unwrap();
    symlink(&other, tree.join("in/link")).unwrap();
    symlink(&other, tmp.path().join("link")).unwrap();
    for path in ["tree", "link", "missing"] {
        delete(&tmp.path().join(path)).unwrap();
        assert!(!tmp.path().join(path).exists());
    }
    delete(&other.join("file")).unwrap();
    assert!(other.exists() && !other.join("file").exists());
}

/// An agent that is stopped has programs that still end while its directory
/// goes. This one swaps a directory for a link all the time.
#[cfg(target_os = "linux")]
#[test]
fn what_a_program_puts_there_meanwhile_is_not_followed() {
    use rustix::fs::{RenameFlags, renameat_with};
    use std::sync::atomic::{AtomicBool, Ordering};

    const FILES: usize = 50;
    let tmp = tempfile::tempdir().unwrap();
    let [tree, spare, other] = ["tree", "spare", "other"].map(|name| tmp.path().join(name));
    let place = tree.join("in");
    fs::create_dir(&other).unwrap();
    for file in 0..FILES {
        fs::write(other.join(file.to_string()), "x").unwrap();
    }
    symlink(&other, &spare).unwrap();
    let ended = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !ended.load(Ordering::Relaxed) {
                let _ = renameat_with(CWD, &spare, CWD, &place, RenameFlags::EXCHANGE);
            }
        });
        for _ in 0..5_000 {
            let _ = fs::create_dir_all(&place);
            let _ = delete(&tree);
        }
        ended.store(true, Ordering::Relaxed);
    });
    assert_eq!(fs::read_dir(&other).unwrap().count(), FILES);
}

/// Whatever is found first, opening or giving rights never goes through a link.
#[test]
fn a_link_is_never_entered() {
    let tmp = tempfile::tempdir().unwrap();
    let (other, link) = (tmp.path().join("other"), tmp.path().join("link"));
    fs::create_dir(&other).unwrap();
    set(&other, 0o500);
    symlink(&other, &link).unwrap();
    assert!(enter(CWD, &link).is_err());
    let _ = give(CWD, &link, FileType::Directory, DIR_RIGHTS);
    assert_eq!(mode_of(&other), 0o500);
}

/// A program that is about to end still writes, deep in the directory.
#[test]
fn what_is_written_late_goes_too() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("dir");
    let deep = dir.join("a/b/c");
    fs::create_dir_all(&deep).unwrap();
    let inside = fs::File::open(&deep).unwrap();
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let ends = Instant::now() + LATE_PAUSE * 5;
            while Instant::now() < ends {
                let _ = rustix::fs::mkdirat(&inside, "late", DIR_RIGHTS);
            }
        });
        delete(&dir).unwrap();
        writer.join().unwrap();
    });
    assert!(!dir.exists());
}

/// Why: each try could wait as long again.
#[test]
fn a_git_that_was_stopped_is_not_tried_again() {
    let tmp = tempfile::tempdir().unwrap();
    let tries = std::cell::Cell::new(0);
    let read = reading_all(tmp.path(), || {
        tries.set(tries.get() + 1);
        let (command, why) = ("add".to_owned(), Late::Still);
        Err(GitError::Late { command, why }.into())
    });
    assert!(read.is_err());
    assert_eq!(tries.get(), 1);
}
