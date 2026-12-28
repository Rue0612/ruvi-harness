//! A user with a home of their own, the harness installed in their Ruvi, and
//! a terminal.

use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::driver::{COMMAND_FILE, COMMAND_TEXT, EDITED_FILE, ROLE_ENV};

/// Names the `ruvi` program to test in.
pub const RUVI_ENV: &str = "RUVI_HARNESS_TEST_RUVI";
pub const AGENT: &str = "standin";
/// What [`EDITED_FILE`] holds in the project.
pub const FIRST_TEXT: &str = "hello\n";
const DRIVER: &str = "standin-driver";
/// The daemon's part of the plugin's manifest, until the manifest itself has it.
const SERVICE: &str = r#"
[service]
command = ["ruvi-harnessd", "--exit-when-unused"]
request = ["project-read", "exec", "listen-local"]

[service.files.ruvi-harnessd]
x86_64-linux  = "ruvi-harnessd-x86_64-linux"
aarch64-linux = "ruvi-harnessd-aarch64-linux"

[service.files.ruvi-harness-indexer]
x86_64-linux  = "ruvi-harness-indexer-x86_64-linux"
aarch64-linux = "ruvi-harness-indexer-aarch64-linux"
"#;
/// Longest one step may take on a busy machine.
const LONGEST: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// Terminals may leave files open, and Ruvi starts no service then.
const TERMINAL: &str = r#"
stty rows 40 cols 140
for open in /proc/self/fd/*; do
  file="${open##*/}"
  if [ "$file" -gt 2 ]; then exec {file}>&-; fi
done
exec "$RUVI" README.md
"#;

pub struct User {
    folder: tempfile::TempDir,
    ruvi: PathBuf,
}

impl User {
    pub fn new(ruvi: &OsStr) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let user = Self {
            folder,
            ruvi: ruvi.into(),
        };
        for dir in [user.config(), user.tools(), user.runtime()] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::set_permissions(user.runtime(), fs::Permissions::from_mode(0o700)).unwrap();
        fs::copy(std::env::current_exe().unwrap(), user.tools().join(DRIVER)).unwrap();
        let cargo = user.tools().join("cargo");
        fs::write(
            &cargo,
            format!(
                "#!/bin/sh\necho '{}' > {COMMAND_FILE}\n",
                COMMAND_TEXT.trim_end()
            ),
        )
        .unwrap();
        fs::set_permissions(cargo, fs::Permissions::from_mode(0o755)).unwrap();
        commit(&user.project(), &[(EDITED_FILE, FIRST_TEXT.as_bytes())]);
        user.install();
        user
    }

    fn at(&self, path: &str) -> PathBuf {
        self.folder.path().canonicalize().unwrap().join(path)
    }

    pub fn project(&self) -> PathBuf {
        self.at("code/mine")
    }

    fn config(&self) -> PathBuf {
        self.at(".config/ruvi")
    }

    /// A folder of their `PATH`.
    fn tools(&self) -> PathBuf {
        self.at("tools")
    }

    fn runtime(&self) -> PathBuf {
        self.at("run")
    }

    /// Installs the harness as Ruvi does, from a repository with this
    /// checkout's manifest and programs.
    fn install(&self) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let manifest = fs::read_to_string(root.join("ruvi-plugin.toml")).unwrap();
        let manifest = format!("{manifest}\n{SERVICE}");
        let mut files = vec![("ruvi-plugin.toml".to_owned(), manifest.into_bytes())];
        let built = Path::new(env!("CARGO_BIN_EXE_ruvi-harnessd"))
            .parent()
            .unwrap();
        for program in ["ruvi-harness", "ruvi-harnessd", "ruvi-harness-indexer"] {
            let bytes = fs::read(built.join(program)).expect("run with `--workspace`");
            files.push((format!("target/release/{program}"), bytes));
        }
        let files: Vec<_> = files
            .iter()
            .map(|(name, b)| (name.as_str(), &b[..]))
            .collect();
        let source = self.at("harness");
        let commit = commit(&source, &files);
        let config = format!(
            r#"
[plugin.ruvi-harness]
url   = "{source}"
rev   = "{commit}"
allow = ["ui", "review", "editor-read", "project-read", "listen-local", "open-links"]

[plugin.ruvi-harness.service]
allow = ["project-read", "exec", "listen-local"]

[plugin.ruvi-harness.config.agents.{AGENT}]
kind    = "driver"
command = ["{DRIVER}"]
env     = {{ {ROLE_ENV} = "1" }}
"#,
            source = source.display(),
        );
        fs::write(self.config().join("config.toml"), config).unwrap();
        let synced = self.run(&self.ruvi).arg("--sync").output().unwrap();
        let plugin = self.at(".local/share/ruvi/plugins/ruvi-harness");
        assert!(plugin.exists(), "not installed: {synced:?}");
    }

    /// `program` in the project, with only this user's surroundings.
    fn run(&self, program: &Path) -> Command {
        let mut path = self.tools().into_os_string();
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap());
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", self.at(""))
            .env("PATH", path)
            .env("XDG_RUNTIME_DIR", self.runtime())
            .env("LANG", "C.UTF-8")
            .env("TERM", "xterm-256color")
            .env("RUVI", &self.ruvi)
            .current_dir(self.project());
        command
    }

    /// Opens Ruvi in a terminal.
    pub fn open(&self) -> Screen {
        let mut child = self
            .run("script".as_ref())
            .args(["-qefc", TERMINAL, "/dev/null"])
            .env("SHELL", "/bin/bash")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let shown = Arc::new(Mutex::new(Vec::new()));
        let mut output = child.stdout.take().unwrap();
        let sink = Arc::clone(&shown);
        std::thread::spawn(move || {
            let mut part = [0; 4096];
            while let Ok(len @ 1..) = output.read(&mut part) {
                sink.lock().unwrap().extend_from_slice(&part[..len]);
            }
        });
        let mut screen = Screen {
            keys: child.stdin.take().unwrap(),
            child,
            shown,
            logs: self.at(".local/state/ruvi"),
        };
        screen.waits_for_word(FIRST_TEXT.trim_end());
        screen
    }

    /// The first worktree of an agent.
    pub fn worktree(&self) -> Option<PathBuf> {
        let mut folders = vec![self.at(".local/share/ruvi/plugin-data/ruvi-harness/projects")];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = entry.file_name();
                if !entry.path().is_dir() || entry.path().is_symlink() {
                    continue;
                }
                if name.to_string_lossy().starts_with(AGENT)
                    && entry.path().join(EDITED_FILE).exists()
                {
                    return Some(entry.path());
                }
                folders.push(entry.path());
            }
        }
        None
    }
}

