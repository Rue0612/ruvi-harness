use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

#[test]
fn only_images_are_copied_and_the_last_ones_replace_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (image, secret) = (dir.path().join("a.png"), dir.path().join("b.png"));
    fs::write(&image, PNG).unwrap();
    fs::write(&secret, "TOKEN=abc").unwrap();
    let copies = dir.path().join("home").join(IMAGES_DIR);
    fs::create_dir(dir.path().join("home")).unwrap();
    let first = copy_in(&copies, &[image.clone(), image.clone()]).unwrap();
    assert_eq!(first.len(), 2);
    let mode = fs::metadata(&first[0]).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o400);
    assert!(copy_in(&copies, &[image.clone(), secret]).is_err());
    let second = copy_in(&copies, std::slice::from_ref(&image)).unwrap();
    assert_eq!(second, [copies.join("1.png")]);
    assert!(!copies.join("2.png").exists());
}

#[test]
fn a_new_or_changed_image_was_made_and_a_link_was_not() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("old.png"), PNG).unwrap();
    let (before, snapshot_opens) = open_trace::capture(|| snapshot(root, &["old.png".to_owned()]));
    assert_eq!(snapshot_opens, 0, "snapshot must not open any files");
    fs::write(root.join("new.png"), PNG).unwrap();
    fs::write(root.join("note.txt"), "text").unwrap();
    std::os::unix::fs::symlink(root.join("new.png"), root.join("link.png")).unwrap();
    let names = ["old.png", "new.png", "note.txt", "link.png"].map(str::to_owned);
    let (made, post_opens) = open_trace::capture(|| made_among(root, &before, &names));
    assert_eq!(made, [root.join("new.png")]);
    // Only `new.png` and `note.txt` are new regular files; `old.png` and `link.png` are skipped.
    assert_eq!(post_opens, 2);
}

#[test]
fn unchanged_dirty_files_are_not_opened_and_extensionless_png_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut changed = Vec::new();
    for i in 0..20 {
        let name = format!("dirty_{i}.rs");
        fs::write(root.join(&name), format!("fn f{i}() {{}}\n")).unwrap();
        changed.push(name);
    }
    let (before, pre_opens) = open_trace::capture(|| snapshot(root, &changed));
    assert_eq!(pre_opens, 0);

    // No new files: 0 opens.
    let (none, zero_opens) = open_trace::capture(|| made_among(root, &before, &changed));
    assert_eq!(none, [] as [PathBuf; 0]);
    assert_eq!(zero_opens, 0);

    // One newly created extensionless PNG: only that file is opened.
    fs::write(root.join("chart"), PNG).unwrap();
    changed.push("chart".to_owned());
    let (found, opens) = open_trace::capture(|| made_among(root, &before, &changed));
    assert_eq!(found, [root.join("chart")]);
    assert_eq!(opens, 1);
}

#[test]
fn stops_opening_after_max_images_are_found() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut names = Vec::new();
    for i in 0..12 {
        let name = format!("img_{i:02}.png");
        fs::write(root.join(&name), PNG).unwrap();
        names.push(name);
    }
    let (found, opens) = open_trace::capture(|| made_among(root, &BTreeSet::new(), &names));
    assert_eq!(found.len(), MAX_IMAGES);
    assert_eq!(opens, MAX_IMAGES);
}

/// The agent can still write in its worktree while its images are looked for.
#[test]
fn an_image_swapped_for_a_pipe_never_makes_the_turn_wait() {
    const LOOKS: usize = 100_000;
    const LIMIT: Duration = Duration::from_secs(30);

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let [image, pipe, shown] = ["image", "pipe", "a.png"].map(|name| root.join(name));
    fs::write(&image, PNG).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    fs::hard_link(&image, &shown).unwrap();

    let done = Arc::new(AtomicBool::new(false));
    let swapping = std::thread::spawn({
        let (done, next) = (Arc::clone(&done), root.join("next"));
        move || {
            while !done.load(Ordering::Relaxed) {
                for file in [&pipe, &image] {
                    fs::hard_link(file, &next).unwrap();
                    fs::rename(&next, &shown).unwrap();
                }
            }
        }
    });
    let (tx, looked) = mpsc::channel();
    std::thread::spawn(move || {
        let before = BTreeSet::new();
        for _ in 0..LOOKS {
            let _ = made_among(&root, &before, &["a.png".to_owned()]);
        }
        tx.send(())
    });
    let looked = looked.recv_timeout(LIMIT);
    done.store(true, Ordering::Relaxed);
    swapping.join().unwrap();
    looked.expect("a look waits for the pipe");
}
