//! Tests for the daemon ↔ parser helper frames.

use std::io::Cursor;

use super::ast1::Ast1Hasher;
use super::refs::{FileRefs, Import, RefKind, SymbolRef};
use super::symbol::{LineSpan, SymbolKind, SymbolRecord};
use super::wire::*;

fn frames(payloads: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for payload in payloads {
        write_frame(&mut out, payload).unwrap();
    }
    out
}

#[test]
fn frames_round_trip_and_end_cleanly() {
    // Verifies the u32le framing: payloads come back in order, an empty
    // payload is a valid frame, and the end of the stream is `None`, not an
    // error, so the daemon can tell a finished run from a truncated one.
    let bytes = frames(&[b"abc", b"", b"de"]);
    assert_eq!(&bytes[..FRAME_LEN_BYTES], &3u32.to_le_bytes());
    let mut reader = Cursor::new(bytes);
    assert_eq!(read_frame(&mut reader, 8).unwrap().unwrap(), b"abc");
    assert_eq!(read_frame(&mut reader, 8).unwrap().unwrap(), b"");
    assert_eq!(read_frame(&mut reader, 8).unwrap().unwrap(), b"de");
    assert!(read_frame(&mut reader, 8).unwrap().is_none());
}

#[test]
fn oversized_frame_is_refused_before_reading() {
    // Verifies the cap is checked on the announced length, so a hostile
    // helper cannot make the daemon allocate an unbounded buffer.
    let mut reader = Cursor::new(frames(&[b"0123456789"]));
    let err = read_frame(&mut reader, 4).unwrap_err();
    assert!(matches!(err, WireError::FrameTooLarge { len: 10, max: 4 }));
    assert_eq!(reader.position(), FRAME_LEN_BYTES as u64);
}

#[test]
fn truncated_streams_are_errors() {
    // Verifies a stream cut inside the length or inside the payload is
    // reported as truncated, never as a short but valid frame.
    let mut header_cut = Cursor::new(vec![1, 0]);
    assert!(matches!(
        read_frame(&mut header_cut, 8),
        Err(WireError::Truncated)
    ));
    let mut bytes = frames(&[b"abcdef"]);
    bytes.truncate(FRAME_LEN_BYTES + 2);
    assert!(matches!(
        read_frame(&mut Cursor::new(bytes), 8),
        Err(WireError::Truncated)
    ));
}

#[test]
fn skip_payload_consumes_exactly_one_frame() {
    // Verifies the helper can drop an oversized blob without buffering it
    // and still read the next frame in step.
    let mut reader = Cursor::new(frames(&[b"big blob", b"next"]));
    let len = read_frame_len(&mut reader).unwrap().unwrap();
    skip_payload(&mut reader, len).unwrap();
    assert_eq!(read_frame(&mut reader, 8).unwrap().unwrap(), b"next");
}

#[test]
fn results_have_a_stable_json_shape() {
    // Verifies the JSON the helper writes: a `status` tag, snake_case skip
    // reasons and symbol records as `collective` serializes them. A change
    // here is a wire version bump.
    let skipped = BlobResult::Skipped {
        reason: SkipReason::TooLarge,
        at: None,
    };
    let json = String::from_utf8(encode_json(&skipped).unwrap()).unwrap();
    assert_eq!(json, r#"{"status":"skipped","reason":"too_large"}"#);
    let parse_error = BlobResult::Skipped {
        reason: SkipReason::ParseError,
        at: Some(SourcePosition { line: 3, column: 7 }),
    };
    let json = String::from_utf8(encode_json(&parse_error).unwrap()).unwrap();
    assert_eq!(
        json,
        r#"{"status":"skipped","reason":"parse_error","at":{"line":3,"column":7}}"#
    );

    let mut hasher = Ast1Hasher::new();
    hasher.ident("f").unwrap();
    let ok = BlobResult::Ok {
        symbols: vec![SymbolRecord {
            qualname: "f".to_owned(),
            kind: SymbolKind::Fn,
            hash: hasher.finish().unwrap(),
            lines: LineSpan { start: 1, end: 2 },
        }],
        refs: FileRefs {
            refs: vec![SymbolRef {
                from: 0,
                kind: RefKind::ReferencesType,
                path: vec!["Vec".to_owned()],
                on: None,
            }],
            imports: vec![Import {
                scope: String::new(),
                alias: "Map".to_owned(),
                path: vec![
                    "std".to_owned(),
                    "collections".to_owned(),
                    "HashMap".to_owned(),
                ],
            }],
            written: Vec::new(),
        },
    };
    let encoded = encode_json(&ok).unwrap();
    let text = String::from_utf8(encoded.clone()).unwrap();
    assert!(text.starts_with(
        r#"{"status":"ok","symbols":[{"qualname":"f","kind":"fn","hash":"sha256-ast1:"#
    ));
    assert!(text.ends_with(
        r#""refs":{"refs":[{"from":0,"kind":"references_type","path":["Vec"]}],"imports":[{"scope":"","alias":"Map","path":["std","collections","HashMap"]}],"written":[]}}"#
    ));
    assert_eq!(decode_json::<BlobResult>(&encoded).unwrap(), ok);
}

#[test]
fn malformed_results_are_refused() {
    // Verifies untrusted helper output that is not a known message, or that
    // carries a hash of another scheme's shape, fails to decode.
    for bad in [
        &b"not json"[..],
        br#"{"status":"maybe"}"#,
        br#"{"status":"ok","symbols":[{"qualname":"f","kind":"fn","hash":"sha256-ast1:zz","lines":{"start":1,"end":1}}]}"#,
    ] {
        assert!(matches!(
            decode_json::<BlobResult>(bad),
            Err(WireError::Malformed(_))
        ));
    }
}

#[test]
fn hello_must_match_this_build_exactly() {
    // Verifies the daemon rejects a helper built with another wire version
    // or parser pin, so hashes of two schemes never mix in one index.
    let hello = Hello::current();
    hello.check().unwrap();
    let decoded: Hello = decode_json(&encode_json(&hello).unwrap()).unwrap();
    assert_eq!(decoded, hello);
    let mut other = Hello::current();
    other.parser = "syn-3.0.11".to_owned();
    assert!(matches!(other.check(), Err(WireError::Incompatible)));
    for version in [WIRE_VERSION - 1, WIRE_VERSION + 1] {
        let of_another_release = Hello {
            version,
            ..Hello::current()
        };
        let refused = of_another_release.check();
        assert!(matches!(refused, Err(WireError::Incompatible)));
    }
}
