//! What the window of AI models shows (harness decision `0042`): the roles,
//! and the models to pick from for one of them. Only lines; `models_view`
//! asks the daemon and takes the keys.

use std::collections::BTreeMap;

use ruvi_plugin_sdk::protocol::{Span, Style};
use serde::{Deserialize, Serialize};

use crate::chat_output::clean;
use crate::fit;
use crate::mode::span;

/// Between an agent's name and its model.
const SEPARATOR: &str = " · ";
/// In the place of a model while the agent picks it.
const BY_ITSELF: &str = "the one it uses by itself";
/// Under an agent that has none to choose from.
const NO_MODELS: &str = "It lists no models.";
/// Shown while background probes check agents for available models.
const PROBING_ROLES: &str = "Checking agents for available models...";
/// Shown under an uncached agent while its models are being probed.
const PROBING_AGENT: &str = "Checking available models...";
/// The line that drops a role's own choice.
const USE_DEFAULT: &str = "Use the default";
/// Columns of the parts of a role's line.
const NAME_COLUMNS: usize = 14;
const ABOUT_COLUMNS: usize = 34;
/// Narrower than this, what a role is about says too little to be shown.
const LEAST_ABOUT_COLUMNS: usize = 12;

/// An agent, and the model it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub agent: String,
    /// `None` for the one the agent uses by itself.
    #[serde(default)]
    pub model: Option<String>,
}

impl Choice {
    /// `claude · sonnet`, or only the agent.
    #[must_use]
    pub fn name(&self) -> String {
        let name = match &self.model {
            Some(model) => format!("{}{SEPARATOR}{model}", self.agent),
            None => self.agent.clone(),
        };
        clean(&name)
    }
}

/// An agent of the config, and the models it told when asked last.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct AgentModels {
    pub id: String,
    #[serde(default)]
    pub models: Vec<String>,
    /// The exact model behind a name of `models`, when the agent told it.
    #[serde(default)]
    pub resolved: BTreeMap<String, String>,
    /// Why it could not say them.
    #[serde(default)]
    pub problem: Option<String>,
}

/// The `model/list` answer.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Choices {
    pub default: Option<Choice>,
    pub chats: Option<Choice>,
    pub orchestrator: Option<Choice>,
    pub team: Option<Choice>,
    pub agents: Vec<AgentModels>,
}

impl Choices {
    /// The choice of `role` itself.
    #[must_use]
    pub const fn own(&self, role: Role) -> Option<&Choice> {
        match role {
            Role::ThisChat => None,
            Role::Default => self.default.as_ref(),
            Role::Chats => self.chats.as_ref(),
            Role::Orchestrator => self.orchestrator.as_ref(),
            Role::Team => self.team.as_ref(),
        }
    }

    /// The exact model behind `choice`, when it isn't its name already.
    fn exact(&self, choice: &Choice) -> Option<&str> {
        let model = choice.model.as_ref()?;
        let agent = self.agents.iter().find(|a| a.id == choice.agent)?;
        let exact = agent.resolved.get(model)?;
        (exact != model).then_some(exact.as_str())
    }

    /// `choice` by its exact model, when the agent told it.
    fn shown(&self, choice: &Choice) -> String {
        match self.exact(choice) {
            Some(exact) => clean(&format!("{}{SEPARATOR}{exact}", choice.agent)),
            None => choice.name(),
        }
    }
}

/// What a model is chosen for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The chat the window was opened from.
    ThisChat,
    Default,
    Chats,
    Orchestrator,
    Team,
}

/// The roles of the home's list.
pub const HOME_ROLES: [Role; 4] = [Role::Default, Role::Chats, Role::Orchestrator, Role::Team];
/// The roles on top of a chat's window.
pub const CHAT_ROLES: [Role; 4] = [
    Role::ThisChat,
    Role::Orchestrator,
    Role::Team,
    Role::Default,
];

