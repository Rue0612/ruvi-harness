//! `ruvi-harness`: thin external Ruvi plugin for the zero-trust AI harness
//! ecosystem (Ruvi ADRs 0008, 0013, and 0015).
//!
//! Speaks Ruvi's Plugin API v1 over `Content-Length`-framed JSON-RPC on
//! stdin/stdout, and bridges `:harness` worktree commands to `ruvi-harnessd`.

#[cfg(unix)]
mod access_rows;
#[cfg(unix)]
mod access_view;
#[cfg(unix)]
mod access_waits;
#[cfg(unix)]
mod agents_map;
#[cfg(unix)]
mod agents_map_cards;
#[cfg(unix)]
mod agents_map_changes;
#[cfg(unix)]
mod ai_plan;
mod areas_cards;
#[cfg(unix)]
mod areas_draft;
#[cfg(unix)]
mod areas_screen;
#[cfg(unix)]
mod areas_share;
#[cfg(unix)]
mod areas_state;
#[cfg(unix)]
mod areas_window;
#[cfg(unix)]
mod chat;
#[cfg(unix)]
mod chat_feed;
#[cfg(unix)]
mod chat_history;
mod chat_marks;
#[cfg(unix)]
mod chat_opened;
#[cfg(unix)]
mod chat_output;
mod chat_questions;
mod chat_queue;
#[cfg(unix)]
mod chat_showing;
mod chat_turn;
#[cfg(unix)]
mod chats_view;
#[cfg(unix)]
mod chats_view_rows;
#[cfg(unix)]
mod code_map_cards;
#[cfg(unix)]
mod code_map_detail;
#[cfg(unix)]
mod code_map_organize;
#[cfg(unix)]
mod code_map_screen;
pub mod commands;
#[cfg(unix)]
mod commands_view;
pub mod complete;
pub mod confirm;
#[cfg(unix)]
pub mod daemon;
mod diagnostics;
mod fit;
mod help;
#[cfg(unix)]
mod home;
mod home_facts;
#[cfg(unix)]
mod home_launch;
mod home_logo;
mod home_mark;
#[cfg(unix)]
mod home_sign_ins;
mod limits_rows;
#[cfg(unix)]
mod limits_view;
mod mode;
#[cfg(unix)]
mod models_rows;
#[cfg(unix)]
mod models_view;
#[cfg(unix)]
mod news;
#[cfg(unix)]
mod notes;
mod notes_delete;
mod notes_edit;
mod notes_review;
mod notes_text;
mod notes_view;
mod notes_view_rows;
mod notices;
#[cfg(unix)]
mod notices_view;
#[cfg(unix)]
mod other_ruvis;
#[cfg(unix)]
mod other_ruvis_join;
#[cfg(unix)]
mod other_ruvis_said;
#[cfg(unix)]
mod outcome;
#[cfg(unix)]
mod plan_pages;
mod plan_rows;
#[cfg(unix)]
mod plan_text;
#[cfg(unix)]
mod plan_view;
pub mod plugin;
pub mod prompt_context;
#[cfg(unix)]
mod review;
mod review_accepted;
mod review_again;
mod review_checks;
mod review_delete;
mod review_findings;
mod review_heads;
#[cfg(unix)]
mod review_io;
mod review_mutants;
mod review_points;
mod review_proofs;
mod review_pull_text;
mod review_rejoin;
mod review_search;
mod review_sent;
mod review_share;
mod review_stop;
#[cfg(unix)]
mod review_waits;
#[cfg(unix)]
mod review_wire;
mod review_words;
#[cfg(unix)]
mod roadmap_cards;
#[cfg(unix)]
mod roadmap_import;
#[cfg(unix)]
mod roadmap_keep;
#[cfg(unix)]
#[cfg(unix)]
mod sign_in_rows;
#[cfg(unix)]
mod sign_in_view;
#[cfg(unix)]
mod singleton_float;
#[cfg(unix)]
mod stats_rows;
#[cfg(unix)]
mod stats_view;
mod subcommand;
#[cfg(unix)]
mod team_asks;
mod team_card;
#[cfg(unix)]
mod team_list;
#[cfg(unix)]
mod team_map;
#[cfg(unix)]
mod team_map_cards;
mod team_map_clashes;
#[cfg(unix)]
mod team_map_drafts;
#[cfg(unix)]
mod team_map_tasks;
#[cfg(unix)]
mod team_minimap;
mod team_places;
#[cfg(unix)]
mod team_waits;
#[cfg(all(test, unix))]
mod test_daemon;
mod usage;
#[cfg(unix)]
mod waits_cards;
#[cfg(unix)]
mod waits_list;
#[cfg(unix)]
mod waits_on_map;
#[cfg(unix)]
mod waits_view;
#[cfg(unix)]
mod worktrees_view;

pub use ruvi_harness_sandbox as sandbox;
pub use ruvi_harnessd::{config, git, worktrees};
