//! From a changed path to the checkouts it touches.
//!
//! Every path here is a real path (symlinks resolved), the form in which the
//! system reports a change. The only file reads are the ignore files.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use super::ignored::IgnoreRules;

/// One checkout with its real paths.
pub(super) struct Checkout {
    /// Path relative to the workspace root, as the caller names it.
    pub(super) name: String,
    /// The working tree.
    pub(super) dir: PathBuf,
    /// Git data of this checkout only (`HEAD`, `index`).
    pub(super) git_dir: PathBuf,
    /// Git data shared with its linked worktrees (`refs`, `config`). The
    /// same as `git_dir` for a main checkout.
    pub(super) common_dir: PathBuf,
}

/// What happened to a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Created,
    Removed,
    /// Moved to or from this path; the systems do not all say which.
    Renamed,
    Modified,
}

/// What a batch of changed paths adds up to.
#[derive(Debug, Default)]
pub(super) struct Found {
    /// Checkouts whose files or git data changed, as indexes into the list
    /// the [`CheckoutMap`] was built from.
    pub(super) changed: BTreeSet<usize>,
    /// A repo or a linked worktree may have appeared or gone.
    pub(super) layout: bool,
    /// An ignore file changed, so other folders may be ignored now.
    pub(super) rules_changed: bool,
    /// New paths that are not ignored. A folder among them can hold a repo,
    /// and needs its own watch where a watch covers one folder only.
    pub(super) appeared: Vec<PathBuf>,
}

/// One working tree. More than one checkout uses it when the workspace
/// reaches it under two names (a symlink).
struct Tree {
    users: Vec<usize>,
    rules: IgnoreRules,
}

/// Who reads a git dir.
#[derive(Default)]
struct GitDir {
    /// Checkouts whose own `HEAD` and `index` are here.
    own: Vec<usize>,
    /// Checkouts whose refs and config are here. Empty for the git dir of a
    /// linked worktree.
    shared: Vec<usize>,
}

/// The deepest known folder that holds a path. The paths are parts of the
/// path that was looked up.
enum Place<'a> {
    /// In this git dir, at this path below it.
    GitDir(&'a Path, &'a Path),
    /// In the working tree at this path.
    Tree(&'a Path),
    /// In no checkout.
    Outside,
}

/// Maps changed paths to checkouts of one workspace.
pub(super) struct CheckoutMap {
    root: PathBuf,
    /// How many folders below `root` discovery looks for a repo.
    max_depth: usize,
    trees: HashMap<PathBuf, Tree>,
    git_dirs: HashMap<PathBuf, GitDir>,
    /// Every checkout, and every folder between it and the root: when one
    /// of them goes, a checkout goes.
    above: HashSet<PathBuf>,
    /// Path that counts even when git ignores it.
    always: Option<PathBuf>,
}

impl CheckoutMap {
    /// Map of `checkouts` in the workspace at `root`. `global_excludes` is
    /// the user's global ignore file.
    pub(super) fn new(
        root: PathBuf,
        max_depth: u32,
        checkouts: &[Checkout],
        global_excludes: Option<&Path>,
    ) -> Self {
        let mut map = Self {
            max_depth: max_depth as usize,
            trees: HashMap::new(),
            git_dirs: HashMap::new(),
            above: HashSet::new(),
            always: None,
            root,
        };
        for (index, checkout) in checkouts.iter().enumerate() {
            map.trees
                .entry(checkout.dir.clone())
                .or_insert_with(|| {
                    let files = std::iter::once(checkout.common_dir.join("info").join("exclude"))
                        .chain(global_excludes.map(Path::to_path_buf));
                    Tree {
                        users: Vec::new(),
                        rules: IgnoreRules::new(checkout.dir.clone(), files.collect()),
                    }
                })
                .users
                .push(index);
            let own = map.git_dirs.entry(checkout.git_dir.clone()).or_default();
            own.own.push(index);
            let common = map.git_dirs.entry(checkout.common_dir.clone()).or_default();
            common.shared.push(index);

            map.above.insert(checkout.dir.clone());
            let named = map.root.join(&checkout.name);
            let between = named.ancestors().take_while(|dir| *dir != map.root);
            map.above.extend(between.map(Path::to_path_buf));
        }
        map
    }

