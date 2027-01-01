use super::*;

/// What Cargo 1.90 writes when a crate of `Cargo.lock` is not downloaded.
const LOCKED: &str = "error: failed to download `itoa v1.0.19`\n\nCaused by:\n  \
                      attempting to make an HTTP request, but --offline was specified\n";
/// What it writes when `Cargo.toml` names a crate that it can't find.
const NEW: &str = "error: no matching package named `serde_json` found\n\
                   location searched: crates.io index\n\
                   note: offline mode (via `--offline`) can sometimes cause surprising \
                   resolution failures\n";
/// What it writes when the crate is in a Git repository.
const GIT: &str = "error: failed to get `foo` as a dependency of package `a v0.1.0 (/a)`\n\n\
                   Caused by:\n  can't checkout from 'https://example.com/x.git': you are in the \
                   offline mode (--offline)\n";

#[test]
fn a_missing_crate_is_told() {
    assert!(misses_crate(LOCKED));
    assert!(misses_crate(NEW));
    assert!(misses_crate(GIT));
    assert_eq!(
        error_lines(&format!("    Blocking waiting for file lock\n{LOCKED}")),
        [
            "error: failed to download `itoa v1.0.19`",
            "Caused by:",
            "  attempting to make an HTTP request, but --offline was specified",
        ]
    );
}

/// What a build script or a test prints is among Cargo's own lines.
#[test]
fn a_program_of_the_project_tells_no_missing_crate() {
    let script = "error: failed to run custom build command for `a v0.1.0 (/a)`\n\nCaused by:\n  \
                  process didn't exit successfully: `/a/build_script_build` (exit status: 1)\n  \
                  --- stderr\n  can't checkout from 'x': you are in the offline mode (--offline)\n";
    assert!(!misses_crate(script));
    // The test ended its last line, or not.
    for end in ["\n", ""] {
        for by in ["test failed, to rerun pass `--test t`", "doctest failed"] {
            let test = format!("{NEW}note: offline mode (via{end}error: {by}\n");
            assert!(!misses_crate(&test), "{test}");
        }
    }
}

/// So is what the manifest says, in an error about it.
#[test]
fn a_quoted_manifest_tells_no_missing_crate() {
    let line = "error: invalid basic string, expected `\"`\n --> Cargo.toml:2:20\n  |\n\
                2 | x = \"offline mode (\n  |                    ^\n";
    let name = "error: invalid character `\n       ` in package name: `a\n       note: offline mode \
                (via`, characters must be Unicode XID characters\n";
    assert!(!misses_crate(line));
    assert!(!misses_crate(name));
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
