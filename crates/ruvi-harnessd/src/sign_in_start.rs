//! Signing in with the user's browser (harness ADR `0058`).
//!
//! The provider's program runs in the sign-in's zone and gives the page to
//! open. After it, the browser answers at a port of this computer, where that
//! program would listen without a sandbox. Ruvi opens that port while the
//! sign-in lasts, and the daemon passes the answer into the zone
//! (`sign_in_answer`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{CALLBACK_SOCKET_NAME, RunStop, SERVICES_ENV};
use serde::Deserialize;

use crate::file_lock::{FileLock, FileLockError};
use crate::shared::open_or_make;
use crate::sign_in::{Account, SignIn, SignInError};
use crate::sign_in_answer::{Answers, Expected};
use crate::sign_in_new::{NewLogin, waits};
use crate::sign_in_run::{Ended, follow};

const START: &str = "start";
/// The step that signs in with a code that the user pastes.
const START_CODE: &str = "start-code";
/// Longest code the user may paste.
const MAX_CODE_BYTES: usize = 4096;
/// The zone of a sign-in, apart from the other steps' so an agent's login can
/// be renewed meanwhile, and the directory of its callback socket.
const ZONE_DIR: &str = "zone-start";
const CALLBACK_DIR: &str = "callback";
/// Locked in the shared directory of the login while the user signs in.
const LOCK_FILE: &str = "signing-in";
/// Longest the user may take in the browser.
const START_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Longest address of a page to open.
const MAX_PAGE_BYTES: usize = 4096;
/// Why nobody signed in.
#[derive(Debug, PartialEq, Eq)]
pub enum StartError {
    /// The user cancelled, or started another sign-in.
    Cancelled,
    /// The daemon ends. The next one does it.
    Leaves,
    /// Anything else, in words for the user.
    Failed(String),
}

impl From<SignInError> for StartError {
    fn from(err: SignInError) -> Self {
        match err {
            SignInError::Leaves => Self::Leaves,
            SignInError::Failed(why) => Self::Failed(why),
        }
    }
}

/// The driver's line with the page to open.
#[derive(Deserialize)]
struct Page {
    open: String,
}

/// The sign-in that waits for the user, if any. Only one does.
#[derive(Debug, Default)]
pub struct SigningIn {
    stop: Mutex<RunStop>,
    one_at_a_time: Mutex<()>,
    /// Where the code of the user goes, and whose sign-in waits for it.
    code: Mutex<Option<(String, Sender<String>)>>,
}

impl SigningIn {
    /// Ends the sign-in that waits, if any.
    pub fn cancel(&self) {
        self.lock_stop().stop();
    }

    /// Ends the one that waits, and starts another.
    fn next(&self) -> (RunStop, MutexGuard<'_, ()>) {
        let stop = RunStop::default();
        let before = std::mem::replace(&mut *self.lock_stop(), stop.clone());
        before.stop();
        *self.lock_code() = None;
        let turn = self.one_at_a_time.lock();
        (stop, turn.unwrap_or_else(PoisonError::into_inner))
    }

    /// The sign-in of `agent` that runs now takes one code, from here.
    fn takes_code(&self, agent: &str) -> Receiver<String> {
        let (typed, input) = mpsc::channel();
        *self.lock_code() = Some((agent.to_owned(), typed));
        input
    }

    /// Gives `code` to the sign-in of `agent` that waits for one.
    ///
    /// # Errors
    /// It isn't a code, or nothing waits for it.
    pub fn code(&self, agent: &str, code: &str) -> Result<(), String> {
        let code = code.trim();
        let plain = code.bytes().all(|byte| byte.is_ascii_graphic());
        if code.is_empty() || code.len() > MAX_CODE_BYTES || !plain {
            return Err("that is not a code: copy it again from the page".to_owned());
        }
        let waits = self.lock_code().take_if(|(of, _)| of == agent);
        let sent = waits.map(|(_, typed)| typed.send(code.to_owned()));
        match sent {
            Some(Ok(())) => Ok(()),
            _ => Err(format!("no sign-in of agent `{agent}` waits for a code")),
        }
    }

