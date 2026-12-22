//! `.worktreeinclude` support for copying selected ignored files (such as
//! `.env` or local tool configs) into newly created agent worktrees
//! (Ruvi ADR 0008).
//!
//! Only gitignored regular files whose relative paths pass symlink-safe
//! confinement inside both the main repository and the new worktree are copied.

use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use ruvi_harness_sandbox::confine_path;

use crate::git::Git;

use super::WorktreeError;

/// Canonical filename read at the repository root (Claude Code / Codex syntax).
pub const WORKTREE_INCLUDE_FILE: &str = ".worktreeinclude";
/// Maximum permitted size of the `.worktreeinclude` rule file itself (64 KiB).
pub const MAX_WORKTREEINCLUDE_FILE_BYTES: u64 = 64 * 1024;
/// Maximum number of parsed rules accepted from `.worktreeinclude`.
pub const MAX_WORKTREEINCLUDE_RULES: usize = 1024;
/// Maximum number of ignored files copied per worktree creation.
pub const MAX_WORKTREEINCLUDE_FILES: usize = 1024;
/// Maximum total bytes copied per worktree creation (64 MiB).
pub const MAX_WORKTREEINCLUDE_BYTES: u64 = 64 * 1024 * 1024;

/// Summary of applying `.worktreeinclude` to a new worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IncludeReport {
    /// Relative paths copied into the new worktree.
    pub copied: Vec<PathBuf>,
    /// Matched or unsafe paths intentionally skipped (symlinks, escapes, caps,
    /// or existing destination files).
    pub skipped: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleAction {
    Include,
    Exclude,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatchScope {
    Relative,
    Anchored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetKind {
    Any,
    DirOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IncludeRule {
    action: RuleAction,
    scope: MatchScope,
    target: TargetKind,
    segments: Vec<String>,
}

/// Parses `.gitignore`-style rules from `.worktreeinclude` text. Returns `None`
/// (fail-closed) when the rule count exceeds [`MAX_WORKTREEINCLUDE_RULES`].
fn parse_rules(content: &str) -> Option<Vec<IncludeRule>> {
    let mut rules = Vec::new();
    for raw_line in content.lines() {
        let mut pat = raw_line.trim_end_matches('\r').trim();
        if pat.is_empty() || pat.starts_with('#') {
            continue;
        }
        let action = if let Some(rest) = pat.strip_prefix('!') {
            pat = rest.trim_start();
            RuleAction::Exclude
        } else {
            RuleAction::Include
        };
        let target = if let Some(rest) = pat.strip_suffix('/') {
            pat = rest;
            TargetKind::DirOnly
        } else {
            TargetKind::Any
        };
        if pat.is_empty() {
            continue;
        }
        let scope = if let Some(rest) = pat.strip_prefix('/') {
            pat = rest;
            MatchScope::Anchored
        } else if pat.contains('/') {
            MatchScope::Anchored
        } else {
            MatchScope::Relative
        };
        let segments: Vec<String> = pat
            .split('/')
            .filter(|seg| !seg.is_empty())
            .map(str::to_owned)
            .collect();
        if !segments.is_empty() {
            if rules.len() >= MAX_WORKTREEINCLUDE_RULES {
                return None;
            }
            rules.push(IncludeRule {
                action,
                scope,
                target,
                segments,
            });
        }
    }
    Some(rules)
}

/// Evaluates rules in order (last matching rule wins).
fn matches_rules(rules: &[IncludeRule], segments: &[&str]) -> bool {
    let mut included = false;
    for rule in rules {
        if rule_matches(rule, segments) {
            included = rule.action == RuleAction::Include;
        }
    }
    included
}

fn rule_matches(rule: &IncludeRule, segments: &[&str]) -> bool {
    if segments.is_empty() {
        return false;
    }
    let check_len = match rule.target {
        TargetKind::Any => segments.len(),
        TargetKind::DirOnly => segments.len().saturating_sub(1),
    };
    if check_len == 0 {
        return false;
    }
    match rule.scope {
        MatchScope::Anchored => {
            (1..=check_len).any(|end| match_segments(&rule.segments, &segments[..end]))
        }
        MatchScope::Relative => {
            let Some(pat) = rule.segments.first() else {
                return false;
            };
            segments[..check_len]
                .iter()
                .any(|seg| match_single_segment(pat, seg))
        }
    }
}

/// Linear/polynomial dynamic-programming matcher supporting `**` segments.
fn match_segments(pattern: &[String], candidate: &[&str]) -> bool {
    let mut dp = vec![false; candidate.len() + 1];
    dp[0] = true;
    for pat_seg in pattern {
        let mut next = vec![false; candidate.len() + 1];
        if pat_seg == "**" {
            let mut seen = false;
            for (ci, &prev) in dp.iter().enumerate() {
                seen |= prev;
                next[ci] = seen;
            }
        } else {
            for ci in 0..candidate.len() {
                if dp[ci] && match_single_segment(pat_seg, candidate[ci]) {
                    next[ci + 1] = true;
                }
            }
        }
        dp = next;
    }
    dp[candidate.len()]
}

/// Iterative two-pointer glob matcher supporting `*` and `?` within one path segment.
fn match_single_segment(pattern: &str, text: &str) -> bool {
    let pat_chars: Vec<char> = pattern.chars().collect();
    let text_chars: Vec<char> = text.chars().collect();
    let (mut pat_idx, mut text_idx) = (0usize, 0usize);
    let (mut wildcard_pat, mut wildcard_text) = (None, 0usize);

    while text_idx < text_chars.len() {
        if pat_idx < pat_chars.len()
            && (pat_chars[pat_idx] == '?' || pat_chars[pat_idx] == text_chars[text_idx])
        {
            pat_idx += 1;
            text_idx += 1;
        } else if pat_idx < pat_chars.len() && pat_chars[pat_idx] == '*' {
            wildcard_pat = Some(pat_idx);
            wildcard_text = text_idx;
            pat_idx += 1;
        } else if let Some(star_idx) = wildcard_pat {
            pat_idx = star_idx + 1;
            wildcard_text += 1;
            text_idx = wildcard_text;
        } else {
            return false;
        }
    }
    while pat_idx < pat_chars.len() && pat_chars[pat_idx] == '*' {
        pat_idx += 1;
    }
    pat_idx == pat_chars.len()
}

fn is_safe_relative_path(rel: &Path) -> bool {
    let mut has_component = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) if seg != ".git" => has_component = true,
            _ => return false,
        }
    }
    has_component
}

