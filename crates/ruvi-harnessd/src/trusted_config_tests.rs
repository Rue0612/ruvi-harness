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

[plugin_host]
max_restarts = 3

[plugin.other-plugin]
url = "https://example.invalid/other"
version = "1.0"
[plugin.other-plugin.config]
write_policy = "direct"

[plugin.ruvi-harness]
url = "https://github.com/Rue0612/ruvi-harness"
version = "0.1"
allow = ["ui", "review", "editor-read", "project-read", "listen-local"]

[plugin.ruvi-harness.config]
checkpoint_name = "Rue"
write_policy = "review"
on_quota_exhausted = "ask"
fallback_agents = ["opencode", "antigravity"]
max_global_agents = 6
max_global_commands = 3
max_global_small_commands = 9
max_finished_worktrees = 12

[plugin.ruvi-harness.config.agents.claude]
kind = "driver"
command = ["claude-driver"]
"#;

    let parsed = parse_trusted_config(raw).unwrap();
    assert_eq!(parsed.checkpoint_name, "Rue");
    assert_eq!(parsed.write_policy, WritePolicy::Review);
    assert_eq!(parsed.on_quota_exhausted, OnQuotaExhausted::Ask);
    assert_eq!(parsed.fallback_agents, ["opencode", "antigravity"]);
    assert_eq!(parsed.max_global_agents, 6);
    assert_eq!(parsed.max_global_commands, 3);
    assert_eq!(parsed.max_global_small_commands, 9);
    assert_eq!(parsed.max_finished_worktrees, 12);
    assert_eq!(parsed.global_quotas().max_global_agents, 6);
    assert!(parsed.agents.contains_key("claude"));
}

#[test]
fn inline_config_table_and_review_policy_parse_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        r#"
[plugin.ruvi-harness]
url = "https://github.com/Rue0612/ruvi-harness"
config = { write_policy = "review", on_quota_exhausted = "ask", max_session_tokens = 12345 }
"#,
    )
    .unwrap();

    let cfg = load_trusted_config(&cfg_path).unwrap();
    assert_eq!(cfg.write_policy, WritePolicy::Review);
    assert_eq!(cfg.on_quota_exhausted, OnQuotaExhausted::Ask);
    assert_eq!(cfg.max_session_tokens, 12345);
}

#[test]
fn unwired_write_and_quota_policies_fail_fast_with_supported_value() {
    for (key, value, supported) in [
        ("write_policy", "auto_apply", "review"),
        ("write_policy", "direct", "review"),
        ("on_quota_exhausted", "wait", "ask"),
        ("on_quota_exhausted", "fallback", "ask"),
    ] {
        let raw = format!("[plugin.ruvi-harness.config]\n{key} = \"{value}\"\n");
        let err = parse_trusted_config(&raw).unwrap_err();
        assert!(
            matches!(
                err,
                TrustedConfigError::UnsupportedPolicy {
                    key: err_key,
                    value: err_value,
                    supported: err_supported,
                } if err_key == key && err_value == value && err_supported == supported
            ),
            "{key}={value}: {err:?}"
        );
        let msg = err.to_string();
        assert!(msg.contains(key), "{msg}");
        assert!(msg.contains(value), "{msg}");
        assert!(msg.contains(supported), "{msg}");
    }
}

#[test]
fn unknown_key_inside_harness_plugin_config_is_rejected() {
    let bad = "[plugin.ruvi-harness.config]\nwrite_polcy = \"direct\"\n";
    assert!(matches!(
        parse_trusted_config(bad),
        Err(TrustedConfigError::Parse(_))
    ));
}

#[test]
fn plugin_entry_without_config_yields_defaults() {
    let raw = "[plugin.ruvi-harness]\nurl = \"https://example.invalid\"\n";
    assert_eq!(parse_trusted_config(raw).unwrap(), HarnessConfig::default());
}

/// The forms Ruvi ADR 0023 removed are refused with the header to write
/// instead, never read and never turned into defaults. Other plugins in the old
/// `[plugins]` table are Ruvi's to report, not the daemon's.
#[test]
fn removed_forms_are_refused_with_the_new_header() {
    for old in [
        "[plugins.ruvi-harness.config]\nwrite_policy = \"review\"\n",
        "[[plugin]]\nname = \"ruvi-harness\"\n[plugin.config]\nwrite_policy = \"direct\"\n",
    ] {
        let err = parse_trusted_config(old).unwrap_err();
        assert!(
            matches!(err, TrustedConfigError::RemovedForm { .. }),
            "{old}"
        );
        assert!(err.to_string().contains("[plugin.ruvi-harness]"), "{err}");
    }
    let other_only = "[plugins.other]\nurl = \"https://example.invalid\"\n";
    assert_eq!(
        parse_trusted_config(other_only).unwrap(),
        HarnessConfig::default()
    );
}

#[test]
fn malformed_plugin_section_is_an_error_not_defaults() {
    // Regression: a section the loader did not understand used to fall back to
    // defaults silently, dropping the user's agents and policy.
    for bad in [
        "plugin = 5\n",
        "[plugin]\nruvi-harness = 5\n",
        "[plugin.ruvi-harness]\nconfig = \"oops\"\n",
        "[plugin.ruvi-harness.config]\nwrite_polcy = \"direct\"\n",
    ] {
        assert!(parse_trusted_config(bad).is_err(), "accepted: {bad}");
    }
}

#[test]
fn the_old_backends_table_names_the_agents_header() {
    let err = parse_trusted_config(
        "[plugin.ruvi-harness.config.backends.claude]\nkind = \"driver\"\ncommand = [\"d\"]\n",
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("[plugin.ruvi-harness.config.agents.<id>]"),
        "{err}"
    );
}

/// Harness ADR `0007`: the old key is refused with the key to write instead,
/// so a fallback order is never dropped or reported as a generic unknown key.
#[test]
fn the_old_fallback_backends_key_names_fallback_agents() {
    let err =
        parse_trusted_config("[plugin.ruvi-harness.config]\nfallback_backends = [\"claude\"]\n")
            .unwrap_err();
    assert!(
        matches!(err, TrustedConfigError::RenamedKey { .. }),
        "{err}"
    );
    assert_eq!(
        err.to_string(),
        "invalid trusted config: [plugin.ruvi-harness.config] fallback_backends \
         is now fallback_agents"
    );
}

#[test]
fn the_users_rules_are_read_whole_or_refused() {
    let raw = |rules: &str| {
        let text = format!("[plugin.ruvi-harness.config]\nrules = \"\"\"\n{rules}\"\"\"\n");
        parse_trusted_config(&text)
    };
    assert_eq!(raw("One.\nTwo.\n").unwrap().rules, "One.\nTwo.\n");
    let longest = "a".repeat(MAX_OWN_RULES_BYTES);
    assert_eq!(raw(&longest).unwrap().rules, longest);
    let err = raw(&format!("{longest}a")).unwrap_err();
    assert!(matches!(err, TrustedConfigError::RulesTooLong), "{err}");
}