    fn lock_code(&self) -> MutexGuard<'_, Option<(String, Sender<String>)>> {
        self.code.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_stop(&self) -> MutexGuard<'_, RunStop> {
        self.stop.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SignIn {
    /// Signs in, giving `open` the page for the user's browser, and waits for
    /// the user to finish there. With `paste`, the browser's answer isn't
    /// waited for: the page shows a code, which [`SigningIn::code`] gives.
    ///
    /// # Errors
    /// The user cancelled or took too long, or the driver failed.
    pub fn start(
        &self,
        signing_in: &SigningIn,
        paste: bool,
        open: &mut dyn FnMut(&str),
    ) -> Result<Account, StartError> {
        self.check_sites().map_err(StartError::Failed)?;
        if paste && !self.takes_pasted_code() {
            let why = "its driver takes no pasted code";
            return Err(StartError::Failed(self.problem(why)));
        }
        let (stop, _turn) = signing_in.next();
        let fail = |why: &str| StartError::Failed(self.problem(why));
        let failed = |err: &dyn std::fmt::Display| fail(&err.to_string());

        let _only = self.only_window().map_err(StartError::Failed)?;
        if waits(self.dir()) {
            // There is place for one.
            drop(self.change()?);
        }
        let new = NewLogin::make(self.dir()).map_err(|err| failed(&err))?;
        let zone = self.zone(ZONE_DIR).map_err(|err| failed(&err))?;
        let callback = self.zones().join(CALLBACK_DIR);
        empty_dir(&callback).map_err(|err| failed(&err))?;
        let command_step = if paste { START_CODE } else { START };
        let input = paste.then(|| signing_in.takes_code(self.agent()));
        let (command, _guard) = self
            .command(command_step, &zone, (new.dir(), Some(&callback)))
            .map_err(|err| failed(&err))?;

        let mut answers = None;
        let mut on_line = |line: &str| {
            // One page for each sign-in.
            if answers.is_some() {
                return;
            }
            let Some(page) = page_of(line) else { return };
            let waits = answers_of(&page, callback.join(CALLBACK_SOCKET_NAME), &stop);
            if waits.is_ok() {
                open(&page);
            } else {
                stop.stop();
            }
            answers = Some(waits);
        };
        let ended = follow(command, START_TIMEOUT, &stop, input, &mut on_line);
        let answers = answers.transpose().map_err(|err| fail(&err))?.flatten();
        answers
            .map_or(Ok(()), Answers::end)
            .map_err(|err| fail(&err))?;
        let account = match ended.map_err(|err| failed(&err))? {
            Ended::Cancelled => return Err(StartError::Cancelled),
            Ended::TimedOut => return Err(fail("nobody signed in in time")),
            ended => self
                .answer(ended)
                .map_err(StartError::Failed)?
                .ok_or_else(|| fail("it ended without an account"))?,
        };
        if stop.is_stopped() {
            return Err(StartError::Cancelled);
        }
        new.make_ready(self.login_file())
            .map_err(|err| failed(&err))?;
        // When this one can't, because it ends or another service is busy with
        // the login, the next step does.
        if let Ok(changing) = self.only_step() {
            self.settle_new(&changing).map_err(StartError::Failed)?;
        }
        Ok(account)
    }

    /// Held while the user signs in: two windows of other projects would
    /// write the same login.
    pub(crate) fn only_window(&self) -> Result<FileLock, String> {
        let failed = |err: io::Error| self.problem(&err.to_string());
        self.make_dirs().map_err(failed)?;
        let file = open_or_make(&self.dir().join(LOCK_FILE)).map_err(failed)?;
        FileLock::take(file).map_err(|err| match err {
            FileLockError::Taken => self.problem(
                "somebody signs in to it or out of it, here or in the window of \
                 another project; finish or cancel that first",
            ),
            FileLockError::Io(err) => failed(err),
        })
    }
}

/// An empty private directory at `dir`.
fn empty_dir(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    ensure_private_dir(dir)
}

/// Waits for the browser's answer to `page`, for the program behind `zone`,
/// when it comes to this computer.
fn answers_of(page: &str, zone: PathBuf, stop: &RunStop) -> Result<Option<Answers>, String> {
    let Some(expected) = Expected::of(page)? else {
        return Ok(None);
    };
    let ruvi = std::env::var_os(SERVICES_ENV).ok_or("Ruvi's service isn't there")?;
    expected
        .wait(Path::new(&ruvi), zone, stop.clone())
        .map(Some)
}

/// The page that a line of the driver asks to open.
fn page_of(line: &str) -> Option<String> {
    let page = serde_json::from_str::<Page>(line).ok()?.open;
    let plain = page.bytes().all(|byte| byte.is_ascii_graphic());
    (plain && page.len() <= MAX_PAGE_BYTES && page.starts_with("https://")).then_some(page)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::config_backends::BackendConfig;
    use crate::shared::SharedDir;

    #[test]
    fn only_a_plain_https_address_is_a_page() {
        let line = |page: &str| serde_json::json!({ "open": page }).to_string();
        assert!(page_of(&line("https://claude.com/a?b=c")).is_some());
        for page in [
            "http://claude.com",
            "file:///etc",
            "https://a b",
            "https://a\u{202e}b",
        ] {
            assert_eq!(page_of(&line(page)), None, "{page}");
        }
        assert_eq!(page_of(r#"{"account":null}"#), None);
    }

    #[test]
    fn a_pasted_code_goes_once_to_the_sign_in_that_takes_one() {
        let signing_in = SigningIn::default();
        assert!(signing_in.code("tool", "early").is_err());
        let (_stop, turn) = signing_in.next();
        let input = signing_in.takes_code("tool");
        for bad in [
            "",
            " ",
            "two words",
            "a\nb",
            &"a".repeat(MAX_CODE_BYTES + 1),
        ] {
            assert!(signing_in.code("tool", bad).is_err(), "{bad:?}");
        }
        assert!(signing_in.code("other", "4/abc").is_err());
        assert_eq!(signing_in.code("tool", " 4/abc \n"), Ok(()));
        assert_eq!(input.try_recv().as_deref(), Ok("4/abc"));
        assert!(signing_in.code("tool", "4/abc").is_err());

        // The next sign-in takes no code that was meant for this one.
        let _input = signing_in.takes_code("tool");
        drop(turn);
        let _next = signing_in.next();
        assert!(signing_in.code("tool", "4/abc").is_err());
    }

    #[test]
    fn a_new_sign_in_ends_the_one_that_waits() {
        let signing_in = SigningIn::default();
        let (first, turn) = signing_in.next();
        drop(turn);
        let (second, _turn) = signing_in.next();
        assert!(first.is_stopped() && !second.is_stopped());
        signing_in.cancel();
        assert!(second.is_stopped());
    }

    /// The services of two projects have one login.
    #[test]
    fn only_one_window_signs_in_to_an_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let config: BackendConfig = serde_json::from_value(json!({
            "kind": "driver", "command": ["/opt/driver"],
            "sign_in": {
                "name": "Tool", "program": "Tool CLI",
                "dir_env": "TOOL_DIR", "file": "login", "target": ".tool/login",
                "hosts": ["login.example.com"],
            },
        }))
        .unwrap();
        let shared = SharedDir::new(&tmp.path().join("shared"));
        let of = |project: &str, agent: &str| {
            let data = tmp.path().join(project);
            SignIn::new(&shared, &data, agent, &config, Path::new("/d")).unwrap()
        };
        let first = of("one", "tool").only_window().unwrap();
        let Err(why) = of("other", "tool").only_window() else {
            panic!("two sign in at once");
        };
        assert!(why.contains("another project"), "{why}");
        // Another agent has another login.
        of("other", "tool-2").only_window().unwrap();
        drop(first);
        of("other", "tool").only_window().unwrap();
    }
}
