//! Unit tests for batched Zone C file reading: frame parsing, real `sh`
//! execution edge cases, budget rollover, and fail-closed error handling.

use std::fs;
use std::path::Path;
use std::process::Command;

use super::{BatchParse, batch_read_args, parse_batch_frames, read_batch_with};
use crate::agent_zone_c::RawRun;

/// Runs `sh` with `args` inside `worktree` and a private `tmp_dir`, mirroring
/// the Zone C environment for unit tests.
fn run_sh(worktree: &Path, tmp_dir: &Path, args: &[String]) -> Result<RawRun, String> {
    let output = Command::new("sh")
        .args(args)
        .current_dir(worktree)
        .env("TMPDIR", tmp_dir)
        .output()
        .map_err(|err| err.to_string())?;
    Ok(RawRun {
        exit_code: output.status.code(),
        stdout: output.stdout,
        stderr: output.stderr,
        timed_out: false,
        ..RawRun::default()
    })
}

/// Frame parser decodes empty files, binary bytes, `BIG`, and `ERR` in order.
#[test]
fn parse_frames_handles_empty_binary_big_and_err() {
    let binary = [0x00, 0xff, 0xfe, b'\n', b'\r', 0x42];
    let mut stdout = Vec::new();
    stdout.extend_from_slice(b"OK 0\n");
    stdout.extend_from_slice(format!("OK {}\n", binary.len()).as_bytes());
    stdout.extend_from_slice(&binary);
    stdout.extend_from_slice(b"BIG\n");
    stdout.extend_from_slice(b"ERR\n");

    let paths = ["empty.rs", "bin.rs", "big.rs", "missing.rs"];
    let parsed = parse_batch_frames(&stdout, &paths, 16);
    assert!(!parsed.stopped);
    assert!(!parsed.malformed);
    assert_eq!(parsed.results.len(), 4);
    assert_eq!(parsed.results[0].as_deref(), Ok(&[][..]));
    assert_eq!(parsed.results[1].as_deref(), Ok(&binary[..]));
    assert!(
        parsed.results[2]
            .as_ref()
            .unwrap_err()
            .contains("larger than")
    );
    assert!(
        parsed.results[3]
            .as_ref()
            .unwrap_err()
            .contains("cannot read")
    );
}

/// Frame parser stops cleanly on `STOP` and flags truncated or bogus frames.
#[test]
fn parse_frames_handles_stop_and_malformed_streams() {
    let paths = ["a.rs", "b.rs", "c.rs"];
    let stopped = parse_batch_frames(b"OK 2\nhiSTOP\n", &paths, 16);
    assert_eq!(
        stopped,
        BatchParse {
            results: vec![Ok(b"hi".to_vec())],
            stopped: true,
            malformed: false,
        }
    );

    let truncated = parse_batch_frames(b"OK 5\nhi", &paths, 16);
    assert!(truncated.malformed);
    assert_eq!(truncated.results.len(), 0);

    let over_limit = parse_batch_frames(b"OK 17\n0123456789abcdefg", &paths, 16);
    assert!(over_limit.malformed);
    assert_eq!(over_limit.results.len(), 0);

    let bogus = parse_batch_frames(b"NOPE\n", &paths, 16);
    assert!(bogus.malformed);
    assert_eq!(bogus.results.len(), 0);
}

