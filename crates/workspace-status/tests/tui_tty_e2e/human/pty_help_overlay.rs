use crate::harness::{PtySession, COLS};
use crate::seed::daily_workspace;
use crate::support::{step_until_changed, WAIT};

/// Compact painted help text so wrapped description fragments rejoin.
fn help_compact(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Documented `?` overlay rows (`tui/help.rs` MOVE / GIT / VIEW).
///
/// Independent of `HELP_GROUPS` so a wrong overlay still fails.
const HELP_MOVE_ROWS: &[(&str, &str)] = &[
    ("j k", "down / up"),
    ("h l", "fold · pan lists/diff · Shift-←→ tree"),
    ("z", "toggle fold (instant; no-op on graph/diff)"),
    ("zz", "toggle subtree (no-op on graph/diff)"),
    ("gg G", "top / bottom of focused pane"),
    ("Home End", "top / bottom"),
    ("/", "search focused pane (Enter arms)"),
    ("n N", "next / prev match (after Enter)"),
    ("Ctrl-f", "search in files"),
];

/// Painted GIT rows. One `e E` tuple matches the overlay; split `e` / `E`
/// tuples used to pass because `"E"` is also inside `HEAD`.
const HELP_GIT_ROWS: &[(&str, &str)] = &[
    ("s", "stage scope"),
    ("S", "stash menu"),
    ("u", "unstage scope"),
    ("x", "revert (y/Y)"),
    ("e E", "open in editor · open in diff tool"),
    ("space", "mark file reviewed (eye)"),
    ("f", "fetch remotes"),
    ("p", "pull behind"),
    ("P", "push ahead/diverged/new"),
    ("d", "default branch"),
    ("b", "depth 0 picker · graph local/origin/*"),
    ("m", "graph merge into HEAD"),
    ("c", "create branch at graph commit (no checkout)"),
    ("W", "remove linked worktree"),
    ("r", "refresh now"),
    ("gx gc", "open branch PR · its CI"),
    ("a p D", "focused stash apply/pop/drop"),
];

const HELP_VIEW_ROWS: &[(&str, &str)] = &[
    ("i \\ M B", "inline / split · wrap · msg · blame"),
    ("< > |", "tree width · full width"),
    ("t", "flat / tree · Staged split"),
    (". *", "show / hide hidden · focus this feature"),
    ("Ctrl-o w", "full-file · keep hunk in view · whitespace"),
    ("o O", "focus branches / clear (graph · repo)"),
    ("PgUp PgDn", "page focused pane"),
    ("Ctrl-u Ctrl-d", "page focused ±5"),
    ("m", "mouse on/off (graph commit: merge)"),
    (";", "comment row/line · Ctrl-r resolves in box"),
    ("V", "highlight diff lines for ; / s / u / x / :"),
    ("y", "copy comments as markdown"),
    ("'", "copy entity reference"),
    (
        "Esc",
        "back / unfocus · right-click · never quit · dismiss failure",
    ),
    ("Enter dblclick", "focus right / drill"),
    (
        ": Ctrl-p F",
        "commands · :<n> go to line · go to file (> first switches)",
    ),
    ("?", "help"),
    ("Tab", "other pane"),
    ("q", "back · twice: quit"),
    ("Ctrl-c Ctrl-c", "quit (press twice)"),
];

/// Split the painted overlay into MOVE / GIT / VIEW columns.
///
/// The help dialog is centered with a two-column margin, so its inner
/// text starts at x = 4 and is `COLS - 8` wide. Columns are not even
/// (`help_column_widths` widens the long one), so each column starts at
/// its title icon (`{icon}  {title}`) on the header row. Footer and the
/// `ICONS` legend under the columns are excluded so neither leaks into
/// the keymap columns.
fn help_group_columns(screen: &str) -> Option<[String; 3]> {
    let lines: Vec<&str> = screen.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.contains("MOVE") && line.contains("GIT") && line.contains("VIEW"))?;
    let inner_w = (COLS as usize).saturating_sub(8);
    let header: Vec<char> = lines[start].chars().skip(4).take(inner_w).collect();
    let title_at = |title: &str| -> Option<usize> {
        let title: Vec<char> = title.chars().collect();
        header
            .windows(title.len())
            .position(|window| window == title.as_slice())
            .map(|at| at.saturating_sub(3))
    };
    let bounds = [0, title_at("GIT")?, title_at("VIEW")?, inner_w];
    let mut cols = [String::new(), String::new(), String::new()];
    for line in &lines[start..] {
        if line.contains("/ search help") || line.contains("Esc closes") {
            break;
        }
        let inner: Vec<char> = line.chars().skip(4).take(inner_w).collect();
        if inner.iter().collect::<String>().trim() == "ICONS" {
            break;
        }
        for (idx, col) in cols.iter_mut().enumerate() {
            let from = bounds[idx].min(inner.len());
            let to = bounds[idx + 1].min(inner.len());
            col.extend(inner[from..to].iter());
            col.push('\n');
        }
    }
    Some(cols)
}

