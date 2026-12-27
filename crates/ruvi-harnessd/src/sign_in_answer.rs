//! The browser's answer at the end of a sign-in (harness ADR `0087`).
//!
//! Ruvi opens the port of the page's `redirect_uri` and gives what comes to
//! it. Any page of the browser can send something there, so only an answer
//! with the `state` of the page passes on to the provider's program.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::{EgressHost, RunStop, SignInListen, SignInPort, send_answer};

/// Where the provider sends the browser at the end (RFC 8252, section 7.3).
const REDIRECT: &str = "redirect_uri";
/// What tells the answer to this sign-in from any other (RFC 6749, 10.12).
const STATE: &str = "state";
const ENCRYPTED: &str = "https://";
const LOOPBACK_URLS: [&str; 2] = ["http://localhost:", "http://127.0.0.1:"];
/// Lower ports belong to the system.
const FIRST_USER_PORT: u16 = 1024;
/// How often the end of the sign-in is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// The answer that a page asks for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Expected {
    to: SignInListen,
    state: Vec<u8>,
}

impl Expected {
    /// What `page` asks for, or `None` when it doesn't send the browser to
    /// this computer.
    ///
    /// # Errors
    /// An answer couldn't be told from one that somebody else sends.
    pub(crate) fn of(page: &str) -> Result<Option<Self>, &'static str> {
        let redirect = match values(page, REDIRECT).as_deref() {
            Some([]) => return Ok(None),
            Some([one]) => String::from_utf8(one.clone()).ok(),
            _ => None,
        };
        let redirect = redirect.ok_or("its page doesn't say where the browser goes at the end")?;
        let after = |start: &str| {
            let there = redirect.get(..start.len())?;
            let same = there.eq_ignore_ascii_case(start);
            same.then(|| &redirect[start.len()..])
        };
        let Some(rest) = LOOPBACK_URLS.into_iter().find_map(after) else {
            // Anything but a site with `https` is another way to name this
            // computer or a program on it, or lets others read the answer.
            return match after(ENCRYPTED) {
                Some(rest) if is_a_site(rest) => Ok(None),
                _ => Err("its page sends the browser to an address that isn't safe"),
            };
        };
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let (port, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let port = port.parse().ok().filter(|port| *port >= FIRST_USER_PORT);
        let port = port.ok_or("its page sends the browser to a port that isn't for programs")?;
        let path = if path.is_empty() { "/" } else { path };
        let to = SignInListen {
            port,
            path: path.to_owned(),
        };
        match values(page, STATE).as_deref() {
            Some([state]) if !state.is_empty() => Ok(Some(Self {
                to,
                state: state.clone(),
            })),
            _ => Err("its page has no `state`, so anybody could answer in your place"),
        }
    }

    /// Whether `target`, the path and query that the browser asked for, is
    /// the answer to this page.
    fn is_answered_by(&self, target: &str) -> bool {
        values(target, STATE).is_some_and(|states| states == [self.state.as_slice()])
    }

    /// Opens the port with the service at `ruvi`, and passes the answers to
    /// the program behind the socket `zone`. When the port closes before its
    /// time, `stop` ends the sign-in.
    ///
    /// # Errors
    /// Ruvi doesn't open the port.
    pub(crate) fn wait(self, ruvi: &Path, zone: PathBuf, stop: RunStop) -> Result<Answers, String> {
        let number = self.to.port;
        let mut port = SignInPort::open(ruvi, self.to.clone())
            .map_err(|err| format!("the browser can't answer at port {number}: {err}"))?;
        let ended = Arc::new(AtomicBool::new(false));
        let over = Arc::clone(&ended);
        let thread = thread::spawn(move || {
            while !over.load(Ordering::Acquire) {
                match port.next(Instant::now() + LOOK_EVERY) {
                    // Without the program there is nobody to tell.
                    Ok(target) if self.is_answered_by(&target) => {
                        let _ = send_answer(&zone, number, &target);
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == ErrorKind::TimedOut => {}
                    Err(_) => {
                        stop.stop();
                        return Some(format!(
                            "Ruvi closed port {number}, where the browser answers"
                        ));
                    }
                }
            }
            None
        });
        Ok(Answers { ended, thread })
    }
}

/// An open port, and who passes on what comes to it.
#[derive(Debug)]
pub(crate) struct Answers {
    ended: Arc<AtomicBool>,
    thread: JoinHandle<Option<String>>,
}

impl Answers {
    /// Closes the port, or says why it closed before.
    pub(crate) fn end(self) -> Result<(), String> {
        self.ended.store(true, Ordering::Release);
        match self.thread.join() {
            Ok(None) => Ok(()),
            Ok(Some(problem)) => Err(problem),
            Err(_) => Err("the port of the browser's answer failed".to_owned()),
        }
    }
}

/// Whether the address `rest`, without its scheme, is of a site, going by
/// its name, and not of this computer.
fn is_a_site(rest: &str) -> bool {
    let place = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    let (host, port) = place.split_once(':').unwrap_or((place, ""));
    port.bytes().all(|byte| byte.is_ascii_digit()) && EgressHost::parse(host).is_ok()
}

/// Every value of `name` in the query of `address`, or `None` when the query
/// isn't well written.
fn values(address: &str, name: &str) -> Option<Vec<Vec<u8>>> {
    let address = address.split('#').next().unwrap_or_default();
    let (_, query) = address.split_once('?').unwrap_or_default();
    let mut values = Vec::new();
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if decoded(key)? == name.as_bytes() {
            values.push(decoded(value)?);
        }
    }
    Some(values)
}

/// `text` of a query without its `+` and `%XX`.
fn decoded(text: &str) -> Option<Vec<u8>> {
    let mut bytes = text.bytes();
    let mut plain = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        plain.push(match byte {
            b'+' => b' ',
            b'%' => hex(bytes.next()?)? << 4 | hex(bytes.next()?)?,
            other => other,
        });
    }
    Some(plain)
}

fn hex(digit: u8) -> Option<u8> {
    let value = char::from(digit).to_digit(16)?;
    u8::try_from(value).ok()
}

#[cfg(all(test, target_os = "linux"))]
#[path = "sign_in_answer_tests.rs"]
mod tests;
