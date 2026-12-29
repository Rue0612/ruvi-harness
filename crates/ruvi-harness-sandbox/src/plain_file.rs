//! Reading files that an agent or a project may have put there: only plain
//! files, and only up to a size.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use rustix::fs::OFlags;

/// Whether a link may be the last name of a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastLink {
    /// The file it leads to is read.
    Follow,
    /// It is an error.
    Refuse,
}

/// Opens `path` to read it when it is a plain file. It never waits, and it
/// checks what it opened, not what was there before.
///
/// # Errors
/// What the system says, or [`ErrorKind::InvalidInput`] for anything else
/// than a plain file.
pub fn open_plain(path: &Path, last: LastLink) -> io::Result<File> {
    let mut flags = OFlags::NONBLOCK;
    flags.set(OFlags::NOFOLLOW, last == LastLink::Refuse);
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(flags.bits().cast_signed());
    let file = options.open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::Error::new(ErrorKind::InvalidInput, "not a plain file"))
    }
}

/// The bytes of the plain file at `path`, also through a link, when they are
/// at most `most`.
///
/// # Errors
/// Those of [`open_plain`], or [`ErrorKind::FileTooLarge`].
pub fn read_small(path: &Path, most: usize) -> io::Result<Vec<u8>> {
    let file = open_plain(path, LastLink::Follow)?;
    let mut bytes = Vec::new();
    // Not by the size it says: some files of the system say 0 and never end.
    file.take((most as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > most {
        return Err(ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// [`read_small`], of a text.
///
/// # Errors
/// Those of [`read_small`], or [`ErrorKind::InvalidData`] when it is not
/// UTF-8.
pub fn read_small_text(path: &Path, most: usize) -> io::Result<String> {
    String::from_utf8(read_small(path, most)?)
        .map_err(|err| io::Error::new(ErrorKind::InvalidData, err.utf8_error()))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    use super::*;

    #[test]
    fn a_file_is_read_up_to_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        fs::write(&file, "1234").unwrap();
        assert_eq!(read_small_text(&file, 4).unwrap(), "1234");
        let err = read_small(&file, 3).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::FileTooLarge);
        fs::write(&file, [0xff]).unwrap();
        let err = read_small_text(&file, 4).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn a_link_is_followed_only_when_it_may_be() {
        let dir = tempfile::tempdir().unwrap();
        let (file, link) = (dir.path().join("file"), dir.path().join("link"));
        fs::write(&file, "text").unwrap();
        symlink(&file, &link).unwrap();
        assert_eq!(read_small(&link, 4).unwrap(), b"text");
        assert!(open_plain(&link, LastLink::Refuse).is_err());
        assert!(open_plain(&file, LastLink::Refuse).is_ok());
    }

    /// Each would never end, or wait for a writer.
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
