//! One turn of a chat, kept from its start until a Ruvi saved what it showed
//! (decision 0077).
//!
//! The turn runs on the connection of the Ruvi that sent the message, and
//! goes on when that closes. [`KeptPeer`] stands between the two and notes
//! all that the client is told, so that any other client can be told the
//! same from the start with [`KeptTurn::watch`], and goes on live.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_output::CHUNK_LIMIT_BYTES;
use crate::peer::{AGENT_ANSWERED, AGENT_ASKED, AGENT_OUTPUT, PeerAsk, TURN_ENDED, TURN_STARTED};
use crate::project_chat::opened::{OPENED_OUTPUT, WOKE_OUTPUT};

/// The `kind` of the output that is the agent's text.
const TEXT: &str = "text";
/// The number of a question, in its params.
const ASK: &str = "ask";
/// Most bytes of questions kept of one turn. An agent that asks more, while
/// nobody is there to answer, is not shown asking. A client that is asked
/// one of those gets it without a number.
const ASKED_LIMIT_BYTES: usize = 256 * 1024;

/// One thing the client is told, in the order it is told.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Step {
    Output {
        kind: String,
        text: String,
    },
    Asked {
        ask: u64,
        method: String,
        params: Value,
    },
    Answered {
        ask: u64,
        answer: Value,
    },
}

/// What is written of a turn that ended.
#[derive(Debug, Serialize, Deserialize)]
struct Saved {
    mode: String,
    lost: u64,
    turn: u64,
    steps: Vec<Step>,
    end: Value,
}

/// A question that waits for the client that watches.
struct Question {
    ask: u64,
    method: String,
    params: Value,
    until: Instant,
    /// The watcher that is asked.
    of: u64,
    /// Its answer: `Null` when it gave none.
    answer: Option<Value>,
}

/// A question that was noted.
struct Noted {
    ask: u64,
    /// Whether a client that comes later is told of it.
    kept: bool,
    /// Whether there is a watcher to ask.
    watched: bool,
}

#[derive(Default)]
struct State {
    /// The agent's number of the turn.
    turn: u64,
    steps: Vec<Step>,
    asks: u64,
    asked_bytes: usize,
    question: Option<Question>,
    /// The number of one that a watcher gets next, so that none is told of it
    /// before.
    about_to_ask: Option<u64>,
    /// Those that may be asked, the newest last.
    watchers: Vec<u64>,
    watched: u64,
    /// `{ "result" }` or `{ "error" }` once it ended.
    end: Option<Value>,
}

/// Where a client that watches is in the turn.
#[derive(Default)]
struct Place {
    step: usize,
    /// Bytes it got of that step, whose text may still grow.
    bytes: usize,
}

