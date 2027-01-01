use collective::stats::log::replay;
use serde_json::json;

use super::*;

const AGENT: &str = "agent-1";
const TURN: u64 = 3;

/// Inner hooks that answer every ask with `answer` and count events.
struct Fake {
    answer: PermissionDecision,
    events: usize,
}

fn fake(answer: PermissionDecision) -> Fake {
    Fake { answer, events: 0 }
}

impl TurnHooks for Fake {
    fn permission(&mut self, _request: &PermissionRequest) -> PermissionDecision {
        self.answer
    }

    fn event(&mut self, _event: &AgentEvent) {
        self.events += 1;
    }
}

fn usage(input: Option<u64>, output: Option<u64>) -> AgentEvent {
    AgentEvent::Usage {
        input_tokens: input,
        cached_input_tokens: None,
        output_tokens: output,
        cost_micros: None,
    }
}

fn ask(input: serde_json::Value) -> PermissionRequest {
    PermissionRequest {
        tool: "Bash".to_owned(),
        summary: "Run: rm".to_owned(),
        input,
    }
}

fn turn(input: u64, output: u64, source: TokenSource) -> StatsRecord {
    StatsRecord::Turn {
        agent: AGENT.to_owned(),
        turn: TURN,
        input,
        cache_read: 0,
        cache_write: 0,
        output,
        source,
    }
}

/// A turn whose every usage event gave both figures is recorded with their
/// sums as `driver`; each refused ask comes first as a `denied` wasted call
/// whose bytes are the tool input. Allowed asks cost nothing extra, and the
/// inner hooks still decide and see every event.
#[test]
fn measured_turn_and_denied_calls() {
    let mut denied = Recorded::new(fake(PermissionDecision::Deny), AGENT, TURN);
    let input = json!({ "command": "rm -rf target" });
    assert_eq!(
        denied.permission(&ask(input.clone())),
        PermissionDecision::Deny
    );
    denied.event(&usage(Some(10), Some(2)));
    denied.event(&usage(Some(5), Some(1)));
    assert_eq!(denied.hooks().events, 2);
    let wasted = StatsRecord::Wasted {
        agent: AGENT.to_owned(),
        turn: TURN,
        tool: "Bash".to_owned(),
        reason: WastedReason::Denied,
        bytes: input.to_string().len() as u64,
        args_sha256: None,
        result_sha256: None,
    };
    assert_eq!(
        denied.records(),
        vec![wasted, turn(15, 3, TokenSource::Driver)]
    );

    let mut allowed = Recorded::new(fake(PermissionDecision::Allow), AGENT, TURN);
    assert_eq!(
        allowed.permission(&ask(json!(null))),
        PermissionDecision::Allow
    );
    assert_eq!(allowed.records(), vec![turn(0, 0, TokenSource::Unknown)]);
}

/// Counts are measured or unknown, never guessed: a turn with no usage, or
/// with any event missing a figure, is `unknown` with no counts.
#[test]
fn partial_or_missing_usage_is_unknown() {
    let mut partial = Recorded::new(fake(PermissionDecision::Allow), AGENT, TURN);
    partial.event(&usage(Some(10), Some(2)));
    partial.event(&usage(Some(4), None));
    assert_eq!(partial.records(), vec![turn(0, 0, TokenSource::Unknown)]);

    let silent = Recorded::new(fake(PermissionDecision::Allow), AGENT, TURN);
    assert_eq!(silent.records(), vec![turn(0, 0, TokenSource::Unknown)]);
}