/// Keys and description must sit as one painted row after wrap-rejoin.
/// Independent `contains` lets `"E"` pass via `HEAD` in `graph merge into HEAD`,
/// and lets split `(e)` / `(E)` tuples pass a combined `e E` description.
fn help_column_has_row(column: &str, keys: &str, desc: &str) -> bool {
    let compact = help_compact(column);
    let row = help_compact(&format!("{keys} {desc}"));
    compact.contains(&row)
}

fn help_version_lower_right(screen: &str) -> bool {
    let version = workspace_status::APP_VERSION;
    let Some(line) = screen.lines().rev().find(|line| line.contains(version)) else {
        return false;
    };
    let Some(idx) = line.rfind(version) else {
        return false;
    };
    line[idx + version.len()..]
        .chars()
        .all(|c| c.is_whitespace() || matches!(c, '│' | '╯' | '╮' | '┘' | '┐' | '║' | '┤'))
}

/// Full documented overlay: groups, key rows, footer, version.
///
/// A no-op (`? help` chrome only), MOVE/GIT/VIEW titles without rows, or
/// a clipped last GIT wrap must fail.
fn documented_help_overlay(screen: &str) -> bool {
    let Some(header) = screen
        .lines()
        .find(|line| line.contains("MOVE") && line.contains("GIT") && line.contains("VIEW"))
    else {
        return false;
    };
    let move_at = match header.find("MOVE") {
        Some(idx) => idx,
        None => return false,
    };
    let git_at = match header.find("GIT") {
        Some(idx) => idx,
        None => return false,
    };
    let view_at = match header.find("VIEW") {
        Some(idx) => idx,
        None => return false,
    };
    if !(move_at < git_at && git_at < view_at) {
        return false;
    }
    let Some([move_col, git_col, view_col]) = help_group_columns(screen) else {
        return false;
    };
    let move_c = help_compact(&move_col);
    let git_c = help_compact(&git_col);
    let view_c = help_compact(&view_col);
    if !move_c.contains("MOVE") || move_c.contains("GIT") || move_c.contains("VIEW") {
        return false;
    }
    if !git_c.contains("GIT") || git_c.contains("MOVE") || git_c.contains("VIEW") {
        return false;
    }
    if !view_c.contains("VIEW") || view_c.contains("MOVE") || view_c.contains("GIT") {
        return false;
    }
    if HELP_MOVE_ROWS
        .iter()
        .any(|(keys, desc)| !help_column_has_row(&move_col, keys, desc))
        || HELP_GIT_ROWS
            .iter()
            .any(|(keys, desc)| !help_column_has_row(&git_col, keys, desc))
        || HELP_VIEW_ROWS
            .iter()
            .any(|(keys, desc)| !help_column_has_row(&view_col, keys, desc))
    {
        return false;
    }
    // Group membership: page keys stay VIEW; git writes stay GIT.
    if move_c.contains("page focused pane")
        || move_c.contains("stage scope")
        || git_c.contains("down / up")
        || view_c.contains("stage scope")
        || view_c.contains("down / up")
        || view_c.contains("open in editor · open in diff tool")
    {
        return false;
    }
    // Themes are palette `Theme: …` rows; no help row (old `T` cycle theme)
    // names a theme key.
    if [&move_c, &git_c, &view_c]
        .iter()
        .any(|column| column.contains("theme"))
    {
        return false;
    }
    screen.contains("/ search help")
        && screen.contains("Esc closes")
        && !screen.contains("? help")
        && help_version_lower_right(screen)
}