/// What a client that watches does next.
enum Next {
    Tell(&'static str, Value),
    Ask {
        ask: u64,
        method: String,
        params: Value,
        until: Instant,
    },
    End(Value),
}

/// One kept turn.
pub struct KeptTurn {
    key: String,
    mode: String,
    /// Older turns of the chat that were dropped to keep this one.
    pub(crate) lost: u64,
    state: Mutex<State>,
    changed: Condvar,
}

impl std::fmt::Debug for KeptTurn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptTurn")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// A name no other turn has. Later ones sort after it.
fn new_key() -> String {
    static LAST: Mutex<u128> = Mutex::new(0);
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = since.map_or(0, |since| since.as_micros());
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    *last = now.max(*last + 1);
    format!("{:016x}", *last)
}

impl KeptTurn {
    /// A turn in `mode` that starts, after `lost` older ones were dropped.
    pub(crate) fn new(mode: &str, lost: u64) -> Self {
        Self {
            key: new_key(),
            mode: mode.to_owned(),
            lost,
            state: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    /// The turn `key` as [`Self::ended`] wrote it.
    pub(crate) fn read(key: String, bytes: &[u8]) -> serde_json::Result<Self> {
        let saved: Saved = serde_json::from_slice(bytes)?;
        Ok(Self {
            key,
            mode: saved.mode,
            lost: saved.lost,
            state: Mutex::new(State {
                turn: saved.turn,
                steps: saved.steps,
                end: Some(saved.end),
                ..State::default()
            }),
            changed: Condvar::new(),
        })
    }

    /// The whole turn, which ended with `end`.
    pub(crate) fn ended(&self, end: &Value) -> serde_json::Result<Vec<u8>> {
        let state = self.lock();
        serde_json::to_vec(&Saved {
            mode: self.mode.clone(),
            lost: self.lost,
            turn: state.turn,
            steps: state.steps.clone(),
            end: end.clone(),
        })
    }

    /// Its name.
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether it ended.
    pub(crate) fn has_ended(&self) -> bool {
        self.lock().end.is_some()
    }

    /// Whether the agent said or did anything. What the harness says around
    /// it does not count.
    pub(crate) fn has_output(&self) -> bool {
        let state = self.lock();
        let of_harness = |kind: &str| [OPENED_OUTPUT, WOKE_OUTPUT].contains(&kind);
        let output = |step: &Step| matches!(step, Step::Output { kind, .. } if !of_harness(kind));
        state.steps.iter().any(output)
    }

    /// Ends the turn, unless it ended.
    pub(crate) fn end(&self, end: Value) {
        self.lock().end.get_or_insert(end);
        self.changed.notify_all();
    }

    /// The params of [`TURN_STARTED`]. One that `ended` is only looked back
    /// at: nobody waits for it.
    pub(crate) fn started(&self) -> Value {
        json!({
            "key": self.key,
            "mode": self.mode,
            "lost": self.lost,
            "ended": self.has_ended(),
        })
    }

    /// Notes one `agent/output`.
    fn output(&self, params: &Value) {
        let (Some(kind), Some(text)) = (params["kind"].as_str(), params["text"].as_str()) else {
            return;
        };
        let mut state = self.lock();
        state.turn = params["turn"].as_u64().unwrap_or_default();
        match state.steps.last_mut() {
            // Text comes in very small pieces.
            Some(Step::Output {
                kind: last,
                text: said,
            }) if last == TEXT && kind == TEXT && said.len() + text.len() <= CHUNK_LIMIT_BYTES => {
                said.push_str(text);
            }
            _ => state.steps.push(Step::Output {
                kind: kind.to_owned(),
                text: text.to_owned(),
            }),
        }
        drop(state);
        self.changed.notify_all();
    }

    /// Notes a question.
    fn asked(&self, method: &str, params: &Value) -> Noted {
        let mut state = self.lock();
        state.asks += 1;
        let ask = state.asks;
        state.asked_bytes += params.to_string().len();
        let kept = state.asked_bytes <= ASKED_LIMIT_BYTES;
        let watched = !state.watchers.is_empty();
        state.about_to_ask = watched.then_some(ask);
        if kept {
            state.steps.push(Step::Asked {
                ask,
                method: method.to_owned(),
                params: params.clone(),
            });
        }
        drop(state);
        self.changed.notify_all();
        Noted { ask, kept, watched }
    }

    fn answered(&self, ask: u64, answer: &Value) {
        let mut state = self.lock();
        let its = |step: &Step| matches!(step, Step::Asked { ask: of, .. } if *of == ask);
        if state.steps.iter().rev().any(its) {
            let answer = answer.clone();
            state.steps.push(Step::Answered { ask, answer });
        }
        drop(state);
        self.changed.notify_all();
    }

    /// Asks the clients that watch, the newest first, until one answers.
    fn ask_watchers(
        &self,
        ask: u64,
        method: &str,
        params: &Value,
        until: Instant,
    ) -> Option<Value> {
        let mut state = self.lock();
        state.about_to_ask = None;
        while let Some(of) = state.watchers.last().copied() {
            state.question = Some(Question {
                ask,
                method: method.to_owned(),
                params: params.clone(),
                until,
                of,
                answer: None,
            });
            self.changed.notify_all();
            let waits = |state: &mut State| {
                let question = state.question.as_ref();
                question.is_some_and(|question| question.answer.is_none())
            };
            let left = until.saturating_duration_since(Instant::now());
            let waited = self.changed.wait_timeout_while(state, left, waits);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
            let answer = state.question.take().and_then(|question| question.answer);
            match answer {
                // It is gone, or can't ask the user.
                Some(Value::Null) => state.watchers.retain(|watcher| *watcher != of),
                answer => return answer,
            }
        }
        None
    }

    /// Tells `peer` the whole turn, from its start to its end, and asks it
    /// the agent's questions from now on. Waits for the turn.
    pub(crate) fn watch(&self, peer: &mut dyn PeerAsk, agent: &str) {
        let me = {
            let mut state = self.lock();
            state.watched += 1;
            let me = state.watched;
            state.watchers.push(me);
            me
        };
        peer.notify(TURN_STARTED, &self.started());
        let mut place = Place::default();
        loop {
            match self.next(me, &mut place, agent) {
                Next::Tell(method, params) => peer.notify(method, &params),
                Next::Ask {
                    ask,
                    method,
                    params,
                    until,
                } => {
                    let left = until.saturating_duration_since(Instant::now());
                    let answer = peer.ask(&method, &params, left).unwrap_or_default();
                    let mut state = self.lock();
                    let mine = |question: &&mut Question| question.of == me && question.ask == ask;
                    if let Some(question) = state.question.as_mut().filter(mine) {
                        question.answer = Some(answer);
                    }
                    drop(state);
                    self.changed.notify_all();
                }
                Next::End(mut end) => {
                    end["key"] = json!(self.key);
                    self.lock().watchers.retain(|watcher| *watcher != me);
                    return peer.notify(TURN_ENDED, &end);
                }
            }
        }
    }

    /// Waits for what watcher `me`, who is at `place`, does next.
    fn next(&self, me: u64, place: &mut Place, agent: &str) -> Next {
        let mut state = self.lock();
        loop {
            // The end of a text that grew.
            if let Some(Step::Output { kind, text }) = state.steps.get(place.step)
                && place.bytes < text.len()
            {
                let new = json!({
                    "id": agent, "turn": state.turn, "kind": kind, "text": text[place.bytes..],
                });
                place.bytes = text.len();
                return Next::Tell(AGENT_OUTPUT, new);
            }
            if place.bytes > 0 && place.step + 1 < state.steps.len() {
                *place = Place {
                    step: place.step + 1,
                    bytes: 0,
                };
                continue;
            }
            let step = state.steps.get(place.step + usize::from(place.bytes > 0));
            let mine = state.question.as_ref();
            let mine = mine.filter(|question| question.of == me && question.answer.is_none());
            // In its place among the rest, unless it was asked elsewhere before.
            if let Some(question) = mine
                && step.is_none_or(
                    |step| matches!(step, Step::Asked { ask, .. } if *ask == question.ask),
                )
            {
                let asks = Next::Ask {
                    ask: question.ask,
                    method: question.method.clone(),
                    params: question.params.clone(),
                    until: question.until,
                };
                if step.is_some() {
                    place.step += 1;
                }
                return asks;
            }
            match step {
                Some(Step::Asked {
                    ask,
                    method,
                    params,
                }) if state.about_to_ask != Some(*ask) => {
                    let told = json!({ ASK: ask, "method": method, "params": params });
                    place.step += 1;
                    return Next::Tell(AGENT_ASKED, told);
                }
                Some(Step::Answered { ask, answer }) => {
                    let told = json!({ ASK: ask, "answer": answer });
                    place.step += 1;
                    return Next::Tell(AGENT_ANSWERED, told);
                }
                // An empty text.
                Some(Step::Output { .. }) => place.step += 1,
                Some(Step::Asked { .. }) | None => {
                    if step.is_none()
                        && let Some(end) = &state.end
                    {
                        return Next::End(end.clone());
                    }
                    let waited = self.changed.wait(state);
                    state = waited.unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}

/// The client whose message started a kept turn, if it is still there, and
/// those that watch the turn.
pub(crate) struct KeptPeer<'a, 'p> {
    turn: &'a KeptTurn,
    client: Option<&'a mut (dyn PeerAsk + 'p)>,
}

impl<'a, 'p> KeptPeer<'a, 'p> {
    /// Notes in `turn` all that `client` is told.
    pub(crate) fn new(turn: &'a KeptTurn, client: Option<&'a mut (dyn PeerAsk + 'p)>) -> Self {
        let mut peer = Self { turn, client };
        peer.tell(TURN_STARTED, &turn.started());
        peer
    }

    fn tell(&mut self, method: &str, params: &Value) {
        if let Some(client) = self.client.as_deref_mut() {
            client.notify(method, params);
        }
    }
}

impl PeerAsk for KeptPeer<'_, '_> {
    /// Asks the client that came last, and then the others: one may be gone.
    fn ask(&mut self, method: &str, params: &Value, timeout: Duration) -> Option<Value> {
        let until = Instant::now() + timeout;
        let Noted { ask, kept, watched } = self.turn.asked(method, params);
        let mut numbered = params.clone();
        if kept {
            numbered[ASK] = json!(ask);
        }
        let mut answer = None;
        if watched {
            if kept {
                let told = json!({ ASK: ask, "method": method, "params": params });
                self.tell(AGENT_ASKED, &told);
            }
            answer = self.turn.ask_watchers(ask, method, &numbered, until);
        }
        let left = until.saturating_duration_since(Instant::now());
        if answer.is_none()
            && !left.is_zero()
            && let Some(client) = self.client.as_deref_mut()
        {
            answer = client.ask(method, &numbered, left);
        }
        let said = answer.clone().unwrap_or_default();
        self.turn.answered(ask, &said);
        if watched && kept {
            self.tell(AGENT_ANSWERED, &json!({ ASK: ask, "answer": said }));
        }
        answer
    }

    fn notify(&mut self, method: &str, params: &Value) {
        if method == AGENT_OUTPUT {
            self.turn.output(params);
        }
        self.tell(method, params);
    }
}
