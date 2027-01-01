//! Chat blocks: agent output stays untrusted, bounded data.

use serde_json::json;

use super::*;

fn chunk(id: &str, turn: u64, kind: &str, text: &str) -> Value {
    json!({ "id": id, "turn": turn, "kind": kind, "text": text })
}

fn turn() -> TurnOutput {
    TurnOutput::new("a-1", Path::new("/wt/a-1"))
}

fn text(text: &str) -> Vec<ChatOut> {
    vec![ChatOut::Stream(text.to_owned())]
}

fn tool_call(text: &str, names: &str) -> Vec<ChatOut> {
    vec![ChatOut::Tool {
        text: text.to_owned(),
        names: names.to_owned(),
    }]
}

/// Text streams; tool calls and status are blocks of their own.
#[test]
fn chunks_are_shown_by_kind() {
    let mut out = turn();
    assert_eq!(out.accept(&chunk("a-1", 3, "text", "Hello")), text("Hello"));
    assert_eq!(
        out.accept(&chunk("a-1", 3, "tool", "Bash: ls")),
        tool_call("Bash: ls", "ls")
    );
    assert_eq!(
        out.accept(&chunk("a-1", 3, "status", "quota")),
        vec![note("status", "quota")]
    );
    assert!(out.wrote_any());
}

/// A tool line says the tool's name once and names files from the worktree.
#[test]
fn tool_lines_are_short() {
    let line = |line: &str| tool(line, "/wt/a-1/");
    assert_eq!(
        vec![line("Edit: Edit src/lib.rs")],
        tool_call("Edit src/lib.rs", "src/lib.rs")
    );
    assert_eq!(
        vec![line("Edit: /wt/a-1/src/lib.rs")],
        tool_call("Edit: src/lib.rs", "src/lib.rs")
    );
    assert_eq!(
        vec![line("Read: Readme.md")],
        tool_call("Read: Readme.md", "Readme.md")
    );
    assert_eq!(vec![line("verify")], tool_call("verify", "verify"));
}

/// Output of another agent or another turn, or of an unknown kind, is not
/// this chat's and is dropped.
#[test]
fn foreign_or_malformed_chunks_are_dropped() {
    let mut out = turn();
    assert_eq!(out.accept(&chunk("b-2", 1, "text", "x")), []);
    assert_eq!(out.accept(&chunk("a-1", 1, "text", "x")), text("x"));
    assert_eq!(out.accept(&chunk("a-1", 2, "text", "late")), []);
    assert_eq!(out.accept(&chunk("a-1", 1, "command", "x")), []);
    assert_eq!(
        out.accept(&json!({ "id": "a-1", "turn": 1, "kind": "text" })),
        []
    );
}

/// Escape sequences and other control characters never reach the editor;
/// newlines and tabs do.
#[test]
fn control_characters_are_stripped() {
    let raw = "\u{1b}[31mred\u{1b}[0m\r\n\tok\u{7}";
    assert_eq!(
        turn().accept(&chunk("a-1", 1, "text", raw)),
        text("[31mred[0m\n\tok")
    );
}

/// A chunk over the daemon's per-notification limit is cut there, on a
/// character boundary.
#[test]
fn chunks_are_cut_at_the_chunk_limit() {
    let long = format!("x{}", "é".repeat(CHUNK_LIMIT_BYTES));
    let kept = turn().accept(&chunk("a-1", 1, "text", &long));
    assert_eq!(kept, text(&long[..CHUNK_LIMIT_BYTES - 1]));
}

/// A turn shows at most the daemon's per-turn limit, then says so once and
/// drops the rest.
#[test]
fn a_turn_stops_at_the_turn_limit() {
    let mut out = turn();
    let full = "y".repeat(CHUNK_LIMIT_BYTES);
    for _ in 0..TURN_OUTPUT_LIMIT_BYTES / CHUNK_LIMIT_BYTES {
        assert_eq!(out.accept(&chunk("a-1", 1, "text", &full)), text(&full));
    }
    assert_eq!(
        out.accept(&chunk("a-1", 1, "text", "z")).last(),
        Some(&note("status", LIMIT_NOTICE))
    );
    assert_eq!(out.accept(&chunk("a-1", 1, "status", "more")), []);
}

/// Streamed replies are not shown twice; a daemon that streamed nothing
/// still shows its reply, and spend or proxy problems are shown.
#[test]
fn turn_end_shows_the_reply_only_when_nothing_streamed() {
    let answer = Ok(
        json!({ "text": "Done.", "report": { "stop_reason": "end_turn" },
        "proxyKilled": true, "quotaProblem": "spend cap reached" }),
    );
    let (shown, last, end) = turn().end(&answer);
    assert_eq!(shown[0], ChatOut::Stream("Done.".to_owned()));
    assert!(matches!(&shown[1], ChatOut::Block(_, t) if t.starts_with("warn: the egress proxy")));
    assert_eq!(shown[2], note("quota", "spend cap reached"));
    assert_eq!(
        last,
        (ChatBlockKind::TurnMeta, "a-1 · turn ended".to_owned())
    );
    assert_eq!(end, TurnEnd::Failed, "the proxy stopped the agent");

    let mut streamed = turn();
    let _ = streamed.accept(&chunk("a-1", 1, "text", "Done."));
    assert_eq!(streamed.end(&answer).0.len(), 2);
}

