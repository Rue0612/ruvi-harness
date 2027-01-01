//! Settings of the harness's home tab (`[plugin.ruvi-harness.config.home]`)
//! and of its keys (`[plugin.ruvi-harness.config.keys]`), harness decision
//! `0022`. The daemon only checks them; the plugin uses them.

use std::ops::RangeInclusive;

use serde::{Deserialize, Deserializer, Serialize, de::Error};

/// Times the animation takes, in milliseconds.
const MILLIS: RangeInclusive<u64> = 1..=10_000;
/// Blinks before the cursor stays lit.
const BLINKS: RangeInclusive<u32> = 0..=20;

/// The logo's animation, as the brand guide has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HomeConfig {
    /// `false` shows the finished logo at once.
    pub animation: bool,
    /// Blinks on the h before the cursor stays lit.
    #[serde(deserialize_with = "blinks")]
    pub blinks: u32,
    /// Per letter of `ruvi`.
    #[serde(deserialize_with = "millis")]
    pub type_ms: u64,
    /// Lit, then dark, this long in each blink.
    #[serde(deserialize_with = "millis")]
    pub blink_ms: u64,
    /// The short pauses before `ruvi` and before `harness`.
    #[serde(deserialize_with = "millis")]
    pub start_ms: u64,
    /// How long the cursor waits after `ruvi`.
    #[serde(deserialize_with = "millis")]
    pub hold_ms: u64,
    /// Per frame of the braille dots.
    #[serde(deserialize_with = "millis")]
    pub frame_ms: u64,
}

impl Default for HomeConfig {
    fn default() -> Self {
        Self {
            animation: true,
            blinks: 2,
            type_ms: 140,
            blink_ms: 600,
            start_ms: 300,
            hold_ms: 520,
            frame_ms: 70,
        }
    }
}

