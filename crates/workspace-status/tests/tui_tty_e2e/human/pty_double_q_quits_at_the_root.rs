use crate::harness::PtySession;
use crate::seed::daily_workspace;
use crate::support::{
    screen_line_from_end, send_gesture, tree_cursor_on, tree_has, Q_EXIT_PROMPT, WAIT,
};

/// Idle Workspace tab with the tree focused: the footer offers `q q quit`
/// and no quit prompt shows.
fn root(screen: &str) -> bool {
    tree_has(screen, "README.md")
        && screen.contains("UNSTAGED")
        && screen_line_from_end(screen, 0)
            .trim_end()
            .ends_with("q q   quit")
        && !screen.contains(Q_EXIT_PROMPT)
}

/// The prompt has its own row between the breadcrumb and the status row.
fn asked(screen: &str) -> bool {
    screen_line_from_end(screen, 1).trim() == Q_EXIT_PROMPT && tree_has(screen, "README.md")
}

/// At the root the first `q` asks, any other key takes the question back
/// and does its own job, and `q` twice quits.
///
/// Fail if one `q` quits, if the prompt stays after `j` or `j` does not
/// move, or if two `q` do not end the process with status 0. The Ctrl-c
/// prompt must never paint. The last two `q` go in one write, so they stay
/// inside the 2 s window on a slow machine.
#[test]
fn pty_double_q_quits_at_the_root() {
    let (_root, workspace) = daily_workspace();
    let mut tui = PtySession::open(&workspace);
    tui.wait_pred(root, "first paint: `q q quit`, no prompt", WAIT);

    tui.key('q');
    tui.wait_pred(asked, "the first q asks", WAIT);
    tui.assert_running("after one q at the root");

    tui.key('j');
    tui.wait_pred(
        |screen| {
            !screen.contains(Q_EXIT_PROMPT)
                && tree_has(screen, "README.md")
                && !tree_cursor_on(screen, "README.md")
        },
        "j clears the prompt and moves the cursor off README",
        WAIT,
    );
    tui.assert_running("after q, j");

    send_gesture(&mut tui, &["q", "q"]);
    tui.wait_exit_without("Press Ctrl-c again to exit", WAIT);
}
