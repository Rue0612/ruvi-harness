//! Tests for an agent's launch settings: parsing and validation.

use std::path::Path;

use serde_json::json;

use super::{BackendConfig, BackendConfigError, FixedFile, expand_home};
use crate::backend::permission::DEFAULT_PERMISSION_TIMEOUT;
use crate::backend::{BackendKind, DEFAULT_TURN_TIMEOUT};
use crate::config::HarnessConfig;

fn claude() -> BackendConfig {
    serde_json::from_value(json!({
        "kind": "driver",
        "command": ["~/bin/ruvi-harness-claude-driver"],
        "egress_hosts": ["api.anthropic.com"],
        "env": { "ANTHROPIC_BASE_URL": "http://api.anthropic.com" },
        "home_files": [{ "source": "~/.claude/.credentials.json", "target": ".claude/.credentials.json" }],
        "inject": [{ "host": "api.anthropic.com", "header": "x-api-key", "value_file": "~/key" }],
    }))
    .unwrap()
}

#[test]
fn a_backend_table_reads_with_defaults() {
    let (config, problem) = HarnessConfig::from_value(&json!({
        "agents": { "claude": serde_json::to_value(claude()).unwrap() },
    }));
    assert_eq!(problem, None);
    let backend = &config.agents["claude"]
        .resolve("claude", Path::new("/nowhere"))
        .unwrap();
    assert_eq!(backend.kind, BackendKind::Driver);
    assert_eq!(backend.turn_timeout_secs, DEFAULT_TURN_TIMEOUT.as_secs());
    assert_eq!(
        backend.permission_timeout_secs,
        DEFAULT_PERMISSION_TIMEOUT.as_secs()
    );
    assert!(!backend.home_files[0].copy);
    assert_eq!(backend.validate("claude"), Ok(()));
}

#[test]
fn unknown_backend_keys_are_rejected() {
    let (config, problem) = HarnessConfig::from_value(&json!({
        "agents": { "x": { "kind": "acp", "command": ["a"], "secret": "no" } },
    }));
    assert!(config.agents.is_empty());
    assert!(problem.is_some());
}

#[test]
fn validation_rejects_unsafe_tables() {
    let mut empty = claude();
    empty.command.clear();
    assert_eq!(
        empty.validate("c"),
        Err(BackendConfigError::EmptyCommand("c".to_owned()))
    );

    let mut stray = claude();
    stray.egress_hosts.clear();
    assert!(matches!(
        stray.validate("c"),
        Err(BackendConfigError::InjectHostNotAllowed { .. })
    ));

    let mut ip = claude();
    ip.egress_hosts.push("127.0.0.1".to_owned());
    assert!(matches!(
        ip.validate("c"),
        Err(BackendConfigError::BadHost { .. })
    ));

    for target in ["/etc/passwd", "../escape", ".claude/../../x", ""] {
        let mut bad = claude();
        bad.home_files[0].target = target.to_owned();
        assert!(
            matches!(bad.validate("c"), Err(BackendConfigError::BadTarget { .. })),
            "{target}"
        );
    }

    for dir in ["/etc", "../escape", ".", ""] {
        let mut bad = claude();
        bad.home_writable = vec![dir.to_owned()];
        assert!(
            matches!(bad.validate("c"), Err(BackendConfigError::BadTarget { .. })),
            "{dir}"
        );
    }

    let mut proxy = claude();
    proxy
        .env
        .insert("HTTPS_PROXY".to_owned(), "http://evil".to_owned());
    assert!(matches!(
        proxy.validate("c"),
        Err(BackendConfigError::ReservedEnv { .. })
    ));

    let mut zero = claude();
    zero.turn_timeout_secs = 0;
    assert!(matches!(
        zero.validate("c"),
        Err(BackendConfigError::ZeroTimeout(_, "turn_timeout_secs"))
    ));

    let mut zero_ask = claude();
    zero_ask.permission_timeout_secs = 0;
    assert!(matches!(
        zero_ask.validate("c"),
        Err(BackendConfigError::ZeroTimeout(
            _,
            "permission_timeout_secs"
        ))
    ));
}

