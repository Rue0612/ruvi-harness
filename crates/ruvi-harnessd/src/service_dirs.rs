//! Where a daemon keeps things (decision `0081`).
//!
//! Ruvi starts one service for each project and names its folders in the
//! environment: one of its own, and one that the services of all projects
//! share. A daemon started by hand without them has one folder for both.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::trusted_config::{default_harness_data_dir, default_ruvi_config_path};

/// The folder of the project's own service.
pub const SERVICE_DATA_ENV: &str = "RUVI_SERVICE_DATA";
/// The folder that the services of all projects share.
pub const SERVICE_SHARED_ENV: &str = "RUVI_SERVICE_SHARED";
/// The user's config for this service, as Ruvi wrote it.
pub const SERVICE_CONFIG_ENV: &str = "RUVI_SERVICE_CONFIG";

/// What the command line names. It goes before the environment.
#[derive(Clone, Debug, Default)]
pub struct Named {
    /// `--data-dir`.
    pub data: Option<PathBuf>,
    /// `--shared-dir`.
    pub shared: Option<PathBuf>,
    /// `--config`.
    pub config: Option<PathBuf>,
}

/// The folders and the config of a daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceDirs {
    /// Its own.
    pub data: PathBuf,
    /// Shared with the services of other projects.
    pub shared: PathBuf,
    /// The user's config.
    pub config: PathBuf,
}

impl ServiceDirs {
    /// What `named` and the environment say.
    ///
    /// # Errors
    /// Ruvi's names are not all there, or one is no absolute path. A service
    /// that guessed would count the user's limits alone, or run without them.
    pub fn find(named: Named) -> Result<Self, String> {
        Self::resolve(named, |name| std::env::var_os(name))
    }

    fn resolve(named: Named, env: impl Fn(&str) -> Option<OsString>) -> Result<Self, String> {
        let all = [SERVICE_DATA_ENV, SERVICE_SHARED_ENV, SERVICE_CONFIG_ENV];
        // The command line names a daemon of its own.
        let by_ruvi = named.data.is_none() && all.iter().any(|name| env(name).is_some());
        if !by_ruvi {
            if named.data.is_some() && named.shared.is_none() && env(SERVICE_SHARED_ENV).is_some() {
                return Err(format!(
                    "`{SERVICE_SHARED_ENV}` is set, so `--data-dir` needs `--shared-dir` too"
                ));
            }
            let data = named.data.unwrap_or_else(default_harness_data_dir);
            return Ok(Self {
                shared: named.shared.unwrap_or_else(|| data.clone()),
                config: named.config.unwrap_or_else(default_ruvi_config_path),
                data,
            });
        }
        let path = |name: &str| {
            let path = env(name).map(PathBuf::from).filter(|p| p.is_absolute());
            path.ok_or_else(|| format!("`{name}` must be an absolute path, as Ruvi sets it"))
        };
        Ok(Self {
            data: path(SERVICE_DATA_ENV)?,
            shared: named.shared.map_or_else(|| path(SERVICE_SHARED_ENV), Ok)?,
            config: named.config.map_or_else(|| path(SERVICE_CONFIG_ENV), Ok)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [(&str, &str); 3] = [
        (SERVICE_DATA_ENV, "/d/projects/a"),
        (SERVICE_SHARED_ENV, "/d/shared"),
        (SERVICE_CONFIG_ENV, "/c/a.toml"),
    ];

    fn resolve(named: Named, env: &[(&str, &str)]) -> Result<ServiceDirs, String> {
        ServiceDirs::resolve(named, |name| {
            let found = env.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| value.into())
        })
    }

    #[test]
    fn a_service_of_ruvi_uses_the_folders_ruvi_names() {
        let dirs = resolve(Named::default(), &ALL).unwrap();
        assert_eq!(dirs.data, PathBuf::from("/d/projects/a"));
        assert_eq!(dirs.shared, PathBuf::from("/d/shared"));
        assert_eq!(dirs.config, PathBuf::from("/c/a.toml"));
    }

    #[test]
    fn a_folder_that_is_missing_or_wrong_is_never_guessed() {
        for (at, (name, _)) in ALL.iter().enumerate() {
            for wrong in [None, Some(""), Some("relative")] {
                let mut env = ALL.to_vec();
                match wrong {
                    Some(value) => env[at].1 = value,
                    None => drop(env.remove(at)),
                }
                let why = resolve(Named::default(), &env).unwrap_err();
                assert!(why.contains(name), "{why}");
            }
        }
    }

    #[test]
    fn by_hand_one_folder_is_for_both() {
        let named = Named {
            data: Some("/mine".into()),
            ..Named::default()
        };
        let dirs = resolve(named.clone(), &[]).unwrap();
        assert_eq!(dirs.data, PathBuf::from("/mine"));
        assert_eq!(dirs.shared, dirs.data);
        // Never by accident where Ruvi names a shared one.
        assert!(resolve(named.clone(), &ALL).is_err());
        let shared = Some("/all".into());
        let dirs = resolve(Named { shared, ..named }, &ALL).unwrap();
        assert_eq!(dirs.shared, PathBuf::from("/all"));
        assert_ne!(dirs.config, PathBuf::from("/c/a.toml"));
    }
}
