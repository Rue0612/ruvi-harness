//! `ruvi-harnessd`: user-level zero-trust supervisor daemon (Zone B, Trusted
//! Computing Base — Ruvi ADR 0015).
//!
//! Owns Git worktrees ([`worktrees`]), safe hook-free Git execution ([`git`]),
//! confined read-only object access for the code cartography ([`git_reader`])
//! and the confined parser helper runs and per-blob symbol cache
//! ([`cartography`]),
//! harness configuration ([`config`]) loaded directly from trusted user TOML
//! ([`trusted_config`]), global cross-project quotas ([`quotas`]), the
//! many-to-many `Task <-> Repository` registry ([`registry`]), the
//! Unix sockets for this user only ([`socket`]), the daemon client
//! ([`client`]), per-connection serving with asks back to the client
//! ([`connection`], [`peer`]), the process and its end ([`daemon`],
//! [`lifetime`], [`daemon_lock`], [`file_lock`]), per-agent MCP sockets ([`agent_mcp`]), and the supervisor dispatcher ([`supervisor`]), backed by
//! [`collective`] and [`ruvi_harness_sandbox`]. Also hosts the unified agent
//! backend layer ([`backend`]) for native ACP and `ruvi-harness-driver`.

#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

/// The last number a card of the map can be put at.
pub use collective::team::areas::{MAX_NAME_CHARS, MAX_PLACE, Partner};