#[test]
fn only_a_leading_tilde_slash_expands() {
    let home = std::env::var_os("HOME").unwrap();
    assert_eq!(
        expand_home("~/x/y"),
        std::path::Path::new(&home).join("x/y")
    );
    assert_eq!(
        expand_home("/abs/~/x"),
        std::path::PathBuf::from("/abs/~/x")
    );
    assert_eq!(expand_home("~user/x"), std::path::PathBuf::from("~user/x"));
}

/// Harness ADR `0007`: a config error names the table the user wrote, which is
/// an agent table.
#[test]
fn config_errors_call_the_table_an_agent() {
    let id = "c".to_owned();
    let errors = [
        BackendConfigError::EmptyCommand(id.clone()),
        BackendConfigError::BadHost {
            id: id.clone(),
            host: "h".to_owned(),
            reason: "r".to_owned(),
        },
        BackendConfigError::InjectHostNotAllowed {
            id: id.clone(),
            host: "h".to_owned(),
        },
        BackendConfigError::BadTarget {
            id: id.clone(),
            target: "t".to_owned(),
        },
        BackendConfigError::ReservedEnv {
            id: id.clone(),
            key: "HOME".to_owned(),
        },
        BackendConfigError::ZeroTimeout(id, "turn_timeout_secs"),
    ];
    for error in errors {
        let text = error.to_string();
        assert!(text.starts_with("agent `c`: "), "{text}");
    }
}

/// A home file stays as the user placed it: no writable directory may hold
/// it, and it is never a copy the agent can change.
#[test]
fn home_files_are_never_writable() {
    let mut agent = claude();
    agent.home_writable = vec![".claude/projects".to_owned()];
    assert_eq!(agent.validate("c"), Ok(()));
    for dir in [
        ".claude",
        ".claude/.credentials.json",
        ".claude/.credentials.json/x",
    ] {
        agent.home_writable = vec![dir.to_owned()];
        assert!(
            matches!(
                agent.validate("c"),
                Err(BackendConfigError::WritableHomeFile { .. })
            ),
            "{dir}"
        );
    }

    let mut copied = claude();
    copied.home_files[0].copy = true;
    let err = copied.validate("c").unwrap_err();
    assert!(err.to_string().contains("remove `copy`"), "{err}");
}

/// Nothing the user lists may replace a file the driver fixes, or let the
/// agent write it.
#[test]
fn fixed_files_cannot_be_replaced_or_writable() {
    let fixed = |target: &str| {
        let mut agent = claude();
        agent.home_writable = vec![".claude/projects".to_owned()];
        agent.home_fixed = vec![FixedFile {
            target: target.to_owned(),
            text: "{}".to_owned(),
        }];
        agent
    };
    assert_eq!(fixed(".claude/settings.json").validate("c"), Ok(()));
    for target in ["/etc/passwd", "../escape", ".", ""] {
        let err = fixed(target).validate("c");
        assert!(
            matches!(err, Err(BackendConfigError::BadTarget { .. })),
            "{target}"
        );
    }
    for target in [".claude", ".claude/projects", ".claude/projects/x.json"] {
        let err = fixed(target).validate("c");
        assert!(
            matches!(err, Err(BackendConfigError::WritableHomeFile { .. })),
            "{target}"
        );
    }
    for target in [".claude/.credentials.json", ".claude/.credentials.json/x"] {
        let err = fixed(target).validate("c");
        assert!(
            matches!(err, Err(BackendConfigError::ReplacedFixedFile { .. })),
            "{target}"
        );
    }
    let mut twice = fixed(".claude/settings.json");
    twice.home_fixed.push(twice.home_fixed[0].clone());
    assert!(matches!(
        twice.validate("c"),
        Err(BackendConfigError::ReplacedFixedFile { .. })
    ));
}