impl Role {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ThisChat => "This chat",
            Self::Default => "Default",
            Self::Chats => "Chats",
            Self::Orchestrator => "Orchestrator",
            Self::Team => "Team agents",
        }
    }

    const fn about(self) -> &'static str {
        match self {
            Self::ThisChat => "the agent you are talking to",
            Self::Default => "used by all the others",
            Self::Chats => "the agents you talk to",
            Self::Orchestrator => "answers in the project's chat",
            Self::Team => "each does one task of a plan",
        }
    }

    /// What the window says under the models.
    const fn notes(self) -> &'static [&'static str] {
        match self {
            Self::ThisChat => &[
                "Same agent: it remembers everything, from your next message.",
                "Another agent reads this chat again, which costs tokens,",
                "and the chat goes to that company too.",
            ],
            Self::Default => &[
                "For the roles without a choice of their own.",
                "Agents that already work keep their model.",
            ],
            Self::Chats | Self::Team => &["Agents that start from now on use it."],
            Self::Orchestrator => &[
                "It answers in the project's chat, from your next message.",
                "Another agent gets the last messages,",
                "so they go to that company too.",
            ],
        }
    }
}

/// What stands on top of the models.
#[derive(Clone, Copy, Debug)]
pub enum Top<'a> {
    /// The role they are for.
    Role,
    /// The roles of a chat's window.
    Tabs,
    /// One agent of the map.
    Agent { id: &'a str, in_team: bool },
}

impl Top<'_> {
    /// What the window says under the models.
    const fn notes(self, role: Role) -> &'static [&'static str] {
        match self {
            Self::Agent { in_team: true, .. } => &[
                "It does a task of a team, so it stays the same agent.",
                "It remembers everything, from its next turn.",
            ],
            Self::Agent { .. } => &[
                "Same agent: it remembers everything, from its next turn.",
                "Another agent reads its chat again, which costs tokens,",
                "and the chat goes to that company too.",
            ],
            Self::Role | Self::Tabs => role.notes(),
        }
    }
}

/// What `<CR>` on a line does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Nothing.
    Text,
    /// Shows the models for the role.
    Role(Role),
    /// Takes the choice; `None` goes back to the default.
    Pick(Option<Choice>),
}

/// The lines of the window, and what each one does.
#[derive(Debug, Default)]
pub struct Screen {
    pub lines: Vec<Vec<Span>>,
    pub rows: Vec<Row>,
}

impl Screen {
    fn add(&mut self, line: Vec<Span>, row: Row) {
        self.lines.push(line);
        self.rows.push(row);
    }

    fn text(&mut self, text: &str, style: Style) {
        self.add(vec![span(text, style)], Row::Text);
    }
}

/// The column of what each role is about, in a window of `cols` columns
/// whose longest model takes `value`. `None` when there is no room for it.
fn about_columns(cols: Option<u16>, value: usize) -> Option<usize> {
    let Some(cols) = cols else {
        return Some(ABOUT_COLUMNS);
    };
    let room = usize::from(cols).saturating_sub(NAME_COLUMNS + value);
    (room >= LEAST_ABOUT_COLUMNS).then(|| room.min(ABOUT_COLUMNS))
}

/// Every role, and what is chosen for it, in a window of `cols` columns,
/// when Ruvi says how many it has.
#[must_use]
pub fn roles(choices: &Choices, cols: Option<u16>, probing: bool) -> Screen {
    let mut screen = Screen::default();
    let values = HOME_ROLES.map(|role| match choices.own(role) {
        Some(choice) => span(choices.shown(choice), Style::Ok),
        None if role == Role::Default => span("not chosen", Style::Muted),
        None => span("default", Style::Muted),
    });
    let longest = values.iter().map(|value| fit::width(&value.text)).max();
    let about = about_columns(cols, longest.unwrap_or_default());
    for (role, value) in HOME_ROLES.into_iter().zip(values) {
        let name = span(format!("{:NAME_COLUMNS$}", role.name()), Style::Normal);
        let mut line = vec![name];
        if let Some(columns) = about {
            line.push(span(fit::column(role.about(), columns), Style::Muted));
        }
        line.push(value);
        screen.add(line, Row::Role(role));
    }
    screen.text("", Style::Normal);
    if probing {
        screen.text(PROBING_ROLES, Style::Muted);
    }
    screen.text("Agents that already work keep their model.", Style::Muted);
    screen
}

