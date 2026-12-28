//! What the window of AI models lists.

use super::*;

#[test]
fn a_model_shows_the_exact_one_behind_its_name() {
    let mut choices = choices();
    let exact = [("sonnet", "claude-sonnet-5"), ("opus", "opus")];
    let exact = exact.map(|(name, model)| (name.to_owned(), model.to_owned()));
    choices.agents[0].resolved = BTreeMap::from(exact);

    let listed = texts(&roles(&choices, None, false));
    assert!(
        listed[0].ends_with("claude · claude-sonnet-5"),
        "{listed:?}"
    );
    let listed = texts(&models(&choices, Role::Team, None, &Top::Role, false));
    assert!(listed.contains(&"  sonnet  claude-sonnet-5".to_owned()));
    // A name that says it already isn't repeated.
    assert!(listed.contains(&"  opus".to_owned()), "{listed:?}");
}

fn choice(agent: &str, model: Option<&str>) -> Choice {
    Choice {
        agent: agent.to_owned(),
        model: model.map(str::to_owned),
    }
}

fn choices() -> Choices {
    Choices {
        default: Some(choice("claude", Some("sonnet"))),
        team: Some(choice("claude", Some("opus"))),
        agents: vec![
            AgentModels {
                id: "claude".to_owned(),
                models: vec!["opus".to_owned(), "sonnet".to_owned()],
                resolved: BTreeMap::new(),
                problem: None,
            },
            AgentModels {
                id: "antigravity".to_owned(),
                models: Vec::new(),
                resolved: BTreeMap::new(),
                problem: None,
            },
        ],
        ..Choices::default()
    }
}

fn texts(screen: &Screen) -> Vec<String> {
    let text = |line: &Vec<Span>| line.iter().map(|s| s.text.as_str()).collect::<String>();
    screen.lines.iter().map(text).collect()
}

fn picks(screen: &Screen) -> Vec<Option<Choice>> {
    let pick = |row: &Row| match row {
        Row::Pick(choice) => Some(choice.clone()),
        _ => None,
    };
    screen.rows.iter().filter_map(pick).collect()
}

#[test]
fn every_role_shows_its_choice_or_the_default() {
    let screen = roles(&choices(), None, false);
    let lines = texts(&screen);
    assert!(lines[0].starts_with("Default") && lines[0].ends_with("claude · sonnet"));
    assert!(lines[1].starts_with("Chats") && lines[1].ends_with("default"));
    assert!(lines[2].starts_with("Team agents") && lines[2].ends_with("claude · opus"));
    let rows: Vec<&Row> = screen.rows[..3].iter().collect();
    assert_eq!(rows, HOME_ROLES.map(Row::Role).iter().collect::<Vec<_>>());
    assert_eq!(screen.lines.len(), screen.rows.len());
}

#[test]
fn orchestrator_role_and_footer_note_are_omitted() {
    assert_eq!(HOME_ROLES, [Role::Default, Role::Chats, Role::Team]);
    assert_eq!(CHAT_ROLES, [Role::ThisChat, Role::Team, Role::Default]);
    let screen = roles(&choices(), None, false);
    let joined = texts(&screen).join("\n").to_lowercase();
    assert!(!joined.contains("orchestrator"), "{joined}");
}

#[test]
fn probing_shows_inline_loading_indicator() {
    let mut uncached = choices();
    uncached.agents[1].models.clear();

    let roles_loading = texts(&roles(&uncached, None, true)).join("\n");
    assert!(roles_loading.contains(PROBING_ROLES), "{roles_loading}");
    let roles_ready = texts(&roles(&uncached, None, false)).join("\n");
    assert!(!roles_ready.contains(PROBING_ROLES), "{roles_ready}");

    let models_loading =
        texts(&models(&uncached, Role::Default, None, &Top::Role, true)).join("\n");
    assert!(models_loading.contains(PROBING_AGENT), "{models_loading}");
    assert!(!models_loading.contains(NO_MODELS), "{models_loading}");
}

/// An agent that told no model is offered as it is, and the model in use is
/// marked.
#[test]
fn a_chat_picks_from_the_models_of_each_agent() {
    let now = choice("claude", Some("sonnet"));
    let screen = models(&choices(), Role::ThisChat, Some(&now), &Top::Tabs, false);
    assert_eq!(
        picks(&screen),
        [
            Some(choice("claude", Some("opus"))),
            Some(now),
            Some(choice("antigravity", None)),
        ]
    );
    let lines = texts(&screen);
    assert!(lines[0].starts_with("[This chat]"), "{}", lines[0]);
    assert!(lines.contains(&"  sonnet  now".to_owned()));
    assert!(lines.iter().any(|l| l.contains("costs tokens")));
    assert_eq!(screen.lines.len(), screen.rows.len());
}

/// A role can go back to the default, and an agent in use without a model
/// stays on the list.
#[test]
fn a_role_can_use_the_default() {
    let now = choice("claude", None);
    let screen = models(&choices(), Role::Team, Some(&now), &Top::Role, false);
    assert_eq!(&picks(&screen)[..2], [None, Some(now)],);
    assert!(texts(&screen).contains(&"Use the default  claude · sonnet".to_owned()));
}

#[test]
fn control_characters_of_a_name_are_not_shown() {
    assert_eq!(choice("claude", Some("a\u{1b}b")).name(), "claude · ab");
}

/// An agent of a team only changes its model; one of no team may also be
/// another agent.
#[test]
fn an_agent_of_a_team_keeps_its_agent() {
    let now = choice("claude", Some("sonnet"));
    let of = |in_team| {
        let top = Top::Agent {
            id: "claude-6",
            in_team,
        };
        models(&choices(), Role::ThisChat, Some(&now), &top, false)
    };
    let team = of(true);
    assert_eq!(texts(&team)[0], "Model of: claude-6");
    assert_eq!(
        picks(&team),
        [Some(choice("claude", Some("opus"))), Some(now.clone())]
    );
    assert_eq!(picks(&of(false)).len(), 3);
}

#[test]
fn an_agent_without_models_says_why() {
    let mut choices = choices();
    choices.agents[1].models.clear();
    let screen = models(&choices, Role::Default, None, &Top::Role, false);
    assert!(texts(&screen).join("\n").contains("It lists no models."));
    choices.agents[1].problem = Some("no sandbox".to_owned());
    let screen = models(&choices, Role::Default, None, &Top::Role, false);
    assert!(
        texts(&screen)
            .join("\n")
            .contains("Its models can't be listed: no sandbox")
    );
}

#[test]
fn a_narrow_window_cuts_what_a_role_is_about_before_its_model() {
    let choices = choices();
    let wide = texts(&roles(&choices, Some(100), false));
    assert_eq!(wide, texts(&roles(&choices, None, false)));

    // 14 for the name and 15 for `claude · sonnet` leave 21 of 50.
    let half = texts(&roles(&choices, Some(50), false));
    assert_eq!(
        half[0],
        "Default       used by all the ot…  claude · sonnet"
    );
    assert!(
        half[..HOME_ROLES.len()]
            .iter()
            .all(|line| line.chars().count() <= 50),
        "{half:?}"
    );

    let narrow = texts(&roles(&choices, Some(32), false));
    assert_eq!(narrow[0], "Default       claude · sonnet");
}
