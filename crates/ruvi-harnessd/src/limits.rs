//! The spending limits the user chose inside the harness (decision `0057`):
//! one for all agents together, and one for each agent that starts.
//!
//! `<data dir>/limits.json` holds them. A figure the user never chose keeps
//! the value of `config.toml`. No sandbox sees the file.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::private_store::JsonStore;
use crate::quotas::GlobalQuotas;
use crate::spend::SpendCap;

/// The file, under the data directory.
const LIMITS_FILE: &str = "limits.json";

/// What is limited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Figure {
    Cost,
    Tokens,
}

/// A choice for each new agent. A `cap` of `None` is no limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chosen {
    pub cap: Option<u64>,
}

/// The limits of all agents together that the user chose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct All {
    pub cost: Option<u64>,
    pub tokens: Option<u64>,
}

/// The limits of each new agent that the user chose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Each {
    pub cost: Option<Chosen>,
    pub tokens: Option<Chosen>,
}

/// What the file holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub all: All,
    pub each: Each,
}

impl Saved {
    /// `quotas` with what the user chose in the place of the config's.
    #[must_use]
    pub fn over(&self, mut quotas: GlobalQuotas) -> GlobalQuotas {
        if let Some(cost) = self.all.cost {
            quotas.max_session_cost_micros = cost;
        }
        if let Some(tokens) = self.all.tokens {
            quotas.max_session_tokens = tokens;
        }
        quotas
    }

    /// The cap a new agent starts with; `config` is that of its table.
    #[must_use]
    pub fn cap(&self, config: SpendCap) -> SpendCap {
        SpendCap {
            tokens: self.each.tokens.map_or(config.tokens, |chosen| chosen.cap),
            cost_micros: self
                .each
                .cost
                .map_or(config.cost_micros, |chosen| chosen.cap),
        }
    }
}

/// The choices, kept on disk.
#[derive(Clone, Debug)]
pub struct Limits {
    store: JsonStore<Saved>,
}

impl Limits {
    /// The choices under `data_dir`. A damaged file counts as none, so the
    /// limits of the config hold.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        let store = JsonStore::new(data_dir, LIMITS_FILE, |err| {
            eprintln!("ruvi-harnessd: the chosen limits are lost: {err}");
        });
        Self { store }
    }

    #[must_use]
    pub fn saved(&self) -> Saved {
        *self.store.lock()
    }

    /// Keeps what `change` does to the choices.
    ///
    /// # Errors
    ///
    /// When it can't be written, and then nothing changes.
    pub fn change(&self, change: impl FnOnce(&mut Saved)) -> io::Result<()> {
        self.store.change(change)
    }
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
