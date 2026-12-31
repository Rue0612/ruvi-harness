//! Tests for `[plugin.ruvi-harness.config.agents.<id>]` tables and drivers
//! installed by Ruvi (harness ADR `0006`).

use std::path::Path;

use serde_json::json;

use super::{AgentConfig, AgentConfigError};
use crate::trusted_config::HARNESS_PLUGIN_NAME;

const URL: &str = "https://github.com/o/claude-driver";

fn agent(value: serde_json::Value) -> AgentConfig {
    serde_json::from_value(value).unwrap()
}

fn by_release() -> AgentConfig {
    agent(json!({ "kind": "driver", "url": URL, "version": "0.1" }))
}

/// Lays out a sidecar the way Ruvi installs it.
fn install(root: &Path, id: &str, url: &str, driver: &str) {
    let dir = root.join(HARNESS_PLUGIN_NAME).join(id);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("source")).unwrap();
    std::fs::write(dir.join("bin").join("claude-driver"), b"").unwrap();
    std::fs::write(
        dir.join("installed.toml"),
        format!(
            "format = 1\nplugin = \"{HARNESS_PLUGIN_NAME}\"\nname = \"{id}\"\nurl = \"{url}\"\n\
             version = \"0.1.0\"\nrev = \"abc\"\nexecutable = \"claude-driver\"\n\n\
             [binary]\nplatform = \"x86_64-linux\"\nasset = \"a\"\nsha256 = \"00\"\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("source").join("ruvi-sidecar.toml"),
        format!(
            "[sidecar]\nexecutable = \"claude-driver\"\n\n\
             [release]\nassets = {{ x86_64-linux = \"a\" }}\n\n{driver}"
        ),
    )
    .unwrap();
}

const DEFAULTS: &str = "[driver]\negress_hosts = [\"api.anthropic.com\"]\n\
                        tool_paths = [\"~/.local/share/claude\"]\n\
                        home_writable = [\".claude/projects\"]\n";

#[test]
fn a_release_driver_runs_the_installed_executable_with_its_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path(), "claude", URL, DEFAULTS);
    let mut entry = by_release();
    entry.args = vec!["--verbose".to_owned()];
    let config = entry.resolve("claude", tmp.path()).unwrap();
    let program = tmp
        .path()
        .join(HARNESS_PLUGIN_NAME)
        .join("claude")
        .join("bin")
        .join("claude-driver");
    assert_eq!(
        config.command,
        [program.to_str().unwrap().to_owned(), "--verbose".to_owned()]
    );
    // Opened by nobody yet.
    assert_eq!(config.needed_sites, ["api.anthropic.com"]);
    assert_eq!(config.sites, Vec::<String>::new());
    assert_eq!(config.home_writable, [".claude/projects"]);
}

#[test]
fn a_key_the_user_writes_replaces_the_driver_default() {
    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path(), "claude", URL, DEFAULTS);
    let mut entry = by_release();
    entry.home_writable = Some(Vec::new());
    let config = entry.resolve("claude", tmp.path()).unwrap();
    assert_eq!(config.home_writable, Vec::<String>::new());
}

/// Why: only what the user writes opens a site, or a driver could.
#[test]
fn an_agent_does_not_start_without_a_site_that_its_driver_needs() {
    let tmp = tempfile::tempdir().unwrap();
    let mut entry = by_release();
    entry.sites = vec!["api.example.com".to_owned()];
    for key in ["sites", "egress_hosts"] {
        let driver = format!("[driver]\n{key} = [\"api.anthropic.com\"]\n");
        install(tmp.path(), "claude", URL, &driver);
        let mut config = entry.resolve("claude", tmp.path()).unwrap();
        assert_eq!(config.sites, ["api.example.com"]);
        let why = config.check_agent_sites("claude").unwrap_err();
        for part in [
            r#"`sites = ["api.example.com", "api.anthropic.com"]`"#,
            "[plugin.ruvi-harness.config.agents.claude]",
            ":Harness restart",
        ] {
            assert!(why.contains(part), "{why}");
        }
        config.sites.push("api.anthropic.com".to_owned());
        assert_eq!(config.check_agent_sites("claude"), Ok(()));
    }
}

#[test]
fn the_old_name_of_sites_is_refused_and_names_the_new_one() {
    let mut table = json!({ "kind": "driver", "command": ["/opt/driver"] });
    table["egress_hosts"] = json!(["api.example.com"]);
    let err = agent(table).resolve("a", Path::new("/")).unwrap_err();
    assert!(err.to_string().contains("is now `sites`"), "{err}");
}

