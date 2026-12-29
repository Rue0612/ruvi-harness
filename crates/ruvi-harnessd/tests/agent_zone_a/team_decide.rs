//! What the user decides about a stuck task (decision `0098`).

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::json;

use super::team::{goal_now, on, task_now};

/// The user changes the task `stuck` in the text of the plan, and nothing else.
pub fn a_stuck_task_gets_the_users_text(sup: &Supervisor, stuck: &str) {
    let plan = on(sup, "team/plan", &json!({})).unwrap();
    let text = plan["text"].as_str().unwrap();
    let send = |from: &str, to: &str| {
        assert!(text.contains(from), "{text}");
        let text = text.replacen(from, to, 1);
        let new = json!({ "task": stuck, "hash": plan["hash"], "text": text });
        on(sup, "team/change_task", &new)
    };
    let refused = send("Make after answer 1", "Make after answer 2").unwrap();
    let problem = refused["problems"][0]["message"].as_str().unwrap();
    assert!(problem.contains("not task `after`"), "{problem}");
    let taken = send("Make never answer 1", "Make never answer 1 now").unwrap();
    assert_eq!(taken["problems"], json!([]));
    assert_eq!(
        task_now(&goal_now(sup), stuck)["goal"],
        "Make never answer 1 now"
    );
    // That text is not the one it was read from any more.
    send("Make never answer 1", "Make never answer 3").unwrap_err();
}
