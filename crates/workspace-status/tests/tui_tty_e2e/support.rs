//! Shared WAIT, tree, and crumb helpers for human-path TTY e2e.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::harness::{left_tree, tree_row_containing, PtySession};
use crate::seed::{REGIONS_ALPHA, REGIONS_OMEGA};

pub const WAIT: Duration = Duration::from_secs(12);

/// Quit prompt after the first `q` at the root (`tui/ctrl_c_exit.rs`).
pub const Q_EXIT_PROMPT: &str = "press q again to quit";

/// Compare-tab close control as painted: brackets around U+2717 (ballot x).
/// One terminal cell per char.
pub const TAB_CLOSE: &str = "[\u{2717}]";

pub const GIT_WAIT: Duration = Duration::from_secs(20);

/// Settle pause of the Linux-only desktop e2e.
#[cfg(target_os = "linux")]
pub const SETTLE_MS: u64 = 200;

pub fn tree_line_containing(screen: &str, needle: &str) -> Option<String> {
    left_tree(screen)
        .lines()
        .find(|line| line.contains(needle))
        .map(str::to_string)
}

/// ASCII linked-worktree kind icon `L` immediately before `name`.
///
/// Trailing sync / counts stay to the right of the name. A trailing `L`
/// after `name` fails.
pub fn tree_line_has_leading_worktree_icon(line: &str, name: &str) -> bool {
    let Some(icon) = line.find('L') else {
        return false;
    };
    let Some(at) = line.find(name) else {
        return false;
    };
    icon < at && !line[at + name.len()..].contains('L')
}

/// Cells after `README.md` on the left-tree file row (trailing chrome).
pub fn after_readme_name(screen: &str) -> Option<String> {
    let line = tree_line_containing(screen, "README.md")?;
    let at = line.find("README.md")?;
    Some(line[at + "README.md".len()..].to_string())
}

/// Trailing ASCII reviewed `*` after `README.md` on the left-tree file row.
///
/// The glyph is right-aligned before the status badge. A `*` elsewhere on
/// the row (or a full-screen substring) must not pass. `UNSTAGED` contains
/// the letters `STAGED`, so the badge on this row is the stage oracle.
pub fn readme_row_reviewed(screen: &str) -> bool {
    after_readme_name(screen)
        .is_some_and(|after| after.contains('*') && after.contains('M') && !after.contains('S'))
}

pub fn readme_row_unreviewed_unstaged(screen: &str) -> bool {
    after_readme_name(screen)
        .is_some_and(|after| !after.contains('*') && after.contains('M') && !after.contains('S'))
}

/// First paint: dirty README focused, no reviewed `*`. Not a repo row.
pub fn idle_dirty_readme_unreviewed(screen: &str) -> bool {
    tree_cursor_on(screen, "README.md")
        && !tree_cursor_on(screen, "app")
        && tree_has(screen, "README.md")
        && tree_has(screen, "app")
        && screen.contains("UNSTAGED")
        && screen.contains("+dirty")
        && readme_row_unreviewed_unstaged(screen)
        && !screen.contains("SEARCH")
        && !screen.contains("MOVE")
        && !screen.contains("[x]")
}

/// Space marked the focused dirty file. File stays. Not fold. Not stage.
pub fn documented_space_reviewed(screen: &str) -> bool {
    tree_cursor_on(screen, "README.md")
        && !tree_cursor_on(screen, "app")
        && tree_has(screen, "README.md")
        && tree_has(screen, "app")
        && screen.contains("UNSTAGED")
        && screen.contains("+dirty")
        && readme_row_reviewed(screen)
        && !screen.contains("SEARCH")
        && !screen.contains("MOVE")
        && !screen.contains("[x]")
}

#[cfg(target_os = "linux")]
pub fn op_finished(screen: &str, verb: &str) -> bool {
    screen.contains(&format!("{verb} 1 repo")) && !screen.contains("failed")
}

#[cfg(target_os = "linux")]
pub fn tree_cleared_ahead_behind(screen: &str) -> bool {
    let left = left_tree(screen);
    !left.contains("v1") && !left.contains("^1")
}

/// Tree row `line` paints `branch` as its branch.
///
/// A checkout row paints the ASCII branch glyph before the name
/// (`& main`). A flat repo row paints the branch text after the repo name
/// (`app  main`) and the branch glyph in its right-aligned icons.
pub fn line_on_branch(line: &str, branch: &str) -> bool {
    if line.contains(&format!("& {branch} ")) {
        return true;
    }
    let text = format!("  {branch} ");
    line.match_indices(&text)
        .any(|(at, _)| line[at + text.len()..].contains('&'))
}

/// Words after `name` on a tree row: the right-aligned icon run (pane
/// border cut off).
pub fn row_icons_after(line: &str, name: &str) -> Vec<String> {
    let Some(at) = line.find(name) else {
        return Vec::new();
    };
    line[at + name.len()..]
        .split_whitespace()
        .filter(|word| *word != "│")
        .map(str::to_string)
        .collect()
}

/// ASCII merge mark (`M` merged, `o` open) of the tree row that paints
/// `name`: the first icon of its right-aligned run.
pub fn merge_mark_after(line: &str, name: &str) -> Option<String> {
    row_icons_after(line, name)
        .into_iter()
        .next()
        .filter(|word| word == "M" || word == "o")
}

/// Some left-tree row paints `branch` as its branch ([`line_on_branch`]).
pub fn tree_has_branch(screen: &str, branch: &str) -> bool {
    left_tree(screen)
        .lines()
        .any(|line| line_on_branch(line, branch))
}

pub fn tree_has(screen: &str, needle: &str) -> bool {
    left_tree(screen).contains(needle)
}

/// Left-tree cursor bar (`▌`) on the row that contains `needle`.
pub fn tree_cursor_on(screen: &str, needle: &str) -> bool {
    tree_line_containing(screen, needle).is_some_and(|line| line.contains('\u{258C}'))
}

/// Thinner unfocused selection marker (`▏`) on the left-tree row that contains `needle`.
pub fn tree_inactive_selection_on(screen: &str, needle: &str) -> bool {
    tree_line_containing(screen, needle).is_some_and(|line| line.contains('\u{258F}'))
}

/// Breadcrumb is the workspace plus the focused file's repo (`workspace › app`).
pub fn launch_breadcrumb_workspace_app(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    let Some(crumb) = lines.get(lines.len().saturating_sub(2)) else {
        return false;
    };
    crumb.trim() == "workspace › app"
}

/// Idle status: directory-tree pill, split preferred but painted inline
/// (`split→inline`), help, file hints.
pub fn launch_status_chrome(screen: &str) -> bool {
    let Some(status) = screen.lines().last() else {
        return false;
    };
    status.contains(" tree")
        && status.contains(" split→inline ")
        && status.contains("? help")
        && status.contains("focus right")
        && status.contains("stage")
        && status.contains("revert")
        && status.contains("fetch")
        && status.contains("edit")
        && status.contains("reviewed")
        && !status.contains("drill")
        && !status.contains("SEARCH")
        && !status.contains("Flat paths")
}

/// Left tree focused, right diff unfocused.
pub fn launch_panes_left_tree_right_diff(screen: &str) -> bool {
    panes_tree_focused_diff_unfocused(screen)
}

/// Documented first paint on the daily seed. A blank, graph-first, ignored-
/// shown, unfolded No-updates, or paint-changed-only frame cannot pass.
pub fn documented_launch_first_paint(screen: &str) -> bool {
    let left = left_tree(screen);
    let readme = tree_line_containing(screen, "README.md");
    let no_updates = tree_line_containing(screen, "No updates");
    launch_panes_left_tree_right_diff(screen)
        && left.contains("# workspace")
        && left.contains("1 changed · all current")
        && tree_has(screen, "app")
        && tree_has_branch(screen, "main")
        && tree_has(screen, "README.md")
        && tree_has(screen, "merger")
        && tree_has(screen, "feature/graph")
        && tree_has(screen, "No updates")
        && readme.is_some_and(|line| line.contains('M'))
        && no_updates.is_some_and(|line| line.contains('>') && line.contains('1'))
        && !tree_has(screen, "lib")
        && !screen.contains("notes")
        && tree_cursor_on(screen, "README.md")
        && !tree_cursor_on(screen, "workspace")
        && !tree_cursor_on(screen, "app")
        && !tree_cursor_on(screen, "merger")
        && !tree_cursor_on(screen, "No updates")
        && screen.contains("app/README.md  inline (too narrow)")
        && screen.contains("UNSTAGED")
        && screen.contains("+dirty")
        && screen.contains("@@ -1 +1,2 @@")
        && launch_breadcrumb_workspace_app(screen)
        && launch_status_chrome(screen)
        && !screen.contains("[workspace]")
        && !screen.contains("SEARCH")
        && !screen.contains("MOVE")
        && !screen.contains("WIP on graph")
        && !screen.contains("Working tree")
        && !screen.contains("focus a repo for the graph")
        && !screen.contains("No matching rows")
        && !screen.contains("loading")
}

/// Pane title row (`tree` / `graph` / `files` / `diff`). Skips the tab strip.
pub fn pane_top(screen: &str) -> &str {
    screen
        .lines()
        .find(|line| {
            (line.contains("tree") || line.contains("graph") || line.contains("files"))
                && (line.contains('─') || line.contains('┐') || line.contains('┌'))
        })
        .or_else(|| screen.lines().nth(1))
        .unwrap_or("")
}

