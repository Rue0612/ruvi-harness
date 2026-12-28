//! The shim holds only what the harness wrote, and refuses layouts it cannot
//! serve safely.

use std::fs;

use super::{ALTERNATES_FILE, ShimError, prepare};

/// The shim names the canonical objects directory in its alternates file and
/// holds the fixed `HEAD` and `config`; preparing it twice gives the same
/// directory (one shim per repository).
#[test]
fn writes_alternates_and_is_idempotent() {
    let root = tempfile::tempdir().expect("temp dir");
    let repo = tempfile::tempdir().expect("temp dir");
    let objects = repo.path().join("objects");
    fs::create_dir(&objects).expect("objects dir");

    let (shim, canonical) = prepare(&root.path().join("shims"), &objects, &[]).expect("shim");
    let alternates = fs::read_to_string(shim.join("objects/info/alternates")).expect("read");
    assert_eq!(alternates, format!("{}\n", canonical[0].display()));
    assert!(
        fs::read_to_string(shim.join("config"))
            .expect("config")
            .contains("bare = true")
    );
    assert!(shim.join("HEAD").is_file());
    assert!(shim.join("refs").is_dir());

    let (again, _) = prepare(&root.path().join("shims"), &objects, &[]).expect("shim again");
    assert_eq!(again, shim);
}

/// A repository with its own alternates borrows objects from elsewhere; the
/// confined reader could not read them, so the shim refuses it up front.
#[test]
fn refuses_nested_alternates() {
    let root = tempfile::tempdir().expect("temp dir");
    let repo = tempfile::tempdir().expect("temp dir");
    let objects = repo.path().join("objects");
    fs::create_dir_all(objects.join("info")).expect("info dir");
    fs::write(objects.join(ALTERNATES_FILE), "/elsewhere\n").expect("alternates");
    let err = prepare(root.path(), &objects, &[]).expect_err("nested alternates");
    assert!(matches!(err, ShimError::NestedAlternates(_)), "{err}");
}

/// A missing objects directory is an error, not an empty shim.
#[test]
fn refuses_missing_objects_dir() {
    let root = tempfile::tempdir().expect("temp dir");
    let err = prepare(root.path(), &root.path().join("absent"), &[]).expect_err("missing");
    assert!(matches!(err, ShimError::NotADirectory(_)), "{err}");
}

/// A newline in the path would split the alternates line into two entries
/// (the second one chosen by whoever named the directory).
#[cfg(unix)]
#[test]
fn refuses_newline_in_path() {
    let root = tempfile::tempdir().expect("temp dir");
    let repo = tempfile::tempdir().expect("temp dir");
    let objects = repo.path().join("obj\n/etc");
    fs::create_dir_all(&objects).expect("objects dir");
    let err = prepare(root.path(), &objects, &[]).expect_err("newline");
    assert!(matches!(err, ShimError::UnsupportedPath(_)), "{err}");
}

/// A repository that the daemon made may borrow from the one it names, and
/// from no other: that one can't borrow in turn.
#[test]
fn a_lender_is_named_and_borrows_from_none() {
    let root = tempfile::tempdir().expect("temp dir");
    let (own, lender) = (root.path().join("own"), root.path().join("lender"));
    for dir in [&own, &lender] {
        fs::create_dir_all(dir.join("info")).expect("info dir");
    }
    fs::write(own.join(ALTERNATES_FILE), "/lender\n").expect("alternates");
    let shims = root.path().join("shims");
    let (shim, named) = prepare(&shims, &own, std::slice::from_ref(&lender)).expect("shim");
    let alternates = fs::read_to_string(shim.join("objects/info/alternates")).expect("read");
    let lines: Vec<String> = named.iter().map(|dir| dir.display().to_string()).collect();
    assert_eq!(alternates.lines().collect::<Vec<_>>(), lines);
    assert_eq!(lines.len(), 2);

    fs::write(lender.join(ALTERNATES_FILE), "/elsewhere\n").expect("alternates");
    let err = prepare(&shims, &own, std::slice::from_ref(&lender)).expect_err("nested alternates");
    assert!(matches!(err, ShimError::NestedAlternates(_)), "{err}");
}

/// Agents that start together prepare the same shim at the same time, and
/// none takes the file another is still writing.
#[test]
fn many_can_prepare_the_same_shim_at_once() {
    const WRITERS: usize = 8;
    const TIMES: usize = 20;
    let root = tempfile::tempdir().expect("temp dir");
    let repo = tempfile::tempdir().expect("temp dir");
    let objects = repo.path().join("objects");
    fs::create_dir(&objects).expect("objects dir");
    let shims = root.path().join("shims");

    std::thread::scope(|scope| {
        for _ in 0..WRITERS {
            scope.spawn(|| {
                for _ in 0..TIMES {
                    prepare(&shims, &objects, &[]).expect("shim");
                }
            });
        }
    });
    let (shim, _) = prepare(&shims, &objects, &[]).expect("shim");
    let left = fs::read_dir(&shim).expect("shim dir").count();
    assert_eq!(left, 4, "HEAD, config, objects and refs, and no `.tmp`");
}
