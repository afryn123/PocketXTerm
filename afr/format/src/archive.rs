//! Reading package archives (`.tar.zst`). The phone (installing) and the
//! publisher (checking before signing) walk archives through this one
//! function, so both apply exactly the same rules.

use std::collections::BTreeSet;
use std::io::Read;

use crate::{archive_entry_path, check_symlink, Error};

/// More entries than any real package needs; bounds memory and time.
pub const MAX_ENTRIES: usize = 100_000;

/// One checked archive entry. Paths are relative to the install prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    /// `mode` is already limited to `0o755` (no setuid, no group/other write).
    File {
        mode: u32,
        size: u64,
    },
    /// `target` stays inside the prefix ([`check_symlink`]).
    Symlink {
        target: String,
    },
    /// `target` is a regular file that appeared earlier in the archive.
    HardLink {
        target: String,
    },
}

fn damaged(why: impl Into<String>) -> Error {
    Error::Archive(why.into())
}

/// Walks a `.tar.zst` archive, checks every entry and calls `visit` with its
/// path, kind and (for files) contents. Rejected, before `visit` sees them:
/// paths outside the prefix, links that leave it, devices and other special
/// entries, a path that appears twice, a path below a symlink of the same
/// archive, hard links to anything but an earlier regular file, and more
/// than [`MAX_ENTRIES`] entries.
pub fn read_archive<R, E>(
    archive: R,
    mut visit: impl FnMut(&str, EntryKind, &mut dyn Read) -> Result<(), E>,
) -> Result<(), E>
where
    R: Read,
    E: From<Error>,
{
    let decoder = zstd::stream::read::Decoder::new(archive)
        .map_err(|e| damaged(format!("not a zstd stream: {e}")))?;
    let mut tar = tar::Archive::new(decoder);
    let entries = tar
        .entries()
        .map_err(|e| damaged(format!("not a tar archive: {e}")))?;
    let mut seen = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut symlinks = BTreeSet::new();
    for entry in entries {
        if seen.len() >= MAX_ENTRIES {
            return Err(damaged(format!("more than {MAX_ENTRIES} entries")).into());
        }
        let mut entry = entry.map_err(|e| damaged(format!("corrupt entry: {e}")))?;
        let raw = std::str::from_utf8(&entry.path_bytes())
            .map_err(|_| damaged("non-UTF-8 path"))?
            .to_owned();
        let path = archive_entry_path(&raw)?;
        if !seen.insert(path.clone()) {
            return Err(damaged(format!("{path} appears twice")).into());
        }
        // Writing below a symlink would follow it; never allow it.
        let mut parent = path.as_str();
        while let Some((up, _)) = parent.rsplit_once('/') {
            if symlinks.contains(up) {
                return Err(Error::UnsafePath(format!("{path} is below symlink {up}")).into());
            }
            parent = up;
        }
        let link_target = || -> Result<String, Error> {
            let bytes = entry
                .link_name_bytes()
                .ok_or_else(|| damaged(format!("{path}: link without target")))?;
            std::str::from_utf8(&bytes)
                .map(str::to_owned)
                .map_err(|_| damaged(format!("{path}: non-UTF-8 link")))
        };
        use tar::EntryType::*;
        let kind = match entry.header().entry_type() {
            Directory => EntryKind::Directory,
            Regular | Continuous => {
                let mode = entry
                    .header()
                    .mode()
                    .map_err(|e| damaged(format!("{path}: {e}")))?
                    & 0o755;
                files.insert(path.clone());
                EntryKind::File {
                    mode,
                    size: entry.size(),
                }
            }
            Symlink => {
                let target = link_target()?;
                check_symlink(&path, &target)?;
                symlinks.insert(path.clone());
                EntryKind::Symlink { target }
            }
            Link => {
                let target = archive_entry_path(&link_target()?)?;
                if !files.contains(&target) {
                    return Err(damaged(format!(
                        "{path}: hard link to {target}, which is not an earlier file"
                    ))
                    .into());
                }
                EntryKind::HardLink { target }
            }
            other => {
                return Err(damaged(format!(
                    "{path}: unsupported entry type {other:?} (devices, fifos, ...)"
                ))
                .into())
            }
        };
        visit(&path, kind, &mut entry)?;
    }
    Ok(())
}
