//! Discover git repos and collect snapshots.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use crate::config::{default_branch_override_for, WorkspaceStatusConfig};
use crate::git::{
    classify_upstream_rewrite, default_branch_or_guess, exec_git_checked, exec_git_z,
    head_equals_ref, is_ancestor, known_default_branch_name, list_local_branches,
    list_worktrees_porcelain, resolve_default_branch_tip_ref, rev_parse_quiet,
    with_every_run_answered, UpstreamRewrite,
};
use crate::helpers::{
    is_default_branch, path_is_under_any, DETACHED_HEAD_BRANCH, STATUS_FAILED_NOTE,
    UNKNOWN_HEAD_BRANCH, UPSTREAM_GONE_NOTE,
};
use crate::parallel::map_with_concurrency;
use crate::refs_stamp::RefsStamp;
use crate::snapshot::{CheckoutKind, FileChange, RepoSnapshot, SyncStatus};
use crate::worktrees::{
    classify_merged_into_default, is_main_worktree_checkout, linked_worktrees_under_cwd,
    may_have_linked_worktrees, parse_worktree_list_porcelain,
};

#[derive(Debug, Clone)]
pub struct RepoCheckoutMeta {
    pub checkout_kind: CheckoutKind,
    pub primary_repo: Option<String>,
}

fn path_depth(repo_path: &str) -> usize {
    repo_path
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .count()
}

fn can_reach_only_repo(repo_path: &str, only_repos: &BTreeSet<String>) -> bool {
    for only in only_repos {
        if only == repo_path {
            return true;
        }
        if only.starts_with(&format!("{repo_path}/")) {
            return true;
        }
    }
    false
}

fn has_git_dir(dir: &Path) -> bool {
    match fs::metadata(dir.join(".git")) {
        Ok(st) => st.is_dir() || st.is_file(),
        Err(_) => false,
    }
}

fn is_main_checkout(repo_dir: &Path) -> bool {
    is_main_worktree_checkout(repo_dir)
}

fn find_main_checkout_rel(cwd: &Path, rel_path: &str) -> Option<String> {
    let cwd_abs = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut abs = cwd.join(rel_path);
    loop {
        if (abs == cwd_abs || abs.starts_with(&cwd_abs)) && is_main_worktree_checkout(&abs) {
            let rel = abs
                .strip_prefix(&cwd_abs)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            return Some(rel);
        }
        match abs.parent() {
            Some(parent) if parent != abs => abs = parent.to_path_buf(),
            _ => break,
        }
    }
    None
}

fn is_effective_directory(parent: &Path, name: &str) -> bool {
    if name.starts_with('.') {
        return false;
    }
    let full = parent.join(name);
    match fs::symlink_metadata(&full) {
        Ok(meta) if meta.is_dir() => true,
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::metadata(&full).map(|m| m.is_dir()).unwrap_or(false)
        }
        _ => false,
    }
}

fn posix_join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchState {
    pub branch: String,
    pub sync_status: SyncStatus,
    pub sync_note: String,
    /// Upstream ref from the header (`origin/main`), when the branch has one.
    pub upstream: Option<String>,
}

/// Parse the `##` porcelain branch header.
pub fn parse_branch_line(line: &str) -> Option<BranchState> {
    let value = line.strip_prefix("## ")?;
    if let Some(branch) = value.strip_prefix("No commits yet on ") {
        let branch = branch.trim();
        if branch.is_empty() {
            return None;
        }
        return Some(BranchState {
            branch: branch.to_string(),
            sync_status: SyncStatus::NoUpstream,
            sync_note: "no commits yet".to_string(),
            upstream: None,
        });
    }
    if value == "HEAD (no branch)" {
        return Some(BranchState {
            branch: DETACHED_HEAD_BRANCH.to_string(),
            sync_status: SyncStatus::NoUpstream,
            sync_note: String::new(),
            upstream: None,
        });
    }

    // `branch...upstream [ahead N, behind M]`
    let (branch_and_rest, tracking) = if let Some((left, right)) = value.split_once(" [") {
        let tracking = right.strip_suffix(']').unwrap_or(right);
        (left, tracking)
    } else {
        (value, "")
    };
    let (branch, upstream) = if let Some((b, u)) = branch_and_rest.split_once("...") {
        (b, Some(u.split_whitespace().next().unwrap_or(u)))
    } else {
        (branch_and_rest, None)
    };
    if branch.is_empty() {
        return None;
    }
    if upstream.is_none() {
        return Some(BranchState {
            branch: branch.to_string(),
            sync_status: SyncStatus::NoUpstream,
            sync_note: String::new(),
            upstream: None,
        });
    }
    let upstream = upstream.map(str::to_string);
    if tracking == "gone" {
        return Some(BranchState {
            branch: branch.to_string(),
            sync_status: SyncStatus::Gone,
            sync_note: UPSTREAM_GONE_NOTE.to_string(),
            upstream,
        });
    }
    let ahead = capture_count(tracking, "ahead ");
    let behind = capture_count(tracking, "behind ");
    if ahead > 0 && behind > 0 {
        return Some(BranchState {
            branch: branch.to_string(),
            sync_status: SyncStatus::Diverged,
            sync_note: format!("diverged (ahead {ahead}, behind {behind})"),
            upstream,
        });
    }
    if behind > 0 {
        return Some(BranchState {
            branch: branch.to_string(),
            sync_status: SyncStatus::Behind,
            sync_note: format!("behind by {behind} commits"),
            upstream,
        });
    }
    if ahead > 0 {
        return Some(BranchState {
            branch: branch.to_string(),
            sync_status: SyncStatus::Ahead,
            sync_note: format!("ahead by {ahead} commits"),
            upstream,
        });
    }
    Some(BranchState {
        branch: branch.to_string(),
        sync_status: SyncStatus::UpToDate,
        sync_note: String::new(),
        upstream,
    })
}

fn capture_count(tracking: &str, label: &str) -> u32 {
    tracking
        .split(label)
        .nth(1)
        .and_then(|s| {
            s.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .ok()
        })
        .unwrap_or(0)
}

