use crate::harness::PtySession;
use crate::seed::daily_workspace;
use crate::support::{join_at_width, wait_join_at_width, WAIT};

/// Wait until the frame `cols` wide joins the panes at `join` (a tree of
/// `join + 1` columns).
fn wait_join(tui: &PtySession, cols: u16, join: u16, what: &str) {
    tui.wait_pred(
        |screen| join_at_width(screen, cols) == Some(join),
        what,
        WAIT,
    );
}

/// The tree pane keeps its share of the terminal width through resizes, and
/// `<` / `>` set the share.
///
/// A 160-column launch paints a 64-column tree (join at column 63), 40%.
/// The default share stops at 80 columns, so 220 columns paint 80. `>`
/// there adds round(5% of 220) = 11 columns: 91, a share of 41.4%. An
/// 80-column terminal then paints 33 columns, and 220 columns paint the 91
/// again. `<` takes the 11 columns away. Fail if a resize keeps the columns
/// instead of the share.
#[test]
fn pty_tree_keeps_its_share_on_resize() {
    let (_root, workspace) = daily_workspace();
    let mut tui = PtySession::open_size(&workspace, 160, 40);
    let launch = wait_join_at_width(&tui, 160, "160-col first paint with a tree/right join");
    assert_eq!(launch, 63, "a 64-col launch tree:\n{}", tui.screen());

    tui.resize(220, 40);
    let wide = wait_join_at_width(&tui, 220, "220-col repaint after the resize");
    assert_eq!(wide, 79, "the default share, capped:\n{}", tui.screen());

    tui.key('>');
    wait_join(
        &tui,
        220,
        90,
        "`>` at 220 cols widens the tree to 91 columns",
    );

    tui.resize(80, 40);
    wait_join(&tui, 80, 32, "80 cols paint the same share, 33 columns");

    tui.resize(220, 40);
    wait_join(&tui, 220, 90, "220 cols give the tree its 91 columns back");

    tui.key('<');
    wait_join(
        &tui,
        220,
        79,
        "`<` at 220 cols narrows the tree to 80 columns",
    );
}

/// A launch in a very wide terminal stops the tree at 80 columns (join
/// at column 79), not 40% of the terminal (120 columns at 300).
#[test]
fn pty_tree_launch_width_caps_at_eighty_columns() {
    let (_root, workspace) = daily_workspace();
    let tui = PtySession::open_size(&workspace, 300, 40);
    let join = wait_join_at_width(&tui, 300, "300-col first paint with a tree/right join");
    assert_eq!(join, 79, "an 80-col launch tree:\n{}", tui.screen());
}
