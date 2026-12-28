//! The test in the place of Ruvi for a daemon process: it passes the windows'
//! connections itself, and hands requests for a sandbox to the real service.

use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{self, Sender};
use std::thread;

use ruvi_harness_sandbox::SERVICES_ENV;
use ruvi_plugin_sdk::services::{Line, Lines, ServiceEvent, ServiceRequest, Wait, send_line};
use serde_json::Value;

/// Runs `daemon`. Returns it with the socket for its windows.
pub fn start(folder: &Path, daemon: &mut Command) -> (Child, PathBuf) {
    let socket = folder.join("services.sock");
    let requests = UnixListener::bind(&socket).unwrap();
    let process = daemon.env(SERVICES_ENV, socket).spawn().unwrap();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for asker in requests.incoming() {
            let sender = sender.clone();
            thread::spawn(move || answer(asker.unwrap(), &sender));
        }
    });
    let service = receiver.recv().unwrap();
    let door = folder.join("windows.sock");
    let windows = UnixListener::bind(&door).unwrap();
    thread::spawn(move || {
        for window in windows.incoming() {
            // A daemon that ended takes none: the window sees it close.
            let _ = send_line(
                service.stream(),
                &ServiceEvent::Connection,
                &[window.unwrap().as_fd()],
            );
        }
    });
    (process, door)
}

fn answer(asker: UnixStream, sender: &Sender<Lines>) {
    let to_daemon = asker.try_clone().unwrap();
    let mut requests = Lines::new(asker);
    let Ok(Some(first)) = requests.next(Wait::Forever) else {
        return;
    };
    if let Ok(ServiceRequest::TakeConnections) = serde_json::from_slice(&first.text) {
        sender.send(requests).unwrap();
        return;
    }
    let real = std::env::var_os(SERVICES_ENV).unwrap();
    let real = UnixStream::connect(real).unwrap();
    let answers = Lines::new(real.try_clone().unwrap());
    if pass(first, &real) {
        thread::spawn(move || pass_all(answers, &to_daemon));
        pass_all(requests, &real);
    }
}

fn pass_all(mut from: Lines, to: &UnixStream) {
    while let Ok(Some(line)) = from.next(Wait::Forever) {
        if !pass(line, to) {
            break;
        }
    }
    let _ = to.shutdown(Shutdown::Write);
}

/// Closes what came with `line`: whoever reads from it waits for its end.
fn pass(line: Line, to: &UnixStream) -> bool {
    let Line { text, descriptors } = line;
    let message: Value = serde_json::from_slice(&text).unwrap();
    let files: Vec<_> = descriptors.iter().map(AsFd::as_fd).collect();
    send_line(to, &message, &files).is_ok()
}
