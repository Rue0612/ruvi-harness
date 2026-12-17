//! Transcript text: agent output stays untrusted, bounded data.

use serde_json::json;

use super::*;

fn chunk(id: &str, turn: u64, kind: &str, text: &str) -> Value {
    json!({ "id": id, "turn": turn, "kind": kind, "text": text })
}

/// The user's lines are quoted, so they read apart from the agent's reply.
#[test]
fn user_text_quotes_every_line() {
    assert_eq!(user_text("fix it\nnow"), "\n> fix it\n> now\n\n");
}

/// Text passes as is; tool calls and status are set apart on their own line.
#[test]
fn chunks_are_written_by_kind() {
    let mut out = TurnOutput::new("a-1");
    assert_eq!(
        out.accept(&chunk("a-1", 3, "text", "Hello")),
        Some("Hello".to_owned())
    );
    assert_eq!(
        out.accept(&chunk("a-1", 3, "tool", "Bash: ls")),
        Some("\n[tool] Bash: ls\n".to_owned())
    );
    assert_eq!(
        out.accept(&chunk("a-1", 3, "status", "quota")),
        Some("\n[status] quota\n".to_owned())
    );
    assert!(out.wrote_any());
}

/// Output of another agent or another turn, or of an unknown kind, is not
/// this chat's and is dropped.
#[test]
fn foreign_or_malformed_chunks_are_dropped() {
    let mut out = TurnOutput::new("a-1");
    assert_eq!(out.accept(&chunk("b-2", 1, "text", "x")), None);
    assert_eq!(
        out.accept(&chunk("a-1", 1, "text", "x")),
        Some("x".to_owned())
    );
    assert_eq!(out.accept(&chunk("a-1", 2, "text", "late")), None);
    assert_eq!(out.accept(&chunk("a-1", 1, "command", "x")), None);
    assert_eq!(
        out.accept(&json!({ "id": "a-1", "turn": 1, "kind": "text" })),
        None
    );
}

/// Escape sequences and other control characters never reach the editor;
/// newlines and tabs do.
#[test]
fn control_characters_are_stripped() {
    let mut out = TurnOutput::new("a-1");
    let text = "\u{1b}[31mred\u{1b}[0m\r\n\tok\u{7}";
    assert_eq!(
        out.accept(&chunk("a-1", 1, "text", text)),
        Some("[31mred[0m\n\tok".to_owned())
    );
}

/// A chunk over the daemon's per-notification limit is cut there, on a
/// character boundary.
#[test]
fn chunks_are_cut_at_the_chunk_limit() {
    let mut out = TurnOutput::new("a-1");
    let text = format!("x{}", "é".repeat(CHUNK_LIMIT_BYTES));
    let kept = out.accept(&chunk("a-1", 1, "text", &text)).unwrap();
    assert!(kept.len() <= CHUNK_LIMIT_BYTES, "{}", kept.len());
    assert_eq!(kept.len(), CHUNK_LIMIT_BYTES - 1);
}

/// A turn writes at most the daemon's per-turn limit, then says so once and
/// drops the rest.
#[test]
fn a_turn_stops_at_the_turn_limit() {
    let mut out = TurnOutput::new("a-1");
    let full = "y".repeat(CHUNK_LIMIT_BYTES);
    let mut written = 0;
    let mut last = String::new();
    while let Some(text) = out.accept(&chunk("a-1", 1, "text", &full)) {
        written += text.trim_end_matches(&format!("\n{LIMIT_NOTICE}\n")).len();
        last = text;
    }
    assert_eq!(written, TURN_OUTPUT_LIMIT_BYTES);
    assert!(last.ends_with(&format!("{LIMIT_NOTICE}\n")), "{last}");
    assert_eq!(out.accept(&chunk("a-1", 1, "status", "more")), None);
}

/// Streamed replies are not written twice; a daemon that streamed nothing
/// still shows its reply, and spend or proxy problems are shown.
#[test]
fn turn_end_shows_the_reply_only_when_nothing_streamed() {
    let answer = Ok(
        json!({ "text": "Done.", "report": { "stop_reason": "end_turn" },
        "proxyKilled": true, "quotaProblem": "spend cap reached" }),
    );
    let quiet = TurnOutput::new("a-1");
    let end = quiet.end(&answer);
    assert!(end.starts_with("Done.\n[warn] the egress proxy"), "{end}");
    assert!(end.contains("\n[quota] spend cap reached\n"), "{end}");
    assert!(end.ends_with("\n[turn ended] end_turn\n"), "{end}");

    let mut streamed = TurnOutput::new("a-1");
    let _ = streamed.accept(&chunk("a-1", 1, "text", "Done."));
    assert!(!streamed.end(&answer).contains("Done."));
}

/// A failed prompt (unknown agent, daemon gone) ends the turn with the error.
#[test]
fn turn_end_shows_errors() {
    let out = TurnOutput::new("a-1");
    assert_eq!(
        out.end(&Err("unknown agent `a-1`".to_owned())),
        "\n[error] unknown agent `a-1`\n"
    );
}
