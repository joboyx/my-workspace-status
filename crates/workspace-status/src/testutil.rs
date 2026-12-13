//! Shared fixtures for this crate's inline unit tests: git fixtures, and
//! snapshot / app-state fixtures.
//!
//! Integration tests under `tests/` use `tests/common/seed.rs`. Inline
//! `#[cfg(test)]` modules cannot reach that file, so each one used to carry
//! its own `git_env` / `git` / `init_repo` copy — five `git_env` variants
//! and fifteen copies of the same init block. This module is the one place
//! those live for `src/`.
//!
//! The snapshot fixtures ([`repo_snapshot`], [`repo`]) are where a test
//! builds a [`RepoSnapshot`] row from scratch: tests set only the fields they
//! care about, so a new field means one edit here, not one per test module.
//! The app-state fixtures ([`app_state`], [`app_state_ascii`],
//! [`app_state_of`], [`focus_state`]) build an [`AppState`] over those
//! rows, and [`launch_settings`] points a real launch at temp stores;
//! [`put_cursor`], [`row_ids`], [`saved_focus`], and [`paint`] read or
//! drive one.
//!
//! [`panic_hook_lock`] serializes the tests that touch the process-wide
//! panic hook or let a worker job panic.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

use crate::git::git_binary;
use crate::snapshot::{
    build_workspace_snapshot, CheckoutKind, FileChange, RepoSnapshot, SyncStatus, WorkspaceSnapshot,
};
use crate::tui::AppState;

// ---------------------------------------------------------------------------
// Process-wide panic hook
// ---------------------------------------------------------------------------

/// Serializes the tests that touch the process-wide panic state: the tests
/// that install the TUI panic hook and set the terminal set-up flag, and
/// the tests that let a worker job panic under `run_job`. While a hook
/// test runs, the hook adds the panic location to a worker panic message,
/// so a worker-panic test that ran at the same time would see other text.
static PANIC_HOOK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Hold [`PANIC_HOOK_LOCK`] for the rest of the test. A test that failed
/// while it held the lock does not block the others.
pub fn panic_hook_lock() -> std::sync::MutexGuard<'static, ()> {
    PANIC_HOOK_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Snapshot and app-state fixtures
// ---------------------------------------------------------------------------

/// A stash entry named `stash_ref` with a made-up commit id derived from
/// that name, for tests that never run git.
pub fn stash_target(stash_ref: &str) -> crate::git::StashTarget {
    crate::git::StashTarget {
        stash_ref: stash_ref.to_string(),
        sha: format!("sha-of-{stash_ref}"),
    }
}

/// A clean primary checkout named `name` on `main` with no upstream.
///
/// This is the only test code that lists every [`RepoSnapshot`] field. Tests
/// set what they care about with struct update syntax:
/// `RepoSnapshot { branch: "feat".into(), ..repo_snapshot("app") }`.
pub fn repo_snapshot(name: &str) -> RepoSnapshot {
    RepoSnapshot {
        repo: name.to_string(),
        branch: "main".to_string(),
        sync_status: SyncStatus::NoUpstream,
        sync_note: String::new(),
        upstream_rewrite: None,
        fetch_error: None,
        head: String::new(),
        has_unstaged: false,
        has_staged: false,
        has_untracked: false,
        changes: Vec::new(),
        checkout_kind: CheckoutKind::Primary,
        primary_repo: None,
        merged_into_default: None,
        default_branch_override: None,
        default_tip_ref: None,
        default_branch: None,
        local_branches: Vec::new(),
    }
}

/// [`repo_snapshot`] for a primary checkout at `path` on `branch`.
pub fn on_branch(path: &str, branch: &str) -> RepoSnapshot {
    RepoSnapshot {
        branch: branch.to_string(),
        ..repo_snapshot(path)
    }
}

/// [`repo_snapshot`] for a linked worktree of `primary` at `path` on
/// `branch`.
pub fn linked_checkout(path: &str, primary: &str, branch: &str) -> RepoSnapshot {
    RepoSnapshot {
        branch: branch.to_string(),
        checkout_kind: CheckoutKind::Linked,
        primary_repo: Some(primary.to_string()),
        ..repo_snapshot(path)
    }
}

