//! Signing in with the user's browser (harness ADR `0058`).
//!
//! The provider's program runs in the sign-in's zone and gives the page to
//! open. After it, the browser answers at a port of this computer, where that
//! program would listen without a sandbox. The daemon takes that port while
//! the sign-in lasts and passes it into the zone.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{CALLBACK_SOCKET_NAME, LoopbackNetBridge, RunStop};
use serde::Deserialize;

use crate::file_lock::{FileLock, FileLockError};
use crate::shared::open_or_make;
use crate::sign_in::{Account, SignIn, SignInError};
use crate::sign_in_new::{NewLogin, waits};
use crate::sign_in_run::{Ended, follow};

const START: &str = "start";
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
/// Where the provider sends the browser at the end (RFC 8252, section 7.3).
const REDIRECT: &str = "redirect_uri=";
const LOOPBACK_URLS: [&str; 2] = ["http://localhost:", "http://127.0.0.1:"];
/// Lower ports belong to the system.
const FIRST_USER_PORT: u16 = 1024;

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
        let turn = self.one_at_a_time.lock();
        (stop, turn.unwrap_or_else(PoisonError::into_inner))
    }

    fn lock_stop(&self) -> MutexGuard<'_, RunStop> {
        self.stop.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SignIn {
    /// Signs in, giving `open` the page for the user's browser, and waits for
    /// the user to finish there.
    ///
    /// # Errors
    /// The user cancelled or took too long, or the driver failed.
    pub fn start(
        &self,
        signing_in: &SigningIn,
        open: &mut dyn FnMut(&str),
    ) -> Result<Account, StartError> {
        self.check_hosts().map_err(StartError::Failed)?;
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
        let (command, _guard) = self
            .command(START, &zone, (new.dir(), Some(&callback)))
            .map_err(|err| failed(&err))?;

        let mut relay = None;
        let mut on_line = |line: &str| {
            // One page for each sign-in.
            if relay.is_some() {
                return;
            }
            let Some(page) = page_of(line) else { return };
            let bridge = callback_port(&page).map(|port| {
                let socket = callback.join(CALLBACK_SOCKET_NAME);
                LoopbackNetBridge::to_zone_port(port, socket)
                    .map_err(|err| format!("the browser can't answer at port {port}: {err}"))
            });
            let bridge = bridge.transpose();
            if bridge.is_ok() {
                open(&page);
            } else {
                stop.stop();
            }
            relay = Some(bridge);
        };
        let ended = follow(command, START_TIMEOUT, &stop, &mut on_line);
        if let Some(Err(problem)) = relay {
            return Err(fail(&problem));
        }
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

/// The page that a line of the driver asks to open.
fn page_of(line: &str) -> Option<String> {
    let page = serde_json::from_str::<Page>(line).ok()?.open;
    let plain = page.bytes().all(|byte| byte.is_ascii_graphic());
    (plain && page.len() <= MAX_PAGE_BYTES && page.starts_with("https://")).then_some(page)
}

/// The port of this computer where `page` sends the browser at the end.
fn callback_port(page: &str) -> Option<u16> {
    let (_, query) = page.split_once('?')?;
    let redirect = query.split('&').find_map(|p| p.strip_prefix(REDIRECT))?;
    let redirect = redirect.to_ascii_lowercase();
    let redirect = redirect.replace("%3a", ":").replace("%2f", "/");
    let rest = LOOPBACK_URLS
        .iter()
        .find_map(|url| redirect.strip_prefix(url))?;
    let port = rest.split('/').next()?.parse().ok()?;
    (port >= FIRST_USER_PORT).then_some(port)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::config_backends::BackendConfig;
    use crate::shared::SharedDir;

    #[test]
    fn the_answer_comes_to_the_port_that_the_page_names() {
        let page = |to: &str| format!("https://claude.com/authorize?code=true&{REDIRECT}{to}&s=1");
        for (redirect, port) in [
            ("http%3A%2F%2Flocalhost%3A45123%2Fcallback", Some(45123)),
            ("http://127.0.0.1:45123", Some(45123)),
            ("http%3A%2F%2Flocalhost%3A22%2Fcallback", None),
            ("http%3A%2F%2Flocalhost%3A99999%2Fcallback", None),
            ("https%3A%2F%2Fplatform.claude.com%2Fcallback", None),
            ("http%3A%2F%2Flocalhost.evil.com%3A45123%2F", None),
        ] {
            assert_eq!(callback_port(&page(redirect)), port, "{redirect}");
        }
        assert_eq!(callback_port("https://claude.com/authorize"), None);
    }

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
