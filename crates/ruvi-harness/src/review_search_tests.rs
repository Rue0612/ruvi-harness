use std::io::{BufRead, BufReader, Write};

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_harnessd::walkthrough::FIND_ACTION_ID;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::json;

use super::*;
use crate::chat::Target;
use crate::review_checks::Checks;

fn plan() -> Value {
    json!({
        "read": 3, "total": 3, "tokens": 900, "secret": 0,
        "agents": [
            { "id": "one", "sites": ["api.one.example"], "wrote": true, "wroteWith": "big",
              "models": [{ "id": "big" }, { "id": "small" }] },
            { "id": "two", "sites": ["api.two.example"], "wrote": false, "models": [] },
        ],
    })
}

fn nodes() -> Nodes {
    let node = |id: &str| {
        let card = json!({ "lines": [[{ "text": "~ changed", "style": "warn" }]] });
        let node = json!({ "id": id, "body": "Fact.", "tags": ["changed"], "card": card });
        (id.to_owned(), node)
    };
    [SUMMARY_NODE_ID, "sym:a", "file:b.toml"].map(node).into()
}

fn reader() -> Reader {
    readers(&plan()).remove(0)
}

fn finding(node: &Value, path: &str) -> Value {
    json!({ "node": node, "path": path, "line": 4, "text": "Wrong." })
}

#[test]
fn the_question_names_the_cost_and_where_the_code_goes() {
    let question = question(&plan(), &readers(&plan()), 0);
    let labels: Vec<&str> = question.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Not now",
            "one · big · wrote these changes · api.one.example",
            "two · api.two.example",
            "one · small · api.one.example",
        ]
    );
    assert_eq!(question.default_id.as_deref(), Some(NOT_NOW));
    assert_eq!(question.cancel_id.as_deref(), Some(NOT_NOW));
    assert_eq!(question.approve_id, None);
    assert_eq!(
        question.kind,
        ConfirmKind::Caution,
        "code leaves the computer"
    );
    assert!(question.choices.iter().all(|c| c.shortcut.is_none()));
    for part in [
        "reads these 3 changes",
        "can't accept, reject or change code",
        "about 900 tokens",
        "The changed code and your request go to the company",
    ] {
        assert!(question.message.contains(part), "{}", question.message);
    }
}

#[test]
fn no_agent_is_missing_from_a_long_list() {
    let mut plan = plan();
    let many: Vec<Value> = (0..20).map(|n| json!({ "id": format!("m{n}") })).collect();
    plan["agents"][0]["models"] = json!(many);
    let readers = readers(&plan);
    assert_eq!(readers.len(), MAX_CHOICES - 1);
    assert!(readers.iter().any(|reader| reader.agent == "two"));
}

#[test]
fn a_problem_goes_to_its_box_or_its_file_or_the_first_one() {
    let mut problems = Problems::default();
    let findings = [
        finding(&json!("sym:a"), "a.rs"),
        finding(&json!("sym:gone"), "b.toml"),
        finding(&Value::Null, "main.rs"),
    ];
    let answer = json!({ "findings": findings, "read": 3, "total": 3 });
    problems.add(&reader(), &answer, &json!(0));
    let mut shown = Nodes::new();
    problems.add_to(&nodes(), &mut shown);

    let body = "one · big found, not proven: Wrong.\n\nChecked, not from an AI:\nFact.";
    for id in ["sym:a", "file:b.toml"] {
        assert_eq!(shown[id]["body"], body);
        assert_eq!(shown[id]["tags"], json!(["changed", "ai"]));
        assert_eq!(
            shown[id]["card"]["lines"][0][1]["text"],
            " · AI: maybe a problem"
        );
    }
    let first = &shown[SUMMARY_NODE_ID];
    assert_eq!(
        first["body"],
        "one · big found in main.rs, line 4, not proven: Wrong.\n\nChecked, not from an AI:\n\
         Fact.\none · big read 3 of 3 changes."
    );
    assert_eq!(first["card"]["lines"][0][1]["text"], " · AI: 1 more");
    assert_eq!(problems.filter().unwrap()["label"], "AI found 3");
}

#[test]
fn a_long_change_goes_on_where_the_last_search_stopped() {
    let mut problems = Problems::default();
    assert_eq!(
        (problems.next(), problems.hint(false)),
        (0, FIND_HINT.to_owned())
    );
    let part = |read| json!({ "findings": [finding(&Value::Null, "a")], "read": read, "total": 5 });
    problems.add(&reader(), &part(2), &json!(0));
    assert_eq!(problems.next(), 2);
    assert_eq!(problems.hint(false), "find problems in the other 3");
    problems.add(&reader(), &part(5), &json!(0));
    assert_eq!(problems.next(), 0);
    assert_eq!(problems.hint(false), FIND_HINT);
    assert_eq!(problems.found.len(), 1, "the same problem shows once");
}

#[test]
fn finding_nothing_is_no_proof_and_a_failure_says_why() {
    let mut problems = Problems::default();
    let none = json!({ "findings": [], "read": 1, "total": 1 });
    problems.add(&reader(), &none, &json!(1));
    assert_eq!(
        problems.notes,
        [
            "one · big read 1 of 1 changes and found nothing, which proves nothing. \
          1 part looks like a secret and isn't sent."
        ]
    );
    assert_eq!(problems.filter(), None);

    problems.fail("no usage left.");
    assert_eq!(problems.hint(false), FAILED_HINT);
    let mut shown = Nodes::new();
    problems.add_to(&nodes(), &mut shown);
    let body = shown[SUMMARY_NODE_ID]["body"].as_str().unwrap();
    assert!(
        body.ends_with("No AI looked for problems: no usage left."),
        "{body}"
    );
}

