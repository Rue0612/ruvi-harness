//! What an agent of a team asks the user for (harness decision `0049`).

use ruvi_harnessd::agent_shell::TOOL_SHELL;

use crate::team_list::Ask;

/// `run a command`, `use 2 tools`: what the calls of `asks` would do.
pub fn asked(asks: &[Ask]) -> String {
    let (does, what) = if asks.iter().all(|ask| ask.tool == TOOL_SHELL) {
        ("run", "command")
    } else {
        ("use", "tool")
    };
    match asks.len() {
        0 | 1 => format!("{does} a {what}"),
        many => format!("{does} {many} {what}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_says_what_its_agent_wants_to_do() {
        let ask = |tool: &str| Ask {
            tool: tool.to_owned(),
        };
        let shell = || ask(TOOL_SHELL);
        assert_eq!(asked(&[shell()]), "run a command");
        assert_eq!(asked(&[shell(), shell()]), "run 2 commands");
        assert_eq!(asked(&[ask("WebFetch")]), "use a tool");
        assert_eq!(asked(&[shell(), ask("WebFetch")]), "use 2 tools");
    }
}
