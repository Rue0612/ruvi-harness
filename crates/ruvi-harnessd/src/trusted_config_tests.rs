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

#[test]
fn plugins_table_form_is_read_including_backends_and_host_scalars() {
    // The `[plugins]` table also holds host scalars (`max_restarts`) and other
    // plugins; only `[plugins.ruvi-harness.config]` is the harness's.
    let raw = r#"
[plugins]
max_restarts = 3

[plugins.other-plugin]
url = "https://example.invalid/other"
[plugins.other-plugin.config]
write_policy = "direct"

[plugins.ruvi-harness]
url = "https://github.com/Rue0612/ruvi-harness"
allow = ["ui", "review"]
[plugins.ruvi-harness.config]
write_policy = "auto_apply"
max_global_agents = 2
[plugins.ruvi-harness.config.backends.claude]
kind = "driver"
command = ["claude-driver"]
"#;
    let parsed = parse_trusted_config(raw).unwrap();
    assert_eq!(parsed.write_policy, WritePolicy::AutoApply);
    assert_eq!(parsed.max_global_agents, 2);
    assert!(parsed.backends.contains_key("claude"));
}

#[test]
fn plugins_table_form_wins_over_legacy_entry() {
    let raw = r#"
[[plugin]]
name = "ruvi-harness"
[plugin.config]
write_policy = "direct"

[plugins.ruvi-harness.config]
write_policy = "review"
"#;
    assert_eq!(
        parse_trusted_config(raw).unwrap().write_policy,
        WritePolicy::Review
    );
}

#[test]
fn plugins_entry_without_config_yields_defaults() {
    let raw = "[plugins.ruvi-harness]\nurl = \"https://example.invalid\"\n";
    assert_eq!(parse_trusted_config(raw).unwrap(), HarnessConfig::default());
}

#[test]
fn malformed_plugins_section_is_an_error_not_defaults() {
    // Regression: a section the loader did not understand used to fall back to
    // defaults silently, dropping the user's backends and policy.
    for bad in [
        "[plugins]\nruvi-harness = 5\n",
        "[plugins.ruvi-harness]\nconfig = \"oops\"\n",
        "[plugins.ruvi-harness.config]\nwrite_polcy = \"direct\"\n",
        "[[plugin]]\nname = \"ruvi-harness\"\nconfig = 7\n",
    ] {
        assert!(parse_trusted_config(bad).is_err(), "accepted: {bad}");
    }
}
