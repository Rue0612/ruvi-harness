//! A [`SandboxRequest`] in the words of Ruvi's service, which makes the
//! sandbox.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

use ruvi_plugin_sdk::services;

use crate::policy::ResourceLimits;
use crate::request::{Mount, Network, SandboxRequest};
use crate::{CALLBACK_SOCKET_FLAG, PROGRAM_SEPARATOR, PROXY_SOCKET_FLAG, ZONE_RELAY_ARG};

/// What to ask for so that `request` runs. `own_program` is the harness's
/// program: with the proxy as its network, the program starts through it.
///
/// # Errors
/// A text that isn't UTF-8, which can't be asked for as it is.
pub(crate) fn wire(
    own_program: &Path,
    request: &SandboxRequest,
) -> io::Result<services::SandboxRequest> {
    let mut args: Vec<OsString> = Vec::new();
    let mut program = request.program.as_os_str();
    let mut execute = request.execute.clone();
    let mut read = request.read.clone();
    let mut sockets = Vec::new();
    if let Network::Proxy { socket, callback } = &request.network {
        program = own_program.as_os_str();
        for list in [&mut execute, &mut read] {
            if !list.iter().any(|path| path == own_program) {
                list.push(own_program.to_path_buf());
            }
        }
        args.extend([ZONE_RELAY_ARG, PROXY_SOCKET_FLAG].map(OsString::from));
        args.push(socket.into());
        if let Some(callback) = callback {
            args.extend([CALLBACK_SOCKET_FLAG.into(), callback.into()]);
            // The relay makes it, and lets nothing after it make another.
            // No right to write there: the program could put another file in
            // its place, and the daemon connects to it.
            sockets.push(callback.parent().unwrap_or(callback).to_path_buf());
        }
        args.extend([PROGRAM_SEPARATOR.into(), request.program.clone()]);
    }
    if let Network::Own { sockets: dir } = &request.network {
        sockets.push(dir.clone());
    }
    args.extend(request.args.iter().cloned());
    let env = request.env.iter();
    Ok(services::SandboxRequest {
        program: text(program)?,
        args: args.iter().map(|arg| text(arg)).collect::<Result<_, _>>()?,
        env: env
            .map(|(name, value)| Ok((text(name)?, text(value)?)))
            .collect::<io::Result<_>>()?,
        working_dir: request.working_dir.clone(),
        read,
        write: request.write.clone(),
        execute,
        sockets,
        mounts: request.mounts.iter().map(mount).collect(),
        loopback: request.network != Network::None,
        terminals: request.terminals,
        limits: limits(request.limits),
        ..services::SandboxRequest::default()
    })
}

fn mount((dest, mount): (&PathBuf, &Mount)) -> services::Mount {
    services::Mount {
        source: mount.source.clone(),
        dest: dest.clone(),
        write: mount.writable,
    }
}

const fn limits(limits: ResourceLimits) -> services::Limits {
    services::Limits {
        cpu_seconds: limits.cpu_secs,
        file_bytes: limits.fsize_bytes,
        open_files: limits.nofile,
        address_space_bytes: limits.address_space_bytes,
        nice: limits.nice,
    }
}

fn text(text: &OsStr) -> io::Result<String> {
    text.to_str().map(ToOwned::to_owned).ok_or_else(|| {
        let why = format!("not UTF-8: {}", text.to_string_lossy());
        io::Error::new(io::ErrorKind::InvalidInput, why)
    })
}
