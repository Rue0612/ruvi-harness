use super::*;

/// What Cargo 1.90 writes when a crate of `Cargo.lock` is not downloaded.
const LOCKED: &str = "error: failed to download `itoa v1.0.19`\n\nCaused by:\n  \
                      attempting to make an HTTP request, but --offline was specified\n";
/// What it writes when `Cargo.toml` names a crate that it can't find.
const NEW: &str = "error: no matching package named `serde_json` found\n\
                   location searched: crates.io index\n\
                   note: offline mode (via `--offline`) can sometimes cause surprising \
                   resolution failures\n";

#[test]
fn a_missing_crate_is_told() {
    assert!(misses_crate(LOCKED));
    assert!(misses_crate(NEW));
    assert_eq!(
        error_lines(&format!("    Blocking waiting for file lock\n{LOCKED}")),
        [
            "error: failed to download `itoa v1.0.19`",
            "Caused by:",
            "  attempting to make an HTTP request, but --offline was specified",
        ]
    );
}

/// rustc quotes the project's code, which may hold Cargo's own words.
#[test]
fn quoted_code_is_no_missing_crate() {
    let stderr = "error[E0308]: mismatched types\n1 | let x: u8 = \"--offline was specified\";\n\
                  error: could not compile `x` (lib) due to 1 previous error\n";
    assert!(!misses_crate(stderr));
    assert_eq!(error_lines(stderr).len(), 3);
}

#[test]
fn a_long_error_is_cut_and_counted() {
    let stderr = format!("error: a\n{}", "b\n".repeat(MAX_ERROR_LINES + 1));
    let lines = error_lines(&stderr);
    assert_eq!(lines.len(), MAX_ERROR_LINES + 1);
    assert_eq!(lines[MAX_ERROR_LINES], "2 more lines not shown");
    assert_eq!(error_lines("   Compiling x\n"), Vec::<String>::new());
}
