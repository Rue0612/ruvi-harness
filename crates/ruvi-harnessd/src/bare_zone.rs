//! An empty Zone A, for a program of an agent that runs without the agent: no
//! project, no tools of the harness and none of the user's files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{
    CanaryRegistry, DEFAULT_PROXY_SOCKET_NAME, EgressPolicy, EgressProxyServer, ZoneGit,
};

use crate::agents_launch::LaunchError;
use crate::worktrees::closed::delete;

/// Its parts, each a private directory.
const WORK_DIR: &str = "work";
const GIT_DIR: &str = "git";
const PROXY_DIR: &str = "proxy";
const TMP_DIR: &str = "tmp";
const HOME_DIR: &str = "home";
/// What the worktree's `.git` names: there is no repository.
const NO_GIT_LINK: &str = "/dev/null";

/// The directories of the zone and its proxy, which runs until this drops.
pub(crate) struct BareZone {
    pub work: PathBuf,
    pub proxy_dir: PathBuf,
    pub tmp: PathBuf,
    pub home: PathBuf,
    git: PathBuf,
    _proxy: EgressProxyServer,
}

impl BareZone {
    /// Remakes the zone in `dir`. It reaches only what `policy` allows.
    pub(crate) fn new(dir: &Path, policy: EgressPolicy) -> Result<Self, LaunchError> {
        Self::watched(dir, policy, Arc::new(CanaryRegistry::new()))
    }

    /// Like [`Self::new`], with a proxy that lets none of `secrets` out.
    pub(crate) fn watched(
        dir: &Path,
        policy: EgressPolicy,
        secrets: Arc<CanaryRegistry>,
    ) -> Result<Self, LaunchError> {
        let _ = delete(dir);
        let [work, git, proxy_dir, tmp] =
            [WORK_DIR, GIT_DIR, PROXY_DIR, TMP_DIR].map(|name| dir.join(name));
        let home = tmp.join(HOME_DIR);
        for path in [dir, &work, &git, &proxy_dir, &tmp, &home] {
            ensure_private_dir(path)?;
        }
        let proxy = EgressProxyServer::start(
            proxy_dir.join(DEFAULT_PROXY_SOCKET_NAME),
            policy,
            secrets,
            None,
        )?;
        Ok(Self {
            work,
            proxy_dir,
            tmp,
            home,
            git,
            _proxy: proxy,
        })
    }

    pub(crate) fn git(&self) -> ZoneGit<'_> {
        ZoneGit {
            dir: &self.git,
            link: Path::new(NO_GIT_LINK),
        }
    }
}
