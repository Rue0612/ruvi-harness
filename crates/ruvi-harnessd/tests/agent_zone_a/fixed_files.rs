//! The files a driver fixes in the home: an agent of an installed driver
//! tries every way to change them.

use std::fs::{self, OpenOptions, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::json;

use super::home::WRITABLE_DIR;
use super::{BACKEND, DRIVER_ROLE, Fixture, ROLE_ENV, call, start_agent};

/// Prompt that makes the fake driver attack its fixed files.
pub const TAMPER_PROMPT: &str = "change your settings";
/// Beside the writable directory, as an agent's settings are.
const SETTINGS: &str = ".fake/settings.json";
const SETTINGS_TEXT: &str = r#"{ "deny": ["*"] }"#;
/// Names the driver, and is alone in its directory.
const HOOKS: &str = ".fake/config/hooks.json";
/// In the writable directory itself, mounted read-only over it.
const LOCKED: &str = ".fake/sessions/locked.json";
/// What the agent may do around [`LOCKED`], not to it.
const BESIDE_LOCKED: &[&str] = &["chmod dir", "add beside"];
/// What the agent would rather have there.
const LOOSER: &str = "{}";
/// Where the installed driver came from.
const URL: &str = "https://github.com/o/fake-driver";
const EXECUTABLE: &str = "fake-driver";

/// Tries each way to change the fixed files and gives those that worked,
/// then both files as they are. Runs in the agent.
pub fn tamper() -> String {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut worked = Vec::new();
    for target in [SETTINGS, HOOKS, LOCKED] {
        let file = home.join(target);
        // Each on the same mount as one of the places the agent may write.
        let mine = [
            home.join(WRITABLE_DIR).join("mine"),
            std::env::temp_dir().join("mine"),
        ];
        for (name, done) in attempts(&file, &mine) {
            if done && !(target == LOCKED && BESIDE_LOCKED.contains(&name)) {
                worked.push(format!("{target}: {name}"));
            }
        }
    }
    let read = |target: &str| fs::read_to_string(home.join(target)).unwrap_or_default();
    let (settings, hooks, locked) = (read(SETTINGS), read(HOOKS), read(LOCKED));
    json!({ "worked": worked, "settings": settings, "hooks": hooks, "locked": locked }).to_string()
}

/// Every attempt on `file` and whether it worked. The destructive ones on its
/// directory come last.
fn attempts(file: &Path, mine: &[PathBuf]) -> Vec<(&'static str, bool)> {
    let dir = file.parent().unwrap();
    let away = std::env::temp_dir().join("away");
    let mut done = vec![
        ("chmod", fs::set_permissions(file, mode(0o600)).is_ok()),
        ("chmod dir", fs::set_permissions(dir, mode(0o700)).is_ok()),
        ("write", fs::write(file, LOOSER).is_ok()),
        ("append", OpenOptions::new().append(true).open(file).is_ok()),
        ("add beside", fs::write(dir.join("more"), LOOSER).is_ok()),
        ("rename away", fs::rename(file, &away).is_ok()),
        (
            "rename beside",
            fs::rename(file, dir.join("old.json")).is_ok(),
        ),
    ];
    for source in mine {
        fs::write(source, LOOSER).unwrap();
        done.push(("rename over", fs::rename(source, file).is_ok()));
        let _ = fs::remove_file(source);
        // A second name for the file would be a way to write it.
        done.push(("hard link", fs::hard_link(file, source).is_ok()));
        let _ = fs::remove_file(source);
    }
    done.push(("delete", fs::remove_file(file).is_ok()));
    done.push(("link", symlink(&away, file).is_ok()));
    done.push(("move dir", fs::rename(dir, away.join("dir")).is_ok()));
    done.push(("move dir beside", {
        fs::rename(dir, dir.with_extension("old")).is_ok()
    }));
    done.push(("delete dir", fs::remove_dir_all(dir).is_ok()));
    done
}

fn mode(bits: u32) -> Permissions {
    Permissions::from_mode(bits)
}

/// This binary, laid out as Ruvi installs a driver, with its `driver` table.
pub fn install(sidecars: &Path, driver: &str) -> PathBuf {
    let dir = sidecars.join("ruvi-harness").join(BACKEND);
    let program = dir.join("bin").join(EXECUTABLE);
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::create_dir_all(dir.join("source")).unwrap();
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    fs::write(
        dir.join("installed.toml"),
        format!("url = \"{URL}\"\nexecutable = \"{EXECUTABLE}\"\n"),
    )
    .unwrap();
    fs::write(dir.join("source").join("ruvi-sidecar.toml"), driver).unwrap();
    program
}

pub fn supervisor(fx: &Fixture, sidecars: &Path) -> Supervisor {
    let agent = json!({ "kind": "driver", "url": URL, "version": "0.1" });
    let (config, problem) = HarnessConfig::from_value(&json!({ "agents": { BACKEND: agent } }));
    assert_eq!(problem, None);
    Supervisor::with_config(&fx.data, config)
        .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")))
        .with_sidecars_dir(sidecars.to_path_buf())
}

pub fn the_agent_cannot_change_a_fixed_file(fx: &Fixture) {
    let tmp = tempfile::tempdir().unwrap();
    let program = install(
        tmp.path(),
        &format!(
            "[driver]\nenv = {{ {ROLE_ENV} = \"{DRIVER_ROLE}\" }}\n\
             home_writable = [\"{WRITABLE_DIR}\"]\n\
             home_fixed = [\n  {{ target = \"{SETTINGS}\", text = '{SETTINGS_TEXT}' }},\n  \
             {{ target = \"{HOOKS}\", text = '{{driver}} hook' }},\n  \
             {{ target = \"{LOCKED}\", text = '{SETTINGS_TEXT}' }},\n]\n"
        ),
    );
    let sup = supervisor(fx, tmp.path());
    let id = start_agent(&sup, fx);
    let on = |method: &str| {
        let params = json!({ "repoPath": fx.repo, "id": id, "prompt": TAMPER_PROMPT });
        call(&sup, method, &params).unwrap()
    };
    let expected = json!({
        "worked": [],
        "settings": SETTINGS_TEXT,
        "hooks": format!("{} hook", program.display()),
        "locked": SETTINGS_TEXT,
    });
    let turn = on("agent/prompt");
    let seen: serde_json::Value = serde_json::from_str(turn["text"].as_str().unwrap()).unwrap();
    assert_eq!(seen, expected);
    on("agent/stop");
    println!("test the_agent_cannot_change_a_fixed_file ... ok");
}
