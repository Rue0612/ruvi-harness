//! The sandbox where a tool draws a picture (decision `0120`): with the look
//! of the user's terminal, and without the agent's project or anything it
//! built.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::place::Sandboxes;
use crate::policy::ResourceLimits;
use crate::request::{Mount, Network, SandboxRequest};
use crate::run_capped::wait_with_timeout;
use crate::run_stop::RunStop;
use crate::specs::COMMAND_TMP;
use crate::zone_specs::{RunOutcome, SandboxError};
use crate::{
    DEVICE_READ_PATHS, DEVICE_WRITE_PATHS, LOADER_DIRS, PROC_SELF, SYSTEM_EXEC_DIRS,
    SYSTEM_READ_DIRS,
};

/// What a tool's program is started with to draw a picture.
pub const PICTURE_FLAG: &str = "--picture";
/// The programs of the system, and none of the user's own.
const PICTURE_PATH: &str = "/usr/local/bin:/usr/bin:/bin";
/// Where it starts. It has no project.
const PICTURE_DIR: &str = "/";
/// Under `$HOME`, what gives the user's terminal its look. The same list as
/// Ruvi's `terminal-look`, which the daemon needs to pass these on.
const HOME_LOOK_DIRS: &[&str] = &[
    ".config/alacritty",
    ".config/fontconfig",
    ".local/share/fonts",
    ".fonts",
];

/// One picture to draw.
#[derive(Clone, Copy, Debug)]
pub struct PictureSpec<'a> {
    /// The tool's program.
    pub program: &'a Path,
    /// A private directory for this picture alone. The program sees it at
    /// [`COMMAND_TMP`].
    pub tmp_dir: &'a Path,
    /// The user's home, of which it reads [`look_dirs`].
    pub home: Option<&'a Path>,
    /// Hard wall-clock timeout.
    pub timeout: Duration,
}

/// Those of the folders with the look of the user's terminal that the daemon
/// sees. There are none without `terminal-look`.
#[must_use]
pub fn look_dirs(home: &Path) -> Vec<PathBuf> {
    let dirs = HOME_LOOK_DIRS.iter().map(|dir| home.join(dir));
    dirs.filter(|dir| dir.is_dir()).collect()
}

impl Sandboxes {
    /// Runs the program of `spec` with [`PICTURE_FLAG`] and `input` as its
    /// standard input.
    ///
    /// # Errors
    /// The sandbox can't be made or started.
    pub fn draw(
        &self,
        spec: &PictureSpec<'_>,
        input: &str,
        stop: &RunStop,
    ) -> Result<RunOutcome, SandboxError> {
        self.check()?;
        let mut sandbox = self.sandbox(picture_request(spec));
        let input = Some(input.as_bytes().to_vec());
        Ok(wait_with_timeout(&mut sandbox, spec.timeout, input, stop)?)
    }
}

fn picture_request(spec: &PictureSpec<'_>) -> SandboxRequest {
    let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
    let tmp = PathBuf::from(COMMAND_TMP);
    let mut read = paths(SYSTEM_READ_DIRS);
    read.extend(paths(DEVICE_READ_PATHS));
    read.push(PathBuf::from(PROC_SELF));
    read.extend(spec.home.map(look_dirs).unwrap_or_default());
    read.push(spec.program.to_path_buf());
    let mut write = paths(DEVICE_WRITE_PATHS);
    write.push(tmp.clone());
    let mut execute = paths(LOADER_DIRS);
    execute.extend(paths(SYSTEM_EXEC_DIRS));
    execute.push(spec.program.to_path_buf());
    let mut env: Vec<(OsString, OsString)> = vec![
        ("PATH".into(), PICTURE_PATH.into()),
        ("TMPDIR".into(), COMMAND_TMP.into()),
    ];
    env.extend(spec.home.map(|home| ("HOME".into(), home.into())));
    SandboxRequest {
        program: spec.program.into(),
        args: vec![PICTURE_FLAG.into()],
        env,
        working_dir: PathBuf::from(PICTURE_DIR),
        read,
        write,
        execute,
        mounts: BTreeMap::from([
            (tmp.clone(), Mount::writable(spec.tmp_dir)),
            // Mounted too, in case the one above covers the place it is in.
            (spec.program.to_path_buf(), Mount::read_only(spec.program)),
        ]),
        // The display and the terminal speak through a socket.
        network: Network::Own { sockets: tmp },
        terminals: true,
        limits: ResourceLimits::console_defaults(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_the_look_that_is_there_and_nothing_else_of_the_home() {
        let home = tempfile::tempdir().unwrap();
        for dir in [".config/alacritty", ".fonts", ".ssh"] {
            std::fs::create_dir_all(home.path().join(dir)).unwrap();
        }
        let spec = PictureSpec {
            program: Path::new("/tool/program"),
            tmp_dir: Path::new("/data/cmd-0"),
            home: Some(home.path()),
            timeout: Duration::from_secs(1),
        };
        let request = picture_request(&spec);
        let of_home = |paths: &[PathBuf]| -> Vec<PathBuf> {
            let inside = paths.iter().filter_map(|p| p.strip_prefix(&home).ok());
            inside.map(Path::to_path_buf).collect()
        };
        let look = [".config/alacritty", ".fonts"].map(PathBuf::from);
        assert_eq!(of_home(&request.read), look);
        assert_eq!(of_home(&request.write), Vec::<PathBuf>::new());
        assert_eq!(of_home(&request.execute), Vec::<PathBuf>::new());
    }
}
