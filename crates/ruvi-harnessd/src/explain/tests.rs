//! Keys, prompts, answer checks and the disk cache.

use collective::cartography::symbol::SymbolKind;
use ruvi_harness_sandbox::CanaryRegistry;

use super::*;

fn key() -> SymbolKey {
    SymbolKey {
        path: "src/store.rs".to_owned(),
        qualname: "Store::save".to_owned(),
        kind: SymbolKind::Method,
    }
}

fn parts(symbol: &SymbolKey) -> KeyParts<'_> {
    KeyParts {
        agent: "claude",
        model: "opus",
        symbol,
        before: Some("sha256-ast1:aa"),
        after: Some("sha256-ast1:bb"),
        neighbors: vec!["n2", "n1"],
    }
}

#[test]
fn keys_ignore_neighbor_order_and_follow_every_part() {
    let symbol = key();
    let base = cache_key(&parts(&symbol));
    assert_eq!(base.len(), 64);
    let mut reordered = parts(&symbol);
    reordered.neighbors = vec!["n1", "n2"];
    assert_eq!(cache_key(&reordered), base);
    let mut other_model = parts(&symbol);
    other_model.model = "sonnet";
    assert_ne!(cache_key(&other_model), base);
    let mut changed_neighbor = parts(&symbol);
    changed_neighbor.neighbors = vec!["n1", "n3"];
    assert_ne!(cache_key(&changed_neighbor), base);
    let mut added = parts(&symbol);
    added.before = None;
    assert_ne!(cache_key(&added), base);
}

#[test]
fn the_prompt_holds_only_the_node_and_its_two_sides() {
    let text = prompt(&Question {
        title: "Store::save · L4–9",
        facts: "Changed. 2 callers.",
        before: Some("fn save() {}"),
        after: None,
        asked: Some("Why?"),
    });
    assert!(text.contains("Change: Store::save · L4–9\nFacts: Changed. 2 callers.\n"));
    assert!(text.contains("\nBefore:\nfn save() {}\n"));
    assert!(text.contains("\nAfter: (none)\n"));
    assert!(text.ends_with("\nThe reviewer asks: Why?\n"));
}

#[test]
fn answers_fold_to_one_clipped_paragraph() {
    let none = CanaryRegistry::new();
    assert_eq!(
        sanitize("  It saves\n\tto disk.  ", &none),
        Ok("It saves to disk.".to_owned())
    );
    let long = "word ".repeat(MAX_NODE_BODY_CHARS);
    assert_eq!(
        sanitize(&long, &none).unwrap().chars().count(),
        MAX_NODE_BODY_CHARS
    );
}

/// The same text is on the map and in a pull request.
#[test]
fn an_explanation_has_only_what_can_be_read() {
    let mut registry = CanaryRegistry::new();
    registry.register_secret("hunter22-secret");
    let seen = sanitize("It sa\u{200b}ves\u{e0041}.", &registry);
    assert_eq!(seen, Ok("It saves.".to_owned()));
    let split = sanitize("uses hunter\u{200b}22-secret", &registry);
    assert_eq!(split, Err(Refused::Secret));
    assert_eq!(sanitize("\u{200b}", &registry), Err(Refused::Empty));
}

#[test]
fn code_control_characters_secrets_and_empty_answers_are_refused() {
    let mut registry = CanaryRegistry::new();
    registry.register_secret("hunter22-secret");
    assert_eq!(
        sanitize("```rust\nfn x(){}\n```", &registry),
        Err(Refused::Code)
    );
    assert_eq!(sanitize("bell \u{7}", &registry), Err(Refused::Control));
    assert_eq!(
        sanitize("uses hunter22-secret", &registry),
        Err(Refused::Secret)
    );
    assert_eq!(
        sanitize("key sk-ant-0123456789abcdefghij", &registry),
        Err(Refused::Secret)
    );
    assert_eq!(sanitize(" \n ", &registry), Err(Refused::Empty));
}

#[test]
fn lines_are_one_based_and_inclusive() {
    let text = "a\nb\nc\nd\n";
    assert_eq!(lines_of(text, 2, 3), "b\nc");
    assert_eq!(lines_of(text, 4, 9), "d");
    assert_eq!(lines_of(text, 9, 9), "");
}

fn entry(text: &str) -> StoredExplanation {
    StoredExplanation {
        text: text.to_owned(),
        agent_id: "a-1".to_owned(),
        session_id: "s-1".to_owned(),
    }
}

#[test]
fn the_store_keeps_answers_by_key_and_purges() {
    let data = tempfile::tempdir().unwrap();
    let store = ExplanationStore::new(data.path(), "repo-1");
    let symbol = key();
    let key = cache_key(&parts(&symbol));
    assert_eq!(store.get(&key), None);
    store.put(&key, &entry("It saves.")).unwrap();
    assert_eq!(store.get(&key), Some(entry("It saves.")));
    assert!(
        data.path()
            .join("repos/repo-1/explanations")
            .join(format!("{key}.toml"))
            .is_file()
    );
    assert!(store.put("../escape", &entry("x")).is_err());
    store.purge().unwrap();
    assert_eq!(store.get(&key), None);
    store.purge().unwrap();
}

#[test]
fn eviction_removes_the_least_recently_used() {
    let data = tempfile::tempdir().unwrap();
    let store = ExplanationStore::new(data.path(), "repo-1");
    let keys: Vec<String> = (0..3u8).map(|i| format!("{i:0>64}")).collect();
    for key in &keys {
        store.put(key, &entry(key)).unwrap();
        // File times need to differ for the order to show.
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(store.get(&keys[0]).is_some());
    store.evict(2).unwrap();
    assert!(store.get(&keys[0]).is_some());
    assert_eq!(store.get(&keys[1]), None);
    assert!(store.get(&keys[2]).is_some());
}

#[test]
fn answers_nobody_used_are_forgotten() {
    let data = tempfile::tempdir().unwrap();
    let store = ExplanationStore::new(data.path(), "repo-1");
    let key = "a".repeat(64);
    store.put(&key, &entry("It saves.")).unwrap();
    forget_unused(data.path(), std::time::Duration::from_secs(60));
    assert!(store.get(&key).is_some());
    std::thread::sleep(std::time::Duration::from_millis(20));
    forget_unused(data.path(), std::time::Duration::ZERO);
    assert_eq!(store.get(&key), None);
}