#[test]
fn a_proof_says_what_the_harness_saw() {
    let mut problems = Problems::default();
    let with_test = |node: &str, text: &str| json!({ "node": node, "path": "a.rs", "line": 4, "text": text, "test": "x();" });
    let findings = [
        with_test("sym:a", "Now."),
        with_test("sym:a", "Always."),
        with_test("sym:a", "No."),
        finding(&json!("sym:a"), "a.rs"),
    ];
    let answer = json!({ "findings": findings, "read": 1, "total": 1 });
    problems.add(&reader(), &answer, &json!(0));
    let tested = problems.untested();
    assert_eq!(tested.len(), 3);
    problems.proving = true;
    assert_eq!(problems.hint(true), PROVING_HINT);

    let results = json!([
        { "outcome": "failsNow", "failed": "x(); (left: 2, right: 1)" },
        { "outcome": "notFromChange", "failed": null },
        { "outcome": "passes", "failed": null },
    ]);
    problems.proven(&tested, Ok(json!({ "results": results, "errors": [] })));
    problems.proving = false;
    assert_eq!(problems.hint(true), RUNNING_HINT);
    assert_eq!(problems.untested(), []);
    let mut shown = Nodes::new();
    problems.add_to(&nodes(), &mut shown);

    let a = &shown["sym:a"];
    assert_eq!(
        a["body"],
        "one · big found: Now.\none · big found: Always.\none · big found, not proven: Wrong.\n\n\
         Checked, not from an AI:\nFact.\n\
         The AI's test passed before this change and fails now: x(); (left: 2, right: 1). \
         Only you know if that is wrong.\n\
         The AI's test fails without this change too."
    );
    assert_eq!(a["card"]["lines"][0][1]["text"], " · AI: a test fails now");
    assert_eq!(
        (&a["kind"], &a["tags"]),
        (&json!("risk"), &json!(["changed", "ai", "risk"]))
    );
    let first = shown[SUMMARY_NODE_ID]["body"].as_str().unwrap();
    assert!(
        first.ends_with("1 left out: the test that the AI wrote for it passes."),
        "{first}"
    );
    assert_eq!(problems.filter().unwrap()["label"], "AI found 3");
}

#[test]
fn tests_that_did_not_run_say_why_and_prove_nothing() {
    let mut problems = Problems::example("sym:a");
    problems.found[0].test = Some("x();".to_owned());
    let tested = problems.untested();
    problems.proven(&tested, Err("no sandbox.".to_owned()));
    assert_eq!(problems.found[0].outcome(), Outcome::Unproven);
    assert_eq!(
        problems.notes,
        ["Tests of problems did not run: no sandbox."]
    );
    // They run again with the next search, and then that is no longer true.
    assert_eq!(problems.untested(), tested);
    problems.start_proving();
    assert_eq!(problems.notes, [] as [String; 0]);
}

/// Tests that could not run come again with those of the next search, so there
/// can be more than the daemon takes at once.
#[tokio::test]
async fn many_tests_go_in_calls_that_the_daemon_takes() {
    const FOUND: usize = MAX_FINDINGS + 1;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join(DEFAULT_SOCKET_NAME);
    let listener = DaemonSocket::bind(&socket).unwrap();
    let checks = Checks::default();
    let flow = json!({ "nodes": [], "actions": [{ "id": FIND_ACTION_ID }] });
    let target = Target {
        id: "a-1".to_owned(),
        project_root: ".".into(),
        socket: socket.into(),
    };
    checks.opened(&json!(1), &target, ("b", "h"), &flow);
    let (tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
    let map = OpenMap {
        checks,
        host: Host::new(tx),
        flow: json!(1),
        run: "r-1".to_owned(),
    };
    let editor = map.host.clone();
    tokio::spawn(async move {
        while let Some(update) = asked.recv().await {
            editor.complete(&json!({ "jsonrpc": "2.0", "id": update["id"], "result": {} }));
        }
    });
    let found: Vec<Value> = (0..FOUND)
        .map(|n| json!({ "node": null, "path": "a.rs", "line": n, "text": "Wrong.", "test": "x();" }))
        .collect();
    let answer = json!({ "findings": found, "read": 1, "total": 1 });
    map.show(|open| open.problems.add(&reader(), &answer, &json!(0)))
        .await;
    let daemon = tokio::task::spawn_blocking(move || {
        [(); 2].map(|()| {
            let mut stream = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["method"], PROVE);
            assert_eq!(request["params"]["run"], "r-1");
            let tests = request["params"]["tests"].as_array().unwrap().len();
            let results = vec![json!({ "outcome": "failsNow", "failed": null }); tests];
            let result = json!({ "results": results, "errors": [] });
            let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
            writeln!(stream, "{reply}").unwrap();
            tests
        })
    });
    let work = Reviewed {
        target,
        base: "b".to_owned(),
        head: "h".to_owned(),
    };

    prove(&map, &work).await;

    assert_eq!(daemon.await.unwrap(), [MAX_FINDINGS, FOUND - MAX_FINDINGS]);
    let left = map.look(|open| (open.problems.untested().len(), open.problems.proving));
    assert_eq!(left, Some((0, false)));
}
