//! Pictures of what a tool shows (decision `0120`). The tool says what to draw
//! in its answer, and its own program draws it in another sandbox, which has
//! the look of the user's terminal and not the project.

use ruvi_harness_sandbox::{RunOutcome, RunStop};

use super::mcp::{ToolAnswer, is_png};
use super::{InstalledTool, ToolPlugins, ToolRight};
use crate::hidden_chars::show_hidden_lines;

/// Longest picture, in base64: an agent's answer has room for it.
const MAX_PICTURE_LEN: usize = super::mcp::MAX_LINE_LEN;
/// Most characters shown of why a program drew nothing.
const MAX_REASON_CHARS: usize = 300;

/// Said with a picture that may not look like what the user sees.
const NO_LOOK: &str = "The picture has a standard look, not the user's: the harness sees no \
    settings or fonts of their terminal (`terminal-look` in [plugin.ruvi-harness.service]).";

/// What a tool drew.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// The PNG image, in base64.
    pub png: String,
    /// Whether the tool had anything of the user's terminal to go by.
    pub has_look: bool,
}

impl ToolPlugins {
    /// `answer` with the picture that it asks for, or with why there is none:
    /// its text is still worth reading.
    pub(super) fn with_picture(
        &self,
        tool: &InstalledTool,
        mut answer: ToolAnswer,
        stop: &RunStop,
    ) -> ToolAnswer {
        let Some(input) = answer.to_draw.take() else {
            return answer;
        };
        let drawn = if tool.has(ToolRight::Picture) {
            self.runner.draw(tool, &input, stop)
        } else {
            Err("this version of the tool doesn't say that it needs `picture`".to_owned())
        };
        match drawn {
            Ok(picture) => {
                answer.images.push(picture.png);
                if !picture.has_look {
                    answer.text = format!("{}\n{NO_LOOK}", answer.text);
                }
            }
            Err(why) => {
                answer.failed = true;
                answer.text = format!("{}\nNo picture: {why}", answer.text);
            }
        }
        answer
    }
}

/// The picture that a program wrote, or why it didn't.
pub(super) fn png_of(run: &RunOutcome) -> Result<String, String> {
    if run.timed_out {
        return Err("it took too long to draw".to_owned());
    }
    let png = String::from_utf8_lossy(&run.stdout);
    let png = png.trim_end();
    if run.exit_code == Some(0) && is_png(png) && png.len() <= MAX_PICTURE_LEN {
        return Ok(png.to_owned());
    }
    let said = String::from_utf8_lossy(&run.stderr);
    let said: String = said.trim().chars().take(MAX_REASON_CHARS).collect();
    Err(if said.is_empty() {
        "the tool drew none".to_owned()
    } else {
        show_hidden_lines(&said)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(exit_code: i32, stdout: &str, stderr: &str) -> RunOutcome {
        RunOutcome {
            exit_code: Some(exit_code),
            stdout: stdout.into(),
            stderr: stderr.into(),
            timed_out: false,
        }
    }

    #[test]
    fn only_a_png_of_a_program_that_ended_well_is_a_picture() {
        const PNG: &str = "iVBORw0KGgo=";
        assert_eq!(png_of(&run(0, &format!("{PNG}\n"), "")).unwrap(), PNG);
        let long = format!("{PNG}{}", "A".repeat(MAX_PICTURE_LEN));
        for bad in [run(1, PNG, ""), run(0, "R0lGODlh", ""), run(0, &long, "")] {
            assert_eq!(png_of(&bad).unwrap_err(), "the tool drew none");
        }
        let why = png_of(&run(1, "", "install Xvfb\u{1b}[2J\n")).unwrap_err();
        assert_eq!(why, "install Xvfb\\u001b[2J");
        let late = RunOutcome {
            timed_out: true,
            ..run(0, PNG, "")
        };
        assert!(png_of(&late).unwrap_err().contains("too long"));
    }
}
