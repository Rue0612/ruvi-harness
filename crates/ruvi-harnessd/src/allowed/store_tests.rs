use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;
use std::time::Duration;

use super::*;

const SCRIPT: &str = "./gen.sh now";
const NOTHING: [Allowed; 0] = [];
const UNCHANGED: [&str; 0] = [];

struct Fixture {
    tmp: tempfile::TempDir,
    store: AllowedCommands,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("worktree")).unwrap();
        fs::write(tmp.path().join("worktree/gen.sh"), "one\n").unwrap();
        let store = AllowedCommands::new(tmp.path());
        Self { tmp, store }
    }

    fn worktree(&self) -> PathBuf {
        self.tmp.path().join("worktree")
    }

    fn allow(&self, text: &str) -> Result<(), AllowError> {
        self.store.allow(
            Path::new("/project"),
            text,
            &self.worktree(),
            SystemTime::now(),
        )
    }

    fn list(&self) -> Vec<Allowed> {
        self.store.list(Path::new("/project")).unwrap()
    }

    fn texts(&self) -> Vec<String> {
        let list = self.list();
        list.iter()
            .map(|one| one.command().text().to_owned())
            .collect()
    }

    /// The file on disk.
    fn file(&self) -> PathBuf {
        let dir = self.tmp.path().join(ALLOWED_DIR);
        let mut files = fs::read_dir(dir).unwrap();
        files.next().unwrap().unwrap().path()
    }
}

#[test]
fn a_command_stays_until_the_user_removes_it_and_only_in_its_project() {
    let fx = Fixture::new();
    assert_eq!(fx.list(), NOTHING);
    fx.allow(SCRIPT).unwrap();
    fx.allow("typos docs").unwrap();
    assert_eq!(fx.texts(), [SCRIPT, "typos docs"]);
    let again = AllowedCommands::new(fx.tmp.path());
    assert_eq!(again.list(Path::new("/project")).unwrap(), fx.list());
    assert_eq!(again.list(Path::new("/other/project")).unwrap(), NOTHING);
    let rights = fs::metadata(fx.file()).unwrap().permissions().mode();
    assert_eq!(rights & 0o077, 0, "only the user reads it");

    fx.store.remove(Path::new("/project"), SCRIPT).unwrap();
    assert_eq!(fx.texts(), ["typos docs"]);
}

/// Allowing it again takes the files as they are now, and no second line.
#[test]
fn the_same_command_is_there_once() {
    let fx = Fixture::new();
    fx.allow(SCRIPT).unwrap();
    fs::write(fx.worktree().join("gen.sh"), "two\n").unwrap();
    assert_eq!(fx.list()[0].changed_in(&fx.worktree()), ["gen.sh"]);
    fx.allow("./gen.sh  'now'").unwrap();
    assert_eq!(fx.texts(), ["./gen.sh  'now'"]);
    assert_eq!(fx.list()[0].changed_in(&fx.worktree()), UNCHANGED);
}

/// Whatever takes the place of a named file, or appears where there was
/// none, is a change.
#[test]
fn any_change_of_a_named_file_is_seen() {
    let fx = Fixture::new();
    let (root, script) = (fx.worktree(), fx.worktree().join("gen.sh"));
    fx.allow(SCRIPT).unwrap();
    let allowed = fx.list().remove(0);
    let changed = || allowed.changed_in(&root);
    assert_eq!(changed(), UNCHANGED);

    fs::remove_file(&script).unwrap();
    assert_eq!(changed(), ["gen.sh"], "gone");
    fs::create_dir(&script).unwrap();
    assert_eq!(changed(), ["gen.sh"], "a directory");
    fs::remove_dir(&script).unwrap();
    fs::write(root.join("same"), "one\n").unwrap();
    symlink("same", &script).unwrap();
    assert_eq!(changed(), ["gen.sh"], "a link to the same text");
    fs::remove_file(&script).unwrap();
    fs::write(&script, [0xff]).unwrap();
    assert_eq!(changed(), ["gen.sh"], "not a text");
    fs::write(&script, "one\n").unwrap();
    assert_eq!(changed(), UNCHANGED, "what the user allowed is back");
    fs::write(root.join("now"), "").unwrap();
    assert_eq!(changed(), ["now"], "a file where there was none");
}

#[test]
fn only_what_can_be_watched_is_allowed() {
    let fx = Fixture::new();
    symlink("gen.sh", fx.worktree().join("link.sh")).unwrap();
    fs::create_dir(fx.worktree().join("dir")).unwrap();
    let refused = |text: &str| fx.allow(text).unwrap_err();
    assert!(matches!(refused("a | b"), AllowError::Command(_)));
    assert!(matches!(refused("sh link.sh"), AllowError::File { .. }));
    for program in ["./missing.sh", "./dir", "./"] {
        assert!(
            matches!(refused(program), AllowError::NoProgram(_)),
            "{program}"
        );
    }
    assert_eq!(fx.list(), NOTHING, "nothing is written then");
}

#[test]
fn the_list_has_a_limit() {
    let fx = Fixture::new();
    let most = usize::try_from(crate::allowed::files::MAX_FILE_BYTES).unwrap();
    // Each byte takes six in the file.
    fs::write(fx.worktree().join("gen.sh"), "\u{1}".repeat(most)).unwrap();
    let full = (0..MAX_LIST_BYTES / most).find_map(|n| fx.allow(&format!("sh gen.sh {n}")).err());
    assert!(matches!(full, Some(AllowError::Full)), "{full:?}");
    assert!(!fx.list().is_empty(), "the others still count");
}

/// Nothing runs from a file that isn't whole, is another project's or was
/// written by hand, with a command that would be refused today.
#[test]
fn a_damaged_list_allows_nothing() {
    let fx = Fixture::new();
    fx.allow(SCRIPT).unwrap();
    let file = fx.file();
    let good = fs::read_to_string(&file).unwrap();
    let bad = [
        good[..good.len() - 2].to_owned(),
        good.replace("/project", "/other"),
        good.replace(SCRIPT, "./gen.sh now | sh"),
        good.replace(SCRIPT, "./gen.sh other"),
        good.replace("\"gen.sh\"", "\"/etc/passwd\""),
    ];
    for text in bad {
        assert_ne!(text, good);
        fs::write(&file, &text).unwrap();
        assert!(fx.store.list(Path::new("/project")).is_err(), "{text}");
        assert!(
            fx.allow("typos docs").is_err(),
            "never written over: {text}"
        );
    }
}

#[test]
fn it_says_since_when() {
    let fx = Fixture::new();
    let day = SystemTime::UNIX_EPOCH + Duration::from_secs(86_400);
    let store = &fx.store;
    store
        .allow(Path::new("/project"), "typos", &fx.worktree(), day)
        .unwrap();
    assert_eq!(fx.list()[0].since(), day);
}