/// Title row must not mark focus with `*` or `●`. PTY e2e is ASCII.
fn title_row_has_no_focus_glyph(screen: &str) -> bool {
    let top = pane_top(screen);
    !top.contains("* tree")
        && !top.contains("* graph")
        && !top.contains("* files")
        && !top.contains("* diff")
        && !top.contains('●')
}

fn title_row_names(screen: &str, left: &str, right: &str, absent: &[&str]) -> bool {
    let top = pane_top(screen);
    top.contains(left)
        && top.contains(right)
        && absent.iter().all(|name| !top.contains(name))
        && title_row_has_no_focus_glyph(screen)
}

/// Rounded overlay box. Confirm / picker / stash chrome covers the status row.
fn overlay_box_open(screen: &str) -> bool {
    screen.contains('╭')
}

/// Right-focused last crumb segment is `[name]`. Idle chrome or above an overlay.
fn breadcrumb_marks_right_focus(screen: &str) -> bool {
    screen.lines().any(|line| {
        let t = line.trim();
        if t == "[workspace]" || t.starts_with("[workspace]") {
            return true;
        }
        t.contains(" › ")
            && t.rsplit(" › ")
                .next()
                .is_some_and(|last| last.trim_start().starts_with('['))
    })
}

/// Left focus: status still offers `focus right`, or the crumb has no
/// `[brackets]` (a narrow row with an armed search can cut every hint).
fn left_pane_focused(screen: &str) -> bool {
    let status = status_line(screen);
    status.contains("focus right")
        || ((overlay_box_open(screen) || status.contains("? help"))
            && !status.contains("Esc ←")
            && !breadcrumb_marks_right_focus(screen))
}

/// Right focus: drill / Esc on status, or crumb `[brackets]`.
fn right_pane_focused(screen: &str) -> bool {
    let status = status_line(screen);
    breadcrumb_marks_right_focus(screen)
        || (!status.contains("focus right") && (status.contains("drill") || status.contains("Esc")))
}

/// True when a pane title on the top row names `files`.
pub fn title_has_files(screen: &str) -> bool {
    pane_top(screen).contains("files")
}

/// True when a pane title on the top row names `graph`.
pub fn title_has_graph(screen: &str) -> bool {
    pane_top(screen).contains("graph")
}

/// True when a pane title on the top row names `diff`.
pub fn title_has_diff(screen: &str) -> bool {
    pane_top(screen).contains("diff")
}

/// Breadcrumb sits on the penultimate row (status is last).
pub fn crumb_line(screen: &str) -> &str {
    let lines: Vec<&str> = screen.lines().collect();
    lines
        .get(lines.len().saturating_sub(2))
        .copied()
        .unwrap_or("")
}

pub fn status_line(screen: &str) -> &str {
    screen.lines().last().unwrap_or("")
}

/// Left tree focused, right file-diff unfocused. Not graph / not files.
pub fn panes_tree_focused_diff_unfocused(screen: &str) -> bool {
    title_row_names(screen, "tree", "diff", &["graph", "files"]) && left_pane_focused(screen)
}

/// Left tree unfocused, right file-diff focused. Not graph / not files.
pub fn panes_tree_unfocused_diff_focused(screen: &str) -> bool {
    title_row_names(screen, "tree", "diff", &["graph", "files"]) && right_pane_focused(screen)
}

/// Left tree focused, right graph unfocused. Not files / not a file diff.
pub fn panes_tree_focused_graph_unfocused(screen: &str) -> bool {
    title_row_names(screen, "tree", "graph", &["files", "diff"]) && left_pane_focused(screen)
}

/// Left tree unfocused, right graph focused. Not files / not a file diff.
pub fn panes_tree_unfocused_graph_focused(screen: &str) -> bool {
    title_row_names(screen, "tree", "graph", &["files", "diff"]) && right_pane_focused(screen)
}

/// Right commit-files focused (left is graph). Not a file diff.
pub fn panes_files_focused(screen: &str) -> bool {
    title_row_names(screen, "graph", "files", &["diff"]) && right_pane_focused(screen)
}

/// Left graph focused, right commit-files unfocused. Not a file diff.
pub fn panes_graph_focused_files_unfocused(screen: &str) -> bool {
    title_row_names(screen, "graph", "files", &["diff"]) && left_pane_focused(screen)
}

/// Left commit-files focused, right commit-diff unfocused. Not graph.
pub fn panes_files_focused_diff_unfocused(screen: &str) -> bool {
    title_row_names(screen, "files", "diff", &["graph"]) && left_pane_focused(screen)
}

/// Left commit-files unfocused, right commit-diff focused. Not graph.
pub fn panes_files_unfocused_diff_focused(screen: &str) -> bool {
    title_row_names(screen, "files", "diff", &["graph"]) && right_pane_focused(screen)
}

/// Merger graph body. Files drill (`wip.txt` / files title) cannot pass.
pub fn merger_graph_body(screen: &str) -> bool {
    screen.contains("WIP on graph")
        && screen.contains("stash@{0}")
        && screen.contains("feature/graph")
        && screen.contains("working tree clean")
        && !screen.contains("wip.txt")
        && !title_has_files(screen)
        && !screen.contains("[stash@{0}]")
}

/// File-diff chrome from the launch README row. Must be gone after drill.
pub fn still_file_diff(screen: &str) -> bool {
    screen.contains("app/README.md")
        || screen.contains("UNSTAGED")
        || screen.contains("@@ -1 +1,2 @@")
        || screen.contains("+dirty")
        || launch_panes_left_tree_right_diff(screen)
}

/// Left-focused merger row with its graph loaded. Enter has not run.
pub fn merger_graph_left_unfocused(screen: &str) -> bool {
    let crumb = crumb_line(screen);
    let status = status_line(screen);
    panes_tree_focused_graph_unfocused(screen)
        && tree_cursor_on(screen, "merger")
        && !tree_cursor_on(screen, "README.md")
        && !tree_cursor_on(screen, "app")
        && crumb.contains("workspace › merger")
        && !crumb.contains("[merger]")
        && status.contains("focus right")
        && !status.contains("drill")
        && !status.contains("← tree")
        && merger_graph_body(screen)
        && !still_file_diff(screen)
        && !screen.contains("SEARCH")
}

/// Documented Enter on a graph-capable tree row: focus the graph, stay
/// on merger. A no-op, a files drill, or README/file-diff cannot pass.
pub fn merger_graph_drilled_right(screen: &str) -> bool {
    let crumb = crumb_line(screen);
    let status = status_line(screen);
    panes_tree_unfocused_graph_focused(screen)
        && tree_has(screen, "merger")
        && !tree_cursor_on(screen, "README.md")
        && !tree_cursor_on(screen, "merger")
        && tree_inactive_selection_on(screen, "merger")
        && crumb.contains("workspace › [merger]")
        && status.contains("drill")
        && status.contains("Esc")
        && (status.contains("← tree") || status.contains("Esc   clear"))
        && !status.contains("focus right")
        && merger_graph_body(screen)
        && !still_file_diff(screen)
        && !screen.contains("SEARCH")
}

/// Wrong keys: Enter drills files, `/` types SEARCH, Shift+S opens stash.
pub fn not_files_search_or_stash(screen: &str) -> bool {
    !title_has_files(screen)
        && !screen.contains("keep.txt")
        && !screen.contains("SEARCH")
        && !screen.contains("Stash ")
}

/// `--all` graph for focusbox. Keep, main, and noise tips are all visible.
pub fn focusbox_full_graph_body(screen: &str) -> bool {
    screen.contains("keep-leaf-commit")
        && screen.contains("noise-leaf-commit")
        && screen.contains("main-leaf-commit")
        && screen.contains("focus-root-commit")
        && screen.contains("working tree clean")
        && screen.contains("[+feature/keep]")
        && screen.contains("[topic/noise]")
        && screen.contains("[main]")
}

/// Ancestors of `feature/keep` only. A no-op or `--all` cannot pass.
pub fn focusbox_keep_only_graph_body(screen: &str) -> bool {
    screen.contains("keep-leaf-commit")
        && screen.contains("focus-root-commit")
        && screen.contains("[+feature/keep]")
        && !screen.contains("noise-leaf-commit")
        && !screen.contains("main-leaf-commit")
        && !screen.contains("[topic/noise]")
        && !screen.contains("[main]")
}

/// Graph loaded, left focus, `--all`. Tab / `o` have not run.
pub fn focusbox_graph_left_full(screen: &str) -> bool {
    let crumb = crumb_line(screen);
    let status = status_line(screen);
    panes_tree_focused_graph_unfocused(screen)
        && tree_cursor_on(screen, "focusbox")
        && crumb.contains("workspace › focusbox")
        && !crumb.contains("[focusbox]")
        && !crumb.contains("graph focus:")
        && status.contains("focus right")
        && !status.contains("drill")
        && !status.contains("clear focus")
        && !screen.contains("Focus branches")
        && focusbox_full_graph_body(screen)
        && not_files_search_or_stash(screen)
}