    /// Count `path` even when git ignores it, in place of an earlier one.
    pub(super) fn set_always(&mut self, path: Option<PathBuf>) {
        self.always = path;
    }

    /// Read every ignore file again at its next use.
    pub(super) fn forget_rules(&mut self) {
        for tree in self.trees.values_mut() {
            tree.rules.forget();
        }
    }

    /// The folders that hold everything to watch: the root, then each
    /// working tree and git dir. They can be inside each other.
    pub(super) fn starts(&self) -> Vec<PathBuf> {
        std::iter::once(&self.root)
            .chain(self.trees.keys())
            .chain(self.git_dirs.keys())
            .cloned()
            .collect()
    }

    /// Whether `path` is in a working tree.
    pub(super) fn in_tree(&self, path: &Path) -> bool {
        matches!(self.locate(path), Place::Tree(_))
    }

    /// Whether `dir` is the working tree of a known checkout.
    pub(super) fn is_checkout(&self, dir: &Path) -> bool {
        self.trees.contains_key(dir)
    }

    /// Whether discovery looks for a repo at `dir`: at most `max_depth`
    /// folders below the root, with no hidden folder on the way.
    pub(super) fn is_reachable(&self, dir: &Path) -> bool {
        let Ok(rel) = dir.strip_prefix(&self.root) else {
            return false;
        };
        let depth = rel.components().count();
        (1..=self.max_depth).contains(&depth)
            && !rel
                .components()
                .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b"."))
    }

    /// Whether a change of an entry directly in the folder `dir` can matter.
    pub(super) fn wants_dir(&mut self, dir: &Path) -> bool {
        match self.locate(dir) {
            Place::Outside => self.is_reachable(dir),
            Place::GitDir(_, rel) => {
                let mut parts = rel.components().map(Component::as_os_str);
                let first = parts.next().and_then(OsStr::to_str);
                match first {
                    None | Some("refs" | "reftable" | "info") => true,
                    // `worktrees/<name>` holds the `gitdir` file.
                    Some("worktrees") => parts.count() <= 1,
                    // Down to the reflog of the stash, `logs/refs/stash`.
                    Some("logs") => parts.next().is_none_or(|p| p == "refs") && parts.count() == 0,
                    Some(_) => false,
                }
            }
            Place::Tree(tree) if tree == dir => true,
            Place::Tree(tree) => {
                let always = self.always.as_ref().is_some_and(|it| it.starts_with(dir));
                dir.file_name() != Some(OsStr::new(".git"))
                    && (always
                        || self
                            .trees
                            .get_mut(tree)
                            .is_some_and(|tree| !tree.rules.is_ignored(dir, || true)))
            }
        }
    }

    /// Add what `change` of `path` means to `found`. `is_dir` is asked only
    /// when the answer depends on it.
    pub(super) fn classify(
        &mut self,
        path: &Path,
        change: Change,
        is_dir: impl FnOnce() -> bool,
        found: &mut Found,
    ) {
        let moved = change != Change::Modified;
        if matches!(change, Change::Removed | Change::Renamed) && self.above.contains(path) {
            found.layout = true;
            return;
        }
        if path.file_name() == Some(OsStr::new(".git")) {
            let parent = path.parent().unwrap_or(path);
            found.layout |= moved && (self.is_checkout(parent) || self.is_reachable(parent));
            return;
        }
        if self.is_worktree_entry(path) {
            found.layout |= moved;
            if change == Change::Created {
                found.appeared.push(path.to_path_buf());
            }
            return;
        }
        let counts = match self.locate(path) {
            Place::Outside => self.is_reachable(path),
            Place::GitDir(dir, rel) => self.classify_git(dir, rel, found),
            Place::Tree(tree) => self.classify_tree(tree, path, moved, is_dir, found),
        };
        if counts && matches!(change, Change::Created | Change::Renamed) {
            found.appeared.push(path.to_path_buf());
        }
    }

    /// The deepest known folder that holds `path`, or is `path`.
    fn locate<'a>(&self, path: &'a Path) -> Place<'a> {
        for dir in path.ancestors() {
            if self.git_dirs.contains_key(dir) {
                let rel = path.strip_prefix(dir).unwrap_or(path);
                return Place::GitDir(dir, rel);
            }
            if self.trees.contains_key(dir) {
                return Place::Tree(dir);
            }
        }
        Place::Outside
    }

    /// Whether `path` is `worktrees` or `worktrees/<name>` in a shared git
    /// dir: git adds and removes them with the linked worktree.
    fn is_worktree_entry(&self, path: &Path) -> bool {
        [Some(path), path.parent()]
            .into_iter()
            .flatten()
            .any(|dir| {
                dir.file_name() == Some(OsStr::new("worktrees"))
                    && dir
                        .parent()
                        .and_then(|common| self.git_dirs.get(common))
                        .is_some_and(|common| !common.shared.is_empty())
            })
    }

    /// A change of `rel` in the git dir `dir`; false when it is noise.
    fn classify_git(&mut self, dir: &Path, rel: &Path, found: &mut Found) -> bool {
        let Some(git_dir) = self.git_dirs.get(dir) else {
            return false;
        };
        let names: Vec<&str> = rel
            .components()
            .filter_map(|part| part.as_os_str().to_str())
            .collect();
        let Some(last) = names.last() else {
            return false;
        };
        if last.ends_with(".lock") {
            return false;
        }
        // `worktree add`, `move` and `repair` write where the checkout is.
        if matches!(names.as_slice(), ["gitdir"] | ["worktrees", _, "gitdir"]) {
            found.layout = true;
            return true;
        }
        if !git_dir.shared.is_empty() {
            match names.as_slice() {
                ["refs" | "reftable", ..]
                | ["packed-refs" | "config"]
                // Deepening a shallow clone changes ancestry, and moves no ref.
                | ["shallow"]
                // `git stash drop` of an older entry only rewrites this reflog.
                | ["logs", "refs", "stash"] => {
                    found.changed.extend(&git_dir.shared);
                    return true;
                }
                ["info", "exclude"] => {
                    found.changed.extend(&git_dir.shared);
                    found.rules_changed = true;
                    let users: Vec<usize> = git_dir.shared.clone();
                    for tree in self.trees.values_mut() {
                        if tree.users.iter().any(|user| users.contains(user)) {
                            tree.rules.forget();
                        }
                    }
                    return true;
                }
                // A linked worktree that is no known checkout.
                ["worktrees", ..] => return false,
                _ => {}
            }
        }
        // Also below `modules/<name>`, the git dir of a submodule.
        let noise = names.iter().any(|name| {
            matches!(*name, "objects" | "logs" | "hooks") || name.starts_with("fsmonitor")
        });
        if noise || last.starts_with("gc.") || *last == "COMMIT_EDITMSG" {
            return false;
        }
        found.changed.extend(&git_dir.own);
        true
    }

    /// A change of `path` in the working tree `dir`; false when git ignores
    /// it. `moved` is false when only the content of `path` changed.
    fn classify_tree(
        &mut self,
        dir: &Path,
        path: &Path,
        moved: bool,
        is_dir: impl FnOnce() -> bool,
        found: &mut Found,
    ) -> bool {
        let Some(tree) = self.trees.get_mut(dir) else {
            return false;
        };
        // The git dir of a repo that is no known checkout.
        let in_git_dir = path
            .strip_prefix(dir)
            .is_ok_and(|rel| rel.components().any(|part| part.as_os_str() == ".git"));
        if path == dir || in_git_dir {
            return false;
        }
        // Another folder takes this name, with its own ignore files.
        if moved && tree.rules.knows(path) {
            tree.rules.forget();
        }
        let is_rule_file = path.file_name() == Some(OsStr::new(".gitignore"))
            && path.parent().is_some_and(|dir| tree.rules.is_open(dir));
        if is_rule_file {
            tree.rules.forget();
            found.rules_changed = true;
        }
        let always = self.always.as_ref().is_some_and(|it| it.starts_with(path));
        let counts = is_rule_file || always || !tree.rules.is_ignored(path, is_dir);
        if counts {
            found.changed.extend(&tree.users);
        }
        counts
    }
}
