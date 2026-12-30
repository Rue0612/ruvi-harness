//! Zone A for an agent that only reads (harness decision `0110`).

use super::*;

/// An agent that only reads gets a worktree it can't change, and no cover for
/// what isn't there: nobody could make it, and the cover would have no place.
#[test]
fn an_agent_that_only_reads_cannot_change_the_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let (git_dir, agent_tmp) = (tmp.path().join("git"), tmp.path().join("tmp"));
    for d in [&wt, &git_dir, &agent_tmp] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(wt.join(".git"), "gitdir: /shared\n").unwrap();
    fs::write(wt.join(".env"), "SECRET=real\n").unwrap();
    let spec = ZoneASpec {
        read_only_worktree: true,
        worktree: &wt,
        git: no_link(&git_dir),
        tmp_dir: &agent_tmp,
        proxy_socket_dir: tmp.path(),
        mcp_socket_dir: None,
        callback_dir: None,
        path_var: None,
        home: None,
        limits: ResourceLimits::console_defaults(),
        extra_env: &[],
        tool_paths: &[],
        read_only_files: &[],
        writable_dirs: &[],
        shimmed_programs: &[],
        hidden_dirs: &[],
        canary_env_file: None,
        secret_index: None,
    };
    let (asked, guard) = zone_a(&spec, "agent");
    assert!(asked.read.contains(&wt) && !asked.write.contains(&wt));
    assert!(asked.write.contains(&agent_tmp));
    let inside = asked.mounts.iter().filter(|m| m.dest.starts_with(&wt));
    let inside: Vec<_> = inside.map(|m| m.dest.clone()).collect();
    assert_eq!(inside, [wt.join(".env"), wt.join(".git")]);
    assert!(guard.absent_dirs().is_empty() && guard.absent_files().is_empty());
}