/// The focus demo workspace: `app` (clean, on `main`) with linked worktrees
/// `app/.worktrees/abc-123` on `feature/ABC-123-invoice-export` and
/// `app/.worktrees/login` on `feature/login`; `services/api` on
/// `feature/abc-123-api`; clean `lib`; dirty `notes` ([`repo`]).
pub fn focus_workspace_repos() -> Vec<RepoSnapshot> {
    vec![
        repo_snapshot("app"),
        linked_checkout(
            "app/.worktrees/abc-123",
            "app",
            "feature/ABC-123-invoice-export",
        ),
        linked_checkout("app/.worktrees/login", "app", "feature/login"),
        on_branch("services/api", "feature/abc-123-api"),
        repo("lib", false),
        repo("notes", true),
    ]
}

/// One unstaged `M` edit of `path` (not staged, not untracked, no rename).
pub fn unstaged_change(path: &str) -> FileChange {
    FileChange {
        path: path.to_string(),
        staged_status: None,
        unstaged_status: Some("M".to_string()),
        untracked: false,
        old_path: None,
    }
}

/// [`repo_snapshot`] for `name`; when `dirty`, it also has an unstaged
/// `README.md` edit ([`unstaged_change`]) and `has_unstaged` set.
pub fn repo(name: &str, dirty: bool) -> RepoSnapshot {
    if !dirty {
        return repo_snapshot(name);
    }
    RepoSnapshot {
        has_unstaged: true,
        changes: vec![unstaged_change("README.md")],
        ..repo_snapshot(name)
    }
}

/// Test [`AppState`] over `repos`: cwd `/tmp`, ASCII glyphs, and the
/// workspace snapshot with no hidden paths, hidden repos off, no filter.
pub fn app_state(repos: &[RepoSnapshot]) -> AppState {
    app_state_ascii(repos, true)
}

/// Same as [`app_state`], but the caller picks the glyph set: `ascii` is
/// the third argument of [`AppState::new`] (`true` for ASCII glyphs).
pub fn app_state_ascii(repos: &[RepoSnapshot], ascii: bool) -> AppState {
    AppState::new(
        PathBuf::from("/tmp"),
        build_workspace_snapshot(repos, &[], false, &[]),
        ascii,
    )
}

/// Test [`AppState`] over a custom `snapshot` (hidden paths, show-hidden,
/// filters): cwd `/tmp`, ASCII glyphs.
pub fn app_state_of(snapshot: WorkspaceSnapshot) -> AppState {
    AppState::new(PathBuf::from("/tmp"), snapshot, true)
}

/// Test [`AppState`] over the focus demo workspace
/// ([`focus_workspace_repos`]).
pub fn focus_state() -> AppState {
    app_state(&focus_workspace_repos())
}

/// Put the cursor of `app` on the tree row `id`. Panics with the row ids
/// when no row has that id.
pub fn put_cursor(app: &mut AppState, id: &str) {
    app.cursor = app
        .rows
        .iter()
        .position(|row| row.id == id)
        .unwrap_or_else(|| panic!("missing row {id}: {:?}", row_ids(app)));
}

/// Ids of the visible tree rows of `app`, top to bottom.
pub fn row_ids(app: &AppState) -> Vec<&str> {
    app.rows.iter().map(|row| row.id.as_str()).collect()
}

/// The focus query the UI-state file of `app` holds for its workspace
/// root, or `None` with no saved entry.
pub fn saved_focus(app: &AppState) -> Option<String> {
    crate::tui::ui_state_store::load_tree_focus(
        &app.ui_store_path,
        &crate::tui::workspace_store_id(&app.cwd),
    )
}

/// Launch settings with no config file and the viewed, comment, and
/// UI-state stores in `dir` (`viewed.json`, `comments.json`,
/// `ui-state.json`), so an [`AppState::launch`] reads and writes only
/// there.
pub fn launch_settings(dir: &Path) -> crate::settings::Settings {
    let (viewed, comments, ui) = (
        dir.join("viewed.json").display().to_string(),
        dir.join("comments.json").display().to_string(),
        dir.join("ui-state.json").display().to_string(),
    );
    crate::settings::Settings::resolve(&Default::default(), |key| match key {
        "WS_STATUS_VIEWED_STORE" => Some(viewed.clone()),
        "WS_STATUS_COMMENT_STORE" => Some(comments.clone()),
        "WS_STATUS_UI_STORE" => Some(ui.clone()),
        _ => None,
    })
}