/// Tab focused the graph. Full `--all` history. Branch focus is off.
pub fn focusbox_graph_right_full(screen: &str) -> bool {
    let crumb = crumb_line(screen);
    let status = status_line(screen);
    panes_tree_unfocused_graph_focused(screen)
        && tree_has(screen, "focusbox")
        && crumb.contains("workspace › [focusbox]")
        && !crumb.contains("graph focus:")
        && !crumb.contains("full graph")
        && status.contains("drill")
        && status.contains("Esc")
        && (status.contains("← tree") || status.contains("Esc   clear"))
        && status.contains("focus branches")
        && !status.contains("clear focus")
        && !status.contains("focus right")
        && !screen.contains("Focus branches")
        && focusbox_full_graph_body(screen)
        && not_files_search_or_stash(screen)
}

/// `o` overlay is open. Cursor may sit on any local branch (sort is
/// authordate). Current checkout still shows `* feature/keep`.
///
/// The overlay covers the status row, so crumb/status helpers do not apply.
pub fn graph_focus_overlay_open(screen: &str) -> bool {
    graph_focus_overlay_chrome(screen) && screen.contains("topic/noise")
}

/// Focus branches dialog chrome, whatever the filter hides. The centered
/// dialog covers the graph rows behind it, so `topic/noise` shows only
/// while the list itself has that row.
fn graph_focus_overlay_chrome(screen: &str) -> bool {
    panes_tree_unfocused_graph_focused(screen)
        && screen.contains("Focus branches")
        && screen.contains("filter:")
        && screen.contains("* feature/keep")
        && screen.contains("Enter apply")
        && screen.contains("Ctrl-o clear")
        && screen.contains("Esc cancel")
        && screen.contains("workspace › [focusbox]")
        && !screen.contains("graph focus:")
        && !screen.contains("drill")
        && not_files_search_or_stash(screen)
}

/// Overlay filter `feature`: cursor on `feature/keep`. Not `main`.
///
/// Every letter types into the overlay filter. `feature` is unique to
/// `feature/keep`.
pub fn graph_focus_overlay_filtered_keep(screen: &str) -> bool {
    graph_focus_overlay_chrome(screen)
        && screen.contains("filter: feature")
        && screen
            .lines()
            .any(|line| line.contains('❯') && line.contains("feature/keep"))
        && !screen.contains("[ ]   main")
}

/// Applied keep focus: toast, `O` clear-focus hint, keep-only graph.
pub fn graph_focus_applied_keep(screen: &str) -> bool {
    let crumb = crumb_line(screen);
    let status = status_line(screen);
    panes_tree_unfocused_graph_focused(screen)
        && crumb.contains("[focusbox]")
        && crumb.contains("graph focus: feature/keep")
        && status.contains("drill")
        && status.contains("Esc")
        && (status.contains("← tree") || status.contains("Esc   clear"))
        && status.contains("focus branches")
        && status.contains("clear focus")
        && !status.contains("focus right")
        && !screen.contains("Focus branches")
        && !screen.contains("Enter apply")
        && focusbox_keep_only_graph_body(screen)
        && not_files_search_or_stash(screen)
}

/// CSI-u Shift+O restored `--all`. Clear-focus hint is gone. Stay on graph.
pub fn graph_focus_cleared_full(screen: &str) -> bool {
    let crumb = crumb_line(screen);
    let status = status_line(screen);
    panes_tree_unfocused_graph_focused(screen)
        && crumb.contains("[focusbox]")
        && crumb.contains("full graph")
        && !crumb.contains("graph focus:")
        && status.contains("drill")
        && status.contains("focus branches")
        && !status.contains("clear focus")
        && !status.contains("focus right")
        && !screen.contains("Focus branches")
        && focusbox_full_graph_body(screen)
        && not_files_search_or_stash(screen)
}

/// Tab to the graph, `o`, filter `feature`, Enter applies `feature/keep`.
///
/// Overlay sort is authordate, so cursor 0 is not always the current `*`
/// row. Filter-then-Enter is the documented apply path.
pub fn apply_current_keep_graph_focus(tui: &mut PtySession) {
    tui.wait_pred(
        focusbox_graph_left_full,
        "focusbox graph loaded on the left (full --all; o / Tab have not run)",
        GIT_WAIT,
    );
    tui.tab();
    tui.wait_pred(
        focusbox_graph_right_full,
        "Tab focuses the graph; full history; branch focus is off",
        WAIT,
    );
    tui.key('o');
    tui.wait_pred(
        graph_focus_overlay_open,
        "o opens Focus branches (files drill / no-op / SEARCH cannot pass)",
        WAIT,
    );
    tui.keys("feature");
    tui.wait_pred(
        graph_focus_overlay_filtered_keep,
        "typing feature filters the overlay onto feature/keep (cursor 0 / main cannot pass)",
        WAIT,
    );
    tui.enter();
    tui.wait_pred(
        graph_focus_applied_keep,
        "Enter applies feature/keep: toast, clear-focus hint, keep-only graph",
        GIT_WAIT,
    );
}

/// Depth-1 fold chevron column when the tree inner origin is x=1.
pub const TREE_DEPTH1_CHEVRON_COL: u16 = 4;

/// Label column past the chevron (same as the tree-hscroll setup click).
pub const TREE_LABEL_COL: u16 = 8;

/// 0-based column of the tree/right box join (`┐┌` / `││` / `┘└`): the
/// tree pane's right border, so a tree `w` columns wide joins at `w − 1`.
pub fn pane_join_col(screen: &str) -> Option<u16> {
    let line = screen.lines().next()?;
    for sep in ["┐┌", "││", "┘└"] {
        if let Some(byte_at) = line.find(sep) {
            return Some(line[..byte_at].chars().count() as u16);
        }
    }
    screen.lines().skip(1).find_map(|line| {
        line.find("││")
            .map(|byte_at| line[..byte_at].chars().count() as u16)
    })
}

/// Tree/right join on the top border, once the frame paints `cols` wide.
///
/// The parser grid takes the new size before the TUI repaints, so an old
/// frame keeps its shorter border line until the new one lands.
pub fn join_at_width(screen: &str, cols: u16) -> Option<u16> {
    let line = screen.lines().find(|line| line.contains("┐┌"))?;
    if line.chars().count() != usize::from(cols) {
        return None;
    }
    pane_join_col(line)
}

/// Wait for the frame at `cols` and return its tree/right join column.
pub fn wait_join_at_width(tui: &PtySession, cols: u16, what: &str) -> u16 {
    tui.wait_pred(|screen| join_at_width(screen, cols).is_some(), what, WAIT);
    join_at_width(&tui.screen(), cols).unwrap_or_else(|| panic!("{what}:\n{}", tui.screen()))
}

/// Column of the first cell of `needle` on its left-tree row, for a click
/// on a row's name. On a depth-2 file row [`TREE_LABEL_COL`] is the file
/// devicon, and a click on an icon pins its popover instead.
pub fn tree_label_col(screen: &str, needle: &str) -> u16 {
    tree_row_containing(screen, needle)
        .and_then(|row| screen.lines().nth(usize::from(row)))
        .and_then(|line| line.find(needle).map(|at| line[..at].chars().count()))
        .and_then(|col| u16::try_from(col).ok())
        .unwrap_or_else(|| panic!("{needle} on the left tree:\n{screen}"))
}

/// Right pane on the default 140-col layout (launch tree width, 40% of the terminal).
pub const RIGHT_PANE_COL: u16 = 90;

/// ASCII collapsed chevron (`>`) on the left-tree row that contains `name`.
pub fn tree_dir_collapsed(screen: &str, name: &str) -> bool {
    left_tree(screen)
        .lines()
        .find(|line| line.contains(name))
        .is_some_and(|line| line.contains('>'))
}

/// ASCII expanded chevron (`v`) on the left-tree row that contains `name`.
pub fn tree_dir_expanded(screen: &str, name: &str) -> bool {
    left_tree(screen)
        .lines()
        .find(|line| line.contains(name))
        .is_some_and(|line| line.contains('v') && !line.contains('>'))
}

/// Folded No-updates group: collapsed chevron, count 1, `lib` hidden.
pub fn no_updates_group_folded(screen: &str) -> bool {
    let Some(line) = tree_line_containing(screen, "No updates") else {
        return false;
    };
    tree_dir_collapsed(screen, "No updates")
        && !tree_dir_expanded(screen, "No updates")
        && line.contains('>')
        && line.contains('1')
        && !tree_has(screen, "lib")
}

/// Last status row (mode pills + hint chips).
pub fn status_row(screen: &str) -> &str {
    screen_line_from_end(screen, 0)
}

/// Breadcrumb row (path left, toast right).
pub fn crumb_row(screen: &str) -> &str {
    screen_line_from_end(screen, 1)
}

