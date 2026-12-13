//! Which paths of one checkout git ignores.
//!
//! The file watcher asks this for every event, so the answer comes from the
//! ignore files alone, with no git process and no index: a tracked file that
//! also matches an ignore rule counts as ignored here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::Match;

/// One folder of the checkout, as the ignore rules see it.
enum Folder {
    /// Git does not look inside it, whatever its own `.gitignore` says.
    Ignored,
    /// Git looks inside it. Holds the rules of its own `.gitignore`.
    Open(Gitignore),
}

/// The ignore rules of one checkout: every `.gitignore`, the repo's
/// `info/exclude`, and the user's global excludes file.
///
/// `.gitignore` files are read when a path below them is first asked for,
/// and kept until [`Self::forget`].
pub(super) struct IgnoreRules {
    /// Real path of the checkout.
    root: PathBuf,
    /// Rule files that apply to the whole checkout, strongest first.
    shared_files: Vec<PathBuf>,
    /// Rules of `shared_files`, in the same order.
    shared: Vec<Gitignore>,
    /// Folders looked at so far. Below an ignored folder nothing is kept.
    folders: HashMap<PathBuf, Folder>,
}

impl IgnoreRules {
    /// Rules of the checkout at `root` (its real path). `shared_files` are
    /// the rule files outside the working tree, strongest first; a missing
    /// one has no rules.
    pub(super) fn new(root: PathBuf, shared_files: Vec<PathBuf>) -> Self {
        let mut rules = Self {
            root,
            shared_files,
            shared: Vec::new(),
            folders: HashMap::new(),
        };
        rules.forget();
        rules
    }

    /// Read every ignore file again at its next use.
    pub(super) fn forget(&mut self) {
        self.folders.clear();
        self.shared = self
            .shared_files
            .iter()
            .map(|file| rules_in(&self.root, file))
            .collect();
    }

    /// True when the answer for the folder `path` is kept, so a new folder
    /// at that path makes the rules stale.
    pub(super) fn knows(&self, path: &Path) -> bool {
        self.folders.contains_key(path)
    }

    /// Whether git ignores `path`, which is below the checkout. `is_dir` is
    /// asked only when the answer depends on it.
    pub(super) fn is_ignored(&mut self, path: &Path, is_dir: impl FnOnce() -> bool) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        if !self.is_open(parent) {
            return true;
        }
        let as_file = self.matches(path, false);
        let as_dir = self.matches(path, true);
        if as_file == as_dir {
            as_file
        } else if is_dir() {
            as_dir
        } else {
            as_file
        }
    }

    /// Whether git looks inside the folder `dir`: neither `dir` nor a folder
    /// above it is ignored. Git never takes a path back from an ignored
    /// folder, so the walk goes from the checkout down.
    pub(super) fn is_open(&mut self, dir: &Path) -> bool {
        if let Some(folder) = self.folders.get(dir) {
            return matches!(folder, Folder::Open(_));
        }
        if dir != self.root {
            let Some(parent) = dir.parent() else {
                return true;
            };
            if !self.is_open(parent) {
                return false;
            }
            if self.matches(dir, true) {
                self.folders.insert(dir.to_path_buf(), Folder::Ignored);
                return false;
            }
        }
        let own = rules_in(dir, &dir.join(".gitignore"));
        self.folders.insert(dir.to_path_buf(), Folder::Open(own));
        true
    }

    /// What the rules say about `path` itself. The nearest `.gitignore` that
    /// names it wins, then the shared files. Every folder above `path` is
    /// already in `folders`.
    fn matches(&self, path: &Path, is_dir: bool) -> bool {
        let nested = path
            .ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(&self.root))
            .filter_map(|dir| match self.folders.get(dir) {
                Some(Folder::Open(rules)) => Some(rules),
                _ => None,
            });
        for rules in nested.chain(&self.shared) {
            match rules.matched(path, is_dir) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        false
    }
}

/// The rules of `file`, relative to the folder `dir`. Like git, a missing
/// file or a line that is no valid pattern has no effect.
fn rules_in(dir: &Path, file: &Path) -> Gitignore {
    let mut builder = GitignoreBuilder::new(dir);
    builder.add(file);
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}
