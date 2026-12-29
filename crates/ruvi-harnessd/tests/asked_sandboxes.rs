//! The harness's side of a sandbox that Ruvi's service makes.
//!
//! Uses `harness = false`: the test binary is also what asks for them.

#[cfg(target_os = "linux")]
#[path = "asked_sandboxes/linux.rs"]
mod linux;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("skipped asked_sandboxes: Ruvi's services need Linux");
}
