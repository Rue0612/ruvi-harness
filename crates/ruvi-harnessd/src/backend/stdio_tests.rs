//! Tests for how long a turn may take.

use std::process::Command;

use super::*;

const TURN_LIMIT: Duration = Duration::from_millis(300);
/// It answers the first call well after [`TURN_LIMIT`].
const SLOW_AGENT: &str = r#"read line; sleep 1; echo '{"jsonrpc":"2.0","id":1,"result":true}'"#;

fn turn_of_slow_agent(waits: &TurnWaits) -> Result<Value, BackendError> {
    let mut agent = Command::new("sh");
    agent.args(["-c", SLOW_AGENT]);
    let mut rpc = StdioJsonRpc::spawn(&mut agent, TURN_LIMIT, Output::Discard).unwrap();
    rpc.call_turn("prompt", &Value::Null, (TURN_LIMIT, waits), |_, _| Ok(()))
}

/// The time that a command of the agent waits for its turn is not the agent's.
#[test]
fn a_turn_does_not_count_the_time_in_the_line() {
    let waits = TurnWaits::default();
    let err = turn_of_slow_agent(&waits).unwrap_err();
    assert!(matches!(err, BackendError::Timeout { .. }), "{err}");

    let _waits_all_the_time = waits.enter("cargo test");
    assert_eq!(turn_of_slow_agent(&waits).unwrap(), true);
}