#[cfg(unix)]
pub mod agent_accepted;
pub mod agent_activity;
#[cfg(unix)]
pub mod agent_chat_read;
pub mod agent_confirm;
pub mod agent_diagnostics;
pub mod agent_file_create;
pub mod agent_file_search;
pub mod agent_find_uses;
pub mod agent_help;
mod agent_help_search;
#[cfg(unix)]
mod agent_home;
#[cfg(unix)]
mod agent_images;
pub mod agent_mcp;
pub mod agent_mcp_service;
#[cfg(unix)]
pub mod agent_memory_answer;
pub mod agent_memory_kept;
pub mod agent_memory_propose;
pub mod agent_memory_search;
pub mod agent_output;
pub mod agent_output_read;
pub mod agent_pull_request;
mod agent_reason;
pub mod agent_rules;
pub mod agent_shell_cargo;
pub mod agent_shell_cargo_zone;
pub mod agent_shell_git;
#[cfg(unix)]
pub mod agent_shown;
pub mod agent_stats;
pub mod agent_stats_calls;
mod agent_stop;
pub mod agent_surgical;
mod agent_surgical_batch;
pub mod agent_surgical_edit;
pub mod agent_surgical_map;
pub mod agent_team;
pub mod agent_team_forms;
#[cfg(unix)]
pub mod agent_test_note;
#[cfg(unix)]
pub mod agent_test_record;
pub mod agent_turn_asks;
pub mod agent_turn_facts;
pub mod agent_verify;
mod agent_verify_steps;
pub mod agent_zone_c;
#[cfg(unix)]
pub mod agents;
#[cfg(unix)]
mod agents_launch;
#[cfg(unix)]
pub mod allowed;
pub mod backend;
mod bare_agent;
mod bare_zone;
pub mod cartography;
#[cfg(unix)]
pub mod chat_stats;
pub mod chats;
pub mod client;
#[cfg(target_os = "linux")]
pub mod clients;
#[cfg(unix)]
pub mod code_organize;
mod code_places;
mod code_titles;
mod computer;
pub mod config;
pub mod config_agents;
pub mod config_backends;
mod config_home;
pub mod config_memory;
mod config_program;
mod config_sidecar;
pub mod config_sign_in;
pub mod config_tools;
#[cfg(unix)]
pub mod connection;
#[cfg(target_os = "linux")]
pub mod daemon;
#[cfg(unix)]
pub mod daemon_lock;
#[cfg(unix)]
mod day_spend;
pub mod disk;
pub mod explain;
pub mod file_lock;
pub mod git;
pub mod git_config;
pub mod git_reader;
mod git_run;
pub mod hidden_chars;
pub mod join;
#[cfg(unix)]
mod kept_turn;
#[cfg(unix)]
mod last_agent;
pub mod lifetime;
pub mod limits;
pub mod line;
#[cfg(unix)]
mod log;
mod model_probe;
pub mod models;
pub mod mutation;
pub mod notices;
#[cfg(unix)]
mod optional_mode;
mod organizing;
pub mod peer;
#[cfg(unix)]
pub mod places;
pub mod plan_left;
pub mod plan_limits;
mod private_store;
#[cfg(unix)]
pub mod project_chat;
#[cfg(unix)]
pub mod project_memory;
pub mod proofs;
pub mod quotas;
pub mod registry;
pub mod review;
pub mod search;
#[cfg(unix)]
pub mod service_dirs;
#[cfg(target_os = "linux")]
pub mod services;
#[cfg(unix)]
pub mod shared;
pub mod shim;
#[cfg(unix)]
pub mod sign_in;
mod sign_in_answer;
mod sign_in_new;
mod sign_in_run;
pub mod sign_in_start;
#[cfg(unix)]
pub mod socket;
pub mod spend;
pub mod spend_format;
pub mod supervisor;
#[cfg(unix)]
mod supervisor_accepted;
mod supervisor_access;
mod supervisor_agent;
mod supervisor_agent_prompt;
mod supervisor_capsule;
#[cfg(unix)]
mod supervisor_chats;
mod supervisor_chats_waiting;
#[cfg(unix)]
mod supervisor_code_map;
mod supervisor_code_organize;
#[cfg(unix)]
mod supervisor_drafts;
#[cfg(unix)]
mod supervisor_explain;
#[cfg(unix)]
mod supervisor_find_uses;
#[cfg(unix)]
mod supervisor_handover;
#[cfg(unix)]
mod supervisor_images;
mod supervisor_join;
mod supervisor_joined;
#[cfg(unix)]
mod supervisor_memory;
#[cfg(unix)]
mod supervisor_models;
#[cfg(unix)]
mod supervisor_mutants;
mod supervisor_newest;
#[cfg(unix)]
mod supervisor_open_agent;
#[cfg(unix)]
mod supervisor_opened_ask;
#[cfg(unix)]
mod supervisor_plan;
mod supervisor_plan_left;
mod supervisor_planner;
#[cfg(unix)]
mod supervisor_project_chat;
#[cfg(unix)]
mod supervisor_proof_runs;
mod supervisor_proofs;
mod supervisor_proofs_cleanup;
mod supervisor_prove;
#[cfg(unix)]
mod supervisor_repo_cache;
mod supervisor_review;
mod supervisor_review_start;
#[cfg(unix)]
mod supervisor_roadmap;
mod supervisor_search;
mod supervisor_secrets;
mod supervisor_sent;
mod supervisor_shared;
#[cfg(unix)]
pub mod supervisor_sign_in;
#[cfg(unix)]
mod supervisor_start;
mod supervisor_start_over;
mod supervisor_stats;
pub mod supervisor_surgical_map;
#[cfg(unix)]
mod supervisor_team;
#[cfg(unix)]
mod supervisor_team_ask;
#[cfg(unix)]
mod supervisor_team_back;
#[cfg(unix)]
mod supervisor_team_clash;
mod supervisor_team_contracts;
mod supervisor_team_decide;
#[cfg(unix)]
mod supervisor_team_review;
mod supervisor_team_run;
#[cfg(unix)]
mod supervisor_team_steer;
#[cfg(unix)]
mod supervisor_team_suggest;
#[cfg(unix)]
mod supervisor_team_talk;
#[cfg(unix)]
mod supervisor_team_test;
#[cfg(unix)]
mod supervisor_team_together;
mod supervisor_team_wait;
#[cfg(unix)]
mod supervisor_tools;
#[cfg(unix)]
mod supervisor_turns;
#[cfg(unix)]
mod supervisor_words;
mod supervisor_worktree;
mod supervisor_worktree_cleanup;
#[cfg(unix)]
mod supervisor_worktree_room;
#[cfg(unix)]
mod team_areas;
#[cfg(unix)]
mod team_asks;
#[cfg(unix)]
mod team_files;
#[cfg(unix)]
mod team_goals;
mod team_judge;
#[cfg(all(test, unix))]
mod test_agent;
pub mod tool_plugins;
pub mod trusted_config;
pub mod turn_waits;
pub mod walkthrough;
pub mod worktrees;
