use std::fs;
use std::sync::Mutex;
use std::time::SystemTime;

use super::*;

const ROOT: &str = "/project";
const SCRIPT: &str = "./gen.sh --all";

/// What ran: the command, and the files it was given.
type Ran = (String, Vec<(String, String)>);

#[derive(Debug, Default)]
struct Runner(Mutex<Vec<Ran>>);

impl CommandRunner for Arc<Runner> {
    fn run(&self, command: &ExactCommand, fixed: &[(&str, &str)]) -> Result<ConsoleRun, String> {
        let fixed = fixed
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()));
        let ran = (command.text().to_owned(), fixed.collect());
        self.0.lock().unwrap().push(ran);
        Ok(ConsoleRun {
            exit_code: Some(3),
            stdout: "made\n".to_owned(),
            ..ConsoleRun::default()
        })
    }
}

#[derive(Clone, Default)]
struct Asks(Arc<Mutex<Vec<Call>>>);

impl AskAccess for Asks {
    fn ask(&self, call: Call) {
        self.0.lock().unwrap().push(call);
    }
}

struct Fixture {
    asks: Asks,
    tmp: tempfile::TempDir,
    store: AllowedCommands,
    requests: AccessRequests,
    mode: Arc<TurnMode>,
    runner: Arc<Runner>,
    tool: AllowedCommandTool,
}

fn who() -> Who {
    Who {
        root: PathBuf::from(ROOT),
        agent: "claude-1".to_owned(),
    }
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("gen.sh"), "one\n").unwrap();
    let store = AllowedCommands::new(&tmp.path().join("data"));
    let mode = Arc::new(TurnMode::default());
    mode.set(ExecutionMode::Build);
    let runner = Arc::new(Runner::default());
    let requests = AccessRequests::default();
    let asks = Asks::default();
    let project = AllowedIn {
        asks: Arc::new(asks.clone()),
        store: store.clone(),
        requests: requests.clone(),
        who: who(),
        worktree: tmp.path().to_path_buf(),
    };
    let tool = AllowedCommandTool::new(project, Box::new(Arc::clone(&runner)), Arc::clone(&mode));
    Fixture {
        asks,
        tmp,
        store,
        requests,
        mode,
        runner,
        tool,
    }
}

impl Fixture {
    fn allow(&self, text: &str) {
        let now = SystemTime::now();
        self.store
            .allow(Path::new(ROOT), text, self.tmp.path(), now)
            .unwrap();
    }

    fn ask(&self, arguments: &Value) -> Result<AllowedAnswer, String> {
        self.tool.execute(arguments)
    }

    fn run(&self, command: &str) -> Result<AllowedAnswer, String> {
        self.ask(&json!({ "command": command }))
    }

    fn asked(&self) -> Vec<Call> {
        self.asks.0.lock().unwrap().clone()
    }

    fn ran(&self) -> usize {
        self.runner.0.lock().unwrap().len()
    }
}

#[test]
fn an_allowed_command_is_listed_and_runs_with_what_the_user_saw() {
    let fx = fixture();
    fx.allow(SCRIPT);
    let AllowedAnswer::List(list) = fx.ask(&json!({})).unwrap() else {
        panic!("a list");
    };
    assert_eq!(list, SCRIPT);
    let AllowedAnswer::Ran(answer) = fx.run(SCRIPT).unwrap() else {
        panic!("a run");
    };
    assert_eq!(answer.compact, "made\n./gen.sh exited with status 3");
    let fixed = vec![("gen.sh".to_owned(), "one\n".to_owned())];
    assert_eq!(*fx.runner.0.lock().unwrap(), [(SCRIPT.to_owned(), fixed)]);
}

/// The agent adds nothing: only the exact text runs.
#[test]
fn anything_but_an_allowed_text_never_runs() {
    let fx = fixture();
    fx.allow(SCRIPT);
    for text in [
        "",
        "./gen.sh",
        "./gen.sh --all --more",
        "./gen.sh  --all",
        " ./gen.sh --all",
        "./gen.sh --all\n",
        "gen.sh --all",
        "sh ./gen.sh --all",
        "./GEN.sh --all",
    ] {
        assert_eq!(fx.run(text), Err(NOT_ALLOWED.to_owned()), "{text:?}");
    }
    for arguments in [
        json!({ "command": [SCRIPT] }),
        json!({ "command": null }),
        json!({ "command": SCRIPT, "args": ["--more"] }),
        json!({ "args": [] }),
        json!([SCRIPT]),
    ] {
        assert_eq!(
            fx.ask(&arguments),
            Err(BAD_ARGUMENTS.to_owned()),
            "{arguments}"
        );
    }
    assert_eq!(fx.ran(), 0);
}

