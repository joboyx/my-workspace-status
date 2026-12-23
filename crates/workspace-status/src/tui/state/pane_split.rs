//! The tree / right pane split: the tree's share of the terminal width,
//! and the full-width pane (`|`).
//!
//! [`AppState::tree_share`] is one share for the Workspace, compare, and
//! Explorer tabs. `<`, `>`, and a divider drag set it; the key press and the
//! drag's release save it for this workspace root to the UI-state store
//! (`treeShare`), and [`AppState::restore_tree_share`] brings it back at
//! launch. A terminal resize changes and saves nothing.
//!
//! At full width the shown pane is the focused one
//! ([`AppState::full_width_pane`]), so whatever moves the focus also shows
//! the pane it moved to, and no move key acts on a hidden pane.

use super::super::action::Effect;
use super::super::split::{
    default_tree_width, pane_widths, step_tree_width, tree_share_of_width, tree_width_from_col,
    tree_width_of_share,
};
use super::super::status::StatusMessage;
use super::super::ui_state_store::{load_tree_share, save_tree_share};
use super::super::viewed::workspace_store_id;
use super::{persist_failed_status, AppState, FocusPane};

impl AppState {
    /// Tree width in columns for a `term_cols`-wide terminal: the columns of
    /// [`Self::tree_share`], or the default width while none is set. Not
    /// clamped: [`pane_widths`] clamps.
    pub(crate) fn tree_width_cols(&self, term_cols: u16) -> u16 {
        match self.tree_share {
            Some(share) => tree_width_of_share(term_cols, share),
            None => default_tree_width(term_cols),
        }
    }

    /// Give the tree the share that `width` columns take of a
    /// `term_cols`-wide terminal, as a divider drag there does.
    pub(crate) fn set_tree_width(&mut self, term_cols: u16, width: u16) {
        self.tree_share = Some(tree_share_of_width(term_cols, width));
    }

    /// Set the tree's share from a divider press or drag at `col`. A column
    /// that paints the tree at its current width (a press on the divider,
    /// or a drag the clamp holds at a narrow terminal) keeps the share, so
    /// its columns can come back when the terminal grows.
    pub(super) fn apply_tree_width_from_col(&mut self, col: u16) {
        let cols = self.layout.term_cols.max(1);
        let width = tree_width_from_col(cols, col);
        if width != pane_widths(cols, self.tree_width_cols(cols)).tree_width {
            self.set_tree_width(cols, width);
        }
    }

    /// `<` / `>`: move the tree / right split by `steps` steps, each 5% of
    /// the terminal width in whole columns ([`step_tree_width`]), and save
    /// the tree's new share. A step the clamp refuses keeps the share. The
    /// key also ends a full-width pane, so the split it moves shows.
    pub(super) fn resize_tree_by_steps(&mut self, steps: i32) -> Effect {
        self.pane_full_width = false;
        let cols = self.layout.term_cols.max(1);
        let current = self.tree_width_cols(cols);
        let stepped = step_tree_width(cols, current, steps);
        if stepped == pane_widths(cols, current).tree_width {
            let edge = if steps < 0 { "narrowest" } else { "widest" };
            self.status = StatusMessage::warn(format!("tree pane is at its {edge}"));
        } else {
            self.set_tree_width(cols, stepped);
        }
        self.save_tree_share_if_changed();
        Effect::None
    }

    /// Save the tree's share for this workspace root when it is not the one
    /// the store holds. A failed save keeps the share for this session and
    /// says so on the status line, like the hidden-repos toggle; the next
    /// `<`, `>`, or drag tries again.
    pub(super) fn save_tree_share_if_changed(&mut self) {
        let Some(share) = self.tree_share else {
            return;
        };
        if self.stored_tree_share == Some(share) {
            return;
        }
        let workspace_id = workspace_store_id(&self.cwd);
        match save_tree_share(&self.ui_store_path, &workspace_id, share) {
            Ok(()) => self.stored_tree_share = Some(share),
            Err(err) => {
                self.status = StatusMessage::error(persist_failed_status("tree width", err));
            }
        }
    }

    /// Launch: start with the share this workspace root saved. No saved
    /// share, or a bad one, keeps the default width.
    pub(super) fn restore_tree_share(&mut self) {
        self.tree_share = load_tree_share(&self.ui_store_path, &workspace_store_id(&self.cwd));
        self.stored_tree_share = self.tree_share;
    }

    /// `|` / palette Full-width pane: give the focused pane the full width,
    /// or bring the split back at its share. A mouse drag ends, because the
    /// panes move under it.
    pub(super) fn toggle_full_width_pane(&mut self) -> Effect {
        self.cancel_mouse_drag();
        self.pane_full_width = !self.pane_full_width;
        Effect::None
    }

    /// The pane that has the full width (the focused one), or `None` while
    /// both panes show. Always `None` on the PRs tab, which lays out its own
    /// panes.
    pub(crate) fn full_width_pane(&self) -> Option<FocusPane> {
        (self.pane_full_width && !self.is_prs_tab()).then_some(self.focus)
    }
}

#[cfg(test)]
mod tests;
