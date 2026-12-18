use super::*;

fn numbered(lines: usize) -> String {
    (1..=lines)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Verifies handles are sequential and read back exactly what was stored.
#[test]
fn insert_then_read_whole_output() {
    let mut store = OutputStore::default();
    assert_eq!(store.insert("a\nb"), "out-1");
    assert_eq!(store.insert("c"), "out-2");
    let slice = store.read("out-1", LineRange::default()).expect("read");
    assert_eq!(
        (
            slice.text.as_str(),
            slice.first_line,
            slice.last_line,
            slice.total_lines
        ),
        ("a\nb", 1, 2, 2)
    );
}

/// Verifies line ranges are 1-based and clamped to what exists.
#[test]
fn reads_a_line_range() {
    let mut store = OutputStore::default();
    let handle = store.insert(&numbered(10));
    let slice = store
        .read(
            &handle,
            LineRange {
                offset: 9,
                limit: 5,
            },
        )
        .expect("read");
    assert_eq!(slice.text, "line 9\nline 10");
    assert_eq!((slice.first_line, slice.last_line), (9, 10));
    let past = store
        .read(
            &handle,
            LineRange {
                offset: 20,
                limit: 5,
            },
        )
        .expect("read");
    assert_eq!(
        (past.text.as_str(), past.first_line, past.last_line),
        ("", 0, 0)
    );
}

/// Verifies one read never returns more than the line cap, whatever the
/// agent asks for.
#[test]
fn caps_lines_per_read() {
    let mut store = OutputStore::default();
    let handle = store.insert(&numbered(MAX_READ_LINES + 50));
    let slice = store
        .read(
            &handle,
            LineRange {
                offset: 1,
                limit: usize::MAX,
            },
        )
        .expect("read");
    assert_eq!(slice.last_line, MAX_READ_LINES);
}

/// Verifies the byte cap per read, and that a single line longer than a read
/// still returns its start so paging makes progress.
#[test]
fn caps_bytes_per_read_and_cuts_one_huge_line() {
    let mut store = OutputStore::default();
    let handle = store.insert(&format!("{}\nnext", "x".repeat(MAX_READ_BYTES * 2)));
    let slice = store.read(&handle, LineRange::default()).expect("read");
    assert_eq!(slice.text.len(), MAX_READ_BYTES);
    assert_eq!((slice.first_line, slice.last_line), (1, 1));
    let next = store
        .read(
            &handle,
            LineRange {
                offset: 2,
                limit: 1,
            },
        )
        .expect("read");
    assert_eq!(next.text, "next");
}

/// Verifies an oversized output is cut at the per-output cap on a char
/// boundary and the cut is reported, never silently dropped.
#[test]
fn cuts_oversized_output_and_reports_it() {
    let mut store = OutputStore::default();
    let text = "é".repeat(MAX_OUTPUT_BYTES);
    let handle = store.insert(&text);
    let slice = store
        .read(
            &handle,
            LineRange {
                offset: 1,
                limit: 1,
            },
        )
        .expect("read");
    assert!(store.bytes() <= MAX_OUTPUT_BYTES);
    assert_eq!(slice.cut_bytes, text.len() - store.bytes());
}

/// Verifies the count bound: the oldest output expires, newer ones stay.
#[test]
fn drops_oldest_past_the_count_bound() {
    let mut store = OutputStore::default();
    for _ in 0..=MAX_OUTPUTS {
        store.insert("x");
    }
    assert_eq!(store.len(), MAX_OUTPUTS);
    assert_eq!(
        store.read("out-1", LineRange::default()),
        Err(ReadError::Expired)
    );
    assert!(store.read("out-2", LineRange::default()).is_ok());
}

/// Verifies the byte bound holds across outputs, so one agent's store stays
/// within its memory budget.
#[test]
fn drops_oldest_past_the_byte_bound() {
    let mut store = OutputStore::default();
    let big = "y".repeat(MAX_OUTPUT_BYTES);
    for _ in 0..=MAX_STORE_BYTES / MAX_OUTPUT_BYTES {
        store.insert(&big);
    }
    assert!(store.bytes() <= MAX_STORE_BYTES);
    assert_eq!(
        store.read("out-1", LineRange::default()),
        Err(ReadError::Expired)
    );
}

/// Verifies forged or non-canonical handles are unknown, so one output has
/// exactly one handle and nothing else parses as one.
#[test]
fn rejects_forged_handles() {
    let mut store = OutputStore::default();
    store.insert("x");
    for forged in [
        "out-0", "out-01", "out-+1", "out-2", "out-", "1", "OUT-1", "out-1 ",
    ] {
        assert_eq!(
            store.read(forged, LineRange::default()),
            Err(ReadError::Unknown),
            "{forged}"
        );
    }
}
