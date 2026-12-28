use super::*;

/// Models that only told their names.
fn named(ids: &[&str]) -> Vec<ModelDescriptor> {
    ids.iter().map(|id| told(id, None)).collect()
}

fn told(id: &str, exact: Option<&str>) -> ModelDescriptor {
    ModelDescriptor {
        id: id.to_owned(),
        label: id.to_owned(),
        context_window: None,
        resolved_model: exact.map(str::to_owned),
    }
}

fn choice(agent: &str, model: &str) -> ModelChoice {
    ModelChoice {
        agent: agent.to_owned(),
        model: Some(model.to_owned()),
    }
}

#[test]
fn what_has_no_choice_of_its_own_runs_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let models = Models::new(&SharedDir::new(dir.path()));
    let chosen = |for_what| models.chosen(for_what, |_| true);
    assert_eq!(chosen(ModelUse::Team), None);

    let sonnet = choice("claude", "sonnet");
    models
        .choose(ModelUse::Default, Some(sonnet.clone()))
        .unwrap();
    let opus = choice("claude", "opus");
    models.choose(ModelUse::Team, Some(opus.clone())).unwrap();
    assert_eq!(chosen(ModelUse::Chats), Some(sonnet.clone()));
    assert_eq!(chosen(ModelUse::Team), Some(opus));

    models.choose(ModelUse::Team, None).unwrap();
    assert_eq!(chosen(ModelUse::Team), Some(sonnet));
}

#[test]
fn an_agent_that_left_the_config_is_not_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let models = Models::new(&SharedDir::new(dir.path()));
    let (gone, kept) = (choice("gone", "a"), choice("claude", "opus"));
    models.choose(ModelUse::Chats, Some(gone)).unwrap();
    models
        .choose(ModelUse::Default, Some(kept.clone()))
        .unwrap();
    let chosen = models.chosen(ModelUse::Chats, |agent| agent == "claude");
    assert_eq!(chosen, Some(kept));
}

#[test]
fn the_choices_outlive_the_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let models = Models::new(&SharedDir::new(dir.path()));
    let opus = choice("claude", "opus");
    models.choose(ModelUse::Chats, Some(opus.clone())).unwrap();
    let listed = [told("opus", Some("claude-opus-5")), told("sonnet", None)];
    models.learn("claude", &listed).unwrap();

    let again = Models::new(&SharedDir::new(dir.path()));
    assert_eq!(again.own(ModelUse::Chats), Some(opus));
    assert_eq!(again.seen("claude"), ["opus", "sonnet"]);
    let exact = BTreeMap::from([("opus".to_owned(), "claude-opus-5".to_owned())]);
    assert_eq!(again.resolved("claude"), exact);

    std::fs::write(dir.path().join(MODELS_FILE), "{").unwrap();
    assert_eq!(
        Models::new(&SharedDir::new(dir.path())).own(ModelUse::Chats),
        None
    );
}

#[test]
fn a_name_that_could_be_an_option_is_not_a_model() {
    let dir = tempfile::tempdir().unwrap();
    let models = Models::new(&SharedDir::new(dir.path()));
    let long = "a".repeat(MAX_MODEL_BYTES + 1);
    let names = ["--help", "", "a b", "a\u{1b}[31m", &long, "org/model:1.5"];
    models.learn("claude", &named(&names)).unwrap();
    assert_eq!(models.seen("claude"), ["org/model:1.5"]);
}

/// Another project's service may have been taken over.
#[test]
fn what_another_service_wrote_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let bad = r#"{"default":{"agent":"a","model":"--help"},"seen":{"a":["--help","opus"]}}"#;
    std::fs::write(dir.path().join(MODELS_FILE), bad).unwrap();
    let models = Models::new(&SharedDir::new(dir.path()));
    assert_eq!(models.chosen(ModelUse::Chats, |_| true), None);
    assert_eq!(models.seen("a"), ["opus"]);
}

#[test]
fn a_file_without_the_exact_models_is_asked_again() {
    let dir = tempfile::tempdir().unwrap();
    let old = r#"{"seen":{"claude":["opus"]}}"#;
    std::fs::write(dir.path().join(MODELS_FILE), old).unwrap();
    let models = Models::new(&SharedDir::new(dir.path()));
    assert_eq!(models.seen("claude"), ["opus"]);
    assert!(!models.has_seen("claude"));
    models.learn("claude", &named(&["opus"])).unwrap();
    assert!(models.has_seen("claude"));
}

#[test]
fn an_exact_model_is_checked_as_a_name_is() {
    let dir = tempfile::tempdir().unwrap();
    let models = Models::new(&SharedDir::new(dir.path()));
    let listed = [told("opus", Some("a\u{1b}[31m"))];
    models.learn("claude", &listed).unwrap();
    assert_eq!(models.seen("claude"), ["opus"]);
    assert!(models.resolved("claude").is_empty());
}
