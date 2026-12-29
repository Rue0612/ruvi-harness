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
    let before = images_among(root, &["old.png".to_owned()]);
    fs::write(root.join("new.png"), PNG).unwrap();
    fs::write(root.join("note.txt"), "text").unwrap();
    std::os::unix::fs::symlink(root.join("new.png"), root.join("link.png")).unwrap();
    let names = ["old.png", "new.png", "note.txt", "link.png"].map(str::to_owned);
    let after = images_among(root, &names);
    assert_eq!(made(&before, after), [root.join("new.png")]);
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
        for _ in 0..LOOKS {
            images_among(&root, &["a.png".to_owned()]);
        }
        tx.send(())
    });
    let looked = looked.recv_timeout(LIMIT);
    done.store(true, Ordering::Relaxed);
    swapping.join().unwrap();
    looked.expect("a look waits for the pipe");
}
