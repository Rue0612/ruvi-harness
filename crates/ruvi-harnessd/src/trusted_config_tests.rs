//! Tests for direct TCB loading of `~/.config/ruvi/config.toml`.

use crate::config::{OnQuotaExhausted, WritePolicy};

use super::*;

#[test]
fn missing_file_returns_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("does-not-exist.toml");
    assert_eq!(
        load_trusted_config(&missing).unwrap(),
        HarnessConfig::default()
    );
}

#[test]
fn extracts_ruvi_harness_plugin_config_and_ignores_unrelated_ruvi_tables() {
    let raw = r#"
theme = "catppuccin"

[keymaps.normal]
"<leader>w" = "save"

[servers.rust_analyzer]
enable = true

[[plugin]]
name = "other-plugin"
url = "https://example.invalid/other"
version = "1.0"
[plugin.config]
anything = 42

[[plugin]]
name = "ruvi-harness"
url = "https://github.com/Rue0612/ruvi-harness"
version = "0.1"
allow = ["ui", "review", "editor-read", "project-read", "listen-local"]

[plugin.config]
checkpoint_name = "Rue"
write_policy = "auto_apply"
on_quota_exhausted = "wait"
fallback_backends = ["opencode", "antigravity"]
max_global_agents = 6
max_global_commands = 3
max_finished_worktrees = 12
"#;

    let parsed = parse_trusted_config(raw).unwrap();
    assert_eq!(parsed.checkpoint_name, "Rue");
    assert_eq!(parsed.write_policy, WritePolicy::AutoApply);
    assert_eq!(parsed.on_quota_exhausted, OnQuotaExhausted::Wait);
    assert_eq!(parsed.fallback_backends, ["opencode", "antigravity"]);
    assert_eq!(parsed.max_global_agents, 6);
    assert_eq!(parsed.max_global_commands, 3);
    assert_eq!(parsed.max_finished_worktrees, 12);
    assert_eq!(parsed.global_quotas().max_global_agents, 6);
    assert_eq!(parsed.retention_policy().max_finished_worktrees, 12);
}

#[test]
fn inline_config_table_and_direct_policy_parse_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        r#"
[[plugin]]
name = "ruvi-harness"
url = "https://github.com/Rue0612/ruvi-harness"
config = { write_policy = "direct", max_session_tokens = 12345 }
"#,
    )
    .unwrap();

    let cfg = load_trusted_config(&cfg_path).unwrap();
    assert_eq!(cfg.write_policy, WritePolicy::Direct);
    assert_eq!(cfg.max_session_tokens, 12345);
}

#[test]
fn unknown_key_inside_harness_plugin_config_is_rejected() {
    let bad = r#"
[[plugin]]
name = "ruvi-harness"
[plugin.config]
write_polcy = "direct"
"#;
    assert!(matches!(
        parse_trusted_config(bad),
        Err(TrustedConfigError::Parse(_))
    ));
}