/// Copies gitignored regular files matched by `<repo_root>/.worktreeinclude`
/// into `worktree_path`, enforcing path confinement and size/count caps.
pub fn copy_worktree_includes(
    repo_root: &Path,
    worktree_path: &Path,
    git: &Git,
) -> Result<IncludeReport, WorktreeError> {
    let include_rel = Path::new(WORKTREE_INCLUDE_FILE);
    let include_raw = repo_root.join(include_rel);
    let include_meta = match fs::symlink_metadata(&include_raw) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(IncludeReport::default()),
        Err(err) => return Err(WorktreeError::Io(err)),
    };
    if !include_meta.file_type().is_file()
        || include_meta.len() > MAX_WORKTREEINCLUDE_FILE_BYTES
        || confine_path(repo_root, include_rel).is_err()
    {
        return Ok(IncludeReport {
            copied: Vec::new(),
            skipped: vec![include_rel.to_path_buf()],
        });
    }

    let Some(content) = read_bounded_include_file(&include_raw)? else {
        return Ok(IncludeReport {
            copied: Vec::new(),
            skipped: vec![include_rel.to_path_buf()],
        });
    };
    let Some(rules) = parse_rules(&content) else {
        return Ok(IncludeReport {
            copied: Vec::new(),
            skipped: vec![include_rel.to_path_buf()],
        });
    };
    if rules.is_empty() {
        return Ok(IncludeReport::default());
    }

    let raw = git.run_raw_bytes(&[
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "-z",
    ])?;
    let mut report = IncludeReport::default();
    let mut total_bytes = 0u64;

    for entry in raw.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Ok(rel_str) = std::str::from_utf8(entry) else {
            continue;
        };
        let rel = Path::new(rel_str);
        if !is_safe_relative_path(rel) {
            continue;
        }
        let segments: Vec<&str> = rel
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .collect();
        if !matches_rules(&rules, &segments) {
            continue;
        }
        copy_one_include(repo_root, worktree_path, rel, &mut report, &mut total_bytes)?;
    }
    Ok(report)
}

/// Reads at most [`MAX_WORKTREEINCLUDE_FILE_BYTES`] bytes from `.worktreeinclude`,
/// returning `Ok(None)` if the file exceeds the cap or is not valid UTF-8.
fn read_bounded_include_file(path: &Path) -> io::Result<Option<String>> {
    let file = fs::File::open(path)?;
    let mut raw = Vec::new();
    let limit = MAX_WORKTREEINCLUDE_FILE_BYTES.saturating_add(1);
    file.take(limit).read_to_end(&mut raw)?;
    if u64::try_from(raw.len()).unwrap_or(u64::MAX) > MAX_WORKTREEINCLUDE_FILE_BYTES {
        return Ok(None);
    }
    Ok(String::from_utf8(raw).ok())
}

fn copy_one_include(
    repo_root: &Path,
    worktree_path: &Path,
    rel: &Path,
    report: &mut IncludeReport,
    total_bytes: &mut u64,
) -> Result<(), WorktreeError> {
    let raw_src = repo_root.join(rel);
    let Ok(src_meta) = fs::symlink_metadata(&raw_src) else {
        report.skipped.push(rel.to_path_buf());
        return Ok(());
    };
    if !src_meta.file_type().is_file() {
        report.skipped.push(rel.to_path_buf());
        return Ok(());
    }
    let (Ok(src), Ok(dst)) = (
        confine_path(repo_root, rel),
        confine_path(worktree_path, rel),
    ) else {
        report.skipped.push(rel.to_path_buf());
        return Ok(());
    };
    if dst.exists() {
        report.skipped.push(rel.to_path_buf());
        return Ok(());
    }
    let next_bytes = total_bytes.saturating_add(src_meta.len());
    if report.copied.len() >= MAX_WORKTREEINCLUDE_FILES || next_bytes > MAX_WORKTREEINCLUDE_BYTES {
        report.skipped.push(rel.to_path_buf());
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&src, &dst)?;
    *total_bytes = next_bytes;
    report.copied.push(rel.to_path_buf());
    Ok(())
}