/// The models to pick from for `role`, under `top`. `now` marks the one it
/// has.
#[must_use]
pub fn models(
    choices: &Choices,
    role: Role,
    now: Option<&Choice>,
    top: &Top<'_>,
    probing: bool,
) -> Screen {
    let mut screen = Screen::default();
    match *top {
        Top::Role => screen.text(&format!("Model of: {}", role.name()), Style::Accent),
        Top::Agent { id, .. } => screen.text(&format!("Model of: {}", clean(id)), Style::Accent),
        Top::Tabs => {
            let mut line = Vec::new();
            for tab in CHAT_ROLES {
                let (text, style) = if tab == role {
                    (format!("[{}]", tab.name()), Style::Accent)
                } else {
                    (format!(" {} ", tab.name()), Style::Muted)
                };
                line.push(span(text, style));
                line.push(span(" ", Style::Normal));
            }
            screen.add(line, Row::Text);
        }
    }
    screen.text("", Style::Normal);
    let marked = |line: &mut Vec<Span>, choice: Option<&Choice>| {
        if choice == now {
            line.push(span("  now", Style::Ok));
        }
    };
    if !matches!(role, Role::ThisChat | Role::Default) {
        let default = choices.default.as_ref();
        let default = default.map_or_else(|| "not chosen".to_owned(), |c| choices.shown(c));
        let mut line = vec![
            span(USE_DEFAULT, Style::Normal),
            span(format!("  {default}"), Style::Muted),
        ];
        marked(&mut line, None);
        screen.add(line, Row::Pick(None));
    }
    // An agent of a team only changes its model.
    let only = match (top, now) {
        (Top::Agent { in_team: true, .. }, Some(now)) => Some(now.agent.as_str()),
        _ => None,
    };
    let agents = choices.agents.iter();
    for agent in agents.filter(|a| only.is_none_or(|only| a.id == only)) {
        screen.text(&clean(&agent.id), Style::Muted);
        let choice = |model: Option<&String>| Choice {
            agent: agent.id.clone(),
            model: model.cloned(),
        };
        let mut offered: Vec<Choice> = agent.models.iter().map(|m| choice(Some(m))).collect();
        // Listed alone when the agent told no model, and when it is the one
        // in use.
        if offered.is_empty() || now == Some(&choice(None)) {
            offered.insert(0, choice(None));
        }
        let names = agent.models.iter().map(|m| m.chars().count());
        let column = names.max().unwrap_or_default();
        for choice in offered {
            let model = choice.model.as_deref().unwrap_or(BY_ITSELF);
            let mut line = vec![span(format!("  {}", clean(model)), Style::Normal)];
            if let Some(exact) = choices.exact(&choice) {
                let gap = column.saturating_sub(model.chars().count()) + 2;
                line.push(span(format!("{:gap$}{}", "", clean(exact)), Style::Muted));
            }
            marked(&mut line, Some(&choice));
            screen.add(line, Row::Pick(Some(choice)));
        }
        if agent.models.is_empty() {
            let why = if probing && agent.problem.is_none() {
                PROBING_AGENT.to_owned()
            } else {
                agent.problem.as_deref().map_or_else(
                    || NO_MODELS.to_owned(),
                    |problem| format!("Its models can't be listed: {}", clean(problem)),
                )
            };
            screen.text(&format!("    {why}"), Style::Muted);
        }
    }
    screen.text("", Style::Normal);
    for note in top.notes(role) {
        screen.text(note, Style::Muted);
    }
    screen
}

#[cfg(test)]
#[path = "models_rows_tests.rs"]
mod tests;
