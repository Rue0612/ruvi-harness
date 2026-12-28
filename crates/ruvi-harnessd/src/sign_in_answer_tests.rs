use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::sync::mpsc;

use ruvi_plugin_sdk::services::{Lines, SignInAnswer, Wait, send_line};

use super::*;

const LONGEST: Duration = Duration::from_secs(20);

fn page(query: &str) -> String {
    format!("https://login.example.com/authorize?code=true&{query}")
}

fn expected() -> Expected {
    let page = page("redirect_uri=http%3A%2F%2Flocalhost%3A45123%2Fcallback&state=a%2Bb%3D");
    Expected::of(&page).unwrap().unwrap()
}

#[test]
fn a_page_names_the_port_the_path_and_the_state() {
    let expected = expected();
    assert_eq!((expected.to.port, &*expected.to.path), (45123, "/callback"));
    assert_eq!(expected.state, b"a+b=");
    for (redirect, path) in [
        ("http://127.0.0.1:45123", "/"),
        ("HTTP%3a%2f%2fLocalHost%3a45123%2fCall%3Fx=1", "/Call"),
    ] {
        let page = page(&format!("state=x&redirect_uri={redirect}#state=y"));
        let expected = Expected::of(&page).unwrap().unwrap();
        assert_eq!(expected.to.path, path, "{redirect}");
    }
}

#[test]
fn a_page_that_sends_the_browser_elsewhere_needs_no_port() {
    for redirect in [
        "https%3A%2F%2Flogin.example.com%2Fcallback",
        "HTTPS://login.example.com:8443/callback?a=b",
    ] {
        let page = page(&format!("redirect_uri={redirect}"));
        assert_eq!(Expected::of(&page), Ok(None), "{redirect}");
    }
    assert_eq!(Expected::of("https://login.example.com/"), Ok(None));
}

#[test]
fn a_page_whose_answer_anybody_could_send_is_refused() {
    let back = "redirect_uri=http://localhost:45123/callback";
    for query in [
        back.to_owned(),
        format!("{back}&state="),
        format!("{back}&state=a&state=b"),
        format!("{back}&state=%zz"),
        format!("{back}&{back}&state=a"),
        "redirect_uri=http://localhost:22/callback&state=a".to_owned(),
        "redirect_uri=http%3A%2F%2Flocalhost.evil.com%3A45123%2F&state=a".to_owned(),
        "redirect_uri=http://localhost/callback&state=a".to_owned(),
        "redirect_uri=https://localhost:45123/callback&state=a".to_owned(),
        "redirect_uri=https://127.0.0.1/callback&state=a".to_owned(),
        "redirect_uri=https://127.1.0x/callback&state=a".to_owned(),
        "redirect_uri=https://localhost.localdomain/callback&state=a".to_owned(),
        "redirect_uri=https://login.example.com:x@localhost/&state=a".to_owned(),
        "redirect_uri=//localhost:45123/callback&state=a".to_owned(),
        "redirect_uri=%20http://login.example.com/&state=a".to_owned(),
        "redirect_uri=h%09ttp://localhost:45123/callback&state=a".to_owned(),
        "redirect_uri=program://callback&state=a".to_owned(),
        "redirect_uri=http://[::1]:45123/callback&state=a".to_owned(),
        "redirect_uri=HTTP://x@localhost:45123/callback&state=a".to_owned(),
        "redirect_uri=http://localhost:99999/callback&state=a".to_owned(),
    ] {
        assert!(Expected::of(&page(&query)).is_err(), "{query}");
    }
}

/// Why: any site open in the browser can send something to the port.
#[test]
fn only_the_state_of_the_page_is_an_answer() {
    let expected = expected();
    for target in [
        "/callback?code=1&state=a%2Bb%3D",
        "/callback?state=%61%2bb=&code=1",
        "/callback?error=access_denied&state=a%2Bb%3D",
    ] {
        assert!(expected.is_answered_by(target), "{target}");
    }
    for target in [
        "/callback",
        "/callback?code=1",
        "/callback?code=1&state=",
        "/callback?code=1&state=other",
        "/callback?code=1&state=a+b=",
        "/callback?state=a%2Bb%3D&state=a%2Bb%3D",
        "/callback?state=a%2Bb%3D&st%61te=other",
        "/callback?state=a%2Bb%3D&%zz=1",
        "/callback?code=1#state=a%2Bb%3D",
    ] {
        assert!(!expected.is_answered_by(target), "{target}");
    }
}

/// Ruvi's side of one port, which sends `targets` and holds it open until the
/// other side goes, or not.
fn port(ruvi: UnixListener, targets: &'static [&str], held: bool) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut lines = Lines::new(ruvi.accept().unwrap().0);
        let asked = lines.next(Wait::Forever).unwrap().unwrap().text;
        let asked = String::from_utf8(asked).unwrap();
        assert!(asked.contains("sign-in/listen"), "{asked}");
        send_line(lines.stream(), &SignInAnswer::Listening {}, &[]).unwrap();
        for target in targets {
            let target = (*target).to_owned();
            send_line(lines.stream(), &SignInAnswer::Answer { target }, &[]).unwrap();
        }
        if held {
            assert!(lines.next(Wait::Forever).unwrap().is_none());
        }
    })
}

#[test]
fn the_program_gets_only_the_answer_to_its_page() {
    let dir = tempfile::tempdir().unwrap();
    let (ruvi, zone) = (dir.path().join("ruvi"), dir.path().join("zone"));
    let targets = &[
        "/callback?code=evil&state=x",
        "/callback?code=1&state=a%2Bb%3D",
    ];
    let served = port(UnixListener::bind(&ruvi).unwrap(), targets, true);
    let program = UnixListener::bind(&zone).unwrap();
    let (said, heard) = mpsc::channel();
    thread::spawn(move || {
        let mut asked = [0; 40];
        let mut daemon = program.accept().unwrap().0;
        daemon.read_exact(&mut asked).unwrap();
        daemon.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
        said.send(asked).unwrap();
    });
    let stop = RunStop::default();
    let answers = expected().wait(&ruvi, zone, stop.clone()).unwrap();
    let asked = heard.recv_timeout(LONGEST).unwrap();
    assert_eq!(asked[..2], 45123_u16.to_be_bytes());
    let line = String::from_utf8_lossy(&asked[2..]);
    assert!(line.starts_with("GET /callback?code=1&state="), "{line}");
    answers.end().unwrap();
    assert!(!stop.is_stopped());
    served.join().unwrap();
}

#[test]
fn a_port_that_closes_ends_the_sign_in_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let ruvi = dir.path().join("ruvi");
    let served = port(UnixListener::bind(&ruvi).unwrap(), &[], false);
    let stop = RunStop::default();
    let answers = expected()
        .wait(&ruvi, dir.path().join("zone"), stop.clone())
        .unwrap();
    let start = Instant::now();
    while !stop.is_stopped() {
        assert!(start.elapsed() < LONGEST);
        thread::sleep(LOOK_EVERY);
    }
    assert!(answers.end().unwrap_err().contains("45123"));
    served.join().unwrap();
}