/// What an agent recorded survives the daemon: each session adds a `start`
/// line, and replaying the log gives back the turn and wasted totals.
#[test]
fn records_reach_the_task_log() {
    let data = tempfile::tempdir().unwrap();
    let mut recorded = Recorded::new(fake(PermissionDecision::Deny), AGENT, TURN);
    recorded.permission(&ask(json!({ "command": "ls" })));
    recorded.event(&usage(Some(7), Some(1)));
    {
        let stats = AgentStats::open(data.path(), AGENT);
        stats.record(recorded.records());
    }
    drop(AgentStats::open(data.path(), AGENT));
    let replayed = replay(data.path(), AGENT).unwrap();
    assert_eq!((replayed.stats.input(), replayed.stats.output()), (7, 1));
    assert_eq!(replayed.stats.wasted_calls(), 1);
    let text =
        std::fs::read_to_string(data.path().join("stats").join(format!("{AGENT}.jsonl"))).unwrap();
    assert_eq!(text.matches("\"t\":\"start\"").count(), 2, "{text}");
}

/// A log that cannot be opened never stops the agent: recording becomes a
/// no-op.
#[test]
fn an_unusable_log_records_nothing() {
    let data = tempfile::tempdir().unwrap();
    let stats = AgentStats::open(data.path(), "../escape");
    stats.record(vec![turn(1, 1, TokenSource::Driver)]);
    AgentStats::disabled().record(vec![turn(1, 1, TokenSource::Driver)]);
    assert!(
        !data.path().join("stats").exists()
            || std::fs::read_dir(data.path().join("stats"))
                .unwrap()
                .next()
                .is_none()
    );
}

/// Calls the agent's MCP tools answer reach the same log, numbered with the
/// turn in progress: here one refused call.
#[test]
fn served_calls_are_recorded_with_the_current_turn() {
    let data = tempfile::tempdir().unwrap();
    let stats = AgentStats::open(data.path(), AGENT);
    stats.set_turn(TURN);
    let refusal = json!({ "content": [{ "type": "text", "text": "no" }], "isError": true });
    stats.record_call("shell_git", &json!({ "args": ["push"] }), &refusal);
    drop(stats);
    let replayed = replay(data.path(), AGENT).unwrap();
    assert_eq!(replayed.stats.wasted_calls(), 1);
    let text =
        std::fs::read_to_string(data.path().join("stats").join(format!("{AGENT}.jsonl"))).unwrap();
    assert!(text.contains(&format!("\"turn\":{TURN}")), "{text}");
}

/// Tokens read again from a cache go to their own figure of the log.
#[test]
fn cached_input_is_recorded_apart() {
    let mut recorded = Recorded::new(fake(PermissionDecision::Allow), AGENT, TURN);
    recorded.event(&AgentEvent::Usage {
        input_tokens: Some(1_000),
        cached_input_tokens: Some(900),
        output_tokens: Some(50),
        cost_micros: None,
    });
    let records = recorded.records();
    let [
        StatsRecord::Turn {
            input,
            cache_read,
            output,
            ..
        },
    ] = records.as_slice()
    else {
        panic!("one turn: {records:?}")
    };
    assert_eq!((*input, *cache_read, *output), (100, 900, 50));
}

/// Everything the harness puts into an agent's context is counted, by what it
/// was, and never its text.
#[test]
fn what_the_harness_adds_is_counted() {
    let data = tempfile::tempdir().unwrap();
    let stats = AgentStats::open(data.path(), AGENT);
    stats.set_turn(TURN);
    let answer = |text: &str| json!({ "content": [{ "type": "text", "text": text }] });
    stats.record_sent(20, 20);
    stats.record_sent(120, 20);
    stats.record_call(
        "memory_search",
        &json!({ "query": "x" }),
        &answer("twelve bytes"),
    );
    stats.record_call(TOOL_OUTPUT_READ, &json!({ "handle": "h" }), &answer("rest"));
    drop(stats);
    let replayed = replay(data.path(), AGENT).unwrap();
    assert_eq!((replayed.injected_bytes, replayed.output_reads), (116, 1));
    assert_eq!(replayed.stats.wasted_calls(), 0);
    let text = std::fs::read_to_string(data.path().join("stats/agent-1.jsonl")).unwrap();
    assert!(!text.contains("twelve"), "{text}");
    assert_eq!(text.matches("push_block").count(), 1, "{text}");
}
