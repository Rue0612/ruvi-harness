//! The text of [`BackendError`] reaches the user through `:Harness`.

use std::io;

use super::BackendError;

/// Harness ADR `0007`: runtime errors call the process an agent, the word the
/// config and `:Harness` use.
#[test]
fn runtime_errors_say_agent() {
    let errors = [
        BackendError::SpawnFailed(io::ErrorKind::NotFound.into()),
        BackendError::TransportClosed,
        BackendError::FrameTooLarge { limit: 1 },
        BackendError::Timeout {
            method: "m".to_owned(),
        },
        BackendError::Protocol("p".to_owned()),
        BackendError::RpcError {
            code: 1,
            message: "m".to_owned(),
        },
    ];
    for error in errors {
        let text = error.to_string();
        assert!(text.contains("agent"), "{text}");
        assert!(!text.contains("backend"), "{text}");
    }
}
