//! Tests for the stdin/stdout loop (`run.rs`), including pipelined batches.

use std::fmt::Write as _;
use std::io::Cursor;

use collective::cartography::stubs::StubsResult;
use collective::cartography::wire::{
    self, BlobResult, Hello, MAX_BLOB_BYTES, MAX_RESULT_BYTES, SkipReason, WireError,
};

use crate::index::index_whole;
use crate::pool::WorkerPool;
use crate::precheck::MAX_BRACKET_DEPTH;
use crate::run::{Mode, caught, serve, serve_index_pipelined};
use crate::split::PARALLEL_MIN_BYTES;

fn encode_frames(blobs: &[&[u8]]) -> Vec<u8> {
    let mut input = Vec::new();
    for blob in blobs {
        wire::write_frame(&mut input, blob).expect("encode frame");
    }
    input
}

fn decode_raw_frames(output: &[u8]) -> (Hello, Vec<Vec<u8>>) {
    let mut reader = Cursor::new(output);
    let hello_bytes = wire::read_frame(&mut reader, MAX_RESULT_BYTES)
        .expect("read hello")
        .expect("hello frame");
    let hello: Hello = wire::decode_json(&hello_bytes).expect("decode hello");
    hello.check().expect("valid hello");
    let mut frames = Vec::new();
    while let Some(frame) = wire::read_frame(&mut reader, MAX_RESULT_BYTES).expect("read frame") {
        frames.push(frame);
    }
    (hello, frames)
}

fn large_file(seed: usize) -> Vec<u8> {
    let mut source = format!("use crate::dep_{seed};\n\n");
    let mut index = 0;
    while source.len() < PARALLEL_MIN_BYTES + 4096 {
        write!(
            source,
            "pub fn f_{seed}_{index}(x: u32) -> u32 {{\n    dep_{seed}(x + {index})\n}}\n\n"
        )
        .expect("write to string");
        index += 1;
    }
    source.into_bytes()
}

fn expected_frame(blob: &[u8]) -> Vec<u8> {
    let result = if u32::try_from(blob.len()).map_or(true, |len| len > MAX_BLOB_BYTES) {
        BlobResult::Skipped {
            reason: SkipReason::TooLarge,
            at: None,
        }
    } else {
        index_whole(blob)
    };
    let encoded = wire::encode_json(&result).expect("encode result");
    if encoded.len() <= usize::try_from(MAX_RESULT_BYTES).unwrap_or(usize::MAX) {
        encoded
    } else {
        wire::encode_json(&BlobResult::Skipped {
            reason: SkipReason::OutputTooLarge,
            at: None,
        })
        .expect("encode output too large")
    }
}

#[test]
fn pipelined_serve_matches_index_whole_byte_for_byte_on_mixed_batches() {
    // Verifies mixed batches of small, large, invalid-UTF-8, oversized,
    // too-deep, and syntax-error blobs match `index_whole` byte-for-byte
    // and preserve strict stdin order.
    let large_a = large_file(1);
    let large_b = large_file(2);
    let oversized = vec![b' '; usize::try_from(MAX_BLOB_BYTES).expect("u32 fits") + 1];
    let too_deep = format!(
        "fn deep() {{ {} {} }}",
        "(".repeat(MAX_BRACKET_DEPTH + 2),
        ")".repeat(MAX_BRACKET_DEPTH + 2)
    );
    let mut owned_smalls = Vec::new();
    for index in 0..24 {
        owned_smalls.push(format!("pub fn small_{index}() -> usize {{ {index} }}\n").into_bytes());
    }

    let mut blobs: Vec<&[u8]> = vec![
        b"pub fn first() {}",
        &large_a,
        b"fn broken( {",
        &oversized,
        &[0xff, 0xfe, 0x00],
        too_deep.as_bytes(),
        b"",
        &large_b,
    ];
    for small in &owned_smalls {
        blobs.push(small.as_slice());
    }

    let stdin = encode_frames(&blobs);
    let mut stdout = Vec::new();
    serve(&mut Cursor::new(&stdin), &mut stdout, Mode::Index).expect("serve");
    let (_, actual_frames) = decode_raw_frames(&stdout);
    let expected_frames: Vec<Vec<u8>> = blobs.iter().map(|blob| expected_frame(blob)).collect();
    assert_eq!(actual_frames, expected_frames);

    // Also exercise `serve_index_pipelined` directly with a bounded pool and
    // tight window so pipelining is always covered regardless of host core count.
    let pool = WorkerPool::new(4);
    let mut cursor = Cursor::new(&stdin);
    let first_len = wire::read_frame_len(&mut cursor)
        .expect("first len")
        .expect("non-empty");
    let mut piped_out = Vec::new();
    serve_index_pipelined(&mut cursor, &mut piped_out, first_len, &pool, 4)
        .expect("pipelined serve");
    let mut piped_reader = Cursor::new(&piped_out);
    let mut piped_frames = Vec::new();
    while let Some(frame) =
        wire::read_frame(&mut piped_reader, MAX_RESULT_BYTES).expect("read piped frame")
    {
        piped_frames.push(frame);
    }
    assert_eq!(piped_frames, expected_frames);
}