fn failed_repo_snapshot(
    repo_path: &str,
    override_name: Option<&str>,
    meta: &RepoCheckoutMeta,
) -> RepoSnapshot {
    RepoSnapshot {
        repo: repo_path.to_string(),
        branch: UNKNOWN_HEAD_BRANCH.to_string(),
        sync_status: SyncStatus::NoUpstream,
        sync_note: STATUS_FAILED_NOTE.to_string(),
        upstream_rewrite: None,
        fetch_error: None,
        head: String::new(),
        has_unstaged: false,
        has_staged: false,
        has_untracked: false,
        changes: Vec::new(),
        checkout_kind: meta.checkout_kind,
        primary_repo: meta.primary_repo.clone(),
        merged_into_default: None,
        default_branch_override: override_name.map(str::to_string),
        default_tip_ref: None,
        default_branch: None,
        local_branches: Vec::new(),
    }
}

fn normalize_porcelain_status(status: char) -> Option<char> {
    match status {
        'R' | 'C' => Some('R'),
        'A' | 'M' | 'D' | 'U' => Some(status),
        'T' => Some('M'),
        _ => None,
    }
}

fn is_unmerged_xy(xy: &str) -> bool {
    xy.contains('U') || xy == "AA" || xy == "DD"
}

#[derive(Debug, Default)]
pub struct PorcelainChanges {
    pub staged: Vec<(char, String, Option<String>)>,
    pub unstaged: Vec<(char, String, Option<String>)>,
    pub untracked: Vec<String>,
}

/// Parse `git status --porcelain=v1 -z [--branch]` output.
///
/// Returns the `## ` branch header (when the first record is one) and the
/// file changes. A record is `XY path\0`; a rename or copy record (`R` or
/// `C` in `X` or `Y`) is `XY new\0old\0`, new path first. Paths are raw,
/// never C-quoted. The old path is kept on the `R` side only.
pub fn parse_porcelain_v1_z(stdout: &str) -> (Option<&str>, PorcelainChanges) {
    let mut out = PorcelainChanges::default();
    let mut records = stdout.split('\0').peekable();
    let header = records.next_if(|r| r.starts_with("## "));
    while let Some(record) = records.next() {
        let (Some(xy), Some(path)) = (record.get(..2), record.get(3..)) else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        let path = path.to_string();
        if xy == "??" {
            out.untracked.push(path);
            continue;
        }
        let old = if xy.contains(['R', 'C']) {
            records.next().map(str::to_string)
        } else {
            None
        };
        if is_unmerged_xy(xy) {
            out.unstaged.push(('U', path, None));
            continue;
        }
        let mut chars = xy.chars();
        if let Some(st) = chars.next().and_then(normalize_porcelain_status) {
            let old = (st == 'R').then(|| old.clone()).flatten();
            out.staged.push((st, path.clone(), old));
        }
        if let Some(st) = chars.next().and_then(normalize_porcelain_status) {
            let old = (st == 'R').then_some(old).flatten();
            out.unstaged.push((st, path, old));
        }
    }
    (header, out)
}

fn merge_file_changes(changes: &PorcelainChanges) -> Vec<FileChange> {
    let mut by_path: BTreeMap<String, FileChange> = BTreeMap::new();
    for (status, path, old) in &changes.staged {
        let entry = by_path.entry(path.clone()).or_insert_with(|| FileChange {
            path: path.clone(),
            staged_status: None,
            unstaged_status: None,
            untracked: false,
            old_path: None,
        });
        entry.staged_status = Some(status.to_string());
        if old.is_some() {
            entry.old_path = old.clone();
        }
    }
    for (status, path, old) in &changes.unstaged {
        let entry = by_path.entry(path.clone()).or_insert_with(|| FileChange {
            path: path.clone(),
            staged_status: None,
            unstaged_status: None,
            untracked: false,
            old_path: None,
        });
        entry.unstaged_status = Some(status.to_string());
        if entry.old_path.is_none() {
            entry.old_path = old.clone();
        }
    }
    for path in &changes.untracked {
        let entry = by_path.entry(path.clone()).or_insert_with(|| FileChange {
            path: path.clone(),
            staged_status: None,
            unstaged_status: None,
            untracked: false,
            old_path: None,
        });
        entry.untracked = true;
    }
    by_path.into_values().collect()
}

/// Paths the walk must skip when no repo is named: `ignoredPaths` always,
/// plus `hiddenPaths` unless the caller cleared them to show hidden repos.
fn excluded_paths(config: &WorkspaceStatusConfig) -> Vec<String> {
    config
        .hidden_paths
        .iter()
        .chain(config.ignored_paths.iter())
        .cloned()
        .collect()
}

fn should_include_repo(
    repo_path: &str,
    excluded: &[String],
    only_repos: Option<&BTreeSet<String>>,
) -> bool {
    if let Some(only) = only_repos {
        return only.contains(repo_path);
    }
    !path_is_under_any(repo_path, excluded)
}

/// Walk `cwd` up to `maxDepth` and return the workspace-relative primary
/// repos, sorted.
///
/// With no named repos (`only_repos` is `None`), the walk never descends
/// into or returns a path at or under an `ignoredPaths` or `hiddenPaths`
/// entry (clear `hidden_paths` first to find hidden repos). With named
/// repos, the walk only heads toward those names and both lists are
/// ignored: a named repo wins.
pub fn find_repos_with_config(
    cwd: &Path,
    config: &WorkspaceStatusConfig,
    only_repos: Option<&BTreeSet<String>>,
) -> Vec<String> {
    let excluded = excluded_paths(config);
    let mut dirs = Vec::new();
    walk(cwd, "", config.max_depth, &excluded, only_repos, &mut dirs);
    dirs.sort();
    dirs
}

fn walk(
    cwd: &Path,
    rel_parent: &str,
    max_depth: u32,
    excluded: &[String],
    only_repos: Option<&BTreeSet<String>>,
    dirs: &mut Vec<String>,
) {
    let parent_depth = if rel_parent.is_empty() {
        0
    } else {
        path_depth(rel_parent)
    };
    if parent_depth as u32 >= max_depth {
        return;
    }
    let abs_parent = if rel_parent.is_empty() {
        cwd.to_path_buf()
    } else {
        cwd.join(rel_parent)
    };
    let Ok(entries) = fs::read_dir(&abs_parent) else {
        return;
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        if !is_effective_directory(&abs_parent, &name) {
            continue;
        }
        let repo_path = posix_join(rel_parent, &name);
        if let Some(only) = only_repos {
            if !can_reach_only_repo(&repo_path, only) {
                continue;
            }
        } else if path_is_under_any(&repo_path, excluded) {
            continue;
        }
        let full = abs_parent.join(&name);
        if has_git_dir(&full) && should_include_repo(&repo_path, excluded, only_repos) {
            dirs.push(repo_path.clone());
        }
        walk(cwd, &repo_path, max_depth, excluded, only_repos, dirs);
    }
}

