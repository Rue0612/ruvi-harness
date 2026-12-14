//! Framing round trips and the limits Ruvi relies on.

use serde_json::json;
use tokio::io::BufReader;

use super::*;

#[tokio::test]
async fn round_trip_keeps_the_message() {
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": "editor/state" });
    let mut bytes = Vec::new();
    write_message(&mut bytes, &message).await.unwrap();
    let mut reader = BufReader::new(bytes.as_slice());
    assert_eq!(read_message(&mut reader).await.unwrap(), Some(message));
    assert_eq!(
        read_message(&mut reader).await.unwrap(),
        None,
        "end of input is a clean stop"
    );
}

#[tokio::test]
async fn header_name_is_case_insensitive_and_other_headers_are_skipped() {
    let input = b"content-length: 2\r\nContent-Type: x\r\n\r\n{}";
    let mut reader = BufReader::new(&input[..]);
    assert_eq!(read_message(&mut reader).await.unwrap(), Some(json!({})));
}

#[tokio::test]
async fn oversized_message_is_refused_before_reading_it() {
    let input = format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE_LEN + 1);
    let mut reader = BufReader::new(input.as_bytes());
    let err = read_message(&mut reader).await.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[tokio::test]
async fn input_ending_inside_a_header_is_an_error() {
    let mut reader = BufReader::new(&b"Content-Length: 5\r\n"[..]);
    assert!(read_message(&mut reader).await.is_err());
}