/// Keys of the home and of the chat's text box, in Vim notation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KeysConfig {
    /// Switches Build and Plan, while writing.
    pub switch_mode: String,
    /// Goes to the next agent, while writing in the home.
    pub switch_agent: String,
    /// The home's menu: write to a new agent. A letter or digit also works
    /// on the map.
    pub new_agent: String,
    /// The home's menu: the map of agents.
    pub map: String,
    /// The home's menu: what waits for you.
    pub pending: String,
    /// The home's menu: the worktrees.
    pub worktrees: String,
    /// The home's menu: the commands that agents may run.
    pub commands: String,
    /// Allows a command, in that list.
    pub add_command: String,
    /// Takes the command under the cursor off that list.
    pub remove_command: String,
    /// The home's menu: the notes that the project keeps for its agents.
    pub notes: String,
    /// Opens all of the note under the cursor in its own window, in that list.
    pub read_note: String,
    /// Opens the note under the cursor as text, in that list.
    pub edit_note: String,
    /// Deletes the note under the cursor, after a question.
    pub delete_note: String,
    /// Deletes the notes of the same chat, or of every agent, after a
    /// question.
    pub delete_notes: String,
    /// Looks for a word in the notes.
    pub find_note: String,
    /// The home's menu: the saved chats.
    pub chats: String,
    /// The saved chats, while writing in the home.
    pub open_chats: String,
    /// Deletes the chat under the cursor, in the list of saved chats.
    pub delete_chat: String,
    /// The map: pauses the goal of the card, or goes on with it.
    pub pause_goal: String,
    /// The map: stops the goal of the card, after a question.
    pub stop_goal: String,
    /// The map: pauses the agent of the card, or goes on with it.
    pub pause_agent: String,
    /// The map: stops the agent of the card, after a question.
    pub stop_agent: String,
    /// The map: writes to every agent of the goal.
    pub write_all: String,
    /// The map: accepts the work of the task under the cursor.
    pub accept_task: String,
    /// The map: gives the task to a new agent.
    pub retry_task: String,
    /// The map: takes a finished goal off it.
    pub read_goal: String,
    /// The map: takes every finished goal off it.
    pub read_all: String,
    /// The map: lists all the teams, on the card of the project.
    pub all_teams: String,
    /// On the project's card: copy the tasks of `TASKS.md` to the plan.
    pub copy_tasks: String,
    /// The map: shows everything that waits in the project or team of the
    /// card.
    pub all_waits: String,
    /// There: marks the request under the cursor to be allowed once.
    pub allow_call: String,
    /// There: marks it to be denied.
    pub deny_call: String,
    /// There: writes the command for an agent that asks for access.
    pub write_command: String,
    /// There: shows what changed in a command that was allowed.
    pub show_change: String,
    /// There: sends the answers that are marked.
    pub send_answers: String,
    /// The map: puts the work of the card in the plan, or changes its task.
    pub keep_task: String,
    /// The map: opens the pages of the plan of the goal under the cursor.
    pub goal_plan: String,
    /// The map: shows what each task of the goal under the cursor does.
    pub goal_tasks: String,
    /// The map: starts the plan of the card, after a question.
    pub start_plan: String,
    /// The map: drops the plan, after a question.
    pub refuse_plan: String,
    /// The map: asks the agent that wrote the plan for changes.
    pub ask_plan: String,
    /// The map: opens the plan as text.
    pub edit_plan: String,
    /// The map: goes back to the plan before its last change.
    pub undo_plan: String,
    /// The pages of a plan: the next one.
    pub next_page: String,
    /// The pages of a plan: the one before.
    pub previous_page: String,
    /// The map: changes the model of the agent of the card, in its menu.
    pub map_model: String,
    /// The home's menu: the AI models.
    pub models: String,
    /// The home's menu: who the agents are signed in as.
    pub sign_ins: String,
    /// Changes the AI of a chat, while writing in it.
    pub change_model: String,
    /// The home's menu: the spending limits.
    pub limits: String,
    /// The home's menu: what the user is told of.
    pub notifications: String,
    /// The map: changes the limit of the agent of the card, in its menu.
    pub map_limit: String,
    /// Changes the spending limits from a chat, while writing in it.
    pub change_limit: String,
    /// Goes to the next role, in a chat's window of AI models.
    pub next_role: String,
    /// In the home's window of AI models: goes back, or drops the choice of
    /// a role.
    pub back: String,
    /// The code map: goes to the next part that changed.
    pub code_map_next: String,
    /// The code map: puts the parts in other folders.
    pub code_map_organize: String,
    /// The code map: keeps the folders that were suggested.
    pub code_map_keep: String,
    /// The code map: goes back to the folders from before.
    pub code_map_back: String,
    /// The screen of a project's teams.
    pub teams: TeamKeys,
}

/// Keys of the screen of a project's teams (decision `0044`). Those of the
/// cards are a letter or digit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TeamKeys {
    /// Uses the teams on the screen.
    pub accept: String,
    /// Renames a team.
    pub rename: String,
    /// Joins a team with another.
    pub join: String,
    /// Chooses the other project that a team works on.
    pub with: String,
    /// Adds a folder or file to a team.
    pub add: String,
    /// Removes a team.
    pub remove: String,
    /// Makes an empty team.
    pub new: String,
    /// Undoes the last change.
    pub undo: String,
    /// Suggests the teams again.
    pub suggest: String,
    /// Stops choosing a team.
    pub cancel: String,
    /// In a team: marks a folder or file.
    pub mark: String,
    /// In a team: makes a new one of what is marked.
    pub split: String,
    /// In a team: sends what is marked to another.
    pub send: String,
    /// In a team: takes out what is marked.
    pub take_out: String,
}

impl Default for TeamKeys {
    fn default() -> Self {
        Self {
            accept: "y".to_owned(),
            rename: "r".to_owned(),
            join: "J".to_owned(),
            with: "w".to_owned(),
            add: "p".to_owned(),
            remove: "x".to_owned(),
            new: "n".to_owned(),
            undo: "u".to_owned(),
            suggest: "S".to_owned(),
            cancel: "c".to_owned(),
            mark: "<Space>".to_owned(),
            split: "s".to_owned(),
            send: "m".to_owned(),
            take_out: "x".to_owned(),
        }
    }
}

