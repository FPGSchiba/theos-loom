//! The capture folder, read as untrusted (spec H3, H5).
//!
//! The capture's sandbox runs git with the worker's configuration, which may run a program of
//! the worker's (`core.fsmonitor`, a filter): so the capture folder may hold anything, links and
//! FIFOs included. On Linux every file is opened relative to the folder with `openat2` and
//! `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS` (`rustix`): no link anywhere on the path is followed,
//! and nothing outside the folder is reached. The walk that sums the folder's size follows no
//! link either. Other systems (the tests on Windows) check each part of the path with
//! `symlink_metadata` before they open it; nothing hostile runs there.

use std::fs::File;
use std::io;
use std::path::Path;

/// An error for something in the folder that is not what it may be.
fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(target_os = "linux")]
pub(super) use linux::Folder;
#[cfg(not(target_os = "linux"))]
pub(super) use portable::Folder;

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::CStr;
    use std::fs::File;
    use std::io;
    use std::os::fd::OwnedFd;
    use std::path::Path;

    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, ResolveFlags, openat2, statat};
    use rustix::io::Errno;

    use super::invalid;

    /// How every path below the folder resolves: inside it, through no link.
    const RESOLVE: ResolveFlags = ResolveFlags::BENEATH.union(ResolveFlags::NO_SYMLINKS);

    /// The capture folder, held open.
    pub(in crate::capture) struct Folder {
        dir: OwnedFd,
    }

    impl Folder {
        /// Opens the folder `dir` (Loom's own path; the folder itself must not be a link).
        pub(in crate::capture) fn open(dir: &Path) -> io::Result<Self> {
            let dir = rustix::fs::open(
                dir,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            Ok(Self { dir })
        }

        /// Opens `rel` below the folder when it is a regular file; `None` when it does not exist.
        /// A link anywhere on the path, or another kind of file, is `InvalidData`.
        pub(in crate::capture) fn open_file(&self, rel: &str) -> io::Result<Option<File>> {
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let fd = match openat2(&self.dir, rel, flags, Mode::empty(), RESOLVE) {
                Ok(fd) => fd,
                Err(Errno::NOENT) => return Ok(None),
                Err(Errno::LOOP | Errno::XDEV) => {
                    return Err(invalid(format!("{rel} goes through a link")));
                }
                // A file where a folder belongs, or a socket or device: shapes the capture made.
                Err(Errno::NOTDIR | Errno::NXIO) => {
                    return Err(invalid(format!("{rel} is not a regular file")));
                }
                Err(errno) => return Err(errno.into()),
            };
            let file = File::from(fd);
            if !file.metadata()?.file_type().is_file() {
                return Err(invalid(format!("{rel} is not a regular file")));
            }
            Ok(Some(file))
        }

        /// The sum of the sizes of everything below the folder, links counted as themselves and
        /// never followed. Stops with `InvalidData` once it passes `cap` bytes or `max_entries`
        /// entries, so a huge folder is refused before it is read.
        pub(in crate::capture) fn total_size(
            &self,
            cap: u64,
            max_entries: usize,
        ) -> io::Result<u64> {
            let mut walk = Walk {
                total: 0,
                entries: 0,
                cap,
                max_entries,
            };
            walk.dir(&self.dir)?;
            Ok(walk.total)
        }
    }

    struct Walk {
        total: u64,
        entries: usize,
        cap: u64,
        max_entries: usize,
    }

    impl Walk {
        fn dir(&mut self, dir: &OwnedFd) -> io::Result<()> {
            for entry in Dir::read_from(dir)? {
                let entry = entry?;
                let name = entry.file_name();
                if name == c"." || name == c".." {
                    continue;
                }
                self.entry(dir, name)?;
            }
            Ok(())
        }

        fn entry(&mut self, dir: &OwnedFd, name: &CStr) -> io::Result<()> {
            self.entries += 1;
            if self.entries > self.max_entries {
                return Err(invalid(format!(
                    "the capture folder holds more than {} entries",
                    self.max_entries
                )));
            }
            let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let size = u64::try_from(stat.st_size).unwrap_or(u64::MAX);
            self.total = self.total.saturating_add(size);
            if self.total > self.cap {
                return Err(invalid(format!(
                    "the capture folder holds more than {} bytes",
                    self.cap
                )));
            }
            if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
                let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
                let sub = openat2(dir, name, flags, Mode::empty(), RESOLVE)?;
                self.dir(&sub)?;
            }
            Ok(())
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod portable {
    use std::fs::{self, File};
    use std::io;
    use std::path::{Path, PathBuf};

    use super::invalid;

    /// The capture folder, by its path.
    pub(in crate::capture) struct Folder {
        dir: PathBuf,
    }

    impl Folder {
        /// The folder `dir`, which must be a folder and not a link.
        pub(in crate::capture) fn open(dir: &Path) -> io::Result<Self> {
            if !fs::symlink_metadata(dir)?.is_dir() {
                return Err(invalid(format!("{} is not a folder", dir.display())));
            }
            Ok(Self {
                dir: dir.to_owned(),
            })
        }

        /// As the Linux version: every part of `rel` is checked not to be a link.
        pub(in crate::capture) fn open_file(&self, rel: &str) -> io::Result<Option<File>> {
            let mut path = self.dir.clone();
            let parts: Vec<&str> = rel.split('/').collect();
            for (i, part) in parts.iter().enumerate() {
                if matches!(*part, "" | "." | "..") {
                    return Err(invalid(format!("{rel} is not a path below the folder")));
                }
                path.push(part);
                let meta = match fs::symlink_metadata(&path) {
                    Ok(meta) => meta,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(e),
                };
                let last = i + 1 == parts.len();
                if meta.file_type().is_symlink() {
                    return Err(invalid(format!("{rel} goes through a link")));
                }
                // A file where a folder belongs, or a folder or odd file at the end.
                if (last && !meta.is_file()) || (!last && !meta.is_dir()) {
                    return Err(invalid(format!("{rel} is not a regular file")));
                }
            }
            File::open(&path).map(Some)
        }

        /// As the Linux version.
        pub(in crate::capture) fn total_size(
            &self,
            cap: u64,
            max_entries: usize,
        ) -> io::Result<u64> {
            let mut total = 0u64;
            let mut entries = 0usize;
            let mut dirs = vec![self.dir.clone()];
            while let Some(dir) = dirs.pop() {
                for entry in fs::read_dir(&dir)? {
                    let entry = entry?;
                    entries += 1;
                    if entries > max_entries {
                        return Err(invalid(format!(
                            "the capture folder holds more than {max_entries} entries"
                        )));
                    }
                    let meta = fs::symlink_metadata(entry.path())?;
                    total = total.saturating_add(meta.len());
                    if total > cap {
                        return Err(invalid(format!(
                            "the capture folder holds more than {cap} bytes"
                        )));
                    }
                    if meta.is_dir() {
                        dirs.push(entry.path());
                    }
                }
            }
            Ok(total)
        }
    }
}

/// Opens the folder `dir` and the file `rel` in it: [`Folder::open`] then [`Folder::open_file`].
pub(super) fn open_in(dir: &Path, rel: &str) -> io::Result<Option<File>> {
    Folder::open(dir)?.open_file(rel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_regular_file_opens_and_a_missing_one_is_none() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(tmp.path().join("logs")).expect("logs");
        std::fs::write(tmp.path().join("logs/a.jsonl"), "1\n").expect("write");
        let folder = Folder::open(tmp.path()).expect("open");
        assert!(folder.open_file("logs/a.jsonl").expect("open").is_some());
        assert!(folder.open_file("logs/b.jsonl").expect("open").is_none());
        assert!(folder.open_file("none/b.jsonl").expect("open").is_none());
        let err = folder.open_file("logs").expect_err("a folder");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{err}");
        let err = folder
            .open_file("logs/a.jsonl/x")
            .expect_err("a file where a folder belongs");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{err}");
    }

    #[test]
    fn the_total_counts_every_file_and_stops_at_its_caps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(tmp.path().join("logs")).expect("logs");
        std::fs::write(tmp.path().join("run.bundle"), vec![0u8; 1000]).expect("write");
        std::fs::write(tmp.path().join("logs/a.jsonl"), vec![b'x'; 100]).expect("write");
        let folder = Folder::open(tmp.path()).expect("open");
        let total = folder.total_size(1_000_000, 10).expect("under the cap");
        assert!(total >= 1100, "{total}");
        let err = folder.total_size(1050, 10).expect_err("over the cap");
        assert!(err.to_string().contains("more than 1050 bytes"), "{err}");
        let err = folder
            .total_size(1_000_000, 2)
            .expect_err("too many entries");
        assert!(err.to_string().contains("more than 2 entries"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn no_link_is_followed_anywhere_on_the_path() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let host = tmp.path().join("host");
        std::fs::create_dir(&host).expect("host");
        std::fs::write(host.join("dispatches.jsonl"), "secret\n").expect("write");
        let capture = tmp.path().join("capture");
        std::fs::create_dir(&capture).expect("capture");
        std::os::unix::fs::symlink(&host, capture.join("logs")).expect("link the folder");
        std::os::unix::fs::symlink(host.join("dispatches.jsonl"), capture.join("capture.json"))
            .expect("link the file");
        let folder = Folder::open(&capture).expect("open");
        for rel in ["logs/dispatches.jsonl", "capture.json"] {
            let err = folder.open_file(rel).expect_err(rel);
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{rel}: {err}");
            assert!(err.to_string().contains("link"), "{rel}: {err}");
        }
        // The walk counts the links, not what they point at.
        let mut big = std::fs::File::create(host.join("big")).expect("big");
        std::io::Write::write_all(&mut big, &vec![0u8; 10_000]).expect("write");
        assert!(folder.total_size(5_000, 10).expect("links are small") < 5_000);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_path_out_of_the_folder_is_refused() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("outside"), "x").expect("write");
        let capture = tmp.path().join("capture");
        std::fs::create_dir(&capture).expect("capture");
        let folder = Folder::open(&capture).expect("open");
        assert!(folder.open_file("../outside").is_err());
        assert!(folder.open_file("/etc/passwd").is_err());
    }
}