/// Whether discovery keeps a linked worktree at `linked_rel` of `primary_rel`.
///
/// With named repos, keep it when the worktree itself is named, or when its
/// primary is named and the worktree is not at or under an `ignored`
/// (`ignoredPaths`) entry: only a repo named on the command line wins over
/// `ignoredPaths`. `hiddenPaths` does not drop a named primary's worktrees.
/// Without named repos, drop it when it is at or under any `excluded` entry
/// (`ignoredPaths`, plus `hiddenPaths` when they were not cleared).
pub fn should_include_linked_worktree(
    linked_rel: &str,
    primary_rel: &str,
    excluded: &[String],
    ignored: &[String],
    only_repos: Option<&BTreeSet<String>>,
) -> bool {
    if let Some(only) = only_repos {
        return only.contains(linked_rel)
            || (only.contains(primary_rel) && !path_is_under_any(linked_rel, ignored));
    }
    !path_is_under_any(linked_rel, excluded)
}

pub fn expand_repos_with_linked_worktrees(
    cwd: &Path,
    walk_primaries: &[String],
    config: &WorkspaceStatusConfig,
    only_repos: Option<&BTreeSet<String>>,
) -> Vec<(String, RepoCheckoutMeta)> {
    let excluded = excluded_paths(config);
    let cwd_abs = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());

    let mut listing_roots: BTreeSet<String> = walk_primaries.iter().cloned().collect();
    if let Some(only) = only_repos {
        for filter in only {
            if walk_primaries.iter().any(|p| p == filter) {
                continue;
            }
            if let Some(main_rel) = find_main_checkout_rel(cwd, filter) {
                listing_roots.insert(main_rel);
            }
        }
    }

    let mut by_path: HashMap<String, RepoCheckoutMeta> = HashMap::new();
    for primary in walk_primaries {
        by_path.insert(
            primary.clone(),
            RepoCheckoutMeta {
                checkout_kind: CheckoutKind::Primary,
                primary_repo: None,
            },
        );
    }

    for primary in &listing_roots {
        let primary_abs = cwd.join(primary);
        // Most repos have no linked worktree: a directory read is far cheaper
        // than a git process that lists only the main checkout.
        if !is_main_checkout(&primary_abs) || !may_have_linked_worktrees(&primary_abs) {
            continue;
        }
        let porcelain = list_worktrees_porcelain(&primary_abs);
        if porcelain.is_empty() {
            continue;
        }
        let linked = linked_worktrees_under_cwd(
            &parse_worktree_list_porcelain(&porcelain),
            &cwd_abs,
            &primary_abs,
        );
        for (_abs, rel) in linked {
            if !should_include_linked_worktree(
                &rel,
                primary,
                &excluded,
                &config.ignored_paths,
                only_repos,
            ) {
                continue;
            }
            by_path.insert(
                rel.clone(),
                RepoCheckoutMeta {
                    checkout_kind: CheckoutKind::Linked,
                    primary_repo: Some(primary.clone()),
                },
            );
        }
    }

    let mut out: Vec<(String, RepoCheckoutMeta)> = by_path.into_iter().collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn override_for_path(
    repo_path: &str,
    primary_repo: Option<&str>,
    default_branches: &std::collections::BTreeMap<String, String>,
) -> Option<String> {
    default_branch_override_for(repo_path, default_branches)
        .or_else(|| primary_repo.and_then(|p| default_branch_override_for(p, default_branches)))
}

/// Merge-into-default for one checkout, against the default branch
/// `default_name` and its tip `default_tip_ref` that [`RefFields::read`]
/// resolved once for the checkout.
///
/// Same-commit as the default tip is open (`Some(false)`), not merged.
fn compute_merged_into_default(
    repo_dir: &Path,
    branch: &str,
    override_name: Option<&str>,
    default_name: &str,
    default_tip_ref: Option<&str>,
) -> Option<bool> {
    if is_default_branch(branch, override_name) || branch == default_name {
        return None;
    }
    match default_tip_ref {
        None => classify_merged_into_default(branch, default_name, None, false),
        Some(tip) => classify_merged_into_default(
            branch,
            default_name,
            is_ancestor(repo_dir, "HEAD", tip),
            head_equals_ref(repo_dir, tip),
        ),
    }
}

/// The [`RepoSnapshot`] fields that come from refs, not from the working
/// tree. They need most of the git processes of a check.
#[derive(Debug, Clone)]
struct RefFields {
    default_branch: Option<String>,
    default_tip_ref: Option<String>,
    merged_into_default: Option<bool>,
    head: String,
    local_branches: Vec<String>,
    upstream_rewrite: Option<UpstreamRewrite>,
}

impl RefFields {
    /// Read the fields of the checkout at `repo_dir` from git.
    ///
    /// Each git file they depend on must be in [`RefsStamp`]: a live check
    /// reuses the fields while that stamp, `branch_state` and
    /// `override_name` stay the same.
    fn read(repo_dir: &Path, branch_state: &BranchState, override_name: Option<&str>) -> Self {
        // Resolve the default branch and its tip once; merge-into-default and
        // the snapshot row share them. The row keeps only a known default (PR
        // status never guesses); classification guesses the same way as the
        // `d` switch target, and falls back to `main` when nothing exists.
        let default_branch = known_default_branch_name(repo_dir, override_name);
        let default_name = default_branch_or_guess(repo_dir, default_branch.clone())
            .unwrap_or_else(|| "main".to_string());
        let default_name = default_name.as_str();
        let default_tip_ref = resolve_default_branch_tip_ref(repo_dir, default_name);
        let merged_into_default = compute_merged_into_default(
            repo_dir,
            &branch_state.branch,
            override_name,
            default_name,
            default_tip_ref.as_deref(),
        );
        let head = rev_parse_quiet("HEAD", repo_dir).unwrap_or_default();
        let local_branches = list_local_branches(repo_dir)
            .into_iter()
            .map(|b| b.name)
            .collect();
        // Only a diverged branch can have its upstream rewritten under it.
        let upstream_rewrite = match (&branch_state.sync_status, &branch_state.upstream) {
            (SyncStatus::Diverged, Some(upstream)) => {
                classify_upstream_rewrite(repo_dir, &branch_state.branch, upstream)
            }
            _ => None,
        };
        Self {
            default_branch,
            default_tip_ref,
            merged_into_default,
            head,
            local_branches,
            upstream_rewrite,
        }
    }
}