/// Toast stack in the bottom-right of the panes: one-shot acks such as
/// `Fetched 1 repo`, `copied`, or `staged README.md`. Reads the text after
/// the ASCII ` ok ` mark on the three pane rows above the pane's bottom
/// row (status is last, breadcrumb above it), newest last.
pub fn toast_rows(screen: &str) -> String {
    (3..=5)
        .rev()
        .filter_map(|from_end| {
            let line = screen_line_from_end(screen, from_end);
            line.rfind(" ok ").map(|at| line[at + 4..].trim_end())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Breadcrumb row plus [`toast_rows`]: where a finished op's ack (toast)
/// or a refusal / failure (breadcrumb) shows.
pub fn ack_rows(screen: &str) -> String {
    format!("{}\n{}", crumb_row(screen), toast_rows(screen))
}

/// Wait predicate: true once `ack` has shown in [`ack_rows`] on some polled
/// screen and `pred` holds on the current one. Use one per wait.
///
/// A toast lives 2.5 s. Under load the reload that `pred` waits for (tree
/// marks, graph rows) can land after the toast is gone, so the ack and the
/// end state need not share one frame. A "paint holds" re-check after the
/// wait uses `pred` alone.
pub fn after_ack<'a>(ack: &'a str, pred: impl Fn(&str) -> bool + 'a) -> impl Fn(&str) -> bool + 'a {
    let seen = std::cell::Cell::new(false);
    move |screen| {
        if ack_rows(screen).contains(ack) {
            seen.set(true);
        }
        seen.get() && pred(screen)
    }
}

/// Trailing `M ` badge, not staged `S `, not reviewed `*`.
pub fn readme_unstaged_badge(screen: &str) -> bool {
    after_readme_name(screen)
        .is_some_and(|after| after.contains("M ") && !after.contains('S') && !after.contains('*'))
}

pub fn has_stage_hint(screen: &str) -> bool {
    let status = status_row(screen);
    status.contains("stage") && !status.contains("unstage")
}

pub fn has_unstage_hint(screen: &str) -> bool {
    status_row(screen).contains("unstage")
}

pub fn pane_unstaged_readme(screen: &str) -> bool {
    screen.contains("UNSTAGED") && screen.contains("app/README.md") && screen.contains("+dirty")
}

pub fn no_wrong_overlays(screen: &str) -> bool {
    !screen.contains("SEARCH")
        && !screen.contains("MOVE")
        && !screen.contains("Stash ")
        && !screen.contains("[x]")
        && !screen.contains("nothing to stage")
        && !screen.contains("nothing to unstage")
}

/// First paint: dirty README focused, unstaged. Not a repo row.
pub fn idle_dirty_readme_unstaged(screen: &str) -> bool {
    let status = status_row(screen);
    tree_cursor_on(screen, "README.md")
        && !tree_cursor_on(screen, "app")
        && tree_has(screen, "README.md")
        && tree_has(screen, "app")
        && readme_unstaged_badge(screen)
        && pane_unstaged_readme(screen)
        && has_stage_hint(screen)
        && !has_unstage_hint(screen)
        && status.contains(" tree")
        && status.contains(" split")
        && crumb_row(screen).trim() == "workspace › app"
        && no_wrong_overlays(screen)
}

/// Cells after `syncbox` on the left-tree repo row (branch + sync mark).
pub fn after_syncbox_name(screen: &str) -> Option<String> {
    let line = tree_line_containing(screen, "syncbox")?;
    let at = line.find("syncbox")?;
    Some(line[at + "syncbox".len()..].to_string())
}

/// Trailing clean `.` on the syncbox row after it lands in No updates.
pub fn syncbox_row_current(screen: &str) -> bool {
    after_syncbox_name(screen).is_some_and(|after| {
        line_on_branch(&after, "main")
            && after.contains('.')
            && !after.contains("^1")
            && !after.contains("v1")
    })
}

/// Trailing ASCII behind-by-1 (`v1`) on the syncbox tree row.
///
/// A `v1` on the graph header or a full-screen substring must not pass.
pub fn syncbox_row_behind(screen: &str) -> bool {
    after_syncbox_name(screen)
        .is_some_and(|after| after.contains("v1") && line_on_branch(&after, "main"))
}

/// Cells after `name` on the left-tree row (branch + sync mark).
pub fn after_repo_name(screen: &str, name: &str) -> Option<String> {
    let line = tree_line_containing(screen, name)?;
    let at = line.find(name)?;
    Some(line[at + name.len()..].to_string())
}

/// Trailing ASCII behind-by-1 (`v1`) on the named left-tree repo row.
pub fn repo_row_behind(screen: &str, name: &str) -> bool {
    after_repo_name(screen, name)
        .is_some_and(|after| after.contains("v1") && line_on_branch(&after, "main"))
}

/// Trailing in-sync mark on the named left-tree repo row (No updates `.`).
pub fn repo_row_in_sync(screen: &str, name: &str) -> bool {
    after_repo_name(screen, name).is_some_and(|after| {
        line_on_branch(&after, "main")
            && after.contains('.')
            && !after.contains("^1")
            && !after.contains("v1")
    })
}

pub fn has_fetch_hint(screen: &str) -> bool {
    status_row(screen).contains("fetch")
}

pub fn has_pull_hint(screen: &str) -> bool {
    status_row(screen).contains("pull")
}

pub fn graph_subject_line(screen: &str, subject: &str) -> Option<String> {
    screen
        .lines()
        .find(|line| line.contains(subject))
        .map(str::to_string)
}

pub fn graph_subject_meta_line(screen: &str, subject: &str) -> Option<String> {
    let mut lines = screen.lines();
    lines.find(|line| line.contains(subject))?;
    lines.next().map(str::to_string)
}

pub fn seed_tree_page_files(workspace: &Path) {
    let app = workspace.join("app");
    for i in 0..30 {
        fs::write(
            app.join(format!("page-{i:02}.txt")),
            format!("page-{i:02}-body\n"),
        )
        .unwrap();
    }
}

pub fn page_file_body_visible(screen: &str) -> bool {
    (0..30).any(|i| screen.contains(&format!("page-{i:02}-body")))
}

/// Left tree focused, right graph unfocused. Not files / not a file diff.
pub fn tree_pane_focused(screen: &str) -> bool {
    panes_tree_focused_graph_unfocused(screen)
}

/// Left tree unfocused, right graph focused. Not files / not a file diff.
pub fn graph_pane_focused(screen: &str) -> bool {
    panes_tree_unfocused_graph_focused(screen)
}

/// Focused graph cursor bar (`▌`) on the right-pane node row that contains
/// `needle`.
///
/// The selected commit or stash also paints the bar on its spacer row (hash,
/// ref chips, `stash@{n}`) right under the node. Only the first `▌` row of a
/// run counts, so a needle that matches a chip on that spacer does not
/// count as the cursor row.
pub fn graph_cursor_on(screen: &str, needle: &str) -> bool {
    let mut above_has_bar = false;
    screen.lines().any(|line| {
        let right = right_of_split(line);
        let bar = right.contains('\u{258C}');
        let node = bar && !above_has_bar;
        above_has_bar = bar;
        node && right.contains(needle)
    })
}

/// Focused list cursor bar (`▌`) on the right-pane row that contains `needle`.
pub fn right_cursor_on(screen: &str, needle: &str) -> bool {
    right_pane(screen)
        .lines()
        .any(|line| line.contains('\u{258C}') && line.contains(needle))
}

/// Thinner unfocused selection marker (`▏`) on the right-pane row that contains `needle`.
pub fn right_inactive_selection_on(screen: &str, needle: &str) -> bool {
    right_pane(screen)
        .lines()
        .any(|line| line.contains('\u{258F}') && line.contains(needle))
}

pub fn right_diff_has_focused_cursor(screen: &str) -> bool {
    right_cursor_on(screen, "UNSTAGED")
        || right_cursor_on(screen, "+dirty")
        || right_cursor_on(screen, "@@")
}

pub fn right_diff_has_inactive_selection(screen: &str) -> bool {
    right_inactive_selection_on(screen, "UNSTAGED")
        || right_inactive_selection_on(screen, "+dirty")
        || right_inactive_selection_on(screen, "@@")
}

pub fn no_mouse_toggle_toast(screen: &str) -> bool {
    !screen.contains("Mouse off") && !screen.contains("Mouse on")
}

pub fn screen_line_from_end(screen: &str, from_end: usize) -> &str {
    let lines: Vec<&str> = screen.lines().collect();
    lines
        .get(lines.len().saturating_sub(from_end + 1))
        .copied()
        .unwrap_or("")
}

/// Right-pane vertical scrollbar thumb at the top of its track: the first
/// right-pane row whose last cell is the bar (`█` thumb or `║` track) is the
/// thumb. The bar shows whenever the content overflows, at the origin too.
pub fn right_vbar_at_top(screen: &str) -> bool {
    right_pane(screen)
        .lines()
        .filter_map(|line| line.trim_end_matches('│').chars().last())
        .find(|ch| matches!(ch, '█' | '║'))
        == Some('█')
}

/// Right-pane cells, excluding top/bottom chrome (same rows as [`left_tree`]).
pub fn right_pane(screen: &str) -> String {
    let lines: Vec<&str> = screen.lines().collect();
    let end = lines.len().saturating_sub(2);
    let start = crate::harness::pane_body_start(lines.len());
    lines[start..end]
        .iter()
        .map(|line| right_of_split(line))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn right_of_split(line: &str) -> String {
    for sep in ["││", "┐┌", "┘└"] {
        if let Some(idx) = line.find(sep) {
            return line[idx + sep.len()..].to_string();
        }
    }
    String::new()
}

/// Cells after `wip.txt` on the left-tree file row (trailing chrome).
#[cfg(target_os = "linux")]
pub fn after_wip_name(screen: &str) -> Option<String> {
    let line = tree_line_containing(screen, "wip.txt")?;
    let at = line.find("wip.txt")?;
    Some(line[at + "wip.txt".len()..].to_string())
}

/// Restored `wip.txt` on the merger tree. Badge `A` is the staged add.
#[cfg(target_os = "linux")]
pub fn merger_wip_added(screen: &str) -> bool {
    tree_has(screen, "wip.txt")
        && tree_has(screen, "merger")
        && after_wip_name(screen).is_some_and(|after| after.contains('A'))
}

/// Right pane still lists merger `stash@{0}` (`WIP on graph`).
#[cfg(target_os = "linux")]
pub fn graph_stash_still_listed(screen: &str) -> bool {
    let right = right_pane(screen);
    right.contains("WIP on graph") || right.contains("stash@{0}")
}

/// Pull, apply-only, drop-only, or stash-push toasts. Graph pop is `popped`.
#[cfg(target_os = "linux")]
pub fn no_pull_or_other_stash_write(screen: &str) -> bool {
    let crumb = ack_rows(screen);
    !crumb.contains("Pulled")
        && !crumb.contains("applied")
        && !crumb.contains("dropped")
        && !crumb.contains("Stashed")
        && !crumb.contains("failed")
}

/// SEARCH / help / stash-menu / pull-idle toasts that are not graph pop.
#[cfg(target_os = "linux")]
pub fn no_wrong_stash_pop_overlays(screen: &str) -> bool {
    !screen.contains("SEARCH")
        && !screen.contains("MOVE")
        && !screen.contains("Stash ")
        && !screen.contains("Drop stash@{")
        && !screen.contains("nothing behind to pull")
        && !screen.contains("no visible repos for that op")
        && no_mouse_toggle_toast(screen)
}

/// Tab focused the merger graph. HEAD is clean. Stash is listed. Pop idle.
#[cfg(target_os = "linux")]
pub fn graph_focused_merger_stash_listed(screen: &str) -> bool {
    merger_graph_drilled_right(screen)
        && graph_pane_focused(screen)
        && graph_stash_still_listed(screen)
        && !tree_has(screen, "wip.txt")
        && !ack_rows(screen).contains("popped")
        && no_pull_or_other_stash_write(screen)
        && no_wrong_stash_pop_overlays(screen)
}

/// Tab lands on the uncommitted row. Stash is the next `j`.
#[cfg(target_os = "linux")]
pub fn graph_focused_merger_before_stash_pop(screen: &str) -> bool {
    graph_focused_merger_stash_listed(screen)
        && graph_cursor_on(screen, "working tree")
        && !graph_cursor_on(screen, "WIP on graph")
}

/// Graph cursor on `stash@{0}` (`WIP on graph`). Hint `p` is pop stash.
#[cfg(target_os = "linux")]
pub fn stash_row_ready_to_pop(screen: &str) -> bool {
    let status = status_row(screen);
    graph_focused_merger_stash_listed(screen)
        && graph_cursor_on(screen, "WIP on graph")
        && !graph_cursor_on(screen, "working tree")
        && status.contains("apply stash")
        && status.contains("pop stash")
        && status.contains("drop stash")
        && !status.contains("pull")
}

/// Graph `p` popped `stash@{0}`: apply + drop. Apply-only / drop-only fail.
/// The wait checks the `popped stash@{0}` toast (`after_ack`).
#[cfg(target_os = "linux")]
pub fn documented_graph_stash_pop(screen: &str) -> bool {
    let status = status_row(screen);
    graph_pane_focused(screen)
        && tree_has(screen, "merger")
        && merger_wip_added(screen)
        && !graph_stash_still_listed(screen)
        && screen.contains("uncommitted changes")
        && !screen.contains("working tree clean")
        && no_pull_or_other_stash_write(screen)
        && !status.contains("pop stash")
        && !status.contains("apply stash")
        && !status.contains("drop stash")
        && status.contains("drill")
        && status.contains(" tree")
        && !status.contains(" split")
        && no_wrong_stash_pop_overlays(screen)
}

/// SEARCH / help / merger-stash / stage toasts that are not app stash create.
pub fn no_stash_wrong_ops(screen: &str) -> bool {
    !screen.contains("SEARCH")
        && !screen.contains("MOVE")
        && !screen.contains("WIP on graph")
        && !screen.contains("popped")
        && !ack_rows(screen).contains("staged")
}

/// App graph lists `stash@{0}` (`WIP on main`). Merger stash cannot pass.
pub fn app_stash_on_graph(screen: &str) -> bool {
    screen.contains("WIP on main")
        && screen.contains("stash@{0}")
        && screen.contains("seed app")
        && !screen.contains("WIP on graph")
}

/// Graph stash row hints on the status row, not the overlay op rows.
pub fn has_graph_stash_hints(screen: &str) -> bool {
    let status = status_row(screen);
    status.contains("apply stash") && status.contains("drop stash") && status.contains("pop stash")
}

/// Stash overlay create row: ` s ` key chip, then the `stash` label.
const STASH_CREATE_OP_ROW: &str = " s  stash";

/// CSI-u Shift+S opened the create-only overlay on the dirty README.
pub fn stash_create_overlay_open(screen: &str) -> bool {
    tree_cursor_on(screen, "README.md")
        && !tree_cursor_on(screen, "app")
        && tree_has(screen, "README.md")
        && readme_unstaged_badge(screen)
        && pane_unstaged_readme(screen)
        && screen.contains("Stash app")
        && screen.contains(STASH_CREATE_OP_ROW)
        && screen.contains("Esc cancel")
        && !screen.contains("apply stash")
        && !screen.contains("pop stash")
        && !screen.contains("drop stash")
        && !screen.contains("SEARCH")
        && !screen.contains("MOVE")
        && !screen.contains("WIP on main")
}

/// Overlay `s` created a path-scoped stash. README left the tree. The wait
/// checks the `Stashed 1 file` toast (`after_ack`).
pub fn documented_stash_created(screen: &str) -> bool {
    let crumb = ack_rows(screen);
    tree_cursor_on(screen, "No updates")
        && !tree_cursor_on(screen, "README.md")
        && !tree_cursor_on(screen, "app")
        && !tree_has(screen, "README.md")
        && !tree_has(screen, "app")
        && tree_has(screen, "No updates")
        && tree_has(screen, "0 changed")
        && !screen.contains("Stash app")
        && !screen.contains(STASH_CREATE_OP_ROW)
        && !screen.contains("UNSTAGED")
        && !screen.contains("WIP on main")
        && !crumb.contains("staged")
        && !crumb.contains("applied")
        && !crumb.contains("popped")
        && !crumb.contains("dropped")
        && no_stash_wrong_ops(screen)
}

/// `l` unfolded No updates. App is listed. README is gone.
pub fn no_updates_unfolded_after_stash(screen: &str) -> bool {
    tree_cursor_on(screen, "No updates")
        && tree_has(screen, "app")
        && tree_has(screen, "lib")
        && !tree_has(screen, "README.md")
}

/// `l` then `j`: app is focused under No updates. App graph shows the stash.
pub fn app_focused_stash_visible(screen: &str) -> bool {
    tree_cursor_on(screen, "app")
        && !tree_cursor_on(screen, "No updates")
        && !tree_cursor_on(screen, "README.md")
        && !tree_has(screen, "README.md")
        && tree_has(screen, "app")
        && tree_has(screen, "lib")
        && tree_has(screen, "No updates")
        && app_stash_on_graph(screen)
        && screen.contains("working tree clean")
        && crumb_row(screen).contains("workspace › app")
        && !crumb_row(screen).contains("[app]")
        && tree_pane_focused(screen)
        && no_stash_wrong_ops(screen)
}

/// Tab focused the app graph on the working-tree row. Stash is the next row.
pub fn app_graph_working_tree_focused(screen: &str) -> bool {
    graph_pane_focused(screen)
        && tree_has(screen, "app")
        && graph_cursor_on(screen, "working tree clean")
        && !graph_cursor_on(screen, "WIP on main")
        && app_stash_on_graph(screen)
        && crumb_row(screen).contains("[app]")
        && no_stash_wrong_ops(screen)
}

/// `j` landed on the app stash row. Graph `a` / `D` hints. Not merger.
pub fn app_graph_stash_row_focused(screen: &str) -> bool {
    graph_pane_focused(screen)
        && tree_has(screen, "app")
        && graph_cursor_on(screen, "WIP on main")
        && app_stash_on_graph(screen)
        && has_graph_stash_hints(screen)
        && crumb_row(screen).contains("[app]")
        && !screen.contains("Drop stash@{0}?")
        && no_stash_wrong_ops(screen)
}

/// Graph `a` applied. README is dirty again. Stash stays (not pop). The wait
/// checks the `applied stash@{0}` toast (`after_ack`).
pub fn documented_stash_applied(screen: &str) -> bool {
    let crumb = ack_rows(screen);
    graph_pane_focused(screen)
        && tree_has(screen, "README.md")
        && tree_has(screen, "app")
        && tree_has(screen, "1 changed")
        && readme_unstaged_badge(screen)
        && screen.contains("uncommitted changes")
        && graph_cursor_on(screen, "WIP on main")
        && app_stash_on_graph(screen)
        && has_graph_stash_hints(screen)
        && !crumb.contains("popped")
        && !crumb.contains("dropped")
        && !crumb.contains("Stashed")
        && !screen.contains("Drop stash@{0}?")
        && no_stash_wrong_ops(screen)
}

/// CSI-u Shift+D opened drop confirm. Stash and dirty README stay until `y`.
pub fn stash_drop_confirm_open(screen: &str) -> bool {
    graph_pane_focused(screen)
        && screen.contains("Drop stash@{0}?")
        && tree_has(screen, "README.md")
        && readme_unstaged_badge(screen)
        && graph_cursor_on(screen, "WIP on main")
        && app_stash_on_graph(screen)
        && screen.contains("uncommitted changes")
        && !screen.contains("SEARCH")
        && !screen.contains("MOVE")
        && !screen.contains("WIP on graph")
        && !screen.contains("popped")
}

/// Confirm `y` dropped the stash. Dirty README stays. Not pop. The wait
/// checks the `dropped stash@{0}` toast (`after_ack`).
pub fn documented_stash_dropped(screen: &str) -> bool {
    let crumb = ack_rows(screen);
    let status = status_row(screen);
    graph_pane_focused(screen)
        && tree_has(screen, "README.md")
        && tree_has(screen, "app")
        && tree_has(screen, "1 changed")
        && readme_unstaged_badge(screen)
        && screen.contains("uncommitted changes")
        && graph_cursor_on(screen, "seed app")
        && !screen.contains("WIP on main")
        && !screen.contains("Drop stash@{0}?")
        && !status.contains("apply stash")
        && !status.contains("drop stash")
        && !crumb.contains("popped")
        && !crumb.contains("applied")
        && no_stash_wrong_ops(screen)
}

/// Make every later `git` call in this repo fail by truncating the index.
///
/// Fixtures used to `chmod 0o000` the index. Root ignores the mode bits,
/// so the repo stayed healthy under `uid 0` and the status-failed
/// assertions timed out in any root container (CI images, devcontainers,
/// agent sandboxes). A short, invalid index header fails for every uid:
/// `fatal: .git/index: index file smaller than expected`.
pub fn corrupt_index(index: &Path) {
    assert!(index.is_file(), "index must exist: {}", index.display());
    fs::write(index, b"DIRC\0\0\0")
        .unwrap_or_else(|err| panic!("corrupt {}: {err}", index.display()));
}

/// CSI-u press then release of an unshifted key (`CSI code ; 1 : 1 u`,
/// `CSI code ; 1 : 3 u`), the bytes of one typed tap.
pub fn csi_u_tap(key: char) -> String {
    let code = u32::from(key.to_ascii_lowercase());
    format!("\x1b[{code};1:1u\x1b[{code};1:3u")
}

/// Shift+letter press then release (`CSI code ; 2 : 1 u`, `: 3 u`).
pub fn csi_u_shift_tap(letter: char) -> String {
    let code = u32::from(letter.to_ascii_lowercase());
    format!("\x1b[{code};2:1u\x1b[{code};2:3u")
}

/// One typeless CSI-u report of an unshifted key (`CSI code ; 1 u`).
///
/// VTE without event types sends this for a press, and sends the
/// key-up as a second identical report in the same burst.
pub fn csi_u_typeless(key: char) -> String {
    let code = u32::from(key.to_ascii_lowercase());
    format!("\x1b[{code};1u")
}

/// One typeless CSI-u report with Shift (`CSI code ; 2 u`).
pub fn csi_u_typeless_shift(letter: char) -> String {
    let code = u32::from(letter.to_ascii_lowercase());
    format!("\x1b[{code};2u")
}

/// Send the keys of one gesture (`gg`, `gt`, a tap and its typeless
/// release, a double-click) in one PTY write.
///
/// The TUI times a gesture by the stdin read its bytes arrived in. The
/// bytes of one small write arrive back to back; in practice a PTY hands
/// them to one read, so every key of the gesture shares one arrival
/// instant. The line discipline does not promise that, but a split read
/// changes the outcome only if the reader also stalls longer than the
/// window between the two reads. Keys sent in separate writes can arrive
/// any time apart.
pub fn send_gesture(tui: &mut PtySession, parts: &[&str]) {
    tui.send_bytes(parts.concat().as_bytes());
}

/// Wait until `pred` holds and return that frame.
///
/// Asserts that follow a wait read this frame, not a second
/// [`PtySession::screen`] call, which can see a later frame.
pub fn wait_screen(
    tui: &PtySession,
    pred: impl Fn(&str) -> bool,
    what: &str,
    timeout: Duration,
) -> String {
    let matched = std::cell::RefCell::new(String::new());
    tui.wait_pred(
        |screen| {
            let hit = pred(screen);
            if hit {
                *matched.borrow_mut() = screen.to_string();
            }
            hit
        },
        what,
        timeout,
    );
    matched.into_inner()
}

/// Path of the comment store of `workspace`: the harness default, unless the
/// test passes its own `WS_STATUS_COMMENT_STORE`.
pub fn comment_store_path(workspace: &Path) -> PathBuf {
    workspace.join(".e2e-state").join("comments.json")
}

/// Text of the comment store of `workspace`. Empty when the file does not
/// exist yet.
///
/// A read in a live TUI uses [`wait_comment_store`]. A direct read fits a TUI
/// that has exited, since quit flushes saves.
pub fn comment_store_text(workspace: &Path) -> String {
    fs::read_to_string(comment_store_path(workspace)).unwrap_or_default()
}

/// Wait until `pred` holds on the comment store text and return that text.
///
/// A save runs on a worker. The screen updates from memory first and the file
/// is written later, so a comment mark does not prove that the save reached
/// the file. The `comment saved` toast does not prove it either: a toast from
/// an earlier save can still be on screen.
pub fn wait_comment_store(workspace: &Path, pred: impl Fn(&str) -> bool, what: &str) -> String {
    let start = Instant::now();
    loop {
        let text = comment_store_text(workspace);
        if pred(&text) {
            return text;
        }
        // A GC save follows a git reload, so it gets the git timeout.
        if start.elapsed() >= GIT_WAIT {
            panic!("timeout waiting for the comment store: {what}:\n{text}");
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// Two SGR left press + release reports on one cell, in one write
/// (see [`send_gesture`]). The TUI reads two left presses on the same
/// cell within 400 ms of arrival as a double-click.
pub fn sgr_double_click(tui: &mut PtySession, col: u16, row: u16) {
    let (x, y) = (col.saturating_add(1), row.saturating_add(1));
    let click = format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m");
    send_gesture(tui, &[&click, &click]);
}

/// Launch paint of [`crate::seed::two_hunk_regions_workspace`]: cursor on
/// `regions.txt`, both hunks in the UNSTAGED diff.
pub fn regions_first_paint(screen: &str) -> bool {
    tree_cursor_on(screen, "regions.txt")
        && tree_has(screen, "app")
        && screen.contains("UNSTAGED")
        && screen.contains(REGIONS_ALPHA)
        && screen.contains(REGIONS_OMEGA)
        && !screen.contains("VISUAL")
        && !screen.contains("MOVE")
}

/// The regions.txt diff has focus, with no highlight and no overlay.
pub fn regions_diff_focused(screen: &str) -> bool {
    tree_has(screen, "regions.txt")
        && !tree_cursor_on(screen, "regions.txt")
        && panes_tree_unfocused_diff_focused(screen)
        && screen.contains("UNSTAGED")
        && screen.contains(REGIONS_ALPHA)
        && !screen.contains("VISUAL")
        && !screen.contains("MOVE")
}

/// `V` highlight is on the focused regions.txt diff (VISUAL hint row).
pub fn regions_highlight_active(screen: &str) -> bool {
    screen.contains("VISUAL")
        && screen.contains("stage / unstage")
        && screen.contains("revert")
        && screen.contains("cancel highlight")
        && panes_tree_unfocused_diff_focused(screen)
        && tree_has(screen, "regions.txt")
        && !tree_cursor_on(screen, "regions.txt")
        && !screen.contains("MOVE")
}

/// Boxed `y` / `n` confirm of a highlighted-range revert.
pub fn revert_range_confirm(screen: &str) -> bool {
    screen.contains("Discard highlighted lines in regions.txt?")
        && screen.contains("cancel")
        && !screen.contains("VISUAL")
        && !screen.contains("revert + delete untracked")
}

/// Launch on the two-hunk regions.txt diff, Tab to it, `V`, then plain
/// `j` presses until the highlight covers the first hunk (ALPHA).
pub fn open_regions_first_hunk_highlight(workspace: &Path) -> PtySession {
    let mut tui = PtySession::open(workspace);
    tui.wait_pred(
        regions_first_paint,
        "launch is the two-hunk dirty regions.txt file diff",
        WAIT,
    );
    tui.tab();
    tui.wait_pred(
        regions_diff_focused,
        "Tab focuses the two-hunk regions.txt diff",
        WAIT,
    );
    tui.shift_letter('V');
    tui.wait_pred(regions_highlight_active, "Shift+V paints VISUAL", WAIT);
    for _ in 0..6 {
        step_cursor(
            &mut tui,
            |tui| tui.letter_press('j'),
            regions_highlight_active,
        );
    }
    tui.wait_pred(
        |screen| regions_highlight_active(screen) && screen.contains(REGIONS_ALPHA),
        "j extends VISUAL over the first hunk (ALPHA)",
        WAIT,
    );
    tui
}

/// Type `text` into the focused text field (palette filter, search
/// prompt, comment body) in one write, the way a paste or fast typing
/// reaches the terminal.
///
/// A text field types every key it reads, nav letters included, so a
/// doubled letter (`full`) arrives whole. The caller waits on the paint
/// it expects next.
pub fn type_palette_filter(tui: &mut PtySession, text: &str) {
    tui.send_bytes(text.as_bytes());
}

/// Where the focused cursor bar (`▌`) is: its screen row and the 14 cells
/// after the bar (a diff line's gutter number and the start of its text,
/// or a list row's label).
///
/// A move changes it, also when a diff scrolls under a fixed cursor row.
/// An inline blame that loads later at the end of the cursor row does not.
/// An unfocused pane draws its cursor as `▏`, so only the focused one
/// counts.
pub fn cursor_key(screen: &str) -> Option<(usize, String)> {
    screen.lines().enumerate().find_map(|(row, line)| {
        let at = line.find('▌')?;
        let after: String = line[at + '▌'.len_utf8()..].chars().take(14).collect();
        Some((row, after))
    })
}

/// Send one nav key with `send` and wait until the focused cursor moved
/// ([`cursor_key`]) on a frame where `on_view` holds.
///
/// One key at a time: the event loop drops a queued copy of a held nav
/// key, so two presses in one read would move once.
pub fn step_cursor(
    tui: &mut PtySession,
    send: impl FnOnce(&mut PtySession),
    on_view: impl Fn(&str) -> bool,
) {
    let before = cursor_key(&tui.screen());
    send(tui);
    tui.wait_pred(
        |screen| on_view(screen) && cursor_key(screen).is_some_and(|k| Some(k) != before),
        "the nav key moves the focused cursor one row",
        WAIT,
    );
}

/// Send one key with `send` and wait until `key_of` reads a different value
/// on a frame where `on_view` holds. `key_of` names the thing the key moves
/// (a cursor row, a pan offset, a scroll position), so an unrelated repaint
/// does not count.
pub fn step_until_changed<K: PartialEq>(
    tui: &mut PtySession,
    send: impl FnOnce(&mut PtySession),
    key_of: impl Fn(&str) -> K,
    on_view: impl Fn(&str) -> bool,
    what: &str,
) {
    let before = key_of(&tui.screen());
    send(tui);
    tui.wait_pred(
        |screen| on_view(screen) && key_of(screen) != before,
        what,
        WAIT,
    );
}

/// Longer than the 400 ms `gg` / `zz` and double-click windows.
///
/// Sleep this long only after a paint has shown the first key (or click)
/// was handled: it arrived before the paint, so the next one arrives at
/// least this long after it and cannot pair with it, however loaded the
/// machine is. This is a lower bound, not a timeout.
pub const PAST_CHORD_WINDOW: Duration = Duration::from_millis(450);

/// The status row shows an armed search chip (`/query`).
pub fn search_chip_armed(screen: &str) -> bool {
    status_row(screen)
        .split_whitespace()
        .any(|word| word.starts_with('/') && word.chars().count() > 1)
}

/// Esc until the right pane gives keyboard focus back, one Esc at a time.
///
/// With a search chip armed, the first Esc only clears the chip. That Esc
/// waits for its own paint (the chip gone, or focus already left) before
/// a second Esc goes out, and only while `still_right` holds, so a drill
/// never pops on an extra Esc.
pub fn esc_to_left(
    tui: &mut PtySession,
    still_right: impl Fn(&str) -> bool,
    now_left: impl Fn(&str) -> bool,
    why: &str,
) {
    let armed = search_chip_armed(&tui.screen());
    tui.esc();
    if armed {
        tui.wait_pred(
            |screen| now_left(screen) || !search_chip_armed(screen),
            "the first Esc clears the armed search chip",
            WAIT,
        );
        if still_right(&tui.screen()) {
            tui.esc();
        }
    }
    tui.wait_pred(now_left, why, WAIT);
}

/// The `?` help overlay is open: its header row names the MOVE and VIEW
/// columns (at any width; the footer text wraps on a narrow grid).
pub fn help_open(screen: &str) -> bool {
    screen
        .lines()
        .any(|line| line.contains("MOVE") && line.contains("VIEW"))
}

/// Prove that every key sent before this call has been handled.
///
/// Keys run in the order they arrive. `?` painting the help overlay
/// therefore means the keys before it ran; Esc closes help again. An
/// absence claim ("that key changed nothing") reads the screen after this,
/// not after a timed sleep. Use it only where `?` opens help: Normal mode
/// with no overlay, no text field, and no `V` highlight (opening help ends
/// a highlight).
pub fn prove_keys_handled(tui: &mut PtySession) {
    tui.key('?');
    tui.wait_pred(
        help_open,
        "? opens help, so every key sent before it was handled",
        WAIT,
    );
    tui.esc();
    tui.wait_pred(help_gone, "Esc closes help", WAIT);
}

/// No row of the help overlay is left on screen: neither the header nor
/// the footer (`Esc closes`, `Needs a Nerd Font`).
fn help_gone(screen: &str) -> bool {
    !help_open(screen) && !screen.contains("Esc closes") && !screen.contains("Needs a Nerd Font")
}

/// [`prove_keys_handled`] for an open Quick Open palette: a typed `z`
/// shows at the end of the filter (`…z▏`) only after the earlier keys ran
/// and only while the palette is still open; Backspace then removes it.
pub fn prove_palette_keys_handled(tui: &mut PtySession) {
    tui.key('z');
    tui.wait_pred(
        |screen| screen.contains("z▏"),
        "a z typed after the earlier keys shows in the open palette filter",
        WAIT,
    );
    tui.send_bytes(b"\x7f");
    tui.wait_pred(
        |screen| !screen.contains("z▏"),
        "Backspace removes the probe z from the filter",
        WAIT,
    );
}

/// `times` plain CSI-u `j` presses, each waiting for the cursor to move
/// ([`step_cursor`]).
pub fn press_j(tui: &mut PtySession, times: usize) {
    for _ in 0..times {
        step_cursor(tui, |tui| tui.letter_press('j'), |_| true);
    }
}

/// Esc on a typed Quick Open commands filter: wait until the query row is
/// back to the bare `>▏` with the palette still open (`Enter run`). The
/// next Esc closes the palette.
pub fn esc_clears_palette_filter(tui: &mut PtySession) {
    tui.esc();
    tui.wait_pred(
        |screen| screen.contains("Enter run") && screen.contains(">▏"),
        "Esc clears the typed palette filter back to `>` and keeps the palette open",
        WAIT,
    );
}

/// `:` opens the command palette; wait for its empty `>▏` query so the
/// next typed keys land in the filter.
pub fn open_command_palette(tui: &mut PtySession) {
    tui.key(':');
    tui.wait_contains(">▏", WAIT);
}

/// Apply a built-in theme the documented way: `:` opens the command
/// palette, `query` (a slug such as `nord`) filters it to the
/// `Theme: {label}` row, and Enter applies that row.
///
/// Returns once the palette is closed and the status shows
/// `theme: {label}`. Enter on any other row cannot pass.
pub fn apply_palette_theme(tui: &mut PtySession, query: &str, label: &str) {
    let row = format!("Theme: {label}");
    let toast = format!("theme: {label}");
    open_command_palette(tui);
    type_palette_filter(tui, query);
    tui.wait_contains(&row, WAIT);
    tui.enter();
    tui.wait_pred(
        |screen| screen.contains(&toast) && !screen.contains(&row),
        &format!("Enter on `{row}` closes the palette and shows `{toast}`"),
        WAIT,
    );
}

/// The compare tab shows the regions.txt diff with the diff pane focused.
pub fn compare_regions_diff_focused(screen: &str) -> bool {
    screen.contains("app ↔ origin/main")
        && screen.contains("COMMITTED")
        && screen.contains(REGIONS_ALPHA)
        && screen.contains(REGIONS_OMEGA)
        && panes_files_unfocused_diff_focused(screen)
        && !screen.contains("Enter run")
}

/// Open `app ↔ origin/main` by real input on
/// `seed::compare_regions_workspace` and focus the regions.txt diff.
///
/// `/app`, `:`, "vs default", Enter opens the tab on regions.txt (the
/// first file). A second Enter focuses the compare diff.
pub fn open_compare_regions_diff(workspace: &Path) -> PtySession {
    let mut tui = PtySession::open(workspace);
    tui.wait_contains("app", WAIT);
    tui.search("app");
    open_compare_regions_in(&mut tui);
    tui
}

/// Open `app ↔ origin/main` in a running session and focus its
/// regions.txt diff, as [`open_compare_regions_diff`] does at launch.
///
/// The Workspace tree must hold focus on a row of `app` (the repo row or
/// one of its files): "Diff vs default in new tab" compares the focused checkout.
pub fn open_compare_regions_in(tui: &mut PtySession) {
    tui.key(':');
    tui.wait_pred(
        |screen| screen.contains("Enter run"),
        "`:` opens Quick Open commands",
        WAIT,
    );
    type_palette_filter(tui, "vs default");
    tui.wait_pred(
        |screen| screen.contains("Diff vs default in new tab") && screen.contains("vs default"),
        "palette filter lands on Diff vs default in new tab",
        WAIT,
    );
    tui.enter();
    tui.wait_pred(
        |screen| {
            screen.contains("app ↔ origin/main")
                && screen.contains("regions.txt")
                && screen.contains(REGIONS_ALPHA)
        },
        "Diff vs default in new tab opens the compare tab on regions.txt",
        GIT_WAIT,
    );
    tui.enter();
    tui.wait_pred(
        compare_regions_diff_focused,
        "Enter focuses the compare regions.txt diff",
        WAIT,
    );
}

/// Slate (the shipped default theme) roles in paint mode, from `tui/theme.rs`.
pub const SLATE_SIDEBAR: (u8, u8, u8) = (0x15, 0x1a, 0x21);
pub const SLATE_SURFACE: (u8, u8, u8) = (0x11, 0x15, 0x1b);
pub const SLATE_CHROME: (u8, u8, u8) = (0x0d, 0x11, 0x16);
pub const SLATE_CURSOR: (u8, u8, u8) = (0x79, 0xa6, 0xdc);
pub const SLATE_HEADING: (u8, u8, u8) = (0x7f, 0xc4, 0xd6);
pub const SLATE_MUTED: (u8, u8, u8) = (0x8a, 0x94, 0xa3);
pub const SLATE_BORDER_DIM: (u8, u8, u8) = (0x2b, 0x34, 0x42);

/// Pane title row of the flat (paint-mode) layout. Row 0 is the tab strip.
/// The row holds a blank cell, the title, a blank cell, then a rule to the
/// pane's right edge: `cursor` on the focused pane, `border_dim` on the
/// other.
pub const FLAT_TITLE_ROW: u16 = 1;

/// First pane body row of the flat layout, right under the title row.
pub const FLAT_BODY_ROW: u16 = FLAT_TITLE_ROW + 1;

/// Pad columns a flat pane keeps on each side of its content. The row
/// gutter is pane column 1; the selected row's bar sits in pane column 0.
pub const FLAT_PAD_COLS: u16 = 1;

/// First column of the right pane in the flat layout: the first title-row
/// cell after the left pane whose background is not `sidebar`.
///
/// Flat panes have no border glyph to split on, so the join is the fill edge.
pub fn flat_join_col(tui: &PtySession, sidebar: (u8, u8, u8)) -> Option<u16> {
    let (cols, _) = tui.grid_size();
    let mut seen_sidebar = false;
    for col in 0..cols {
        let bg = tui.cell_paint(FLAT_TITLE_ROW, col)?.bg;
        if bg == Some(sidebar) {
            seen_sidebar = true;
        } else if seen_sidebar {
            return Some(col);
        }
    }
    None
}

/// Last pane body row of the flat layout (crumb and status rows below it).
pub fn flat_pane_last_row(tui: &PtySession) -> u16 {
    tui.grid_size().1.saturating_sub(3)
}

/// Left pane body rows (title row excluded), one line per screen row.
pub fn flat_left_body(tui: &PtySession, join: u16) -> String {
    (FLAT_BODY_ROW..=flat_pane_last_row(tui))
        .map(|row| tui.grid_row_text(row, 0..join))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Right pane body rows (title row excluded), one line per screen row.
pub fn flat_right_body(tui: &PtySession, join: u16) -> String {
    let (cols, _) = tui.grid_size();
    (FLAT_BODY_ROW..=flat_pane_last_row(tui))
        .map(|row| tui.grid_row_text(row, join..cols))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 0-based screen row of the left pane body row that contains `needle`.
pub fn flat_left_row_containing(tui: &PtySession, join: u16, needle: &str) -> Option<u16> {
    (FLAT_BODY_ROW..=flat_pane_last_row(tui))
        .find(|row| tui.grid_row_text(*row, 0..join).contains(needle))
}

/// Left pane cursor bar (`▌`) on the body row that contains `needle`.
pub fn flat_left_cursor_on(tui: &PtySession, join: u16, needle: &str) -> bool {
    flat_left_row_containing(tui, join, needle)
        .is_some_and(|row| tui.grid_row_text(row, 0..join).contains('\u{258C}'))
}

/// Every OSC 8 link in `raw`: its URL and the visible text it wraps, with
/// CSI sequences (cursor moves, colours) removed. `vt100` drops OSC 8 from
/// the screen model, so links are read from the raw PTY bytes.
fn osc8_links(raw: &str) -> Vec<(String, String)> {
    raw.split("\x1b]8;;")
        .skip(1)
        .filter_map(|tail| tail.split_once("\x1b\\"))
        .filter(|(url, _)| !url.is_empty())
        .map(|(url, body)| (url.to_string(), strip_csi(body)))
        .collect()
}

/// `s` without its `ESC [ … final` sequences.
fn strip_csi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Tokyo Night `diffAddBg`. Keep in sync with `tui/theme.rs` TOKYO_NIGHT.
pub const DIFF_ADD_BG: (u8, u8, u8) = (0x3f, 0x4d, 0x39);
/// Tokyo Night `diffAddWordBg`.
pub const DIFF_ADD_WORD_BG: (u8, u8, u8) = (0x42, 0x68, 0x32);

/// Expected background of each cell from a `mask`: `#` is `word_bg`, any
/// other char `row_bg`.
pub fn bgs_from_mask(
    mask: &str,
    row_bg: (u8, u8, u8),
    word_bg: (u8, u8, u8),
) -> Vec<Option<(u8, u8, u8)>> {
    mask.chars()
        .map(|c| Some(if c == '#' { word_bg } else { row_bg }))
        .collect()
}

/// The first on-screen `add` needle paints the exact Tokyo Night add
/// backgrounds of `add_mask` (see [`bgs_from_mask`]). The `del` needle
/// follows `del_mask` with two different backgrounds read from the screen:
/// the diff cursor can sit on the `-` line and tint its row and word
/// backgrounds, so only the add line checks exact colours.
pub fn assert_word_bgs(
    tui: &PtySession,
    (add, add_mask): (&str, &str),
    (del, del_mask): (&str, &str),
    when: &str,
) {
    let screen = tui.screen();
    assert_eq!(
        tui.first_needle_bgs(add),
        Some(bgs_from_mask(add_mask, DIFF_ADD_BG, DIFF_ADD_WORD_BG)),
        "{when}: word background of `{add}` must follow `{add_mask}`:\n{screen}"
    );
    let bgs = tui
        .first_needle_bgs(del)
        .unwrap_or_else(|| panic!("{when}: `{del}` missing:\n{screen}"));
    let row_bg = bgs[del_mask.find(|c| c != '#').expect("an unmarked cell")].expect("row bg");
    let word_bg = bgs[del_mask.find('#').expect("a marked cell")].expect("word bg");
    assert_ne!(row_bg, word_bg, "{when}: `-` word bg differs:\n{screen}");
    assert_eq!(
        bgs,
        bgs_from_mask(del_mask, row_bg, word_bg),
        "{when}: word background of `{del}` must follow `{del_mask}`:\n{screen}"
    );
}

/// OSC 8 links (URL, wrapped text) in the raw PTY output from byte `from` on.
pub fn links_since(tui: &PtySession, from: usize) -> Vec<(String, String)> {
    let raw = tui.raw_output();
    osc8_links(&String::from_utf8_lossy(&raw[from.min(raw.len())..]))
}

/// Write `body` as the UI-state store at `path` (parent dirs too), for a
/// test that launches on a pre-written `WS_STATUS_UI_STORE`.
pub fn write_ui_store(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// Workspace-row chip of the `ABC-123` focus on
/// [`crate::seed::tree_focus_workspace`] (ASCII glyph `(o)`).
pub const FOCUS_CHIP_ABC: &str = "(o) ABC-123 · 2/4 repos";

/// Outside-focus row of the `ABC-123` focus on
/// [`crate::seed::tree_focus_workspace`]: `lib` and the dirty `notes`.
pub const OUTSIDE_ROW_ABC: &str = "2 outside focus · 1 dirty";

/// The left-tree workspace root row (`# workspace …`) contains `text`.
pub fn workspace_row_has(screen: &str, text: &str) -> bool {
    tree_line_containing(screen, "# workspace").is_some_and(|line| line.contains(text))
}

/// The tree is narrowed to `ABC-123`: the chip on the workspace row, the
/// folded outside row, the focused repos shown and the outside repos not.
pub fn tree_focused_on_abc(screen: &str) -> bool {
    workspace_row_has(screen, FOCUS_CHIP_ABC)
        && tree_line_containing(screen, OUTSIDE_ROW_ABC).is_some_and(|line| line.contains('>'))
        && tree_has(screen, "app")
        && tree_has(screen, "services/api")
        && !tree_has(screen, "notes")
        && !tree_has(screen, "lib")
}

/// Launch paint of [`crate::seed::tree_focus_workspace`] with no focus:
/// the dirty `notes/README.md` focused, no chip, no outside row.
pub fn tree_focus_first_paint(screen: &str) -> bool {
    tree_cursor_on(screen, "README.md")
        && tree_has(screen, "app")
        && tree_has(screen, "services/api")
        && tree_has(screen, "notes")
        && !workspace_row_has(screen, "(o)")
        && !tree_has(screen, "outside focus")
}

/// From the launch paint of [`crate::seed::tree_focus_workspace`]: `/app`
/// puts the cursor on `app` (on `feature/ABC-123-invoice-export`), then `*`
/// focuses the tree on its ticket token `ABC-123`.
pub fn focus_feature_from_app(tui: &mut PtySession) {
    tui.wait_pred(
        tree_focus_first_paint,
        "first paint: every repo shows, no focus chip, no outside row",
        GIT_WAIT,
    );
    tui.search("app");
    tui.wait_pred(
        |screen| tree_cursor_on(screen, "app") && !tree_cursor_on(screen, "README.md"),
        "/app moves the tree cursor to the app row",
        WAIT,
    );
    tui.key('*');
    tui.wait_pred(
        after_ack("focus: ABC-123", tree_focused_on_abc),
        "`*` on app focuses ABC-123: chip on the workspace row, folded outside row",
        WAIT,
    );
}