/// Only a turn the agent finished counts as one; the user's own cancel is
/// no failure.
#[test]
fn turn_end_tells_failures_from_cancels() {
    let end = |reason: &str| {
        let answer = Ok(json!({ "text": "", "report": { "stop_reason": reason } }));
        let (_, (_, text), end) = turn().end(&answer);
        (text, end)
    };
    assert_eq!(
        end("completed"),
        ("a-1 · turn ended".to_owned(), TurnEnd::Finished)
    );
    assert_eq!(
        end("cancelled"),
        ("a-1 · turn ended: cancelled".to_owned(), TurnEnd::Cancelled)
    );
    assert_eq!(
        end("api_error"),
        ("a-1 · turn ended: api_error".to_owned(), TurnEnd::Failed)
    );
    let (shown, last, end) = turn().end(&Err("unknown agent `a-1`".to_owned()));
    assert_eq!(shown, []);
    assert_eq!(
        last,
        (
            ChatBlockKind::Notice,
            "error: unknown agent `a-1`".to_owned()
        )
    );
    assert_eq!(end, TurnEnd::Failed);
}

#[test]
fn turn_end_formats_turn_spend_and_renders_soft_quota_warnings() {
    let answer = Ok(json!({
        "text": "Done.",
        "report": { "stop_reason": "end_turn" },
        "turnUsage": { "tokens": 4_200, "cachedTokens": 90_000, "costMicros": 80_000 },
        "quotaWarnings": [
            "All agents: $20.00 of $25.00 used."
        ]
    }));
    let (shown, last, end) = turn().end(&answer);
    assert_eq!(
        shown[1],
        ChatOut::Block(
            ChatBlockKind::Warning,
            "All agents: $20.00 of $25.00 used.".to_owned()
        )
    );
    assert_eq!(
        last,
        (
            ChatBlockKind::TurnMeta,
            "a-1 · turn ended · 4.2k tok · 90k cached · $0.08".to_owned()
        )
    );
    assert_eq!(end, TurnEnd::Finished, "soft warnings stay non-blocking");
}

#[test]
fn turn_end_omits_unreported_spend_and_keeps_uncounted_notice() {
    let unreported = Ok(json!({
        "text": "Done.",
        "report": { "stop_reason": "end_turn" },
        "turnUsage": {},
        "quotaProblem": "agent `a-1` reported no usage, so the global spend cap does not count this turn"
    }));
    let (shown, last, end) = turn().end(&unreported);
    assert_eq!(
        shown[1],
        note(
            "quota",
            "agent `a-1` reported no usage, so the global spend cap does not count this turn"
        )
    );
    assert_eq!(
        last,
        (ChatBlockKind::TurnMeta, "a-1 · turn ended".to_owned())
    );
    assert_eq!(end, TurnEnd::Finished);

    let tokens_only = Ok(json!({
        "text": "",
        "report": { "stop_reason": "cancelled" },
        "turnUsage": { "tokens": 1_500 }
    }));
    let (_, last, end) = turn().end(&tokens_only);
    assert_eq!(
        last,
        (
            ChatBlockKind::TurnMeta,
            "a-1 · turn ended: cancelled · 1.5k tok".to_owned()
        )
    );
    assert_eq!(end, TurnEnd::Cancelled);
}

#[test]
fn a_warning_or_refusal_about_a_limit_names_the_key() {
    let turn = || turn().naming("<C-l>");
    let answer = Ok(json!({
        "text": "",
        "report": { "stop_reason": "end_turn" },
        "quotaWarnings": ["$0.81 of $1.00 used."]
    }));
    let warning = "$0.81 of $1.00 used.\n<C-l> raises the limit.".to_owned();
    assert_eq!(
        turn().end(&answer).0,
        [ChatOut::Block(ChatBlockKind::Warning, warning)]
    );

    let refused = Err("reached its cost limit; raise it in the spending limits".to_owned());
    assert_eq!(
        turn().end(&refused).0,
        [ChatOut::Block(
            ChatBlockKind::Warning,
            "<C-l> raises the limit.".to_owned()
        )]
    );
    assert_eq!(turn().end(&Err("unknown agent".to_owned())).0, []);
}

#[test]
fn an_opened_agent_shows_also_past_the_limit() {
    let mut output = TurnOutput::new("a-1", Path::new("/w"));
    let note =
        |kind: &str, text: &str| json!({ "id": "a-1", "turn": 1, "kind": kind, "text": text });
    let chunk = "x".repeat(CHUNK_LIMIT_BYTES);
    for _ in 0..=TURN_OUTPUT_LIMIT_BYTES / CHUNK_LIMIT_BYTES {
        output.accept(&note("text", &chunk));
    }
    assert_eq!(output.accept(&note("text", "more")), []);
    let named = json!({ "id": "b-2", "title": "Fix\nit \u{1b}[31m" }).to_string();
    let shown = output.accept(&note(OPENED_OUTPUT, &named));
    let [ChatOut::Opened { agent, task }] = &shown[..] else {
        panic!("{shown:?}");
    };
    assert_eq!(agent, "b-2");
    assert!(!task.contains(char::is_control), "{task:?}");
    assert_eq!(output.accept(&note(OPENED_OUTPUT, "{}")), []);
}

#[test]
fn why_the_chat_answers_alone_is_a_line_of_its_own() {
    let mut output = TurnOutput::new("a-1", Path::new("/w"));
    let why = json!({ "id": "a-1", "turn": 1, "kind": WOKE_OUTPUT, "text": "gave\nup" });
    let line = ChatOut::Block(ChatBlockKind::Notice, "gave up".to_owned());
    assert_eq!(output.accept(&why), [line]);
    assert!(!output.wrote_any(), "the answer itself is still to come");
}
