//! The subcommands of `:harness`, and how they are read from what the user
//! typed.

/// The subcommands, in the order the usage message lists them.
const SUBCOMMANDS: &str = "project, code-map, teams, sign-in, notifications, notes, stats, commands, new, list, open, checkpoint, remove, discard, start, prompt, chat, cancel, stop, running, usage, restart";

/// `chat` took an agent id once.
const CHAT_TAKES_NO_ID: &str = "chat takes no id: it lists the chats, and Enter opens one";

/// One `:harness` subcommand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subcommand {
    /// Open the project's chat (harness decision `0110`).
    Home,
    /// Open the project's tab: teams, board and timeline (harness decision
    /// `0128`).
    Project,
    /// Open the map of the project's code (harness decision `0115`).
    CodeMap,
    /// Open the project's teams (harness decision `0044`).
    Teams,
    /// Open the window of sign-ins, optionally on one configured agent.
    SignIn(Option<String>),
    /// Choose what team events notify you (harness decision `0097`).
    Notifications,
    /// Open the notes kept for agents (harness decision `0103`).
    Notes,
    /// Open what the agents used (harness flight recorder design).
    Stats,
    /// Open the commands agents may run (harness decision `0112`).
    Commands,
    /// Create a worktree for this agent name.
    New(String),
    /// Show every agent worktree.
    List,
    /// Open a tab on the worktree.
    Open(String),
    /// Commit everything in the worktree to its branch, with an optional
    /// message.
    Checkpoint(String, Option<String>),
    /// Remove a worktree and its branch, only if no work would be lost.
    Remove(String),
    /// Remove a worktree and its branch, throwing away its changes.
    Discard(String),
    /// Start this configured agent, in a new worktree.
    Start(String),
    /// Send the text to a running agent and wait for its turn to end.
    Prompt(String, String),
    /// List the project's chats, to go on with one (harness decision
    /// `0024`).
    Chat,
    /// Stop the turn a running agent is on.
    Cancel(String),
    /// End a running agent. Its worktree stays.
    Stop(String),
    /// Show the running agents.
    Running,
    /// Show session token and cost usage against configured limits.
    Usage,
    /// End the daemon now, so that an update applies.
    Restart,
}

impl Subcommand {
    /// Whether the command changes the repository with git, so it must not
    /// run beside another such command. A prompt can run for minutes and
    /// must leave room for `cancel` and `stop`.
    #[must_use]
    pub fn uses_git(&self) -> bool {
        !matches!(
            self,
            Self::Home
                | Self::Project
                | Self::CodeMap
                | Self::Teams
                | Self::SignIn(_)
                | Self::Notifications
                | Self::Notes
                | Self::Stats
                | Self::Commands
                | Self::Prompt(..)
                | Self::Chat
                | Self::Cancel(_)
                | Self::Stop(_)
                | Self::Running
                | Self::Usage
                | Self::Restart
        )
    }
}

/// Parses the text after `:harness`. No subcommand means the
/// project's chat.
pub fn parse(args: &str) -> Result<Subcommand, String> {
    let args = args.trim();
    let (sub, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let rest = rest.trim();
    let one = |what: &str| match rest {
        "" => Err(format!("{sub} needs {what}")),
        arg if arg.contains(char::is_whitespace) => Err(format!("too many arguments: {args}")),
        arg => Ok(arg.to_owned()),
    };
    // Subcommands are typed in any case (Ruvi decision 0055); ids and text
    // keep theirs.
    match sub.to_ascii_lowercase().as_str() {
        "" => Ok(Subcommand::Home),
        "project" if rest.is_empty() => Ok(Subcommand::Project),
        "code-map" if rest.is_empty() => Ok(Subcommand::CodeMap),
        "teams" if rest.is_empty() => Ok(Subcommand::Teams),
        "sign-in" if rest.is_empty() => Ok(Subcommand::SignIn(None)),
        "sign-in" => one("an agent name").map(|agent| Subcommand::SignIn(Some(agent))),
        "notifications" if rest.is_empty() => Ok(Subcommand::Notifications),
        "notes" if rest.is_empty() => Ok(Subcommand::Notes),
        "stats" if rest.is_empty() => Ok(Subcommand::Stats),
        "commands" if rest.is_empty() => Ok(Subcommand::Commands),
        "new" => one("an agent name").map(Subcommand::New),
        "list" if rest.is_empty() => Ok(Subcommand::List),
        "open" => one("an agent id").map(Subcommand::Open),
        "checkpoint" => {
            let (id, message) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if id.is_empty() {
                return Err("checkpoint needs an agent id".to_owned());
            }
            let message = message.trim();
            Ok(Subcommand::Checkpoint(
                id.to_owned(),
                (!message.is_empty()).then(|| message.to_owned()),
            ))
        }
        "remove" => one("an agent id").map(Subcommand::Remove),
        "discard" => one("an agent id").map(Subcommand::Discard),
        "start" => one("an agent name").map(Subcommand::Start),
        "prompt" => {
            let (id, text) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let text = text.trim();
            if id.is_empty() || text.is_empty() {
                return Err("prompt needs an agent id and the text to send".to_owned());
            }
            Ok(Subcommand::Prompt(id.to_owned(), text.to_owned()))
        }
        "chat" if rest.is_empty() => Ok(Subcommand::Chat),
        "chat" => Err(CHAT_TAKES_NO_ID.to_owned()),
        "cancel" => one("an agent id").map(Subcommand::Cancel),
        "stop" => one("an agent id").map(Subcommand::Stop),
        "running" if rest.is_empty() => Ok(Subcommand::Running),
        "usage" if rest.is_empty() => Ok(Subcommand::Usage),
        "restart" if rest.is_empty() => Ok(Subcommand::Restart),
        _ => Err(format!("unknown subcommand `{args}` ({SUBCOMMANDS})")),
    }
}
