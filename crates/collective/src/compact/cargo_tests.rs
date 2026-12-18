use super::*;

/// rustc's E0308 as cargo prints it, trimmed of fields the compactor ignores
/// except `explanation`, `rendered` and `children`, which must be tolerated.
const MISMATCH: &str = r#"{"reason":"compiler-message","package_id":"sample","message":{"$message_type":"diagnostic","message":"mismatched types","code":{"code":"E0308","explanation":"Expected type did not match."},"level":"error","spans":[{"file_name":"src/main.rs","line_start":2,"column_start":18,"is_primary":true,"label":"expected `u32`, found `&str`"},{"file_name":"src/main.rs","line_start":2,"column_start":12,"is_primary":false,"label":"expected due to this"}],"children":[],"rendered":"error[E0308]: mismatched types"}}"#;
const UNUSED: &str = r#"{"reason":"compiler-message","message":{"message":"unused variable: `x`","code":{"code":"unused_variables"},"level":"warning","spans":[{"file_name":"src/main.rs","line_start":3,"column_start":9,"is_primary":true,"label":null}]}}"#;
const FAILURE_NOTE: &str = r#"{"reason":"compiler-message","message":{"message":"For more information about this error, try `rustc --explain E0308`.","code":null,"level":"failure-note","spans":[]}}"#;
const ABORTING: &str = r#"{"reason":"compiler-message","message":{"message":"aborting due to 1 previous error","code":null,"level":"error","spans":[]}}"#;
const EMITTED: &str = r#"{"reason":"compiler-message","message":{"message":"2 warnings emitted","code":null,"level":"warning","spans":[]}}"#;
const LINKER: &str = r#"{"reason":"compiler-message","message":{"message":"linking with `cc` failed: exit status: 1","code":null,"level":"error","spans":[]}}"#;
const ARTIFACT: &str =
    r#"{"reason":"compiler-artifact","package_id":"sample","target":{"name":"sample"}}"#;
const FAILED: &str = r#"{"reason":"build-finished","success":false}"#;
const SUCCEEDED: &str = r#"{"reason":"build-finished","success":true}"#;

fn stream(lines: &[&str]) -> String {
    lines.join("\n")
}

/// Verifies the essentials an agent needs to fix an error survive: code,
/// primary location (not the secondary span) and the primary label.
#[test]
fn keeps_error_with_primary_location_and_label() {
    let report = compact_cargo_json(&stream(&[MISMATCH, FAILED]));
    assert_eq!(report.success, Some(false));
    assert_eq!(report.errors.len(), 1);
    assert_eq!(
        report.render(),
        "cargo: failed, 1 error, 0 warnings\n\
         error[E0308] src/main.rs:2:18: mismatched types (expected `u32`, found `&str`)"
    );
}

/// Verifies notes, rustc's own summaries and artifact notices are dropped,
/// since they repeat what the kept diagnostics say.
#[test]
fn drops_notes_summaries_and_artifacts() {
    let report = compact_cargo_json(&stream(&[
        ARTIFACT,
        MISMATCH,
        FAILURE_NOTE,
        ABORTING,
        UNUSED,
        EMITTED,
        FAILED,
    ]));
    assert_eq!((report.errors.len(), report.warnings.len()), (1, 1));
    assert_eq!(report.unparsed_lines, 0);
}

/// Verifies an error without a span (linker failure) is kept: only rustc's
/// known summaries are dropped, never real errors.
#[test]
fn keeps_span_less_real_errors() {
    let report = compact_cargo_json(&stream(&[LINKER, FAILED]));
    assert_eq!(
        report.render(),
        "cargo: failed, 1 error, 0 warnings\nerror: linking with `cc` failed: exit status: 1"
    );
}

/// Verifies the same diagnostic from two targets (lib and test build of one
/// file) is shown once, which is most of the saving on `cargo test`.
#[test]
fn deduplicates_repeated_diagnostics() {
    let report = compact_cargo_json(&stream(&[UNUSED, UNUSED, SUCCEEDED]));
    assert_eq!(
        report.render(),
        "cargo: ok, 0 errors, 1 warning\nwarning[unused_variables] src/main.rs:3:9: unused variable: `x`"
    );
}

/// Verifies errors are listed before warnings whatever the stream order, so
/// the cap never hides an error behind warnings.
#[test]
fn renders_errors_before_warnings() {
    let rendered = compact_cargo_json(&stream(&[UNUSED, MISMATCH])).render();
    let lines: Vec<&str> = rendered.lines().collect();
    assert!(lines[1].starts_with("error[E0308]"));
    assert!(lines[2].starts_with("warning[unused_variables]"));
}

/// Verifies the entry cap and the count of what it hid, so output stays
/// bounded and the agent knows to read the full text.
#[test]
fn caps_shown_diagnostics() {
    let lines: Vec<String> = (0..MAX_SHOWN_DIAGNOSTICS + 3)
        .map(|n| UNUSED.replace("\"line_start\":3", &format!("\"line_start\":{}", n + 1)))
        .collect();
    let report = compact_cargo_json(&lines.join("\n"));
    assert_eq!(report.warnings.len(), MAX_SHOWN_DIAGNOSTICS + 3);
    let rendered = report.render();
    // Status line, the capped diagnostics, then the "not shown" line.
    assert_eq!(rendered.lines().count(), 1 + MAX_SHOWN_DIAGNOSTICS + 1);
    assert!(rendered.ends_with("3 more diagnostics not shown"));
}

/// Verifies human-format or junk lines are counted, not parsed, so a caller
/// that forgot `--message-format=json` gets a visible hint.
#[test]
fn counts_non_json_lines() {
    let report = compact_cargo_json("   Compiling sample v0.1.0\n{\"no\":\"reason\"}\n\n");
    assert_eq!(report.unparsed_lines, 2);
    assert_eq!(
        report.render(),
        "cargo: no result, 0 errors, 0 warnings\n2 lines were not cargo JSON"
    );
}

/// Verifies a message with an unexpected shape is skipped instead of failing
/// the whole stream (untrusted input).
#[test]
fn skips_malformed_compiler_messages() {
    let odd = r#"{"reason":"compiler-message","message":"not an object"}"#;
    let report = compact_cargo_json(&stream(&[odd, MISMATCH]));
    assert_eq!(report.errors.len(), 1);
}

/// Verifies hostile text in a message cannot inject extra lines.
#[test]
fn rendered_diagnostic_stays_on_one_line() {
    let hostile = UNUSED.replace("unused variable: `x`", "a\\nb\\r\\u001b[2Jc");
    let rendered = compact_cargo_json(&hostile).render();
    assert_eq!(rendered.lines().count(), 2);
}
