//! Misbehaving helpers played by the test binary.

use std::io::{Read, Write};

use collective::cartography::refs::{FileRefs, RefKind, SymbolRef};
use collective::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
use collective::cartography::wire::{self, BlobResult, Hello, MAX_RESULT_BYTES, SkipReason};
use collective::memory::anchor::TaggedHash;
use ruvi_harnessd::cartography::BlobIndex;

/// Environment variable that turns this binary into a probe helper.
pub const ROLE_ENV: &str = "RUVI_INDEXER_TEST_ROLE";
/// Hash of every symbol the probes report.
const HASH: &str = "sha256-ast1:1111111111111111111111111111111111111111111111111111111111111111";
/// The blob that makes [`Role::CrashOnHostile`] exit.
pub const HOSTILE_BLOB: &[u8] = b"hostile";
/// How long the hanging probe sleeps (the runner kills it long before).
const HANG_SECS: u64 = 600;

/// What a probe does.
#[derive(Clone, Copy, Debug)]
pub enum Role {
    /// Answers the first blob, then reads the rest before it answers them,
    /// as the real helper may. It exits when it reads [`HOSTILE_BLOB`], so
    /// the answers it still owes are lost.
    CrashOnHostile,
    /// Says hello, then never answers.
    Hang,
    /// Answers with bytes that are not JSON.
    Garbage,
    /// Announces an answer longer than the cap.
    Oversized,
    /// Reports a symbol with an empty qualname.
    InvalidSymbols,
    /// Reports a reference from a symbol the file does not have.
    InvalidRefs,
    /// Skips every blob as a parse error.
    SkipAll,
    /// Says hello with another wire version.
    WrongHello,
    /// Exits before its hello.
    Silent,
}

const ROLES: [Role; 9] = [
    Role::CrashOnHostile,
    Role::Hang,
    Role::Garbage,
    Role::Oversized,
    Role::InvalidSymbols,
    Role::InvalidRefs,
    Role::SkipAll,
    Role::WrongHello,
    Role::Silent,
];

impl Role {
    /// The value of [`ROLE_ENV`] for this role.
    pub fn name(self) -> String {
        format!("{self:?}")
    }
}

/// The symbol every answering probe reports.
fn record(qualname: &str) -> SymbolRecord {
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind: SymbolKind::Fn,
        hash: TaggedHash::parse(HASH).expect("hash"),
        lines: LineSpan { start: 1, end: 1 },
    }
}

/// What the runner makes of a probe's good answer.
pub fn ok_answer() -> BlobIndex {
    BlobIndex::Symbols {
        symbols: vec![record("answer")],
        refs: FileRefs::default(),
    }
}

fn send<T: serde::Serialize>(out: &mut impl Write, message: &T) {
    wire::write_frame(out, &wire::encode_json(message).expect("encode")).expect("write");
    out.flush().expect("flush");
}

/// Plays `name` on stdin and stdout.
pub fn run(name: &str) {
    let role = ROLES
        .into_iter()
        .find(|role| role.name() == name)
        .expect("known role");
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    match role {
        Role::Silent => return,
        Role::WrongHello => {
            let mut hello = Hello::current();
            hello.version += 1;
            send(&mut out, &hello);
            return;
        }
        _ => send(&mut out, &Hello::current()),
    }
    if matches!(role, Role::CrashOnHostile) {
        crash_on_hostile(&mut input, &mut out);
        return;
    }
    while let Some(len) = wire::read_frame_len(&mut input).expect("frame") {
        wire::skip_payload(&mut input, len).expect("payload");
        answer(role, &mut out);
    }
    drain(&mut input);
}

fn crash_on_hostile(input: &mut impl Read, out: &mut impl Write) {
    let mut owed = 0;
    let mut first = true;
    while let Some(len) = wire::read_frame_len(input).expect("frame") {
        if wire::read_payload(input, len).expect("payload") == HOSTILE_BLOB {
            std::process::exit(1);
        }
        if first {
            send(out, &good_result());
        } else {
            owed += 1;
        }
        first = false;
    }
    for _ in 0..owed {
        send(out, &good_result());
    }
}

/// What a probe that works answers.
fn good_result() -> BlobResult {
    BlobResult::Ok {
        symbols: vec![record("answer")],
        refs: FileRefs::default(),
    }
}

fn answer(role: Role, out: &mut impl Write) {
    match role {
        Role::Hang => std::thread::sleep(std::time::Duration::from_secs(HANG_SECS)),
        Role::Garbage => {
            wire::write_frame(out, b"not json").expect("write");
            out.flush().expect("flush");
        }
        Role::Oversized => {
            out.write_all(&(MAX_RESULT_BYTES + 1).to_le_bytes())
                .expect("write");
            out.flush().expect("flush");
        }
        Role::InvalidSymbols => send(
            out,
            &BlobResult::Ok {
                symbols: vec![record("")],
                refs: FileRefs::default(),
            },
        ),
        Role::InvalidRefs => send(
            out,
            &BlobResult::Ok {
                symbols: vec![record("answer")],
                refs: FileRefs {
                    refs: vec![SymbolRef {
                        from: 1,
                        kind: RefKind::Calls,
                        path: vec!["f".to_owned()],
                        on: None,
                    }],
                    imports: Vec::new(),
                    written: Vec::new(),
                },
            },
        ),
        Role::SkipAll => send(
            out,
            &BlobResult::Skipped {
                reason: SkipReason::ParseError,
                at: None,
            },
        ),
        Role::CrashOnHostile | Role::WrongHello | Role::Silent => {}
    }
}

fn drain(input: &mut impl Read) {
    let _ = std::io::copy(input, &mut std::io::sink());
}
