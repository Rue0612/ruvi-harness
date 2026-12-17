//! The version floor: the reader refuses a git without the CVE-2026-111760
//! fix, and must not refuse newer lines or vendor-suffixed builds of patched
//! releases.

use super::{is_patched, parse_git_version};

/// Plain, Windows and Apple version lines all parse to the same numbers.
#[test]
fn parses_vendor_suffixes() {
    assert_eq!(parse_git_version("git version 2.56.1\n"), Some((2, 56, 1)));
    assert_eq!(
        parse_git_version("git version 2.56.1.windows.1"),
        Some((2, 56, 1))
    );
    assert_eq!(
        parse_git_version("git version 2.55.1 (Apple Git-160)"),
        Some((2, 55, 1))
    );
    assert_eq!(parse_git_version("git version 3.0"), Some((3, 0, 0)));
}

/// Anything that is not a `git version` line is unknown (and so refused).
#[test]
fn rejects_unknown_output() {
    for output in [
        "",
        "hello",
        "git version",
        "git version x.y.z",
        "version 2.56.1",
    ] {
        assert_eq!(parse_git_version(output), None, "{output:?}");
    }
}

/// Every listed line is patched from its first fixed release on, newer lines
/// always, older releases never.
#[test]
fn floor_follows_the_patched_releases() {
    for patched in [
        (2, 50, 2),
        (2, 51, 3),
        (2, 54, 2),
        (2, 56, 1),
        (2, 57, 0),
        (3, 0, 0),
    ] {
        assert!(is_patched(patched), "{patched:?}");
    }
    for unpatched in [
        (2, 43, 0),
        (2, 49, 9),
        (2, 50, 1),
        (2, 51, 2),
        (2, 56, 0),
        (1, 99, 0),
    ] {
        assert!(!is_patched(unpatched), "{unpatched:?}");
    }
}
