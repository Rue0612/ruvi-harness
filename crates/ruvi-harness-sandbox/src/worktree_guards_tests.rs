use std::collections::BTreeMap;
use std::fs;

use super::{collect_worktree_guards, is_guarded_in_worktree};

#[test]
fn nested_protected_paths_are_mounted_read_only() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    let git_link = tmp.path().join("gitlink");
    fs::create_dir_all(wt.join("sub/.cargo")).unwrap();
    fs::write(wt.join("sub/.cargo/config.toml"), "[build]\n").unwrap();
    fs::write(wt.join("sub/.mcp.json"), "{}").unwrap();
    fs::write(&git_link, "gitdir: /nowhere\n").unwrap();

    let mut mounts = BTreeMap::new();
    let _guard = collect_worktree_guards(&mut mounts, &wt, &git_link, None).unwrap();
    assert!(mounts.contains_key(&wt.join("sub/.cargo")));
    assert!(mounts.contains_key(&wt.join("sub/.mcp.json")));
    assert!(is_guarded_in_worktree("sub/.cargo/config.toml".as_ref()));
    assert!(is_guarded_in_worktree("sub/.mcp.json".as_ref()));
}
