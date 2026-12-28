use serde_json::json;

use super::*;

fn config(sign_in: &serde_json::Value) -> BackendConfig {
    serde_json::from_value(json!({
        "kind": "driver",
        "command": ["/opt/driver"],
        "sites": ["api.example.com", "login.example.com"],
        "home_writable": [".tool/chats"],
        "sign_in": sign_in,
    }))
    .unwrap()
}

fn table() -> serde_json::Value {
    json!({
        "name": "Tool",
        "program": "Tool CLI",
        "dir_env": "TOOL_CONFIG_DIR",
        "file": "login.json",
        "target": ".tool/login.json",
        "hosts": ["login.example.com"],
    })
}

#[test]
fn an_agent_never_reaches_the_hosts_of_the_sign_in() {
    let config = config(&table());
    config.validate("a").unwrap();
    let hosts = config.agent_hosts("a").unwrap();
    assert_eq!(hosts, [EgressHost::parse("api.example.com").unwrap()]);
}

#[test]
fn a_host_of_the_sign_in_opens_nothing_by_itself() {
    let mut config = config(&table());
    assert_eq!(config.check_sign_in_sites("a"), Ok(()));
    assert_eq!(config.sites_to_list(), None);
    config.sites.pop();
    let why = config.check_sign_in_sites("a").unwrap_err();
    assert!(why.contains("signs in at `login.example.com`"), "{why}");
    let all = config.sites_to_list().unwrap();
    assert_eq!(all, ["api.example.com", "login.example.com"]);
    // An agent that is signed in goes on without it.
    assert_eq!(config.check_agent_sites("a"), Ok(()));
}

#[test]
fn every_missing_site_is_asked_for_at_once() {
    let mut config = config(&table());
    config.sites.clear();
    config.needed_sites = vec!["api.example.com".to_owned()];
    let all = config.sites_to_list().unwrap();
    assert_eq!(all, ["api.example.com", "login.example.com"]);
    let why = config.check_sign_in_sites("a").unwrap_err();
    assert!(
        why.contains(r#"["api.example.com", "login.example.com"]"#),
        "{why}"
    );
}

#[test]
fn an_unsafe_table_is_refused() {
    for (key, value) in [
        ("dir_env", "HOME"),
        ("dir_env", "LD_PRELOAD_DIR"),
        ("dir_env", "A=B_DIR"),
        ("file", "../login.json"),
        ("file", "a/b"),
        ("file", ""),
        ("target", "../x"),
        ("target", "/x"),
        ("target", ".tool/chats/login.json"),
    ] {
        let mut bad = table();
        bad[key] = json!(value);
        assert!(config(&bad).validate("a").is_err(), "{key} = {value}");
    }
}
