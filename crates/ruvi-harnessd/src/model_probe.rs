//! The models of an agent that never ran (decision `0042`): its driver starts
//! only to say which it has. That needs no login and no model call, so it gets
//! an empty directory, no network, no tools of the harness and none of the
//! user's files.

use std::path::Path;

use ruvi_harness_sandbox::EgressPolicy;

use crate::agents_launch::LaunchError;
use crate::backend::ModelDescriptor;
use crate::bare_agent::BareAgent;
use crate::bare_zone::BareZone;
use crate::config_backends::BackendConfig;

/// The probe's directory under the data directory, remade each time.
const PROBE_DIR: &str = "model-probe";

/// The models that the driver of `config` says it has.
pub(crate) fn models_of(
    backend_id: &str,
    config: &BackendConfig,
    data_dir: &Path,
    own_program: &Path,
) -> Result<Vec<ModelDescriptor>, LaunchError> {
    let dir = data_dir.join(PROBE_DIR);
    // The sandbox wants a proxy. This one lets nothing through.
    let zone = BareZone::new(&dir, EgressPolicy::new([]))?;
    // Its login stays out.
    let mut agent = BareAgent::start((backend_id, config), (&dir, zone), None, own_program)?;
    Ok(agent.backend.initialize()?.models)
}
