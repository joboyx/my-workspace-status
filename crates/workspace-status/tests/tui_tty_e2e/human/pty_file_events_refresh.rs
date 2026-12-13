//! Automatic live refresh (`WS_STATUS_WATCH_MS` not set) with the real file
//! watcher.
//!
//! Every wait here is shorter than the safety check that would show the
//! same change with no file event, so only an event can pass the test.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::common::seed::{git, new_workspace, seed_repo};
use crate::harness::PtySession;
use crate::support::{right_pane, tree_cursor_on, tree_has, tree_has_branch, GIT_WAIT, WAIT};

/// Folder of `lib` that git ignores.
const IGNORED_DIR: &str = "ignored";
/// File of `app` that git ignores.
const IGNORED_FILE: &str = "out.log";

/// A TUI in automatic mode over `app` (dirty, focused) and the clean `docs`
/// and `lib`, with a log of every git process it starts.
struct Session {
    tui: PtySession,
    workspace: PathBuf,
    log: PathBuf,
}

impl Session {
    /// Open, and wait until the file watcher works.
    fn open(prefix: &str) -> Self {
        let (root, workspace) = new_workspace(prefix);
        seed_repo(&workspace, "app", "main", true);
        seed_repo(&workspace, "docs", "main", false);
        seed_repo(&workspace, "lib", "main", false);
        fs::write(workspace.join("app/.gitignore"), "out.log\n").unwrap();
        fs::write(workspace.join("app").join(IGNORED_FILE), "first line\n").unwrap();
        fs::write(workspace.join("lib/.gitignore"), "ignored/\n").unwrap();
        fs::create_dir(workspace.join("lib").join(IGNORED_DIR)).unwrap();
        fs::write(workspace.join("lib/guide.md"), "# guide\n").unwrap();
        git(&workspace.join("app"), &["add", ".gitignore"]);
        git(&workspace.join("lib"), &["add", ".gitignore", "guide.md"]);
        for repo in ["app", "lib"] {
            git(&workspace.join(repo), &["commit", "-q", "-m", "ignore"]);
        }

        let log = root.join("git.log");
        let shim = git_shim(&root, &log);
        let tui = PtySession::open_with_env(
            &workspace,
            &[
                ("WS_STATUS_WATCH_MS", ""),
                ("WORKSPACE_STATUS_GIT", shim.to_str().unwrap()),
            ],
        );
        tui.wait_pred(
            |screen| tree_cursor_on(screen, "README.md"),
            "first paint: the cursor is on app's README.md",
            WAIT,
        );
        let session = Self {
            tui,
            workspace,
            log,
        };
        // The launch checks `lib` once. The watcher's first message leads
        // to the second check, long before a safety check of a clean repo.
        session.wait_status_runs("lib", 2);
        session
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.workspace.join(rel)
    }

    /// Arguments of each git process in `repo`, oldest first.
    fn git_runs(&self, repo: &str) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter(|(dir, _)| Path::new(dir).ends_with(repo))
            .map(|(_, args)| args.to_string())
            .collect()
    }

    fn wait_status_runs(&self, repo: &str, count: usize) {
        let start = Instant::now();
        loop {
            let runs = self.git_runs(repo);
            if runs.iter().filter(|args| args.contains(" status ")).count() >= count {
                return;
            }
            assert!(
                start.elapsed() < GIT_WAIT,
                "timeout waiting for status run {count} in {repo}: {runs:#?}"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }
}

/// A git wrapper that adds `<folder>\t<arguments>` to `log` for each run.
fn git_shim(root: &Path, log: &Path) -> PathBuf {
    let shim = root.join("git-shim");
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\nprintf '%s\\t%s\\n' \"$(pwd)\" \"$*\" >> '{}'\nexec git \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    shim
}

#[test]
fn pty_file_events_show_an_outside_edit() {
    let session = Session::open("ws-tui-tty-events-edit");
    assert!(!tree_has(&session.tui.screen(), "guide.md"));
    fs::write(session.path("lib/guide.md"), "# edited outside\n").unwrap();
    session.tui.wait_pred(
        |screen| tree_has(screen, "guide.md"),
        "the edit in the clean repo lib shows",
        GIT_WAIT,
    );
}

#[test]
fn pty_file_events_show_an_outside_commit() {
    let session = Session::open("ws-tui-tty-events-commit");
    let app = session.path("app");
    assert!(tree_has(&session.tui.screen(), "README.md"));
    git(&app, &["commit", "-q", "-a", "-m", "commit made outside"]);
    session.tui.wait_pred(
        |screen| !tree_has(screen, "README.md") && tree_has(screen, "all current"),
        "the commit in app takes its only change off the tree",
        GIT_WAIT,
    );
}

#[test]
fn pty_file_events_show_an_outside_branch_switch() {
    let session = Session::open("ws-tui-tty-events-branch");
    assert!(!tree_has_branch(&session.tui.screen(), "feature/outside"));
    git(
        &session.path("lib"),
        &["checkout", "-q", "-b", "feature/outside"],
    );
    session.tui.wait_pred(
        |screen| tree_has_branch(screen, "feature/outside"),
        "the new branch of the clean repo lib shows",
        GIT_WAIT,
    );
}

#[test]
fn pty_file_events_show_a_new_repo() {
    let session = Session::open("ws-tui-tty-events-new-repo");
    assert!(!tree_has(&session.tui.screen(), "late"));
    seed_repo(&session.workspace, "late", "main", true);
    session.tui.wait_pred(
        |screen| tree_has(screen, "late"),
        "the repo made after launch shows",
        GIT_WAIT,
    );
}

/// A write into an ignored folder is no reason to run git.
#[test]
fn pty_file_events_start_no_git_for_an_ignored_write() {
    let session = Session::open("ws-tui-tty-events-ignored");
    let before = session.git_runs("lib");
    for n in 0..20 {
        let file = format!("lib/{IGNORED_DIR}/{n}.txt");
        fs::write(session.path(&file), "ignored\n").unwrap();
    }
    // A later change elsewhere: when it shows, a check that the ignored
    // writes led to would be over.
    fs::write(session.path("docs/later.txt"), "counted\n").unwrap();
    session.tui.wait_pred(
        |screen| tree_has(screen, "later.txt"),
        "the new file in docs shows",
        GIT_WAIT,
    );
    let after = session.git_runs("lib");
    assert_eq!(after[before.len()..], [] as [String; 0], "git runs in lib");
}

/// The file that the Explorer shows reloads also when git ignores it.
#[test]
fn pty_file_events_reload_an_ignored_file_in_the_explorer() {
    let mut session = Session::open("ws-tui-tty-events-explorer");
    session.tui.key('-');
    session.tui.wait_pred(
        |screen| tree_cursor_on(screen, "README.md") && tree_has(screen, IGNORED_FILE),
        "`-` opens the Explorer of app on README.md",
        GIT_WAIT,
    );
    session.tui.key('k');
    session.tui.wait_pred(
        |screen| tree_cursor_on(screen, IGNORED_FILE) && right_pane(screen).contains("first line"),
        "`k` moves to the ignored file and shows it",
        GIT_WAIT,
    );
    fs::write(
        session.path("app").join(IGNORED_FILE),
        "first line\nsecond line\n",
    )
    .unwrap();
    session.tui.wait_pred(
        |screen| right_pane(screen).contains("second line"),
        "the line added outside shows without `r`",
        GIT_WAIT,
    );
}
