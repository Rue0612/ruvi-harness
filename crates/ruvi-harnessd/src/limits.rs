//! The spending limits the user chose inside the harness (decision `0057`):
//! one for all agents together, and one for each agent that starts.
//!
//! `<data dir>/limits.json` holds them. A figure the user never chose keeps
//! the value of `config.toml`. No sandbox sees the file.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::private_fs::private_options;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use serde::{Deserialize, Serialize};

use crate::quotas::GlobalQuotas;
use crate::spend::SpendCap;

/// The file, under the data directory.
const LIMITS_FILE: &str = "limits.json";
/// A new one, before it takes the place of the old one.
const NEW_LIMITS_FILE: &str = "limits.json.new";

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
    dir: PathBuf,
    saved: Arc<Mutex<Saved>>,
}

impl Limits {
    /// The choices under `data_dir`. A damaged file counts as none, so the
    /// limits of the config hold.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        let saved = read(&data_dir.join(LIMITS_FILE)).unwrap_or_else(|err| {
            eprintln!("ruvi-harnessd: the chosen limits are lost: {err}");
            Saved::default()
        });
        Self {
            dir: data_dir.to_path_buf(),
            saved: Arc::new(Mutex::new(saved)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Saved> {
        // Only whole values are put in it, so a panic leaves it usable.
        self.saved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn saved(&self) -> Saved {
        *self.lock()
    }

    /// Keeps what `change` does to the choices.
    ///
    /// # Errors
    ///
    /// When it can't be written, and then nothing changes.
    pub fn change(&self, change: impl FnOnce(&mut Saved)) -> io::Result<()> {
        let mut saved = self.lock();
        let mut new = *saved;
        change(&mut new);
        if new != *saved {
            write(&self.dir, &new)?;
            *saved = new;
        }
        Ok(())
    }
}

fn read(path: &Path) -> io::Result<Saved> {
    match fs::read(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
        bytes => Ok(serde_json::from_slice(&bytes?)?),
    }
}

/// Writes the file whole or not at all.
fn write(dir: &Path, saved: &Saved) -> io::Result<()> {
    ensure_private_dir(dir)?;
    let new = dir.join(NEW_LIMITS_FILE);
    let mut options = private_options();
    let mut file = options.create(true).write(true).truncate(true).open(&new)?;
    file.write_all(&serde_json::to_vec(saved)?)?;
    file.sync_all()?;
    fs::rename(new, dir.join(LIMITS_FILE))
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
