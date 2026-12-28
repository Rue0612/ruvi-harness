use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

use super::relay_streams;

const QUIET: Duration = Duration::from_millis(200);
const PAUSE: Duration = Duration::from_millis(40);

/// The two ends of a relay that allows [`QUIET`].
fn relayed() -> (UnixStream, UnixStream) {
    let (client, near) = UnixStream::pair().unwrap();
    let (far, site) = UnixStream::pair().unwrap();
    for stream in [&near, &far] {
        stream.set_read_timeout(Some(QUIET)).unwrap();
    }
    for stream in [&client, &site] {
        stream.set_read_timeout(Some(QUIET * 50)).unwrap();
    }
    thread::spawn(move || relay_streams(near, far));
    (client, site)
}

#[test]
fn a_long_answer_keeps_the_side_that_only_listens_open() {
    let (mut client, mut site) = relayed();
    let start = Instant::now();
    let mut byte = [0];
    while start.elapsed() < QUIET * 4 {
        site.write_all(b"a").unwrap();
        client.read_exact(&mut byte).unwrap();
        thread::sleep(PAUSE);
    }

    client.write_all(b"q").unwrap();
    assert_eq!(site.read(&mut byte).unwrap(), 1, "the site saw the end");
    assert_eq!(&byte, b"q");
}

#[test]
fn a_relay_that_is_quiet_both_ways_ends() {
    let (mut client, mut site) = relayed();
    let mut rest = Vec::new();
    assert_eq!(client.read_to_end(&mut rest).unwrap(), 0);
    assert_eq!(site.read_to_end(&mut rest).unwrap(), 0);
}
