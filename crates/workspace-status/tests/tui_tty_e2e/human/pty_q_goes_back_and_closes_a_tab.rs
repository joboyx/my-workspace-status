use crate::harness::PtySession;
use crate::seed::compare_ahead_workspace;
use crate::support::{prove_keys_handled, screen_line_from_end, GIT_WAIT, Q_EXIT_PROMPT, WAIT};

const COMPARE_TAB: &str = "app ↔ origin/main";

/// The pinned chip at the end of the status row.
fn chip(screen: &str, want: &str) -> bool {
    screen_line_from_end(screen, 0).trim_end().ends_with(want)
}

/// One `q` on a compare tab: from the diff it goes to the file list, and
/// from the file list it closes the tab. The TUI keeps running and does not
/// ask to quit.
///
/// Fail if the first `q` closes the tab, if the second one leaves it, if
/// either quits or asks to quit, or if the footer does not say `q back` on
/// the tab and `q q quit` on the Workspace tab.
#[test]
fn pty_q_goes_back_and_closes_a_tab() {
    let (_root, workspace) = compare_ahead_workspace();
    let mut tui = PtySession::open(&workspace);
    tui.wait_contains("app", WAIT);
    tui.search("app");
    tui.key(':');
    tui.keys("vs default");
    tui.enter();
    tui.wait_contains(COMPARE_TAB, GIT_WAIT);
    tui.enter();
    tui.wait_pred(
        |screen| {
            screen.contains("COMMITTED") && screen.contains("← files") && chip(screen, "q   back")
        },
        "Enter moves the focus to the compare diff",
        WAIT,
    );

    tui.key('q');
    tui.wait_pred(
        |screen| !screen.contains("← files") && chip(screen, "q   back"),
        "q goes back to the file list",
        WAIT,
    );
    prove_keys_handled(&mut tui);
    let screen = tui.screen();
    assert!(screen.contains(COMPARE_TAB), "the tab stays:\n{screen}");

    tui.key('q');
    tui.wait_pred(
        |screen| !screen.contains(COMPARE_TAB) && screen.contains("# workspace"),
        "q on the file list closes the tab",
        WAIT,
    );
    let screen = tui.screen();
    assert!(!screen.contains(Q_EXIT_PROMPT), "{screen}");
    tui.assert_running("after q closed the tab");

    // The Workspace search that found `app` is still armed: `q` clears it.
    tui.key('q');
    tui.wait_pred(
        |screen| chip(screen, "q q   quit"),
        "the Workspace root offers `q q quit`",
        WAIT,
    );
    tui.quit_from_root(WAIT);
}
