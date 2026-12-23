//! Tree, file-diff, and graph hscroll oracles for PTY e2e.
//!
//! Tree callers pass **left-pane cells only**. A search chip that already
//! contains [`TREE_HSCROLL_TAIL`] must not count. The PTY harness splits
//! vt100 cells on the join. Graph / file-diff pan asserts the unique tail
//! on the right pane, not the tree or the search chip.

/// Visible prefix of the long tree path while the viewport is at column 0.
pub const TREE_HSCROLL_PREFIX: &str = "very-long";
/// Unique tail of the long tree path. Unpanned it shows after the `…` of
/// the cut; panned it shows without the prefix.
pub const TREE_HSCROLL_TAIL: &str = "TAIL99";
/// Directory under the daily `app` repo that holds [`TREE_HSCROLL_FILE`].
pub const TREE_HSCROLL_DIR: &str = "app/src/app/workspace-tree";
/// Long tree-row filename: [`TREE_HSCROLL_PREFIX`] to [`TREE_HSCROLL_TAIL`].
pub const TREE_HSCROLL_FILE: &str = "very-long-workspace-tree-component-name-TAIL99.ts";
/// Unique tail of a long file-diff line.
pub const DIFF_HSCROLL_TAIL: &str = "UNIQUE_DIFF_TAIL";
/// Unique tail of a long graph subject (`n…` prefix plus this marker).
pub const GRAPH_HSCROLL_TAIL: &str = "UNIQUE_GRAPH_TAIL";
/// Prefix of [`GRAPH_HSCROLL_TAIL`] that still fits after max pan.
///
/// The remaining label viewport is often shorter than the full tail.
pub const GRAPH_HSCROLL_VISIBLE: &str = "UNIQUE_GRAP";

/// True when a left-pane row shows the prefix and the `…` of its cut.
pub fn is_clipped(left: &str) -> bool {
    left.lines()
        .any(|row| row.contains(TREE_HSCROLL_PREFIX) && row.contains('…'))
}

/// True when left-pane text shows the tail and has dropped the prefix.
pub fn is_panned_to_tail(left: &str) -> bool {
    left.contains(TREE_HSCROLL_TAIL) && !left.contains(TREE_HSCROLL_PREFIX)
}

/// Assert the tree row is clipped: prefix on screen, then a `…`.
pub fn assert_clipped(left: &str) {
    assert!(
        is_clipped(left),
        "expected clipped tree row (`{TREE_HSCROLL_PREFIX}` and `…` on one row):\n{left}"
    );
}

/// Assert the tree row has panned: tail on screen, prefix gone.
pub fn assert_panned_to_tail(left: &str) {
    assert!(
        is_panned_to_tail(left),
        "expected panned tree row (`{TREE_HSCROLL_TAIL}` without `{TREE_HSCROLL_PREFIX}`):\n{left}"
    );
}
