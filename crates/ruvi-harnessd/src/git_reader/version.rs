//! The git version floor of the reader (`docs/cartography-design.md` §2b).
//!
//! CVE-2026-111760 (GHSA-vp2w-7xxj-jvxr) is fixed in the releases of
//! [`PATCHED_RELEASES`]. A git older than the first patched release of its
//! `major.minor` line, or of a line before the first one listed, is refused.
//! Distribution builds that backport the fix but keep an older version
//! number are refused too: the reader fails closed.

/// A git release, `major.minor.patch`.
pub type GitRelease = (u32, u32, u32);

/// The first patched release of each maintained line.
pub const PATCHED_RELEASES: &[GitRelease] = &[
    (2, 50, 2),
    (2, 51, 3),
    (2, 52, 1),
    (2, 53, 1),
    (2, 54, 1),
    (2, 55, 1),
    (2, 56, 1),
];

/// What `git version` prints before the version number.
const VERSION_PREFIX: &str = "git version ";
/// Separates the numbers of a version.
const VERSION_SEPARATOR: char = '.';

/// Reads `major.minor.patch` from the output of `git version`, ignoring any
/// vendor suffix (`2.56.1.windows.1`, `2.56.1 (Apple Git-1)`).
#[must_use]
pub fn parse_git_version(output: &str) -> Option<GitRelease> {
    let version = output.trim().strip_prefix(VERSION_PREFIX)?;
    let version = version.split_whitespace().next()?;
    let mut numbers = version
        .split(VERSION_SEPARATOR)
        .map(|part| part.parse::<u32>().ok());
    let major = numbers.next()??;
    let minor = numbers.next()??;
    let patch = numbers.next().flatten().unwrap_or(0);
    Some((major, minor, patch))
}

/// Whether `release` contains the fix.
#[must_use]
pub fn is_patched(release: GitRelease) -> bool {
    let (major, minor, _) = release;
    let newest = PATCHED_RELEASES.iter().max().copied();
    if newest.is_some_and(|(n_major, n_minor, _)| (major, minor) > (n_major, n_minor)) {
        return true;
    }
    PATCHED_RELEASES.iter().any(|&(p_major, p_minor, p_patch)| {
        (p_major, p_minor) == (major, minor) && release.2 >= p_patch
    })
}

#[cfg(test)]
#[path = "version_tests.rs"]
mod tests;
