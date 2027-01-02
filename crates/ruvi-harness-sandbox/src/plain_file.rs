//! Reading files that an agent or a project may have put there: only plain
//! files, and only up to a size.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read as _};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

#[cfg(unix)]
use rustix::fs::OFlags;
#[cfg(unix)]
use rustix::io::Errno;

/// Whether a link may be the last name of a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastLink {
    /// The file it leads to is read.
    Follow,
    /// It is an error.
    Refuse,
}

fn not_plain() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "not a plain file")
}

fn open_plain_options_with_metadata(
    path: &Path,
    options: &mut OpenOptions,
    last: LastLink,
) -> io::Result<(File, Metadata)> {
    #[cfg(unix)]
    let file = {
        let mut flags = OFlags::NONBLOCK;
        flags.set(OFlags::NOFOLLOW, last == LastLink::Refuse);
        options.custom_flags(flags.bits().cast_signed());
        match options.open(path) {
            Ok(file) => file,
            Err(err)
                if last == LastLink::Refuse && Errno::from_io_error(&err) == Some(Errno::LOOP) =>
            {
                return Err(not_plain());
            }
            Err(err) => return Err(err),
        }
    };
    #[cfg(not(unix))]
    let file = {
        if last == LastLink::Refuse && std::fs::symlink_metadata(path)?.file_type().is_symlink() {
            return Err(not_plain());
        }
        options.open(path)?
    };
    let meta = file.metadata()?;
    if meta.is_file() {
        Ok((file, meta))
    } else {
        Err(not_plain())
    }
}

/// Opens `path` using `options` only when it is a plain file. It never waits
/// on Unix, and it checks what it opened, not what was there before.
///
/// # Errors
/// What the system says, or [`ErrorKind::InvalidInput`] for anything else
/// than a plain file (including a symlink when `last` is [`LastLink::Refuse`]).
pub fn open_plain_with(path: &Path, options: &mut OpenOptions, last: LastLink) -> io::Result<File> {
    open_plain_options_with_metadata(path, options, last).map(|(file, _)| file)
}

/// Opens `path` to read it when it is a plain file, returning the file and the
/// [`Metadata`] from its open-descriptor check. It never waits, and it checks
/// what it opened, not what was there before.
///
/// # Errors
/// What the system says, or [`ErrorKind::InvalidInput`] for anything else
/// than a plain file.
pub fn open_plain_with_metadata(path: &Path, last: LastLink) -> io::Result<(File, Metadata)> {
    open_plain_options_with_metadata(path, OpenOptions::new().read(true), last)
}

/// Opens `path` to read it when it is a plain file. It never waits, and it
/// checks what it opened, not what was there before.
///
/// # Errors
/// What the system says, or [`ErrorKind::InvalidInput`] for anything else
/// than a plain file.
pub fn open_plain(path: &Path, last: LastLink) -> io::Result<File> {
    open_plain_with(path, OpenOptions::new().read(true), last)
}

/// The bytes of the plain file at `path`, following or refusing a final link
/// per `last`, when they are at most `most`.
///
/// # Errors
/// Those of [`open_plain`], or [`ErrorKind::FileTooLarge`].
pub fn read_small_with(path: &Path, last: LastLink, most: usize) -> io::Result<Vec<u8>> {
    let file = open_plain(path, last)?;
    let mut bytes = Vec::new();
    // Not by the size it says: some files of the system say 0 and never end.
    file.take((most as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > most {
        return Err(ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// The bytes of the plain file at `path`, also through a link, when they are
/// at most `most`.
///
/// # Errors
/// Those of [`open_plain`], or [`ErrorKind::FileTooLarge`].
pub fn read_small(path: &Path, most: usize) -> io::Result<Vec<u8>> {
    read_small_with(path, LastLink::Follow, most)
}

/// [`read_small_with`], of a text.
///
/// # Errors
/// Those of [`read_small_with`], or [`ErrorKind::InvalidData`] when it is not
/// UTF-8.
pub fn read_small_text_with(path: &Path, last: LastLink, most: usize) -> io::Result<String> {
    String::from_utf8(read_small_with(path, last, most)?)
        .map_err(|err| io::Error::new(ErrorKind::InvalidData, err.utf8_error()))
}

/// [`read_small`], of a text.
///
/// # Errors
/// Those of [`read_small`], or [`ErrorKind::InvalidData`] when it is not
/// UTF-8.
pub fn read_small_text(path: &Path, most: usize) -> io::Result<String> {
    read_small_text_with(path, LastLink::Follow, most)
}

#[cfg(test)]
mod tests {
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    #[cfg(unix)]
    use std::process::Command;

    use super::*;

    #[test]
    fn a_file_is_read_up_to_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        fs::write(&file, "1234").unwrap();
        assert_eq!(read_small_text(&file, 4).unwrap(), "1234");
        assert_eq!(
            read_small_text_with(&file, LastLink::Refuse, 4).unwrap(),
            "1234"
        );
        let err = read_small(&file, 3).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::FileTooLarge);
        let err = read_small_with(&file, LastLink::Refuse, 3).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::FileTooLarge);
        fs::write(&file, [0xff]).unwrap();
        let err = read_small_text(&file, 4).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        let err = read_small_text_with(&file, LastLink::Refuse, 4).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_followed_only_when_it_may_be() {
        let dir = tempfile::tempdir().unwrap();
        let (file, link, dangling) = (
            dir.path().join("file"),
            dir.path().join("link"),
            dir.path().join("dangling"),
        );
        fs::write(&file, "text").unwrap();
        symlink(&file, &link).unwrap();
        symlink(dir.path().join("missing"), &dangling).unwrap();
        assert_eq!(read_small(&link, 4).unwrap(), b"text");
        for rejected in [&link, &dangling] {
            let err = open_plain(rejected, LastLink::Refuse).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidInput);
            let err = read_small_with(rejected, LastLink::Refuse, 4).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidInput);
            let err = open_plain_with(rejected, OpenOptions::new().write(true), LastLink::Refuse)
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidInput);
        }
        assert!(open_plain(&file, LastLink::Refuse).is_ok());
        assert!(open_plain_with(&file, OpenOptions::new().write(true), LastLink::Refuse).is_ok());
        let (_, meta) = open_plain_with_metadata(&file, LastLink::Refuse).unwrap();
        assert!(meta.is_file());
        assert_eq!(meta.len(), 4);
        let err = open_plain_with_metadata(&link, LastLink::Refuse).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
    }

    /// Each would never end, or wait for a writer.
    #[cfg(unix)]
    #[test]
    fn what_is_no_plain_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (pipe, endless) = (dir.path().join("pipe"), dir.path().join("endless"));
        let made = Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        symlink("/dev/zero", &endless).unwrap();
        for path in [&pipe, &endless, dir.path()] {
            let err = read_small(path, 4).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidInput, "{}", path.display());
        }
    }
}