/// Paint `app` on a `cols` × 30 test terminal; the painted buffer.
pub fn paint(app: &mut AppState, cols: u16) -> ratatui::buffer::Buffer {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(cols, 30)).unwrap();
    terminal.draw(|frame| crate::tui::draw(frame, app)).unwrap();
    terminal.backend().buffer().clone()
}

// ---------------------------------------------------------------------------
// Key event fixtures
// ---------------------------------------------------------------------------

/// A press of `code` with no modifiers.
pub fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// A press of `code` with Ctrl.
pub fn ctrl(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::CONTROL))
}

// ---------------------------------------------------------------------------
// Git fixtures
// ---------------------------------------------------------------------------

/// Deterministic author / committer plus config isolation.
///
/// `GIT_CONFIG_GLOBAL` / `GIT_CONFIG_NOSYSTEM` keep a developer's own
/// `init.defaultBranch`, hooks, and aliases out of fixture repos.
pub fn git_env() -> Vec<(&'static str, &'static str)> {
    vec![
        ("GIT_AUTHOR_NAME", "workspace-status test"),
        ("GIT_AUTHOR_EMAIL", "workspace-status-test@example.invalid"),
        ("GIT_COMMITTER_NAME", "workspace-status test"),
        (
            "GIT_COMMITTER_EMAIL",
            "workspace-status-test@example.invalid",
        ),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
    ]
}

/// Run `git` in `cwd` with [`git_env`]. Panics on a non-zero exit.
pub fn git(cwd: &Path, args: &[&str]) {
    let mut cmd = Command::new(git_binary());
    cmd.args(args).current_dir(cwd);
    for (k, v) in git_env() {
        cmd.env(k, v);
    }
    let status = cmd.status().expect("git runs");
    assert!(status.success(), "git {args:?} in {}", cwd.display());
}

/// `git init -b main` in `dir`, creating it when missing.
///
/// `git init -b` needs git 2.28 (2020). The checkout fallback keeps older
/// hosts working; it is a no-op on any supported CI image.
///
/// Identity is written into the repo's own config, not left to [`git_env`].
/// The env vars only reach commands this module spawns, and these fixtures
/// exist to drive production code — `merge_into_head`, `stash_push`, and the
/// rest spawn their own git with no such env. Without a repo-local identity
/// they fail with `empty ident name` on any host that has no global
/// `user.email`, which is every clean CI runner.
pub fn init_repo_empty(dir: &Path) {
    fs::create_dir_all(dir).expect("create fixture dir");
    let mut cmd = Command::new(git_binary());
    cmd.args(["init", "-q", "-b", "main"]).current_dir(dir);
    for (k, v) in git_env() {
        cmd.env(k, v);
    }
    let born_on_main = cmd.status().map(|s| s.success()).unwrap_or(false);
    if !born_on_main {
        git(dir, &["init", "-q"]);
        git(dir, &["checkout", "-q", "-b", "main"]);
    }
    git(dir, &["config", "user.name", "workspace-status test"]);
    git(
        dir,
        &[
            "config",
            "user.email",
            "workspace-status-test@example.invalid",
        ],
    );
}

/// [`init_repo_empty`] plus a committed `README.md` on `main`.
pub fn init_repo(dir: &Path) {
    init_repo_empty(dir);
    fs::write(dir.join("README.md"), "# seed\n").expect("write seed README");
    git(dir, &["add", "README.md"]);
    git(dir, &["commit", "-q", "-m", "seed"]);
}

/// Commit one file `name` in `dir`. Its content and the commit message are
/// the name.
pub fn commit(dir: &Path, name: &str) {
    fs::write(dir.join(name), name).expect("write fixture file");
    git(dir, &["add", name]);
    git(dir, &["commit", "-q", "-m", name]);
}

/// A unique temp path for `prefix`. Not created.
///
/// Process id plus a counter keeps parallel test threads apart; the
/// timestamp keeps reruns apart.
pub fn unique_dir(prefix: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after epoch")
        .as_nanos();
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "{prefix}-{pid}-{nanos}-{seq}",
        pid = std::process::id()
    ))
}

/// `unix_path` (`/opt/git`) as an absolute path on this host: on Windows a
/// path with no drive is relative, so it gets one there.
pub fn abs_path(unix_path: &str) -> String {
    if cfg!(windows) {
        format!("C:{unix_path}")
    } else {
        unix_path.to_string()
    }
}