/// What one [`process_repo_live`] run read from the refs of a checkout, and
/// the state it read them in. The next run of that checkout takes it back.
#[derive(Debug)]
pub struct RefsCheck {
    stamp: RefsStamp,
    override_name: Option<String>,
    branch_state: BranchState,
    fields: RefFields,
}

/// Snapshot of one checkout, with every field read from git. `None` when
/// `repo_path` holds no checkout.
pub fn process_repo(
    repo_path: &str,
    cwd: &Path,
    do_fetch: bool,
    override_name: Option<&str>,
    meta: &RepoCheckoutMeta,
) -> Option<RepoSnapshot> {
    check_repo(
        repo_path,
        cwd,
        do_fetch,
        override_name,
        meta,
        |repo_dir, branch_state| RefFields::read(repo_dir, branch_state, override_name),
    )
}

/// [`process_repo`] for the live refresh, which checks the same checkout
/// again and again. Never fetches.
///
/// `previous` is what the last run of this checkout returned, or `None` to
/// read every field from git. While the refs, the branch header of
/// `git status` and the override are as they were in that run, its
/// ref-derived fields are reused and `git status` is the only process.
///
/// The second value is for the next run. It is `None` when the refs cannot
/// be stamped, or when a git command did not answer: its empty answer must
/// not outlive this check.
pub fn process_repo_live(
    repo_path: &str,
    cwd: &Path,
    override_name: Option<&str>,
    meta: &RepoCheckoutMeta,
    previous: Option<&Arc<RefsCheck>>,
) -> Option<(RepoSnapshot, Option<Arc<RefsCheck>>)> {
    // Before any git command: a ref that moves during this check must make
    // the next stamp differ.
    let stamp = RefsStamp::read(&cwd.join(repo_path));
    let mut check = None;
    let snapshot = check_repo(
        repo_path,
        cwd,
        false,
        override_name,
        meta,
        |repo_dir, branch_state| {
            let unchanged = previous.filter(|prev| {
                stamp.as_ref() == Some(&prev.stamp)
                    && prev.override_name.as_deref() == override_name
                    && prev.branch_state == *branch_state
            });
            if let Some(prev) = unchanged {
                check = Some(Arc::clone(prev));
                return prev.fields.clone();
            }
            let (fields, answered) =
                with_every_run_answered(|| RefFields::read(repo_dir, branch_state, override_name));
            check = stamp.filter(|_| answered).map(|stamp| {
                Arc::new(RefsCheck {
                    stamp,
                    override_name: override_name.map(str::to_string),
                    branch_state: branch_state.clone(),
                    fields: fields.clone(),
                })
            });
            fields
        },
    )?;
    Some((snapshot, check))
}

/// The one check behind [`process_repo`] and [`process_repo_live`]: fetch
/// when asked, run `git status`, and take the ref-derived fields from
/// `ref_fields`.
fn check_repo(
    repo_path: &str,
    cwd: &Path,
    do_fetch: bool,
    override_name: Option<&str>,
    meta: &RepoCheckoutMeta,
    ref_fields: impl FnOnce(&Path, &BranchState) -> RefFields,
) -> Option<RepoSnapshot> {
    let repo_dir = cwd.join(repo_path);
    if !has_git_dir(&repo_dir) {
        return None;
    }
    // A failed fetch is not fatal: the row still reports status from the
    // refs it had, and names the failure so it does not read as fresh.
    let fetch_error = if do_fetch {
        exec_git_checked(&["fetch", "--quiet"], &repo_dir).err()
    } else {
        None
    };
    let porcelain = exec_git_z(
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--ahead-behind",
            "--untracked-files=all",
        ],
        &repo_dir,
    )
    .unwrap_or_default();
    let (header, parsed) = parse_porcelain_v1_z(&porcelain);
    let Some(branch_state) = parse_branch_line(header.unwrap_or("")) else {
        return Some(RepoSnapshot {
            fetch_error,
            ..failed_repo_snapshot(repo_path, override_name, meta)
        });
    };
    let changes = merge_file_changes(&parsed);
    let has_unstaged = !parsed.unstaged.is_empty();
    let has_staged = !parsed.staged.is_empty();
    let has_untracked = !parsed.untracked.is_empty();
    let RefFields {
        default_branch,
        default_tip_ref,
        merged_into_default,
        head,
        local_branches,
        upstream_rewrite,
    } = ref_fields(&repo_dir, &branch_state);
    Some(RepoSnapshot {
        repo: repo_path.to_string(),
        branch: branch_state.branch,
        sync_status: branch_state.sync_status,
        sync_note: branch_state.sync_note,
        upstream_rewrite,
        fetch_error,
        head,
        has_unstaged,
        has_staged,
        has_untracked,
        changes,
        checkout_kind: meta.checkout_kind,
        primary_repo: meta.primary_repo.clone(),
        merged_into_default,
        default_branch_override: override_name.map(str::to_string),
        default_tip_ref,
        default_branch,
        local_branches,
    })
}

/// Discover checkouts (walk + linked worktrees) without running `git status`.
///
/// Each entry is `(path, checkout meta, default-branch override)`. Used by
/// the TTY loop to stream [`process_repo_live`] jobs after a cheap discover.
pub fn discover_checkouts(
    cwd: &Path,
    config: &WorkspaceStatusConfig,
    only_repos: Option<&BTreeSet<String>>,
) -> Vec<(String, RepoCheckoutMeta, Option<String>)> {
    let walk_primaries = find_repos_with_config(cwd, config, only_repos);
    let entries = expand_repos_with_linked_worktrees(cwd, &walk_primaries, config, only_repos);
    let default_branches = &config.default_branches;
    entries
        .into_iter()
        .map(|(repo_path, meta)| {
            let override_name =
                override_for_path(&repo_path, meta.primary_repo.as_deref(), default_branches);
            (repo_path, meta, override_name)
        })
        .collect()
}

