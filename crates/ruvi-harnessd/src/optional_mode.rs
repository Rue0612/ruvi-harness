//! Reads the optional `mode` of a prompt.

use ruvi_harness_sandbox::ExecutionMode;
use serde::{Deserialize, Deserializer};

pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<ExecutionMode>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    struct Wrapped(#[serde(with = "crate::backend::execution_mode_serde")] ExecutionMode);
    Ok(Option::<Wrapped>::deserialize(deserializer)?.map(|Wrapped(mode)| mode))
}
