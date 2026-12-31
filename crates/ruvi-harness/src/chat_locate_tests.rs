//! Which agents a chat may open on.

use super::locate::is_running;
use super::*;
use std::path::Path;

/// Only a running agent of this project, in this worktree, can chat.
#[test]
fn is_running_matches_the_id_and_the_worktree() {
    let list = json!({ "agents": [
        { "id": "a-1", "worktree": "/other/a-1" },
        { "id": "b-1", "worktree": "/wt/b-1" },
    ] });
    assert!(is_running(&list, "b-1", Path::new("/wt/b-1")));
    assert!(!is_running(&list, "a-1", Path::new("/wt/a-1")));
    assert!(!is_running(&json!({}), "b-1", Path::new("/wt/b-1")));
}

fn worktree_reply(request: &Value, writer: &mut UnixStream) {
    assert_eq!(request["method"], "worktree/get");
    let worktree = json!({ "id": ID, "path": "/wt/a-1", "branch": "ruvi/agent/a-1",
        "missing": false });
    reply(writer, request, &json!({ "worktree": worktree }));
}

/// A worktree with a running agent in it gives the tab's root.
#[test]
fn locate_finds_a_running_agents_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("worktree/get", Box::new(worktree_reply)),
            (
                "agent/list",
                Box::new(|request, writer| {
                    assert_eq!(request["method"], "agent/list");
                    let agents = json!({ "agents": [{ "id": ID, "worktree": "/wt/a-1" }] });
                    reply(writer, request, &agents);
                }),
            ),
        ],
    );
    assert_eq!(locate(&target(dir.path())), Ok(PathBuf::from("/wt/a-1")));
    served.join().unwrap();
}

/// A worktree whose agent is not running gets no tab, and says how to start one.
#[test]
fn locate_refuses_an_agent_that_is_not_running() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("worktree/get", Box::new(worktree_reply)),
            (
                "agent/list",
                Box::new(|request, writer| reply(writer, request, &json!({ "agents": [] }))),
            ),
        ],
    );
    let err = locate(&target(dir.path())).unwrap_err();
    assert_eq!(err, "a-1: not running; start an agent with :harness start");
    served.join().unwrap();
}

/// An unknown id is the daemon's error, named with the id.
#[test]
fn locate_reports_an_unknown_id() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![(
            "worktree/get",
            Box::new(|request, writer| {
                let error = json!({ "jsonrpc": "2.0", "id": request["id"],
                "error": { "code": -32000, "message": "no agent worktree `a-1`" } });
                writeln!(writer, "{error}").unwrap();
            }),
        )],
    );
    let err = locate(&target(dir.path())).unwrap_err();
    assert_eq!(err, "a-1: no agent worktree `a-1`");
    served.join().unwrap();
}