#[test]
fn a_driver_without_defaults_starts_with_none() {
    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path(), "claude", URL, "");
    let config = by_release().resolve("claude", tmp.path()).unwrap();
    assert!(config.needed_sites.is_empty() && config.sites.is_empty());
}

/// Nothing of these is in reach of the harness (harness ADR `0083`).
#[test]
fn an_agent_with_files_or_programs_of_the_user_says_that_it_does_not_work() {
    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path(), "claude", URL, DEFAULTS);
    for (key, value) in [
        ("tool_paths", json!(["~/tools"])),
        (
            "home_files",
            json!([{ "source": "~/key", "target": "key" }]),
        ),
    ] {
        let mut table = json!({ "kind": "driver", "url": URL, "version": "0.1" });
        table[key] = value;
        let err = agent(table).resolve("claude", tmp.path()).unwrap_err();
        assert!(matches!(err, AgentConfigError::Shape { .. }));
        assert!(
            err.to_string().contains(&format!("`{key}` doesn't work")),
            "{err}"
        );
    }
}

#[test]
fn a_driver_not_installed_says_to_sync() {
    let tmp = tempfile::tempdir().unwrap();
    let err = by_release().resolve("claude", tmp.path()).unwrap_err();
    assert!(matches!(err, AgentConfigError::NotInstalled { .. }));
    assert!(err.to_string().contains("ruvi --sync"), "{err}");
}

#[test]
fn a_driver_from_another_url_says_to_sync() {
    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path(), "claude", "https://github.com/x/fork", DEFAULTS);
    let err = by_release().resolve("claude", tmp.path()).unwrap_err();
    assert!(matches!(err, AgentConfigError::NotInstalled { .. }));
    assert!(err.to_string().contains("x/fork"), "{err}");
}

#[test]
fn unknown_driver_defaults_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path(), "claude", URL, "[driver]\nsecret = \"no\"\n");
    let err = by_release().resolve("claude", tmp.path()).unwrap_err();
    assert!(matches!(err, AgentConfigError::BadInstall { .. }));
}

#[test]
fn the_resolved_settings_are_still_checked() {
    let tmp = tempfile::tempdir().unwrap();
    install(
        tmp.path(),
        "claude",
        URL,
        "[driver]\nenv = { HOME = \"/x\" }\n",
    );
    let err = by_release().resolve("claude", tmp.path()).unwrap_err();
    assert!(matches!(err, AgentConfigError::Backend(_)));
}

#[test]
fn a_table_is_command_or_url_never_both_or_neither() {
    let dir = Path::new("/nowhere");
    for bad in [
        json!({ "kind": "driver" }),
        json!({ "kind": "driver", "command": ["d"], "url": URL, "version": "0.1" }),
        json!({ "kind": "driver", "url": URL }),
        json!({ "kind": "driver", "command": ["d"], "version": "0.1" }),
        json!({ "kind": "driver", "command": ["d"], "args": ["x"] }),
    ] {
        let err = agent(bad.clone()).resolve("claude", dir).unwrap_err();
        assert!(
            matches!(err, AgentConfigError::Shape { .. }),
            "{bad}: {err}"
        );
    }
}

#[test]
fn an_agent_name_is_never_a_path() {
    let tmp = tempfile::tempdir().unwrap();
    let err = by_release().resolve("../claude", tmp.path()).unwrap_err();
    assert!(matches!(err, AgentConfigError::Shape { .. }));
}

#[test]
fn a_command_agent_keeps_working_without_ruvi() {
    let config = agent(json!({ "kind": "driver", "command": ["~/bin/agent", "--stdio"] }))
        .resolve("local", Path::new("/nowhere"))
        .unwrap();
    assert_eq!(config.command, ["~/bin/agent", "--stdio"]);
}

#[test]
fn the_users_spend_cap_reaches_each_agent() {
    let dir = Path::new("/nowhere");
    let capped = json!({ "kind": "driver", "command": ["d"],
        "max_session_tokens": 7, "max_session_cost_micros": 9 });
    let cap = agent(capped).resolve("claude", dir).unwrap().spend_cap();
    assert_eq!((cap.tokens, cap.cost_micros), (Some(7), Some(9)));
}

/// Nothing in ACP proves that an agent runs commands only through the
/// harness, so none starts (harness ADR `0017`), whatever else its table says.
#[test]
fn an_acp_agent_is_refused_before_anything_else_is_checked() {
    let tmp = tempfile::tempdir().unwrap();
    for table in [
        json!({ "kind": "acp", "command": ["a"] }),
        json!({ "kind": "acp", "url": URL, "version": "0.1" }),
        json!({ "kind": "acp" }),
    ] {
        let err = agent(table.clone())
            .resolve("local", tmp.path())
            .unwrap_err();
        assert_eq!(err, AgentConfigError::AcpRefused("local".into()), "{table}");
    }
}