/// Icon legend rows under the key columns, scrolled into view: title,
/// group headings, and catalog name + meaning (glyphs depend on the mode).
fn help_legend_top(screen: &str) -> bool {
    let compact = help_compact(screen);
    screen.lines().any(|line| line.contains("│ ICONS "))
        && compact.contains("Tree")
        && compact.contains("worktree Linked git worktree")
        && compact.contains("Workspace root")
}

/// The last legend rows (Chrome is last in the catalog) at the bottom.
fn help_legend_bottom(screen: &str) -> bool {
    let compact = help_compact(screen);
    compact.contains("Chrome")
        && compact.contains("rails Graph lanes from")
        && compact.contains("selection Selected row")
        && help_version_lower_right(screen)
}

/// `?` paints the documented MOVE / GIT / VIEW overlay on a live TTY, and
/// PgDn scrolls the `ICONS` legend under it into view.
///
/// Fail if `?` is a no-op, if the groups are wrong, if a documented key
/// row is missing (including a clipped last GIT wrap), if a row still names
/// a theme key (themes are palette rows, not `T`), or if the legend
/// is missing or cannot be scrolled to. Help `/` search and Enter-arm
/// stay on `pty_help_enter_does_not_arm_pane_search`.
#[test]
fn pty_help_overlay() {
    let (_root, workspace) = daily_workspace();
    let mut tui = PtySession::open(&workspace);
    tui.wait_contains("README.md", WAIT);
    tui.wait_pred(
        |screen| {
            screen.contains("? help")
                && screen.contains("README.md")
                && !screen.contains("MOVE")
                && !screen.contains("open in editor")
                && !screen.contains("/ search help")
        },
        "idle chrome shows ? help and the overlay is closed",
        WAIT,
    );

    tui.key('?');
    tui.wait_pred(
        documented_help_overlay,
        "documented MOVE / GIT / VIEW overlay (groups, key rows, footer, version)",
        WAIT,
    );

    assert!(
        !help_legend_bottom(&tui.screen()),
        "legend bottom must sit below the fold before PgDn:\n{}",
        tui.screen()
    );
    tui.page_down();
    tui.wait_pred(
        help_legend_top,
        "PgDn scrolls the ICONS legend title and Tree rows into view",
        WAIT,
    );
    // One PgDn at a time until the bottom shows. PgDn is a held
    // navigation key: the event loop drops queued copies of it
    // (`keep_held_nav_backlog` in `tui/event_pump.rs`), so a burst of presses
    // can count as one, so each PgDn waits for the help body to scroll
    // before the next. The loop stops on the bottom rows.
    for _ in 0..10 {
        if help_legend_bottom(&tui.screen()) {
            break;
        }
        step_until_changed(
            &mut tui,
            PtySession::page_down,
            str::to_string,
            |_| true,
            "PgDn scrolls the help body one page",
        );
    }
    tui.wait_pred(
        help_legend_bottom,
        "more PgDn reaches the Graph and Chrome legend rows",
        WAIT,
    );

    tui.esc();
    tui.wait_pred(
        |screen| {
            !screen.contains("MOVE")
                && !screen.contains("open in editor")
                && !screen.contains("/ search help")
                && screen.contains("? help")
                && screen.contains("README.md")
        },
        "Esc closes help and restores idle ? help chrome",
        WAIT,
    );
}
