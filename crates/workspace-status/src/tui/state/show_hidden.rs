//! The "show hidden repos" toggle (`.`): one flag per workspace root.
//!
//! [`AppState::toggle_show_hidden`] flips [`AppState::show_hidden`],
//! rebuilds the tree, and saves the value for this workspace root to the
//! UI-state store (`showHidden`). [`AppState::restore_show_hidden`] brings
//! the saved value back at launch, unless `-a` already shows hidden repos.
//! The key, the palette row, and the Hidden icon popover all dispatch
//! [`super::super::action::Action::ToggleShowHidden`], so each one saves.

use std::time::Instant;

use super::super::action::Effect;
use super::super::status::StatusMessage;
use super::super::tree::{default_folds, flatten_with};
use super::super::ui_state_store::{load_show_hidden, save_show_hidden};
use super::super::viewed::workspace_store_id;
use super::{initial_cursor, persist_failed_status, tree_signatures, AppState};

/// Status after `.` shows hidden repos, and after a launch restores it.
const SHOWING_HIDDEN: &str = "showing hidden repos";
/// Status after `.` hides hidden repos.
const HIDING_HIDDEN: &str = "hiding hidden repos";

impl AppState {
    /// `.` / palette / Hidden icon: flip "show hidden repos", rebuild the
    /// tree, and save the new value for this workspace root.
    ///
    /// The cursor keeps its row (or its nearest ancestor). A failed save
    /// keeps the flip and says so on the status line, like the whitespace
    /// toggle.
    pub(super) fn toggle_show_hidden(&mut self) -> Effect {
        self.show_hidden = !self.show_hidden;
        self.snapshot.show_hidden = self.show_hidden;
        self.rebuild_rows();
        // A hidden checkout whose status failed counts only while shown.
        self.sync_live_refresh_outage(Instant::now());
        self.status = if self.show_hidden {
            SHOWING_HIDDEN.into()
        } else {
            HIDING_HIDDEN.into()
        };
        let workspace_id = workspace_store_id(&self.cwd);
        if let Err(err) = save_show_hidden(&self.ui_store_path, &workspace_id, self.show_hidden) {
            self.status = StatusMessage::error(persist_failed_status("hidden repos", err));
        }
        Effect::LoadRightPane
    }

    /// Launch: show hidden repos when this workspace root saved them on,
    /// and say so once (`showing hidden repos`).
    ///
    /// A launch that already shows them (`-a`) reads and writes nothing:
    /// `-a` wins for that launch and leaves the saved value as is. The tree
    /// is built as an `-a` launch builds it (default folds, the launch
    /// cursor row). Runs before the focus restore, which rebuilds the tree
    /// over the visible repos.
    pub(super) fn restore_show_hidden(&mut self) {
        if self.show_hidden {
            return;
        }
        let workspace_id = workspace_store_id(&self.cwd);
        if load_show_hidden(&self.ui_store_path, &workspace_id) != Some(true) {
            return;
        }
        self.show_hidden = true;
        self.snapshot.show_hidden = true;
        self.tree = self.visible_tree();
        self.folds = default_folds(&self.tree);
        self.rows = flatten_with(&self.tree, &self.folds, self.ascii);
        self.cursor = initial_cursor(&self.rows);
        self.signatures = tree_signatures(&self.tree, &self.file_facts);
        self.status.offer_info(SHOWING_HIDDEN);
    }
}

#[cfg(test)]
mod tests;
