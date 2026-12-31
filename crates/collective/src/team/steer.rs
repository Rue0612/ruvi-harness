//! What the user does with one agent of a team, or says to all of them
//! (decision `0099`).

use super::talk::OPEN_LETTER;
use super::work::Stage;
use super::{Team, TeamError, Why, Work};

/// Most characters the user can write to all the agents of a goal: each new
/// agent reads all of it.
pub const MAX_SAID: usize = 8000;
/// What comes before the user's words.
const SAID: &str = "The user wrote this to every agent of this goal:";

impl Team {
    /// Whether the agent of `task` starts no turn, by itself or with the
    /// whole team.
    #[must_use]
    pub fn is_held(&self, task: &str) -> bool {
        self.paused.is_some() || self.work.get(task).is_some_and(Work::is_paused)
    }

    /// `task` starts no turn until the user goes on with it. One that runs
    /// ends first.
    ///
    /// # Errors
    ///
    /// When `agent` does not have the task, or is done with it.
    pub fn pause_agent(&mut self, task: &str, agent: &str) -> Result<(), TeamError> {
        self.steered(task, agent)?.paused = true;
        Ok(())
    }

    /// `task` goes on, also with another agent than the one that was paused.
    ///
    /// # Errors
    ///
    /// When it is not paused.
    pub fn go_on_with(&mut self, task: &str) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        if !work.is_paused() {
            return Err(TeamError::NotPaused);
        }
        work.paused = false;
        Ok(())
    }

    /// The user stopped `agent`, and decides what happens to `task`.
    ///
    /// # Errors
    ///
    /// When `agent` does not have the task, or is done with it.
    pub fn stop_agent(&mut self, task: &str, agent: &str) -> Result<(), TeamError> {
        self.steered(task, agent)?.give(agent);
        self.close(task, agent, Why::Stopped).map(drop)
    }

    /// The user wants a new agent on `task` in the place of `agent`.
    ///
    /// # Errors
    ///
    /// When `agent` does not have the task, or is done with it.
    pub fn replace_agent(&mut self, task: &str, agent: &str) -> Result<(), TeamError> {
        self.stop_agent(task, agent)?;
        self.retry(task)
    }

    /// The user writes `text` to every agent: those at work read it before
    /// their next turn, and later ones with their task. Returns how many are
    /// at work.
    ///
    /// # Errors
    ///
    /// When it is empty, or too much with what they wrote before.
    pub fn say(&mut self, text: &str) -> Result<usize, TeamError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(TeamError::NothingSaid);
        }
        let before = self.said.iter().map(|said| said.chars().count());
        if before.sum::<usize>() + text.chars().count() > MAX_SAID {
            return Err(TeamError::SaidTooMuch);
        }
        self.said.push(text.to_owned());
        let at_work = |(id, work): (&String, &Work)| work.is_at_work().then(|| id.clone());
        let tasks: Vec<String> = self.work.iter().filter_map(at_work).collect();
        for task in &tasks {
            if let Some(work) = self.work.get_mut(task) {
                work.mail.letters.push(format!("{SAID}\n{text}"));
            }
            self.call_back(task, OPEN_LETTER);
        }
        Ok(tasks.len())
    }

    /// What the user wrote to all the agents, for one that starts now.
    #[must_use]
    pub fn said_to_all(&self) -> Option<String> {
        (!self.said.is_empty()).then(|| format!("\n\n{SAID}\n{}", self.said.join("\n\n")))
    }

    /// The work on `task` while `agent` has it and is not done.
    fn steered(&mut self, task: &str, agent: &str) -> Result<&mut Work, TeamError> {
        let work = self.work_mut(task)?;
        if work.is_at_work() && work.its_agent() == Some(agent) {
            Ok(work)
        } else {
            Err(TeamError::NotItsAgent)
        }
    }
}

impl Work {
    /// Whether its agent has something left to do, also while it is closed
    /// and waits for others.
    const fn is_at_work(&self) -> bool {
        matches!(
            self.stage,
            Stage::Working { .. } | Stage::Joining { .. } | Stage::Back { .. }
        )
    }

    /// Whether the user paused it.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused && (self.is_at_work() || matches!(self.stage, Stage::Open))
    }
}