#[test]
fn plan_mode_has_the_same_tool_and_refuses_it() {
    let fx = fixture();
    fx.allow(SCRIPT);
    fx.mode.set(ExecutionMode::Plan);
    assert_eq!(fx.run(SCRIPT), Err(PLAN_REFUSAL.to_owned()));
    assert_eq!(fx.ask(&json!({})), Err(PLAN_REFUSAL.to_owned()));
    assert_eq!(fx.ran(), 0);
}

#[test]
fn a_command_the_user_took_away_is_gone() {
    let fx = fixture();
    let nothing = Ok(AllowedAnswer::List(NOTHING.to_owned()));
    assert_eq!(fx.ask(&json!({})), nothing);
    fx.allow(SCRIPT);
    fx.store.remove(Path::new(ROOT), SCRIPT).unwrap();
    assert_eq!(fx.ask(&json!({})), nothing);
    assert_eq!(fx.run(SCRIPT), Err(NOT_ALLOWED.to_owned()));
}

#[test]
fn a_command_allowed_once_runs_once() {
    let fx = fixture();
    let once = |text| Allowed::new(text, fx.tmp.path(), SystemTime::now()).unwrap();
    fx.requests.allow_once(&who(), once(SCRIPT));
    let list = AllowedAnswer::List(format!("{SCRIPT} [once]"));
    assert_eq!(fx.ask(&json!({})), Ok(list));

    fs::write(fx.tmp.path().join("gen.sh"), "two\n").unwrap();
    assert!(fx.run(SCRIPT).unwrap_err().contains("changed since"));
    assert_eq!(fx.asked(), [], "it asks for access again instead");
    fs::write(fx.tmp.path().join("gen.sh"), "one\n").unwrap();
    fx.run(SCRIPT).unwrap();
    assert_eq!(fx.run(SCRIPT), Err(NOT_ALLOWED.to_owned()));
    assert_eq!(fx.ran(), 1);
}

/// It is not used up while the project's list has the same command.
#[test]
fn a_command_allowed_always_and_once_is_listed_once() {
    let fx = fixture();
    fx.allow(SCRIPT);
    let once = Allowed::new(SCRIPT, fx.tmp.path(), SystemTime::now()).unwrap();
    fx.requests.allow_once(&who(), once);
    let list = AllowedAnswer::List(SCRIPT.to_owned());
    assert_eq!(fx.ask(&json!({})), Ok(list));
    fx.run(SCRIPT).unwrap();
    assert_eq!(fx.requests.once(&who()).len(), 1);
}

#[test]
fn a_command_whose_file_changed_waits_for_the_user() {
    let fx = fixture();
    fx.allow(SCRIPT);
    fx.allow("typos docs");
    fs::write(fx.tmp.path().join("gen.sh"), "two\n").unwrap();
    let changed = format!("`gen.sh` changed since the user allowed `{SCRIPT}`, {STOPPED}");
    assert_eq!(fx.run(SCRIPT), Err(changed));
    assert_eq!(fx.asked(), [Call::changed(SCRIPT)]);
    assert_eq!(fx.ran(), 0);
    let list = AllowedAnswer::List(format!(
        "{SCRIPT} [does not run: `gen.sh` changed]\ntypos docs"
    ));
    assert_eq!(fx.ask(&json!({})), Ok(list));
    fx.run("typos docs").unwrap();
}

/// The project's list still has the old file.
#[test]
fn a_changed_file_allowed_once_runs_once() {
    let fx = fixture();
    fx.allow(SCRIPT);
    fs::write(fx.tmp.path().join("gen.sh"), "two\n").unwrap();
    let once = Allowed::new(SCRIPT, fx.tmp.path(), SystemTime::now()).unwrap();
    fx.requests.allow_once(&who(), once);
    let list = AllowedAnswer::List(format!("{SCRIPT} [once]"));
    assert_eq!(fx.ask(&json!({})), Ok(list));
    fx.run(SCRIPT).unwrap();
    let fixed = vec![("gen.sh".to_owned(), "two\n".to_owned())];
    assert_eq!(*fx.runner.0.lock().unwrap(), [(SCRIPT.to_owned(), fixed)]);
    assert!(fx.run(SCRIPT).unwrap_err().contains("changed since"));
    assert_eq!(fx.ran(), 1);
}

/// A list that can't be read allows nothing.
#[test]
fn a_damaged_list_runs_nothing() {
    let fx = fixture();
    fx.allow(SCRIPT);
    let mut files = fs::read_dir(fx.tmp.path().join("data/allowed")).unwrap();
    fs::write(files.next().unwrap().unwrap().path(), "{").unwrap();
    assert_eq!(fx.run(SCRIPT), Err(NO_LIST.to_owned()));
    assert_eq!(fx.ran(), 0);
}
