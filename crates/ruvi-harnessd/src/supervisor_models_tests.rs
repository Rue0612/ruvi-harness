//! The choices of AI models over JSON-RPC, without an agent.

use super::*;
use crate::backend::ModelDescriptor;
use crate::chats::{Chat, Talk, WhyUnread, WorksFor, now};
use crate::config::HarnessConfig;
use crate::config_agents::AgentConfig;

const ID: &str = "claude-1";

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("project");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| crate::git::Git::in_dir(&repo).run(args).unwrap();
        git(&["init", "--quiet", "--initial-branch=main"]);
        let identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
        let commit = ["commit", "--quiet", "--allow-empty", "-m", "init"];
        git(&[&identity[..], &commit].concat());
        let repo = repo.canonicalize().unwrap();
        Self { tmp, repo }
    }

    /// A daemon with two agents, as after it started again.
    fn daemon(&self) -> Supervisor {
        let mut config = HarnessConfig::default();
        for id in ["antigravity", "claude"] {
            let agent = json!({ "kind": "driver", "command": ["/x"] });
            let agent: AgentConfig = serde_json::from_value(agent).unwrap();
            config.agents.insert(id.to_owned(), agent);
        }
        Supervisor::with_config(self.tmp.path().join("data"), config)
    }

    /// A chat whose agent ended, with `title` once it had a turn.
    fn chat(&self, sup: &Supervisor, title: Option<&str>) -> ChatKey {
        let key = ChatKey::new(&self.repo, ID).unwrap();
        let chat = Chat {
            id: ID.to_owned(),
            backend: "claude".to_owned(),
            session_id: "s-1".to_owned(),
            title: title.map(str::to_owned),
            last_used: now(),
            remade: false,
            reviewed: None,
            reviewed_test: false,
            model: None,
            unread: false,
            why_unread: WhyUnread::default(),
            memory: 0,
            works_for: WorksFor::default(),
            plan_task: None,
            talk: Talk::default(),
            opened: None,
        };
        let hold = sup.chats.hold(&key).unwrap();
        sup.chats.store(&hold, &chat).unwrap();
        key
    }

    fn change(&self, sup: &Supervisor, model: &str) -> RpcResult {
        let params = json!({ "repoPath": self.repo, "id": ID, "model": model });
        call(sup, "agent/model", &params)
    }
}

fn call(sup: &Supervisor, method: &str, params: &Value) -> RpcResult {
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let answer = sup.handle_request(&ask).unwrap();
    match answer.get("error") {
        Some(err) => Err((
            err["code"].as_i64().unwrap(),
            err["message"].as_str().unwrap().to_owned(),
        )),
        None => Ok(answer["result"].clone()),
    }
}

#[test]
fn a_choice_is_listed_and_outlives_the_daemon() {
    let fx = Fixture::new();
    let sup = fx.daemon();
    let empty = json!({ "default": null, "chats": null, "orchestrator": null, "team": null, "agents": [
        { "id": "antigravity", "models": [], "resolved": {} }, { "id": "claude", "models": [], "resolved": {} },
    ] });
    assert_eq!(call(&sup, "model/list", &Value::Null), Ok(empty));

    let opus = json!({ "agent": "claude", "model": "opus" });
    let set = json!({ "for": "team", "choice": opus });
    call(&sup, "model/set", &set).unwrap();
    let list = call(&fx.daemon(), "model/list", &Value::Null).unwrap();
    assert_eq!((&list["team"], &list["default"]), (&opus, &Value::Null));
}

#[test]
fn the_agent_chosen_for_chats_is_offered_first() {
    let fx = Fixture::new();
    let sup = fx.daemon();
    last_agent_started(&fx, "claude");
    let offered = || call(&sup, "backend/list", &Value::Null).unwrap()["last"].clone();
    assert_eq!(offered(), "claude");
    let set = json!({ "for": "default", "choice": { "agent": "antigravity" } });
    call(&sup, "model/set", &set).unwrap();
    assert_eq!(offered(), "antigravity");
    assert_eq!(sup.model_of(ModelUse::Chats, "antigravity"), None);
}