#[test]
fn single_blob_and_empty_requests_match_index_whole() {
    let mut empty_out = Vec::new();
    serve(
        &mut Cursor::new(Vec::<u8>::new()),
        &mut empty_out,
        Mode::Index,
    )
    .expect("empty");
    assert_eq!(decode_raw_frames(&empty_out).1, Vec::<Vec<u8>>::new());

    let large = large_file(7);
    for blob in [b"pub fn one() -> u8 { 1 }".as_slice(), large.as_slice()] {
        let stdin = encode_frames(&[blob]);
        let mut stdout = Vec::new();
        serve(&mut Cursor::new(&stdin), &mut stdout, Mode::Index).expect("single blob");
        let (_, frames) = decode_raw_frames(&stdout);
        assert_eq!(frames, vec![expected_frame(blob)]);
    }
}

#[test]
fn truncated_input_flushes_preceding_answers_and_errors() {
    let mut stdin = encode_frames(&[b"fn a() {}", b"fn b() {}", b"fn c() {}"]);
    stdin.truncate(stdin.len() - 2);
    let mut stdout = Vec::new();
    let err = serve(&mut Cursor::new(&stdin), &mut stdout, Mode::Index).unwrap_err();
    assert!(matches!(err, WireError::Truncated), "{err:?}");
    let (_, frames) = decode_raw_frames(&stdout);
    assert_eq!(
        frames,
        vec![expected_frame(b"fn a() {}"), expected_frame(b"fn b() {}")]
    );
}

#[test]
fn stubs_mode_stays_intact() {
    let stdin = encode_frames(&[b"fn add(a: i32, b: i32) -> i32 { a + b }"]);
    let mut stdout = Vec::new();
    serve(&mut Cursor::new(&stdin), &mut stdout, Mode::Stubs).expect("stubs");
    let (_, frames) = decode_raw_frames(&stdout);
    assert_eq!(frames.len(), 1);
    let result: StubsResult = wire::decode_json(&frames[0]).expect("decode stubs");
    assert_eq!(result.functions.len(), 1);
}

#[test]
fn a_panicking_job_leaves_the_worker_running() {
    // Verifies a panic costs only its own job. A dead worker would leave
    // queued jobs unanswered until the daemon's deadline.
    let pool = WorkerPool::new(1);
    pool.submit(|| panic!("job"));
    let (tx, rx) = std::sync::mpsc::channel();
    pool.submit(move || tx.send(()).expect("send"));
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .expect("the worker runs the next job");
}

#[test]
fn a_panic_while_parsing_is_an_error_answer() {
    // Verifies the pipeline always hears from a job, so it never blocks on a
    // blob whose parse panicked.
    assert!(matches!(caught(|| panic!("parse")), Err(WireError::Io(_))));
    assert_eq!(caught(|| Ok(vec![1])).expect("frame"), [1]);
}