/// A repository at `folder` with `files`. Returns its commit.
fn commit(folder: &Path, files: &[(&str, &[u8])]) -> String {
    for (name, bytes) in files {
        let file = folder.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, bytes).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    git(&["add", "--all", "--force"]);
    git(&["commit", "--quiet", "--message=start"]);
    git(&["rev-parse", "HEAD"])
}

/// Ruvi in a terminal.
pub struct Screen {
    child: Child,
    keys: ChildStdin,
    shown: Arc<Mutex<Vec<u8>>>,
    logs: PathBuf,
}

impl Screen {
    pub fn types(&mut self, keys: &str) {
        self.shown.lock().unwrap().clear();
        self.keys.write_all(keys.as_bytes()).unwrap();
        self.keys.flush().unwrap();
    }

    /// Waits until `look` finds what it looks for.
    pub fn waits<T>(&mut self, what: &str, look: impl Fn() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = look() {
                return found;
            }
            let ended = self.child.try_wait().unwrap();
            if start.elapsed() > LONGEST || ended.is_some() {
                let shown = self.shown.lock().unwrap().escape_ascii().to_string();
                panic!(
                    "{what}: not seen, Ruvi ended: {ended:?}\n{shown}\n{}",
                    self.said()
                );
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }

    /// Waits until `word` was drawn after the last keys. Ruvi draws only what
    /// changed, so words that stand together may come apart.
    pub fn waits_for_word(&mut self, word: &str) {
        let shown = Arc::clone(&self.shown);
        self.waits(word, || {
            let shown = shown.lock().unwrap();
            let found = String::from_utf8_lossy(&shown).contains(word);
            found.then_some(())
        });
    }

    /// The logs of Ruvi and its services.
    fn said(&self) -> String {
        let logs = fs::read_dir(&self.logs).into_iter().flatten().flatten();
        let logs = logs.map(|entry| {
            let text = fs::read_to_string(entry.path()).unwrap_or_default();
            format!("{}:\n{text}", entry.path().display())
        });
        logs.collect::<Vec<_>>().join("\n")
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.keys.write_all(b"\x1b\x1b:qa!\r");
        let start = Instant::now();
        while start.elapsed() < LONGEST && matches!(self.child.try_wait(), Ok(None)) {
            std::thread::sleep(LOOK_EVERY);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