impl Default for KeysConfig {
    fn default() -> Self {
        Self {
            switch_mode: "<Tab>".to_owned(),
            switch_agent: "<C-a>".to_owned(),
            new_agent: "n".to_owned(),
            map: "m".to_owned(),
            pending: "p".to_owned(),
            worktrees: "w".to_owned(),
            commands: "r".to_owned(),
            add_command: "a".to_owned(),
            remove_command: "d".to_owned(),
            notes: "t".to_owned(),
            read_note: "<CR>".to_owned(),
            edit_note: "e".to_owned(),
            delete_note: "d".to_owned(),
            delete_notes: "D".to_owned(),
            find_note: "/".to_owned(),
            chats: "c".to_owned(),
            open_chats: "<C-o>".to_owned(),
            delete_chat: "d".to_owned(),
            pause_goal: "P".to_owned(),
            stop_goal: "X".to_owned(),
            pause_agent: "p".to_owned(),
            stop_agent: "x".to_owned(),
            write_all: "w".to_owned(),
            accept_task: "y".to_owned(),
            retry_task: "t".to_owned(),
            read_goal: "r".to_owned(),
            read_all: "R".to_owned(),
            all_teams: "t".to_owned(),
            copy_tasks: "c".to_owned(),
            all_waits: "p".to_owned(),
            allow_call: "y".to_owned(),
            deny_call: "d".to_owned(),
            write_command: "w".to_owned(),
            show_change: "s".to_owned(),
            send_answers: "S".to_owned(),
            keep_task: "K".to_owned(),
            goal_plan: "o".to_owned(),
            goal_tasks: "T".to_owned(),
            start_plan: "y".to_owned(),
            refuse_plan: "d".to_owned(),
            ask_plan: "i".to_owned(),
            edit_plan: "e".to_owned(),
            undo_plan: "u".to_owned(),
            next_page: "n".to_owned(),
            previous_page: "p".to_owned(),
            map_model: "M".to_owned(),
            models: "a".to_owned(),
            sign_ins: "s".to_owned(),
            change_model: "<C-a>".to_owned(),
            limits: "l".to_owned(),
            notifications: "o".to_owned(),
            map_limit: "L".to_owned(),
            change_limit: "<C-l>".to_owned(),
            next_role: "<Tab>".to_owned(),
            back: "<BS>".to_owned(),
            code_map_next: "n".to_owned(),
            code_map_organize: "o".to_owned(),
            code_map_keep: "y".to_owned(),
            code_map_back: "u".to_owned(),
            teams: TeamKeys::default(),
        }
    }
}

fn millis<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let value = u64::deserialize(deserializer)?;
    in_range(value, &MILLIS)
}

fn blinks<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let value = u32::deserialize(deserializer)?;
    in_range(value, &BLINKS)
}

fn in_range<T, E>(value: T, range: &RangeInclusive<T>) -> Result<T, E>
where
    T: PartialOrd + std::fmt::Display,
    E: Error,
{
    if range.contains(&value) {
        return Ok(value);
    }
    let (from, to) = (range.start(), range.end());
    Err(E::custom(format!("{value} is not from {from} to {to}")))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn each_key_has_a_default() {
        let home: HomeConfig = serde_json::from_value(json!({ "blinks": 0 })).unwrap();
        assert_eq!((home.blinks, home.type_ms, home.animation), (0, 140, true));
        let keys: KeysConfig = serde_json::from_value(json!({ "pending": "e" })).unwrap();
        assert_eq!((keys.pending.as_str(), keys.worktrees.as_str()), ("e", "w"));
    }

    #[test]
    fn values_that_would_never_end_or_flood_the_screen_are_refused() {
        for bad in [
            json!({ "frame_ms": 0 }),
            json!({ "blink_ms": 10_001 }),
            json!({ "blinks": 21 }),
            json!({ "speed": 2 }),
        ] {
            let read: Result<HomeConfig, _> = serde_json::from_value(bad.clone());
            assert!(read.is_err(), "{bad}");
        }
    }
}
