// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! [`FileStore`]: a [`Store`] on a local directory.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use runi_context::Context;

use crate::error::{Error, ErrorKind, Result, check};
use crate::store::Store;

/// Prefix of the staging files a write goes through. Keys may not use it.
const TMP_PREFIX: &str = ".tmp-";

/// A [`Store`] on a directory of the local filesystem: key `a/b/c` is the
/// file `<root>/a/b/c`.
///
/// Every write is staged in a temporary file in the target directory and
/// fsynced before it becomes visible, so a reader never sees half an object:
/// `put` renames the staged file over the key, and `put_if_absent` hard-links
/// it to the key, which the kernel refuses atomically when the key exists —
/// the atomic create the table rests on, across processes as well as threads.
/// The directory is fsynced after each change so the name survives a crash.
///
/// Files are created `0600` and directories `0700`. The store holds whatever
/// bytes the table gives it, which are sealed; it never sees plaintext.
///
/// Keys are validated, never rewritten: a key with an empty, `.` or `..`
/// segment, a NUL byte, a leading `/`, or a segment starting with `.tmp-` is
/// refused with [`ErrorKind::Invalid`], so no key can address a file outside
/// the root.
#[derive(Debug, Clone)]
pub struct FileStore {
    root: PathBuf,
}

impl FileStore {
    /// A store rooted at `root`, which is created (`0700`) if missing.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .map_err(|e| Error::io(&root.display().to_string(), e))?;
        Ok(FileStore { root })
    }

    /// The directory the store lives in.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, key: &str) -> Result<PathBuf> {
        validate_key(key)?;
        Ok(self.root.join(key))
    }

    /// Writes `data` to a fresh staging file next to `dest` and fsyncs it.
    fn stage(&self, key: &str, dest: &Path, data: &[u8]) -> Result<PathBuf> {
        let dir = dest
            .parent()
            .ok_or_else(|| Error::new(ErrorKind::Invalid, format!("barn: bad key {key:?}")))?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| Error::io(key, e))?;
        let mut rnd = [0u8; 12];
        runi_seal::random(&mut rnd).map_err(|e| Error::with_source(ErrorKind::Seal, e))?;
        let tmp = dir.join(format!("{TMP_PREFIX}{}", hex(&rnd)));
        let res = (|| -> io::Result<()> {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(data)?;
            f.sync_all()
        })();
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(Error::io(key, e));
        }
        Ok(tmp)
    }
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

fn validate_key(key: &str) -> Result<()> {
    let bad = key.is_empty()
        || key.contains('\0')
        || key
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.starts_with(TMP_PREFIX));
    if bad {
        return Err(Error::new(
            ErrorKind::Invalid,
            format!("barn: key {key:?} is not a valid file store key"),
        ));
    }
    Ok(())
}

pub(crate) fn hex(b: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push(DIGITS[(x >> 4) as usize] as char);
        s.push(DIGITS[(x & 15) as usize] as char);
    }
    s
}

impl Store for FileStore {
    fn put(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        check(ctx)?;
        let dest = self.path(key)?;
        let tmp = self.stage(key, &dest, data)?;
        if let Err(e) = fs::rename(&tmp, &dest) {
            let _ = fs::remove_file(&tmp);
            return Err(Error::io(key, e));
        }
        if let Some(dir) = dest.parent() {
            sync_dir(dir).map_err(|e| Error::io(key, e))?;
        }
        Ok(())
    }

    fn put_if_absent(&self, ctx: &Context, key: &str, data: &[u8]) -> Result<()> {
        check(ctx)?;
        let dest = self.path(key)?;
        if dest.exists() {
            return Err(Error::exists(key));
        }
        let tmp = self.stage(key, &dest, data)?;
        let linked = fs::hard_link(&tmp, &dest);
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(Error::exists(key)),
            Err(e) => return Err(Error::io(key, e)),
        }
        if let Some(dir) = dest.parent() {
            sync_dir(dir).map_err(|e| Error::io(key, e))?;
        }
        Ok(())
    }

    fn get(&self, ctx: &Context, key: &str) -> Result<Vec<u8>> {
        check(ctx)?;
        let p = self.path(key)?;
        match fs::read(&p) {
            Ok(b) => Ok(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Error::not_found(key)),
            Err(e) => Err(Error::io(key, e)),
        }
    }

    fn list(&self, ctx: &Context, prefix: &str) -> Result<Vec<String>> {
        check(ctx)?;
        // Walk only the deepest directory the prefix names in full.
        let dir_part = match prefix.rfind('/') {
            Some(i) => &prefix[..=i],
            None => "",
        };
        let mut out = Vec::new();
        let start = self.root.join(dir_part);
        let mut stack = vec![(start, dir_part.to_owned())];
        while let Some((dir, rel)) = stack.pop() {
            check(ctx)?;
            let rd = match fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) if e.kind() == io::ErrorKind::NotADirectory => continue,
                Err(e) => return Err(Error::io(prefix, e)),
            };
            for ent in rd {
                let ent = ent.map_err(|e| Error::io(prefix, e))?;
                let Ok(name) = ent.file_name().into_string() else {
                    continue; // not UTF-8: no key names it
                };
                if name.starts_with(TMP_PREFIX) {
                    continue;
                }
                let key = format!("{rel}{name}");
                let ft = ent.file_type().map_err(|e| Error::io(&key, e))?;
                if ft.is_dir() {
                    let sub = format!("{key}/");
                    // Descend only where a key under it could match.
                    if sub.starts_with(prefix) || prefix.starts_with(&sub) {
                        stack.push((ent.path(), sub));
                    }
                } else if ft.is_file() && key.starts_with(prefix) {
                    out.push(key);
                }
            }
        }
        out.sort_unstable();
        Ok(out)
    }

    fn delete(&self, ctx: &Context, key: &str) -> Result<()> {
        check(ctx)?;
        let p = self.path(key)?;
        match fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::io(key, e)),
        }
    }
}
