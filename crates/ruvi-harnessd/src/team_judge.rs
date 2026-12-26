//! What a run of a task's judging test says to the agent of the task
//! (decision `0032`): the error, never the test's code.
//!
//! The output is untrusted: the agent's own code runs in the test and prints
//! what it likes. So only the panic of this test or the compiler's error
//! lines are kept, cut, and with hidden characters made visible. An agent
//! that hides the test's code inside its own panic can still read it; the
//! user's review is what catches that.

use collective::compact::libtest::compact_test_output;
use collective::team::Failure;

use crate::agent_zone_c::ConsoleRun;
use crate::backend::permission::cut_chars;
use crate::hidden_chars::show_hidden;
use crate::proofs::{TestRun, parse_test_run};

/// Longest message, in characters.
const MAX_MESSAGE_CHARS: usize = 2_000;
/// Most lines of a panic.
const MAX_PANIC_LINES: usize = 20;
/// Most errors of a build.
const MAX_ERRORS: usize = 5;
/// Shortest line of the test's code that may not be told.
const MIN_SECRET_CHARS: usize = 12;
/// How the line that names a panic's place looks around the place.
const PANICKED_AT: &str = " panicked at ";
/// How a failed `assert!` starts, before the test's own code.
const ASSERTION: &str = "assertion failed: ";
/// How a backtrace hint starts.
const NOTE: &str = "note: ";
/// How the compiler's errors start.
const ERROR: &str = "error";
/// Errors that only sum up the others.
const SUMMARIES: &[&str] = &["error: could not compile", "error: aborting"];
/// How the compiler names the place of an error.
const ARROW: &str = "--> ";

/// The test that judges a task.
#[derive(Clone, Copy, Debug)]
pub struct Judged<'a> {
    /// Its path, as libtest prints it.
    pub path: &'a str,
    /// Its file.
    pub file: &'a str,
    /// The whole code of the file.
    pub code: &'a str,
}

/// How the test failed in `run`, or `None` when it passed.
#[must_use]
pub fn failure(run: &ConsoleRun, test: &Judged<'_>) -> Option<Failure> {
    let exit_code = if run.timed_out { None } else { run.exit_code };
    let (message, at) = match parse_test_run(&run.stdout, test.path, exit_code) {
        TestRun::Passed if exit_code == Some(0) => return None,
        TestRun::Failed => panic_of(&run.stdout, test.path),
        TestRun::Passed | TestRun::BuildFailed => build_errors(&run.stderr),
        TestRun::Unfinished => ("the test did not end in time".to_owned(), None),
        TestRun::NotFound => {
            let file = test.file;
            let message = format!(
                "no such test was built: `{file}` has to be a module of the crate, declared with \
                 `#[cfg(test)]`"
            );
            (message, None)
        }
    };
    Some(Failure {
        message: tell(&message, test.code),
        at: at.map(|at| show_hidden(&at)),
    })
}

/// The panic of the test at `path`, and its place.
fn panic_of(stdout: &str, path: &str) -> (String, Option<String>) {
    let report = compact_test_output(stdout);
    let output = report
        .failures
        .into_iter()
        .find(|failure| failure.name == path)
        .map(|failure| failure.output)
        .unwrap_or_default();
    let place = |line: &String| {
        let (_, at) = line.split_once(PANICKED_AT)?;
        Some(at.trim_end_matches(':').to_owned())
    };
    let Some((start, at)) = output
        .iter()
        .enumerate()
        .find_map(|(n, line)| Some((n, place(line)?)))
    else {
        return ("the test failed and said nothing".to_owned(), None);
    };
    let lines = output[start + 1..].iter().take(MAX_PANIC_LINES);
    let message: Vec<&str> = lines
        .map(String::as_str)
        .take_while(|line| !line.starts_with(NOTE))
        .map(|line| {
            if line.starts_with(ASSERTION) {
                "an assertion of the test failed"
            } else {
                line
            }
        })
        .collect();
    (message.join("\n").trim_end().to_owned(), Some(at))
}

/// The compiler's errors without the code they quote, and the place of the
/// first one.
fn build_errors(stderr: &str) -> (String, Option<String>) {
    let mut errors = Vec::new();
    let mut at = None;
    for line in stderr.lines() {
        let summary = SUMMARIES.iter().any(|start| line.starts_with(start));
        if line.starts_with(ERROR) && !summary {
            errors.push(line);
        } else if let Some(place) = line.trim_start().strip_prefix(ARROW)
            && errors.len() == 1
            && at.is_none()
        {
            at = Some(place.to_owned());
        }
    }
    errors.truncate(MAX_ERRORS);
    if errors.is_empty() {
        return ("cargo could not build the test".to_owned(), None);
    }
    let message = format!("the test does not build:\n{}", errors.join("\n"));
    (message, at)
}

/// `message` as the agent may read it: cut, with hidden characters seen, and
/// without lines that hold a line of the test's code.
fn tell(message: &str, code: &str) -> String {
    let secrets: Vec<&str> = code
        .lines()
        .map(str::trim)
        .filter(|line| line.chars().count() >= MIN_SECRET_CHARS)
        .collect();
    let lines: Vec<String> = message
        .lines()
        .map(|line| {
            if secrets.iter().any(|secret| line.contains(secret)) {
                "(a line with code of the test is not shown)".to_owned()
            } else {
                show_hidden(line)
            }
        })
        .collect();
    cut_chars(&lines.join("\n"), MAX_MESSAGE_CHARS)
}

#[cfg(test)]
#[path = "team_judge_tests.rs"]
mod tests;
