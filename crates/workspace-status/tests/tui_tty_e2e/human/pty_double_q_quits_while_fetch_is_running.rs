use crate::seed::unfetched_behind_workspace;
use crate::slow_git::{open_with_slow_git, wait_slow_git_started, SlowFetchPullGit};
use crate::support::{crumb_row, send_gesture, tree_has, WAIT};

/// Idle first paint: workspace chrome, no Ctrl+C quit prompt.
fn idle_tui_ready_for_fetch(screen: &str) -> bool {
    tree_has(screen, "# workspace")
        && tree_has(screen, "No updates")
        && screen.contains(" tree")
        && screen.contains("? help")
        && !screen.contains("Press Ctrl-c again to exit")
        && !screen.contains("MOVE")
}

/// `q` twice quits while a slow fetch is still running.
///
/// The quit must not wait for the git child and must not panic. Live PTY:
/// workspace `f` starts a slow fetch, then two `q` arrive in one write. A
/// hang or a non-zero exit is red. The Ctrl+C prompt must never paint.
/// `pty_double_q_quits_at_the_root` proves that one `q` only asks.
#[test]
fn pty_double_q_quits_while_fetch_is_running() {
    let (_root, workspace) = unfetched_behind_workspace();
    let slow = SlowFetchPullGit::install(&workspace);
    let mut tui = open_with_slow_git(&workspace, &slow);
    tui.wait_pred(
        idle_tui_ready_for_fetch,
        "first paint: workspace chrome, no Ctrl+C quit prompt",
        WAIT,
    );

    tui.key('f');
    wait_slow_git_started(&slow, || tui.screen(), WAIT);
    // The wrapper starts before the occupy paint lands: wait for the paint.
    // "Fetching" shows only while the slow fetch holds the occupy.
    tui.wait_pred(
        |screen| crumb_row(screen).contains("Fetching") || screen.contains("Fetching"),
        "q must be pressed during occupy: Fetching paints",
        WAIT,
    );

    send_gesture(&mut tui, &["q", "q"]);
    tui.wait_exit_without("Press Ctrl-c again to exit", WAIT);
}
