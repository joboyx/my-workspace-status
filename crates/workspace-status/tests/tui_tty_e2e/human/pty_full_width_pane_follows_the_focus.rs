use crate::harness::PtySession;
use crate::seed::daily_workspace;
use crate::support::{join_at_width, wait_join_at_width, WAIT};

const COLS: u16 = 160;

/// True when the frame shows one pane, titled `title`, across the whole
/// width, and the status row says so.
fn one_pane(screen: &str, title: &str) -> bool {
    join_at_width(screen, COLS).is_none()
        && screen.contains(" full width ")
        && screen.lines().any(|line| {
            line.starts_with(&format!("┌{title}─"))
                && line.ends_with('┐')
                && line.chars().count() == usize::from(COLS)
        })
}

/// `|` gives the focused pane the full width, and the shown pane follows
/// the focus: Tab shows the diff, Esc shows the tree. A second `|` brings
/// the split back where it was, and `>` ends a full-width pane too. `n` of a
/// tree search shows the tree from a full-width diff.
///
/// Fail if `|` does nothing, if a focus change leaves the hidden pane
/// focused, if the split comes back at another width, or if `n` moves the
/// cursor of a hidden tree.
#[test]
fn pty_full_width_pane_follows_the_focus() {
    let (_root, workspace) = daily_workspace();
    let mut tui = PtySession::open_size(&workspace, COLS, 40);
    let split = wait_join_at_width(&tui, COLS, "first paint with a tree/right join");

    tui.key('|');
    tui.wait_pred(|s| one_pane(s, "tree"), "`|` shows the tree alone", WAIT);
    tui.key('\t');
    tui.wait_pred(|s| one_pane(s, "diff"), "Tab shows the diff alone", WAIT);
    tui.key('\x1b');
    tui.wait_pred(|s| one_pane(s, "tree"), "Esc shows the tree again", WAIT);

    tui.key('|');
    tui.wait_pred(
        |s| join_at_width(s, COLS) == Some(split) && !s.contains(" full width "),
        "`|` brings the split back at its width",
        WAIT,
    );

    tui.key('|');
    tui.wait_pred(|s| one_pane(s, "tree"), "`|` again", WAIT);
    tui.key('>');
    tui.wait_pred(
        |s| join_at_width(s, COLS) == Some(split + 8),
        "`>` ends full width and widens the tree by 5%",
        WAIT,
    );

    // `n` steps the tree search, so the tree shows, not the diff it leaves.
    tui.search("readme");
    tui.key('|');
    tui.wait_pred(|s| one_pane(s, "tree"), "the searched tree alone", WAIT);
    tui.key('\t');
    tui.wait_pred(|s| one_pane(s, "diff"), "Tab shows the diff", WAIT);
    tui.key('n');
    tui.wait_pred(|s| one_pane(s, "tree"), "`n` shows the tree", WAIT);
}
