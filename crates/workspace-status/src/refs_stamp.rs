//! Fingerprint of the git data behind a checkout's ref-derived snapshot
//! fields (default branch, merge state, `HEAD` sha, local branches, upstream
//! rewrite).
//!
//! It is file stats only, with no git process, so a live check can tell
//! "nothing but the working tree can have changed" before it starts one.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What one file or directory looked like. Git replaces a ref file by a
/// rename, so on Unix the inode changes even when size and time do not.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    inode: u64,
}

impl FileStamp {
    fn of(meta: &fs::Metadata) -> io::Result<Self> {
        Ok(Self {
            len: meta.len(),
            modified: meta.modified()?,
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(meta),
        })
    }
}

/// Stats of every file the ref-derived fields of one checkout depend on.
///
/// Two equal stamps mean that git reads the same refs. Take the stamp before
/// the git commands whose answers it stands for: a ref that moves while they
/// run then makes the next stamp differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RefsStamp(BTreeMap<PathBuf, Option<FileStamp>>);

impl RefsStamp {
    /// Stamp the checkout at `dir` (main checkout, linked worktree, or
    /// submodule). `None` when any part cannot be read; a file that does not
    /// exist is part of the stamp.
    pub(crate) fn read(dir: &Path) -> Option<Self> {
        Self::try_read(dir).ok()
    }

    fn try_read(dir: &Path) -> io::Result<Self> {
        let git_dir = git_dir(dir)?;
        let common_dir = common_dir(&git_dir)?;
        let mut stamp = Self(BTreeMap::new());
        // A linked worktree keeps its own `HEAD` here, also with reftable.
        for name in ["HEAD", "config.worktree", "reftable"] {
            stamp.add(git_dir.join(name))?;
        }
        for name in [
            "packed-refs",
            "config",
            "refs/heads",
            "refs/remotes",
            // A tag with a branch's name changes what git prints and
            // resolves for that name.
            "refs/tags",
            "reftable",
            // Deepening a shallow clone changes ancestry and moves no ref.
            "shallow",
            // The upstream rewrite check reads the upstream's reflog, which
            // `git gc` expires without a ref change.
            "logs/refs/remotes",
        ] {
            stamp.add(common_dir.join(name))?;
        }
        Ok(stamp)
    }

    /// Add `path`, and everything below it when it is a directory.
    fn add(&mut self, path: PathBuf) -> io::Result<()> {
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.0.insert(path, None);
                return Ok(());
            }
            Err(err) => return Err(err),
        };
        if meta.is_dir() {
            for entry in fs::read_dir(&path)? {
                self.add(entry?.path())?;
            }
        }
        self.0.insert(path, Some(FileStamp::of(&meta)?));
        Ok(())
    }
}

/// The git dir of the checkout at `dir`: `.git`, or the directory a `.git`
/// file (linked worktree, submodule) names.
pub(crate) fn git_dir(dir: &Path) -> io::Result<PathBuf> {
    let dot_git = dir.join(".git");
    if fs::metadata(&dot_git)?.is_dir() {
        return Ok(dot_git);
    }
    let text = fs::read_to_string(&dot_git)?;
    let target = text
        .strip_prefix("gitdir: ")
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(dir.join(target.trim_end_matches(['\r', '\n'])))
}

/// The git dir that holds the shared refs: the one a linked worktree's
/// `commondir` file names, else `git_dir` itself.
pub(crate) fn common_dir(git_dir: &Path) -> io::Result<PathBuf> {
    match fs::read_to_string(git_dir.join("commondir")) {
        Ok(target) => Ok(git_dir.join(target.trim_end_matches(['\r', '\n']))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(git_dir.to_path_buf()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{git, init_repo, unique_dir};

    #[test]
    fn a_git_dir_that_cannot_be_read_gives_no_stamp() {
        let root = unique_dir("ws-refs-stamp-none");
        fs::create_dir_all(&root).unwrap();
        assert_eq!(RefsStamp::read(&root), None, "no .git");
        fs::write(root.join(".git"), "not a gitfile\n").unwrap();
        assert_eq!(RefsStamp::read(&root), None, "broken gitfile");
        let _ = fs::remove_dir_all(root);
    }

    /// Reftable repos move refs only inside `reftable/`, and a linked
    /// worktree has its own one for its `HEAD`. The files are written by
    /// hand because older git cannot create such a repo.
    #[test]
    fn a_reftable_write_changes_the_stamp_of_the_checkouts_that_read_it() {
        let root = unique_dir("ws-refs-stamp-reftable");
        let main = root.join("main");
        let linked = root.join("linked");
        init_repo(&main);
        git(&main, &["worktree", "add", "-q", "../linked"]);
        let stamps = || (RefsStamp::read(&main), RefsStamp::read(&linked));
        let write_table = |git_dir: &str| {
            let dir = main.join(git_dir).join("reftable");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("tables.list"), "0x01.ref\n").unwrap();
        };

        let before = stamps();
        assert!(before.0.is_some() && before.1.is_some());
        write_table(".git/worktrees/linked");
        let own = stamps();
        assert_eq!(own.0, before.0, "the main checkout does not read it");
        assert_ne!(own.1, before.1);
        write_table(".git");
        let shared = stamps();
        assert_ne!(shared.0, own.0);
        assert_ne!(shared.1, own.1);
        let _ = fs::remove_dir_all(root);
    }
}