/// The cap is the user's policy: a driver's own defaults cannot set or widen
/// it.
#[test]
fn a_driver_cannot_set_a_spend_cap() {
    let tmp = tempfile::tempdir().unwrap();
    install(
        tmp.path(),
        "claude",
        URL,
        "[driver]\nmax_session_cost_micros = 1000000000\n",
    );
    let err = by_release().resolve("claude", tmp.path()).unwrap_err();
    assert!(matches!(err, AgentConfigError::BadInstall { .. }), "{err}");
}

/// `text` is a TOML literal, as a driver writes it.
fn fixed(target: &str, text: &str) -> String {
    format!("[driver]\nhome_fixed = [{{ target = \"{target}\", text = '''{text}''' }}]\n")
}

#[test]
fn a_driver_fixes_files_in_the_home_and_can_name_itself_in_them() {
    let tmp = tempfile::tempdir().unwrap();
    let text = r#"{ "run": "'{driver}' hook" }"#;
    install(tmp.path(), "claude", URL, &fixed(".agent/hooks.json", text));
    let mut entry = by_release();
    // What the user replaces does not touch them.
    entry.home_writable = Some(Vec::new());
    let config = entry.resolve("claude", tmp.path()).unwrap();
    assert_eq!(config.home_fixed.len(), 1);
    assert_eq!(config.home_fixed[0].target, ".agent/hooks.json");
    assert_eq!(
        config.home_fixed[0].text,
        format!(r#"{{ "run": "'{}' hook" }}"#, config.command[0])
    );
}

/// They keep the agent's own tools off, so only the driver writes them.
#[test]
fn the_user_table_cannot_set_fixed_files() {
    let table = json!({ "kind": "driver", "url": URL, "version": "0.1", "home_fixed": [] });
    let err = serde_json::from_value::<AgentConfig>(table).unwrap_err();
    assert!(err.to_string().contains("home_fixed"), "{err}");
}

/// Such a path could end the quotes around it and add to the file.
#[test]
fn a_driver_path_that_could_break_out_of_a_fixed_file_is_refused() {
    for name in ["it's", "a\"b", "a\\b", "a\nb"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(name);
        install(&root, "claude", URL, &fixed("hooks.json", "'{driver}'"));
        let err = by_release().resolve("claude", &root).unwrap_err();
        assert!(matches!(err, AgentConfigError::BadInstall { .. }), "{err}");
        // A file that does not name the driver is not affected.
        install(&root, "claude", URL, &fixed("hooks.json", "{}"));
        assert!(by_release().resolve("claude", &root).is_ok());
    }
}

#[test]
fn oversized_and_non_utf8_sidecar_manifests_are_bad_installs() {
    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path(), "claude", URL, "");
    let manifest = tmp
        .path()
        .join(HARNESS_PLUGIN_NAME)
        .join("claude")
        .join("source")
        .join("ruvi-sidecar.toml");

    let oversized = "#".repeat(64 * 1024 + 1);
    std::fs::write(&manifest, oversized).unwrap();
    let err = by_release().resolve("claude", tmp.path()).unwrap_err();
    assert!(matches!(err, AgentConfigError::BadInstall { .. }), "{err}");
    assert!(err.to_string().contains("larger than"), "{err}");

    std::fs::write(&manifest, [0xff, 0xfe]).unwrap();
    let err = by_release().resolve("claude", tmp.path()).unwrap_err();
    assert!(matches!(err, AgentConfigError::BadInstall { .. }), "{err}");
}

#[cfg(unix)]
#[test]
fn fifo_manifest_is_refused_and_symlink_manifest_is_followed() {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path(), "claude", URL, DEFAULTS);
    let manifest = tmp
        .path()
        .join(HARNESS_PLUGIN_NAME)
        .join("claude")
        .join("source")
        .join("ruvi-sidecar.toml");

    let real = tmp.path().join("linked-manifest.toml");
    std::fs::rename(&manifest, &real).unwrap();
    symlink(&real, &manifest).unwrap();
    assert!(by_release().resolve("claude", tmp.path()).is_ok());

    std::fs::remove_file(&manifest).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(&manifest)
            .status()
            .unwrap()
            .success()
    );
    let err = by_release().resolve("claude", tmp.path()).unwrap_err();
    assert!(matches!(err, AgentConfigError::BadInstall { .. }), "{err}");
}