/// Walk primaries and linked worktrees, then [`process_repo`] each checkout.
///
/// Independent checkouts run with at most `fetch_concurrency` in flight (the
/// resolved `fetchConcurrency`, default 10). Output order matches discovery
/// order.
pub fn collect_snapshots(
    cwd: &Path,
    do_fetch: bool,
    config: &WorkspaceStatusConfig,
    only_repos: Option<&BTreeSet<String>>,
    fetch_concurrency: usize,
) -> Vec<RepoSnapshot> {
    check_discovered(
        cwd,
        config,
        only_repos,
        fetch_concurrency,
        move |path, cwd, override_name, meta| {
            process_repo(path, cwd, do_fetch, override_name, meta)
        },
    )
}

/// [`collect_snapshots`] with no fetch, and with what the next
/// [`process_repo_live`] of each checkout may reuse.
pub(crate) fn collect_live_snapshots(
    cwd: &Path,
    config: &WorkspaceStatusConfig,
    only_repos: Option<&BTreeSet<String>>,
    fetch_concurrency: usize,
) -> Vec<(RepoSnapshot, Option<Arc<RefsCheck>>)> {
    check_discovered(
        cwd,
        config,
        only_repos,
        fetch_concurrency,
        |path, cwd, override_name, meta| process_repo_live(path, cwd, override_name, meta, None),
    )
}

/// Run `check` on each discovered checkout, in parallel, and keep the
/// answers in discovery order.
fn check_discovered<T: Send + 'static>(
    cwd: &Path,
    config: &WorkspaceStatusConfig,
    only_repos: Option<&BTreeSet<String>>,
    fetch_concurrency: usize,
    check: impl Fn(&str, &Path, Option<&str>, &RepoCheckoutMeta) -> Option<T> + Send + Sync + 'static,
) -> Vec<T> {
    let entries = discover_checkouts(cwd, config, only_repos);
    let cwd = cwd.to_path_buf();
    map_with_concurrency(
        entries,
        fetch_concurrency,
        move |(repo_path, meta, override_name)| {
            check(&repo_path, &cwd, override_name.as_deref(), &meta)
        },
    )
    .into_iter()
    .flatten()
    .collect()
}