fn last_agent_started(fx: &Fixture, id: &str) {
    let data = fx.tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    crate::last_agent::save(&crate::shared::SharedDir::new(&data), id).unwrap();
}

/// The model of one agent never goes to another.
#[test]
fn a_model_counts_only_for_its_agent() {
    let fx = Fixture::new();
    let sup = fx.daemon();
    let opus = json!({ "agent": "claude", "model": "opus" });
    let set = json!({ "for": "chats", "choice": opus });
    call(&sup, "model/set", &set).unwrap();
    let model = |agent| sup.model_of(ModelUse::Chats, agent);
    assert_eq!(model("claude").as_deref(), Some("opus"));
    assert_eq!(model("antigravity"), None);
}

#[test]
fn a_wrong_agent_or_name_is_refused() {
    let fx = Fixture::new();
    let sup = fx.daemon();
    for (agent, model) in [("codex", "opus"), ("claude", "--help"), ("claude", "a b")] {
        let choice = json!({ "agent": agent, "model": model });
        let set = json!({ "for": "default", "choice": choice });
        let (code, _) = call(&sup, "model/set", &set).unwrap_err();
        assert_eq!(code, INVALID_PARAMS, "{agent} {model}");
    }
    let list = call(&sup, "model/list", &Value::Null).unwrap();
    assert_eq!(list["default"], Value::Null);
}

#[test]
fn a_chat_that_ended_keeps_the_model_for_when_it_goes_on() {
    let fx = Fixture::new();
    let sup = fx.daemon();
    let key = fx.chat(&sup, Some("Fix the counter"));
    fx.change(&sup, "haiku").unwrap();
    assert_eq!(
        sup.chats.load(&key).unwrap().model.as_deref(),
        Some("haiku")
    );
    let list = call(&sup, "chat/list", &json!({ "repoPath": fx.repo })).unwrap();
    assert_eq!(list["chats"][0]["model"], "haiku");
    assert_eq!(fx.change(&sup, "-p").unwrap_err().0, INVALID_PARAMS);
}

/// Another agent takes the place of one that runs, never of a saved chat.
#[test]
fn a_chat_that_ended_keeps_its_agent() {
    let fx = Fixture::new();
    let sup = fx.daemon();
    let key = fx.chat(&sup, Some("Fix the counter"));
    let mut params = json!({ "repoPath": fx.repo, "id": ID, "agent": "antigravity" });
    let refused = call(&sup, "agent/model", &params).unwrap_err();
    assert_eq!(refused, (INVALID_PARAMS, ENDED.to_owned()));
    params["agent"] = json!("codex");
    let unknown = call(&sup, "agent/model", &params).unwrap_err();
    assert!(unknown.1.contains("no agent `codex`"), "{unknown:?}");
    assert_eq!(sup.chats.load(&key).unwrap().backend, "claude");
}

#[test]
fn only_an_ask_starts_a_driver_and_says_why_it_could_not() {
    let fx = Fixture::new();
    let sup = fx.daemon();
    let opus = ModelDescriptor {
        id: "opus".to_owned(),
        label: "Opus".to_owned(),
        context_window: None,
        resolved_model: Some("claude-opus-5".to_owned()),
    };
    sup.models.learn("claude", &[opus]).unwrap();
    let plain = call(&sup, "model/list", &Value::Null).unwrap();
    assert!(plain["agents"][0].get("problem").is_none(), "{plain}");

    // `/x` is no driver, so it can't say anything, sandbox or not.
    let asked = call(&sup, "model/list", &json!({ "ask": true })).unwrap();
    let [antigravity, claude] = [&asked["agents"][0], &asked["agents"][1]];
    let problem = antigravity["problem"].as_str().unwrap_or_default();
    assert!(!problem.is_empty(), "{asked}");
    assert_eq!(antigravity["models"], json!([]));
    // One that told its models before is not started again.
    let resolved = json!({ "opus": "claude-opus-5" });
    let kept = json!({ "id": "claude", "models": ["opus"], "resolved": resolved });
    assert_eq!(claude, &kept);
}