/// The instant `ago` before now, for a test about something that happened
/// earlier.
///
/// `Instant::now() - ago` panics on Windows while the host has been up for
/// less than `ago`, because the clock counts from boot. This waits until the
/// clock has room instead, so keep `ago` to seconds. For a longer age, land
/// the event at now and draw a later frame ([`crate::tui::AppState`]'s
/// `frame_now`).
pub fn instant_ago(ago: Duration) -> Instant {
    loop {
        if let Some(at) = Instant::now().checked_sub(ago) {
            return at;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The argument that ends a [`write_sh_script`] script before its body.
#[cfg(target_os = "macos")]
const SH_SCRIPT_WARM_UP: &str = "--warm-up";

/// Writes `path` as an executable `/bin/sh` script that runs `body`.
///
/// On macOS the first exec of a new executable file waits for a system
/// security check, and the system checks one file at a time. With many tests
/// starting new scripts at once, a script can take seconds to start, so a
/// test that runs it under a short time limit fails. On macOS this function
/// therefore runs the script once with no time limit, as
/// `<path> --warm-up`. A first line ends that run before `body`, so `body`
/// has no side effects from it. Elsewhere the script is only `body`.
#[cfg(unix)]
pub fn write_sh_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    #[cfg(target_os = "macos")]
    let guard = format!("if [ \"$1\" = {SH_SCRIPT_WARM_UP} ]; then exit 0; fi\n");
    #[cfg(not(target_os = "macos"))]
    let guard = "";
    fs::write(path, format!("#!/bin/sh\n{guard}{body}\n")).expect("write script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("make script executable");
    #[cfg(target_os = "macos")]
    {
        let status = Command::new(path)
            .arg(SH_SCRIPT_WARM_UP)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("warm up script");
        assert!(status.success(), "warm-up run of {path:?}: {status}");
    }
}

/// What the checkout under test holds when the maintainer force-pushes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RewriteKind {
    /// Nothing of yours: the checkout only holds the dropped bot commits.
    Dropped,
    /// One commit of yours sits on top of the dropped bot commits.
    YourCommit,
    /// Normal divergence: your commit, and `main` moved on without a rewrite.
    NormalDivergence,
}

/// A bare remote, a maintainer clone, and a checkout after the maintainer
/// force-pushed `main`. Built by [`upstream_rewrite_fixture`].
pub struct RewriteFixture {
    /// Directory that holds every repo of the fixture. Removed on drop.
    pub root: PathBuf,
    /// The checkout under test, on `main` tracking `origin/main`, fetched.
    pub checkout: PathBuf,
    /// Tip of the checkout's `main` before the fetch, with your commit when any.
    pub local_tip: String,
    /// The base commit both histories share.
    pub base: String,
    /// The first bot commit on top of `base` (the old remote history).
    pub bot1: String,
    /// The remote tip after the push (`origin/main`).
    pub upstream_tip: String,
}

impl Drop for RewriteFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Commit one file in `dir` and return the new `HEAD`.
fn commit_file_at(dir: &Path, name: &str, msg: &str) -> String {
    fs::write(dir.join(name), format!("{name}\n")).expect("write fixture file");
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
    head_sha(dir)
}

/// Full `HEAD` sha of the repo at `dir`.
fn head_sha(dir: &Path) -> String {
    let out = Command::new(git_binary())
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .output()
        .expect("git rev-parse runs");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Clone a non-empty `remote` into `root/<name>` with a repo-local identity.
fn clone_with_identity(root: &Path, remote: &Path, name: &str) -> PathBuf {
    git(
        root,
        &["clone", "-q", remote.to_str().expect("utf8 path"), name],
    );
    let dir = root.join(name);
    git(&dir, &["config", "user.name", "workspace-status test"]);
    git(
        &dir,
        &[
            "config",
            "user.email",
            "workspace-status-test@example.invalid",
        ],
    );
    dir
}

/// An upstream repo and a clone that tracks it, for pull tests.
///
/// Returns `(root, up, down)`. `up` is an [`init_repo`] repo at `root/up`.
/// `down` is its clone at `root/down`, on `main` tracking `origin/main`,
/// with a repo-local identity. The caller removes `root`.
pub fn pull_fixture(prefix: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = unique_dir(prefix);
    let up = root.join("up");
    init_repo(&up);
    let down = clone_with_identity(&root, &up, "down");
    (root, up, down)
}

/// Build the "a maintainer force-pushed `main` and dropped bot commits" story.
///
/// A bare remote gets a base commit and two bot commits from a maintainer
/// clone. The checkout under test clones them. Then the maintainer drops the
/// bot commits (`reset --hard HEAD~2`), commits a release commit, and runs
/// `push --force`. The checkout fetches, so `origin/main` and its reflog show
/// the rewrite. `kind` picks what the checkout holds, see [`RewriteKind`].
pub fn upstream_rewrite_fixture(kind: RewriteKind) -> RewriteFixture {
    let root = unique_dir("ws-rewrite");
    fs::create_dir_all(&root).expect("create fixture root");
    let remote = root.join("remote.git");
    git(
        &root,
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            remote.to_str().unwrap(),
        ],
    );
    // `git clone` of an empty remote warns; build the maintainer repo by init.
    let maint = root.join("maint");
    init_repo_empty(&maint);
    git(
        &maint,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    let base = commit_file_at(&maint, "base.txt", "base");
    let bot1 = commit_file_at(&maint, "bot1.txt", "chore(deps): bot bump 1");
    commit_file_at(&maint, "bot2.txt", "chore(deps): bot bump 2");
    git(&maint, &["push", "-q", "-u", "origin", "main"]);
    let checkout = clone_with_identity(&root, &remote, "checkout");

    if kind != RewriteKind::Dropped {
        commit_file_at(&checkout, "mine.txt", "feat: mine");
    }
    let local_tip = head_sha(&checkout);

    if kind == RewriteKind::NormalDivergence {
        commit_file_at(&maint, "up.txt", "feat: upstream");
        git(&maint, &["push", "-q", "origin", "main"]);
    } else {
        git(&maint, &["reset", "-q", "--hard", "HEAD~2"]);
        commit_file_at(&maint, "release.txt", "chore(release): 1.0.0");
        git(&maint, &["push", "-q", "--force", "origin", "main"]);
    }
    let upstream_tip = head_sha(&maint);
    git(&checkout, &["fetch", "-q"]);

    RewriteFixture {
        root,
        checkout,
        local_tip,
        base,
        bot1,
        upstream_tip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Back-to-back calls never repeat a name, even on a clock that ticks
    /// in microseconds (macOS): the counter keeps them apart.
    #[test]
    fn unique_dir_never_repeats_a_name_back_to_back() {
        let names: std::collections::HashSet<PathBuf> =
            (0..2_000).map(|_| unique_dir("ws-unique")).collect();
        assert_eq!(names.len(), 2_000);
    }

    #[test]
    fn instant_ago_is_at_least_that_long_ago() {
        let ago = Duration::from_millis(250);
        assert!(instant_ago(ago).elapsed() >= ago);
    }

    #[test]
    fn abs_path_is_absolute_on_this_host_and_keeps_its_tail() {
        let path = abs_path("/opt/git");
        assert!(Path::new(&path).is_absolute(), "{path}");
        assert!(path.ends_with("/opt/git"), "{path}");
    }

    #[test]
    fn repo_snapshot_is_a_clean_primary_checkout_on_main_with_no_upstream() {
        let snap = repo_snapshot("app");
        assert_eq!(snap.repo, "app");
        assert_eq!(snap.branch, "main");
        assert_eq!(snap.sync_status, SyncStatus::NoUpstream);
        assert_eq!(snap.sync_note, "");
        assert!(snap.upstream_rewrite.is_none());
        assert_eq!(snap.head, "");
        assert!(!snap.has_unstaged);
        assert!(!snap.has_staged);
        assert!(!snap.has_untracked);
        assert!(snap.changes.is_empty());
        assert_eq!(snap.checkout_kind, CheckoutKind::Primary);
        assert_eq!(snap.primary_repo, None);
        assert_eq!(snap.merged_into_default, None);
        assert_eq!(snap.default_branch_override, None);
        assert_eq!(snap.default_tip_ref, None);
        assert_eq!(snap.default_branch, None);
        assert!(snap.local_branches.is_empty());
    }

    #[test]
    fn dirty_repo_has_one_unstaged_readme_edit() {
        let snap = repo("app", true);
        assert_eq!(snap.repo, "app");
        assert_eq!(snap.branch, "main");
        assert!(snap.has_unstaged);
        assert!(!snap.has_staged);
        assert!(!snap.has_untracked);
        assert_eq!(
            snap.changes,
            vec![FileChange {
                path: "README.md".to_string(),
                staged_status: None,
                unstaged_status: Some("M".to_string()),
                untracked: false,
                old_path: None,
            }]
        );
    }
}
