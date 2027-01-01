//! Tests for what the agents used.

use collective::stats::TokenSource;
use collective::stats::log::StatsRecord;

use super::*;
use crate::config::HarnessConfig;
use crate::test_agent::{Fixture, ID, TITLE, fixture, fixture_with_config};

const INPUT: u64 = 1200;

fn key(fx: &Fixture) -> ChatKey {
    ChatKey::new(&fx.repo, ID).unwrap()
}

/// The agent does one turn.
fn work(fx: &Fixture) {
    fx.sup.agent_stats(&key(fx)).record(vec![StatsRecord::Turn {
        agent: ID.to_owned(),
        turn: 1,
        input: INPUT,
        cache_read: 0,
        cache_write: 0,
        output: 1,
        source: TokenSource::Driver,
    }]);
}

fn listed(fx: &Fixture) -> Vec<ChatStats> {
    let answer = fx.call("stats/list", &json!({})).unwrap();
    serde_json::from_value(answer["chats"].clone()).unwrap()
}

#[test]
fn a_chats_numbers_are_listed_and_go_with_it() {
    let fx = fixture();
    assert_eq!(listed(&fx), []);
    work(&fx);
    let listed_now = listed(&fx);
    assert_eq!(listed_now.len(), 1);
    let chat = &listed_now[0];
    assert_eq!((chat.id.as_str(), chat.title.as_str()), (ID, TITLE));
    assert_eq!((chat.turns, chat.input), (1, INPUT));
    fx.call("chat/delete", &json!({})).unwrap();
    assert_eq!(listed(&fx), []);
    // An id can come again.
    assert!(!fx.sup.chats.stats_home(&key(&fx)).exists());
}

/// Two projects each have a `claude-1`.
#[test]
fn another_projects_agent_of_the_same_name_has_its_own_numbers() {
    let fx = fixture();
    work(&fx);
    let other = ChatKey::new(&fx.repo.join("other"), ID).unwrap();
    drop(fx.sup.agent_stats(&other));
    let other = replay(&fx.sup.chats.stats_home(&other), ID).unwrap();
    assert_eq!(other.stats.turns(), 0);
}

#[test]
fn nothing_is_written_when_chats_are_not_saved() {
    let config = HarnessConfig {
        saved_chats_days: 0,
        ..HarnessConfig::default()
    };
    let fx = fixture_with_config(config);
    work(&fx);
    assert_eq!(listed(&fx), []);
    let home = fx.sup.chats.stats_home(&key(&fx));
    assert!(!home.join(STATS_DIR).exists());
}

#[test]
fn logs_apart_from_the_chats_go_once_they_are_old() {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    let data = tempfile::tempdir().unwrap();
    fs::create_dir(data.path().join(STATS_DIR)).unwrap();
    let [old, new] = ["claude-1.jsonl", "claude-2.jsonl"].map(|name| {
        let path = data.path().join(STATS_DIR).join(name);
        fs::write(&path, "").unwrap();
        path
    });
    let file = fs::File::options().append(true).open(&old).unwrap();
    file.set_modified(SystemTime::now() - DAY * 2).unwrap();
    forget_old_logs(data.path(), DAY);
    assert!(!old.exists() && new.exists());
}

#[test]
fn the_sum_has_every_number_of_every_chat() {
    let one = ChatStats {
        turns: 1,
        output_reads: 2,
        last_used: 5,
        ..ChatStats::default()
    };
    let other = ChatStats {
        turns: 3,
        truncated: true,
        last_used: 4,
        ..ChatStats::default()
    };
    let all = ChatStats::sum(&[one, other]);
    assert_eq!((all.turns, all.output_reads, all.last_used), (4, 2, 5));
    assert!(all.truncated);
}