/// Real `sh` batch script reads empty, binary, and special-name files while
/// reporting `BIG` and `ERR` for oversized, missing, and directory entries.
#[test]
fn sh_batch_handles_edge_cases_without_aborting_other_files() {
    let dir = tempfile::tempdir().unwrap();
    let wt = dir.path().join("wt");
    let tmp = dir.path().join("tmp");
    fs::create_dir_all(wt.join("subdir")).unwrap();
    fs::create_dir_all(&tmp).unwrap();

    let binary = [0x00, 0xff, 0xfe, b'\n', 0x01];
    fs::write(wt.join("empty.rs"), b"").unwrap();
    fs::write(wt.join("bin.rs"), binary).unwrap();
    fs::write(wt.join("big.rs"), vec![b'a'; 17]).unwrap();
    fs::write(wt.join("-dash.rs"), b"dash\n").unwrap();
    fs::write(wt.join("with space.rs"), b"space\n").unwrap();

    let paths = [
        "empty.rs",
        "bin.rs",
        "big.rs",
        "missing.rs",
        "subdir",
        "-dash.rs",
        "with space.rs",
    ];
    let mut invocations = 0;
    let results = read_batch_with(&paths, 16, 256, 4096, |args| {
        invocations += 1;
        run_sh(&wt, &tmp, args)
    });

    assert_eq!(invocations, 1);
    assert_eq!(results.len(), paths.len());
    assert_eq!(results[0].as_deref(), Ok(&[][..]));
    assert_eq!(results[1].as_deref(), Ok(&binary[..]));
    assert!(results[2].as_ref().unwrap_err().contains("larger than"));
    assert!(results[3].as_ref().unwrap_err().contains("cannot read"));
    assert!(results[4].as_ref().unwrap_err().contains("cannot read"));
    assert_eq!(results[5].as_deref(), Ok(&b"dash\n"[..]));
    assert_eq!(results[6].as_deref(), Ok(&b"space\n"[..]));
}

/// A small output budget triggers `STOP\n` rollover across multiple batches,
/// and a file larger than the budget still makes forward progress when first.
#[test]
fn sh_batch_rolls_over_on_budget_and_max_paths() {
    let dir = tempfile::tempdir().unwrap();
    let wt = dir.path().join("wt");
    let tmp = dir.path().join("tmp");
    fs::create_dir_all(&wt).unwrap();
    fs::create_dir_all(&tmp).unwrap();

    let names = ["f0.rs", "f1.rs", "f2.rs", "f3.rs", "f4.rs"];
    for (i, name) in names.iter().enumerate() {
        fs::write(wt.join(name), format!("file-{i:02}-payload-1234567890")).unwrap();
    }

    // Budget smaller than a single file still emits one file per batch (no infinite loop).
    let mut single_file_batches = 0;
    let results = read_batch_with(&names, 128, 256, 10, |args| {
        single_file_batches += 1;
        run_sh(&wt, &tmp, args)
    });
    assert_eq!(single_file_batches, 5);
    for (i, result) in results.iter().enumerate() {
        assert_eq!(
            result.as_deref(),
            Ok(format!("file-{i:02}-payload-1234567890").as_bytes())
        );
    }

    // Budget fitting ~2 frames (~68 bytes) completes 5 files in 3 batches.
    let mut budget_batches = 0;
    let results = read_batch_with(&names, 128, 256, 70, |args| {
        budget_batches += 1;
        run_sh(&wt, &tmp, args)
    });
    assert_eq!(budget_batches, 3);
    assert_eq!(results.len(), 5);
    assert!(results.iter().all(Result::is_ok));

    // Chunking by max_paths = 2 splits 5 files into 3 batches.
    let mut chunk_batches = 0;
    let results = read_batch_with(&names, 128, 2, 4096, |args| {
        chunk_batches += 1;
        run_sh(&wt, &tmp, args)
    });
    assert_eq!(chunk_batches, 3);
    assert_eq!(results.len(), 5);
    assert!(results.iter().all(Result::is_ok));
}

/// Non-zero exit, timeout, or launcher error fails closed without looping.
#[test]
fn read_batch_with_fails_closed_on_runner_failure() {
    let paths = ["a.rs", "b.rs"];
    let err_results = read_batch_with(&paths, 16, 256, 1024, |_| Err("lease exhausted".to_owned()));
    assert_eq!(
        err_results,
        vec![
            Err("lease exhausted".to_owned()),
            Err("lease exhausted".to_owned()),
        ]
    );

    let timed_out = read_batch_with(&paths, 16, 256, 1024, |_| {
        Ok(RawRun {
            exit_code: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            timed_out: true,
            ..RawRun::default()
        })
    });
    assert!(timed_out.iter().all(Result::is_err));
    assert_eq!(timed_out.len(), 2);

    // Paths are always placed after `--` in the argv.
    let args = batch_read_args(&["-a.rs", "b.rs"], 16, 1024);
    let sep = args.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(&args[sep + 1..], ["-a.rs", "b.rs"]);
}
