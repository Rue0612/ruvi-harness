//! What the daemon keeps of code that went to a pull request, without the
//! sandboxes that join files.

use serde_json::{Value, json};

use super::*;
use crate::test_agent::{Fixture, ID, fixture, git};

const OLD: &str = "a\nb\n";
const SENT: &str = "a\nB\n";

fn sent(files: &Value) -> Value {
    json!({ "branch": "ruvi/count-better", "commit": "c".repeat(40), "ticket": "t-1", "files": files })
}

/// Keeps `pull_request` as the end of a review does.
fn keep(fx: &Fixture, pull_request: &Value) {
    let head = git(&fx.repo, &["rev-parse", "HEAD"]);
    let params = json!({ "head": head, "pullRequest": pull_request });
    fx.call("chat/reviewed", &params).unwrap();
}

fn waiting(fx: &Fixture) -> Value {
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    json!(fx.sup.sent_not_here(&store, ID))
}

fn with_worktree() -> Fixture {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    store.get_or_remake(ID, || store.head()).unwrap();
    fx
}

/// The next Ruvi, or the next daemon, still knows the pull request of a chat.
/// Another review's end that says nothing of it changes nothing.
#[test]
fn a_chats_pull_request_is_kept_until_the_folder_has_the_code() {
    let fx = with_worktree();
    std::fs::write(fx.repo.join("a.rs"), OLD).unwrap();
    let files = json!([
        { "path": "a.rs", "before": OLD, "after": SENT },
        { "path": "new.rs", "before": null, "after": "new\n" },
        { "path": "gone.rs", "before": "old\n", "after": null },
    ]);
    assert_eq!(waiting(&fx), Value::Null);
    keep(&fx, &sent(&files));
    let head = git(&fx.repo, &["rev-parse", "HEAD"]);
    fx.call("chat/reviewed", &json!({ "head": head })).unwrap();
    // `gone.rs` is not in the folder, as in the pull request.
    let left = json!([files[0], files[1]]);
    assert_eq!(waiting(&fx), sent(&left));

    // Merged and pulled.
    std::fs::write(fx.repo.join("a.rs"), SENT).unwrap();
    assert_eq!(waiting(&fx), sent(&json!([files[1]])));
    std::fs::write(fx.repo.join("new.rs"), "new\n").unwrap();
    // Told once that nothing is left, so that Ruvi forgets it too.
    assert_eq!(waiting(&fx), sent(&json!([])));
    assert_eq!(waiting(&fx), Value::Null);
    // What the user does to those files later is their own change.
    std::fs::write(fx.repo.join("a.rs"), OLD).unwrap();
    assert_eq!(waiting(&fx), Value::Null);
}

/// A file outside the project is never read, whatever a client says.
#[test]
fn a_path_out_of_the_project_is_not_read() {
    let fx = with_worktree();
    std::fs::write(fx.tmp.path().join("outside"), SENT).unwrap();
    let files = json!([{ "path": "../outside", "before": OLD, "after": SENT }]);
    keep(&fx, &sent(&files));
    assert_eq!(waiting(&fx), sent(&files));
}

/// What is in the file's place can't make the service wait or fill its memory.
#[cfg(unix)]
#[test]
fn only_a_plain_file_of_a_reviews_size_is_read() {
    use rustix::fs::{CWD, FileType, Mode, mknodat};
    let fx = with_worktree();
    let pipe = fx.repo.join("pipe.rs");
    mknodat(CWD, &pipe, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
    let large = std::fs::File::create(fx.repo.join("large.rs")).unwrap();
    large.set_len(MAX_REVIEW_BYTES as u64 + 1).unwrap();
    let files = json!([
        { "path": "large.rs", "before": OLD, "after": SENT },
        { "path": "pipe.rs", "before": OLD, "after": SENT },
    ]);
    keep(&fx, &sent(&files));
    assert_eq!(waiting(&fx), sent(&files));
}

/// It goes with the chat.
#[test]
fn deleting_the_chat_deletes_it() {
    let fx = with_worktree();
    keep(
        &fx,
        &sent(&json!([{ "path": "a.rs", "before": null, "after": SENT }])),
    );
    fx.call("chat/delete", &Value::Null).unwrap();
    assert_eq!(waiting(&fx), Value::Null);
}