/// Exit-style validation: `Err` lists the unknown repo name.
///
/// `loaded` is the merged config from `load_workspace_status_config`. Named
/// repos bypass `hiddenPaths` and `ignoredPaths`, so the walk here clears
/// both lists.
pub fn validate_filter_repos(
    cwd: &Path,
    loaded: &WorkspaceStatusConfig,
    filter_repos: &[String],
) -> Result<(), String> {
    if filter_repos.is_empty() {
        return Ok(());
    }
    let config = WorkspaceStatusConfig {
        hidden_paths: Vec::new(),
        ignored_paths: Vec::new(),
        ..loaded.clone()
    };
    let walk_primaries = find_repos_with_config(cwd, &config, None);
    let entries = expand_repos_with_linked_worktrees(cwd, &walk_primaries, &config, None);
    let known: BTreeSet<String> = entries.into_iter().map(|(p, _)| p).collect();
    for repo in filter_repos {
        if !known.contains(repo) {
            return Err(repo.clone());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_branch_no_upstream() {
        let s = parse_branch_line("## main").unwrap();
        assert_eq!(s.branch, "main");
        assert_eq!(s.sync_status, SyncStatus::NoUpstream);
    }

    #[test]
    fn parse_branch_deleted_upstream_is_gone_not_up_to_date() {
        let s = parse_branch_line("## feature/x...origin/feature/x [gone]").unwrap();
        assert_eq!(s.sync_status, SyncStatus::Gone);
        assert_eq!(s.sync_note, "upstream gone");
        assert_eq!(s.upstream.as_deref(), Some("origin/feature/x"));
    }

    #[test]
    fn parse_branch_ahead_behind() {
        let s = parse_branch_line("## feature/x...origin/feature/x [ahead 2, behind 1]").unwrap();
        assert_eq!(s.sync_status, SyncStatus::Diverged);
        assert_eq!(s.sync_note, "diverged (ahead 2, behind 1)");
        assert_eq!(s.upstream.as_deref(), Some("origin/feature/x"));
    }

    #[test]
    fn parse_branch_keeps_the_upstream_name_only_with_an_upstream() {
        let up = parse_branch_line("## main...origin/main").unwrap();
        assert_eq!(up.upstream.as_deref(), Some("origin/main"));
        assert_eq!(parse_branch_line("## main").unwrap().upstream, None);
        assert_eq!(
            parse_branch_line("## No commits yet on main")
                .unwrap()
                .upstream,
            None
        );
    }

    #[test]
    fn parse_untracked_and_modified() {
        let (header, parsed) = parse_porcelain_v1_z("## main\0 M README.md\0?? new.txt\0");
        assert_eq!(header, Some("## main"));
        assert_eq!(parsed.unstaged[0].0, 'M');
        assert_eq!(parsed.untracked, vec!["new.txt"]);
    }

    /// `(status, path, old path)` as [`PorcelainChanges`] holds it.
    fn change(status: char, path: &str, old: Option<&str>) -> (char, String, Option<String>) {
        (status, path.to_string(), old.map(str::to_string))
    }

    #[test]
    fn parse_porcelain_v1_z_keeps_odd_paths_raw() {
        let stdout = "## main...origin/main [ahead 1]\0\
                      \x20M my file.txt\0\
                      A  a -> b.txt\0\
                      R  new name.txt\0old.txt\0\
                      RM renamed é.txt\0tab\tname.txt\0\
                      UU both.txt\0\
                      ?? café.md\0\
                      ??  lead space.txt\0";
        let (header, parsed) = parse_porcelain_v1_z(stdout);
        assert_eq!(header, Some("## main...origin/main [ahead 1]"));
        assert_eq!(
            parsed.staged,
            vec![
                change('A', "a -> b.txt", None),
                change('R', "new name.txt", Some("old.txt")),
                change('R', "renamed é.txt", Some("tab\tname.txt")),
            ]
        );
        assert_eq!(
            parsed.unstaged,
            vec![
                change('M', "my file.txt", None),
                change('M', "renamed é.txt", None),
                change('U', "both.txt", None),
            ]
        );
        assert_eq!(parsed.untracked, vec!["café.md", " lead space.txt"]);
    }

    #[test]
    fn parse_porcelain_v1_z_without_a_header_reads_every_record() {
        let (header, parsed) = parse_porcelain_v1_z(" M a.rs\0");
        assert_eq!(header, None);
        assert_eq!(parsed.unstaged, vec![change('M', "a.rs", None)]);
    }
}

#[cfg(test)]
mod path_list_tests {
    use super::*;
    use crate::testutil::{git, init_repo, unique_dir};

    /// Workspace with repos at each relative path in `repos`.
    fn workspace(repos: &[&str]) -> std::path::PathBuf {
        let root = unique_dir("ws-discovery-paths");
        fs::create_dir_all(&root).unwrap();
        for repo in repos {
            init_repo(&root.join(repo));
        }
        root
    }

    fn config(hidden: &[&str], ignored: &[&str]) -> WorkspaceStatusConfig {
        WorkspaceStatusConfig {
            hidden_paths: hidden.iter().map(|s| s.to_string()).collect(),
            ignored_paths: ignored.iter().map(|s| s.to_string()).collect(),
            ..WorkspaceStatusConfig::with_defaults()
        }
    }

    fn found(
        root: &Path,
        config: &WorkspaceStatusConfig,
        only: Option<&BTreeSet<String>>,
    ) -> Vec<String> {
        discover_checkouts(root, config, only)
            .into_iter()
            .map(|(path, _, _)| path)
            .collect()
    }

    #[test]
    fn ignored_repo_folder_is_not_discovered() {
        let root = workspace(&["app", "notes"]);
        assert_eq!(found(&root, &config(&[], &["notes"]), None), vec!["app"]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ignored_folder_hides_every_repo_under_it() {
        let root = workspace(&["app", "tmp/a", "tmp/b/c"]);
        assert_eq!(
            found(&root, &config(&[], &[]), None),
            vec!["app", "tmp/a", "tmp/b/c"]
        );
        assert_eq!(found(&root, &config(&[], &["tmp"]), None), vec!["app"]);
        assert_eq!(found(&root, &config(&["tmp"], &[]), None), vec!["app"]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn entry_matches_whole_segments_not_a_prefix() {
        let root = workspace(&["tmp", "tmpfoo", "app/tmp"]);
        assert_eq!(
            found(&root, &config(&["tmp"], &["tmp"]), None),
            vec!["app/tmp", "tmpfoo"]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn linked_worktree_under_a_listed_path_is_dropped() {
        let root = workspace(&["app"]);
        fs::create_dir_all(root.join("tmp")).unwrap();
        git(
            &root.join("app"),
            &["worktree", "add", "-q", "-b", "feat", "../tmp/app-feat"],
        );
        assert_eq!(
            found(&root, &config(&[], &[]), None),
            vec!["app", "tmp/app-feat"]
        );
        assert_eq!(found(&root, &config(&[], &["tmp"]), None), vec!["app"]);
        assert_eq!(found(&root, &config(&["tmp"], &[]), None), vec!["app"]);
        let named: BTreeSet<String> = ["app".to_string()].into();
        assert_eq!(
            found(&root, &config(&[], &["tmp"]), Some(&named)),
            vec!["app"],
            "a named primary does not bring back a linked worktree under ignoredPaths"
        );
        assert_eq!(
            found(&root, &config(&["tmp"], &[]), Some(&named)),
            vec!["app", "tmp/app-feat"],
            "a named primary keeps its linked worktrees under hiddenPaths"
        );
        let named_linked: BTreeSet<String> = ["tmp/app-feat".to_string()].into();
        let loaded = config(&[], &["tmp"]);
        assert_eq!(
            found(&root, &loaded, Some(&named_linked)),
            vec!["tmp/app-feat"],
            "a linked worktree named itself wins over ignoredPaths"
        );
        assert_eq!(
            validate_filter_repos(&root, &loaded, &["tmp/app-feat".to_string()]),
            Ok(())
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cleared_hidden_list_still_excludes_ignored_paths() {
        let root = workspace(&["app", "notes", "tmp/a"]);
        let loaded = config(&["notes"], &["tmp"]);
        assert_eq!(found(&root, &loaded, None), vec!["app"]);
        let show_hidden = WorkspaceStatusConfig {
            hidden_paths: Vec::new(),
            ..loaded
        };
        assert_eq!(found(&root, &show_hidden, None), vec!["app", "notes"]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn named_repo_under_listed_path_is_found_and_validates() {
        let root = workspace(&["app", "tmp/a", "notes"]);
        let loaded = config(&["notes"], &["tmp"]);
        let named: BTreeSet<String> = ["notes".to_string(), "tmp/a".to_string()].into();
        assert_eq!(found(&root, &loaded, Some(&named)), vec!["notes", "tmp/a"]);
        assert_eq!(
            validate_filter_repos(&root, &loaded, &["tmp/a".to_string(), "notes".to_string()]),
            Ok(())
        );
        assert_eq!(
            validate_filter_repos(&root, &loaded, &["tmp/missing".to_string()]),
            Err("tmp/missing".to_string())
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ignored_wins_over_hidden() {
        let root = workspace(&["tmp/a", "tmp/b", "notes"]);
        let loaded = config(&["tmp", "notes"], &["tmp/a", "notes"]);
        let show_hidden = WorkspaceStatusConfig {
            hidden_paths: Vec::new(),
            ..loaded
        };
        assert_eq!(found(&root, &show_hidden, None), vec!["tmp/b"]);
        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod upstream_rewrite_tests {
    use super::*;
    use crate::testutil::{upstream_rewrite_fixture, RewriteFixture, RewriteKind};

    fn snapshot(fixture: &RewriteFixture) -> RepoSnapshot {
        let meta = RepoCheckoutMeta {
            checkout_kind: CheckoutKind::Primary,
            primary_repo: None,
        };
        process_repo("checkout", &fixture.root, false, None, &meta).expect("repo snapshot")
    }

    #[test]
    fn dropped_commits_set_the_rewrite_and_keep_the_sync_note() {
        let fixture = upstream_rewrite_fixture(RewriteKind::Dropped);
        let snap = snapshot(&fixture);
        assert_eq!(snap.sync_status, SyncStatus::Diverged);
        assert_eq!(snap.sync_note, "diverged (ahead 2, behind 1)");
        let rewrite = snap.upstream_rewrite.expect("classified as a rewrite");
        assert_eq!(rewrite.upstream, "origin/main");
        assert_eq!(rewrite.dropped, 2);
        assert_eq!(rewrite.yours, 0);
        assert_eq!(rewrite.tip, fixture.local_tip);
    }

    #[test]
    fn a_branch_that_is_not_diverged_has_no_rewrite() {
        let fixture = upstream_rewrite_fixture(RewriteKind::Dropped);
        crate::testutil::git(&fixture.checkout, &["reset", "-q", "--hard", "origin/main"]);
        let snap = snapshot(&fixture);
        assert_eq!(snap.sync_status, SyncStatus::UpToDate);
        assert_eq!(snap.upstream_rewrite, None);
    }
}

#[cfg(test)]
mod live_check_tests {
    use super::*;
    use crate::git::runs_started;
    use crate::testutil::{
        commit, git, init_repo, pull_fixture, unique_dir, upstream_rewrite_fixture, RewriteKind,
    };
    use std::path::PathBuf;

    const META: RepoCheckoutMeta = RepoCheckoutMeta {
        checkout_kind: CheckoutKind::Primary,
        primary_repo: None,
    };

    /// One checkout that is checked again and again, as the live refresh
    /// does it.
    struct Live {
        root: PathBuf,
        repo: &'static str,
        last: Option<Arc<RefsCheck>>,
    }

    impl Live {
        fn new(root: &Path, repo: &'static str) -> Self {
            Self {
                root: root.to_path_buf(),
                repo,
                last: None,
            }
        }

        /// Check once. Returns the snapshot and the git processes it took.
        fn check(&mut self, override_name: Option<&str>) -> (RepoSnapshot, usize) {
            let before = runs_started();
            let (snap, check) = process_repo_live(
                self.repo,
                &self.root,
                override_name,
                &META,
                self.last.as_ref(),
            )
            .expect("repo snapshot");
            self.last = check;
            (snap, runs_started() - before)
        }

        /// The same checkout with every field read from git.
        fn fresh(&self, override_name: Option<&str>) -> RepoSnapshot {
            process_repo(self.repo, &self.root, false, override_name, &META).expect("repo snapshot")
        }
    }

    /// `down` on `feature` (no upstream, so the status header names no
    /// commit) at `origin/main`, with a second branch `topic/a`, a remote
    /// branch `origin/develop`, and a linked worktree on `main`.
    fn feature_fixture() -> (PathBuf, PathBuf) {
        let (root, _up, down) = pull_fixture("ws-live-check");
        git(&down, &["checkout", "-q", "-b", "feature"]);
        git(&down, &["branch", "topic/a"]);
        git(
            &down,
            &["update-ref", "refs/remotes/origin/develop", "HEAD"],
        );
        git(&down, &["worktree", "add", "-q", "../linked", "main"]);
        (root, down)
    }

    #[test]
    fn an_unchanged_repo_costs_one_git_status() {
        let (root, _down) = feature_fixture();
        for repo in ["down", "linked"] {
            let mut live = Live::new(&root, repo);
            let (first, full) = live.check(None);
            assert!(full > 1, "{repo}: nothing to reuse yet: {full}");
            assert_eq!(first, live.fresh(None), "{repo}");
            let (again, runs) = live.check(None);
            assert_eq!(runs, 1, "{repo}");
            assert_eq!(again, first, "{repo}");
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_working_tree_edit_costs_one_git_status_and_shows() {
        let (root, down) = feature_fixture();
        let mut live = Live::new(&root, "down");
        live.check(None);
        fs::write(down.join("README.md"), "edited\n").unwrap();
        fs::write(down.join("new.txt"), "new\n").unwrap();
        let (snap, runs) = live.check(None);
        assert_eq!(runs, 1);
        assert!(snap.has_unstaged && snap.has_untracked);
        assert_eq!(snap, live.fresh(None));
        let _ = fs::remove_dir_all(root);
    }

    /// Each change moves a ref-derived field, so a check that reused the old
    /// fields would differ from the fresh one.
    #[test]
    fn a_ref_change_gives_the_same_snapshot_as_a_fresh_check() {
        type Change = fn(root: &Path, down: &Path);
        let changes: [(&str, Change); 8] = [
            ("new commit", |_, down| commit(down, "one.txt")),
            ("branch switch", |_, down| {
                git(down, &["checkout", "-q", "topic/a"]);
            }),
            ("new branch with a slash", |_, down| {
                git(down, &["branch", "topic/b"]);
            }),
            ("deleted branch", |_, down| {
                git(down, &["branch", "-q", "-D", "topic/a"]);
            }),
            ("deleted packed branch", |_, down| {
                git(down, &["pack-refs", "--all"]);
                git(down, &["branch", "-q", "-D", "topic/a"]);
            }),
            ("remote ref update", |root, down| {
                commit(&root.join("up"), "up.txt");
                git(down, &["fetch", "-q"]);
            }),
            ("origin/HEAD", |_, down| {
                let target = "refs/remotes/origin/develop";
                git(down, &["symbolic-ref", "refs/remotes/origin/HEAD", target]);
            }),
            ("tag with the name of a branch", |_, down| {
                git(down, &["tag", "topic/a"]);
            }),
        ];
        for (label, change) in changes {
            let (root, down) = feature_fixture();
            let mut live = Live::new(&root, "down");
            let (before, _) = live.check(None);
            change(&root, &down);
            let (after, _) = live.check(None);
            assert_eq!(after, live.fresh(None), "{label}");
            assert_ne!(after, before, "{label}: the change must show");
            assert_eq!(live.check(None), (after, 1), "{label}: cheap again");
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn packed_refs_give_the_same_snapshot() {
        let (root, down) = feature_fixture();
        let mut live = Live::new(&root, "down");
        let (before, _) = live.check(None);
        git(&down, &["pack-refs", "--all"]);
        let (after, _) = live.check(None);
        assert_eq!(after, live.fresh(None));
        assert_eq!(after, before);
        let _ = fs::remove_dir_all(root);
    }

    /// The main checkout sees the commit only through the shared refs: its
    /// own `HEAD` and branch stay where they are.
    #[test]
    fn a_commit_in_a_linked_worktree_merges_the_main_checkouts_branch() {
        let root = unique_dir("ws-live-linked");
        let app = root.join("app");
        init_repo(&app);
        git(&app, &["checkout", "-q", "-b", "feature"]);
        git(&app, &["worktree", "add", "-q", "../linked", "main"]);
        let mut live = Live::new(&root, "app");
        assert_eq!(live.check(None).0.merged_into_default, Some(false));
        commit(&root.join("linked"), "linked.txt");
        let (snap, _) = live.check(None);
        assert_eq!(snap.merged_into_default, Some(true));
        assert_eq!(snap, live.fresh(None));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_new_override_is_not_answered_from_the_last_check() {
        let (root, _down) = feature_fixture();
        let mut live = Live::new(&root, "down");
        live.check(None);
        let (snap, _) = live.check(Some("topic/a"));
        assert_eq!(snap.default_branch.as_deref(), Some("topic/a"));
        assert_eq!(snap, live.fresh(Some("topic/a")));
        let _ = fs::remove_dir_all(root);
    }

    /// `git gc` expires reflog entries and moves no ref; the rewrite
    /// classification reads them.
    #[test]
    fn an_expired_upstream_reflog_ends_the_rewrite() {
        let fixture = upstream_rewrite_fixture(RewriteKind::Dropped);
        let mut live = Live::new(&fixture.root, "checkout");
        assert!(live.check(None).0.upstream_rewrite.is_some());
        let expire = ["reflog", "expire", "--expire=now", "--all"];
        git(&fixture.checkout, &expire);
        let (snap, _) = live.check(None);
        assert_eq!(snap.upstream_rewrite, None);
        assert_eq!(snap, live.fresh(None));
    }

    /// `fetch --unshallow` adds history below the same refs.
    #[test]
    fn deepening_a_shallow_clone_updates_the_merge_state() {
        let root = unique_dir("ws-live-shallow");
        let up = root.join("up");
        init_repo(&up);
        let clone = ["clone", "-q", "--no-local", "--depth=1", "up", "down"];
        git(&root, &clone);
        let down = root.join("down");
        git(&down, &["checkout", "-q", "-b", "feature"]);
        commit(&up, "one.txt");
        commit(&up, "two.txt");
        git(&down, &["fetch", "-q", "--depth=1"]);
        let mut live = Live::new(&root, "down");
        assert_eq!(live.check(None).0.merged_into_default, Some(false));
        git(&down, &["fetch", "-q", "--unshallow"]);
        assert_eq!(live.check(None).0.merged_into_default, Some(true));
        let _ = fs::remove_dir_all(root);
    }

    /// Discovery asks git only about a repo that has linked worktrees, and
    /// finds the same checkouts as `git worktree list` in each state.
    #[test]
    fn discovery_lists_worktrees_only_where_there_are_some() {
        let root = unique_dir("ws-live-discover");
        let app = root.join("app");
        init_repo(&app);
        let config = WorkspaceStatusConfig::with_defaults();
        let discover = || {
            let before = runs_started();
            let found: Vec<(String, CheckoutKind, Option<String>)> =
                discover_checkouts(&root, &config, None)
                    .into_iter()
                    .map(|(path, meta, _)| (path, meta.checkout_kind, meta.primary_repo))
                    .collect();
            (found, runs_started() - before)
        };
        let primary = ("app".to_string(), CheckoutKind::Primary, None);
        let linked = (
            "app/.worktrees/feat".to_string(),
            CheckoutKind::Linked,
            Some("app".to_string()),
        );
        assert_eq!(discover(), (vec![primary.clone()], 0), "never had one");
        git(&app, &["worktree", "add", "-q", ".worktrees/feat"]);
        assert_eq!(discover(), (vec![primary.clone(), linked], 1), "has one");
        git(&app, &["worktree", "remove", ".worktrees/feat"]);
        assert_eq!(discover(), (vec![primary.clone()], 0), "removed");
        fs::create_dir_all(app.join(".git/worktrees")).unwrap();
        assert_eq!(discover(), (vec![primary], 0), "empty directory");
        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod default_branch_tests {
    use super::*;
    use crate::testutil::{git, init_repo, unique_dir};

    #[test]
    fn the_default_branch_is_the_override_else_origin_head_else_unknown() {
        let root = unique_dir("ws-default-branch");
        init_repo(&root.join("app"));
        let meta = RepoCheckoutMeta {
            checkout_kind: CheckoutKind::Primary,
            primary_repo: None,
        };
        let default_of = |override_name: Option<&str>| {
            process_repo("app", &root, false, override_name, &meta)
                .expect("repo snapshot")
                .default_branch
        };
        assert_eq!(default_of(None), None, "no origin/HEAD: no guess");
        assert_eq!(default_of(Some("trunk")).as_deref(), Some("trunk"));

        let app = root.join("app");
        git(&app, &["update-ref", "refs/remotes/origin/develop", "HEAD"]);
        git(
            &app,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/develop",
            ],
        );
        assert_eq!(default_of(None).as_deref(), Some("develop"), "origin/HEAD");
        assert_eq!(
            default_of(Some("main")).as_deref(),
            Some("main"),
            "the override wins"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// The `d` switch target and the branch merge-into-default classifies
    /// against are the same branch, with or without `origin/HEAD`.
    #[test]
    fn the_switch_target_and_the_classification_default_agree() {
        let cases: [(&str, &[&[&str]], &str); 4] = [
            (
                "only master",
                &[&["branch", "-m", "main", "master"]],
                "master",
            ),
            (
                "only develop",
                &[&["branch", "-m", "main", "develop"]],
                "develop",
            ),
            ("main and develop", &[&["branch", "develop"]], "develop"),
            (
                "origin/HEAD set",
                &[
                    &["branch", "develop"],
                    &["update-ref", "refs/remotes/origin/main", "HEAD"],
                    &[
                        "symbolic-ref",
                        "refs/remotes/origin/HEAD",
                        "refs/remotes/origin/main",
                    ],
                ],
                "main",
            ),
        ];
        let meta = RepoCheckoutMeta {
            checkout_kind: CheckoutKind::Primary,
            primary_repo: None,
        };
        for (label, setup, expected) in cases {
            let root = unique_dir("ws-default-agree");
            let app = root.join("app");
            init_repo(&app);
            for args in setup {
                git(&app, args);
            }
            let switch_target = crate::git::get_default_branch(&app, None);
            let snap = process_repo("app", &root, false, None, &meta).expect("repo snapshot");
            let classified = snap
                .default_tip_ref
                .as_deref()
                .map(|tip| tip.strip_prefix("origin/").unwrap_or(tip).to_string());
            assert_eq!(switch_target.as_deref(), Some(expected), "{label}: switch");
            assert_eq!(classified, switch_target, "{label}: classification");
            let _ = fs::remove_dir_all(&root);
        }
    }
}
