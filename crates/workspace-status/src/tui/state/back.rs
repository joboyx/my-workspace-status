//! Going back: the one list of steps that `Esc` and `q` share, and what `q`
//! does once there is no step left.
//!
//! [`AppState::back_step`] picks the next step for the active tab.
//! `Esc` ([`Action::NavEsc`](super::super::action::Action::NavEsc)) takes it
//! and does nothing when there is none. `q`
//! ([`Action::BackOrQuit`](super::super::action::Action::BackOrQuit)) takes
//! the same step; with none left it closes a compare, Explorer, or PRs tab,
//! and on the Workspace tab a second `q` quits.

use super::super::action::Effect;
use super::super::ctrl_c_exit::Q_EXIT_PROMPT;
use super::super::drill::DrillView;
use super::{AppState, FocusPane};

/// One step back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackStep {
    /// Narrow PRs tab: from the detail to the list.
    PrsList,
    /// End the `V` highlight.
    EndHighlight,
    /// Clear the armed search.
    ClearSearch,
    /// Drop the compare picker that still loads.
    DropComparePicker,
    /// From the right pane to the left pane.
    LeftPane,
    /// From a commit diff to the commit's files.
    CommitFiles,
    /// From a commit's files to the graph.
    Graph,
}

impl AppState {
    /// The step back from here, or `None` at the root of the active tab.
    ///
    /// Overlays, pickers, and text fields are input modes with their own
    /// `Esc`, so they never get here. An outage toast is not a step: only
    /// `Esc` dismisses it ([`Self::esc_dismisses_outage_toasts`]).
    fn back_step(&self) -> Option<BackStep> {
        if self.is_prs_tab() {
            return self.prs_detail_focused().then_some(BackStep::PrsList);
        }
        if self.diff_visual_anchor.is_some() {
            return Some(BackStep::EndHighlight);
        }
        if self.search_active {
            return Some(BackStep::ClearSearch);
        }
        // The picker and the drill belong to the Workspace tab: a session
        // tab leaves them parked.
        let workspace = self.tabs.is_workspace();
        if workspace && self.compare_picker_pending.is_some() {
            return Some(BackStep::DropComparePicker);
        }
        if self.focus == FocusPane::Right {
            return Some(BackStep::LeftPane);
        }
        match self.drill {
            _ if !workspace => None,
            DrillView::Diff { .. } => Some(BackStep::CommitFiles),
            DrillView::Files { .. } => Some(BackStep::Graph),
            DrillView::Graph => None,
        }
    }

    /// Go one step back. `None` when there is none, and nothing changes.
    pub(super) fn step_back(&mut self) -> Option<Effect> {
        let effect = match self.back_step()? {
            BackStep::PrsList => self.prs_toggle_detail(),
            BackStep::EndHighlight => self.cancel_diff_visual(),
            BackStep::ClearSearch => {
                self.search_active = false;
                self.search_query.clear();
                self.search_hit = None;
                self.status = "search cleared".into();
                Effect::None
            }
            BackStep::DropComparePicker => {
                self.compare_picker_pending = None;
                Effect::None
            }
            BackStep::LeftPane => {
                self.focus = FocusPane::Left;
                Effect::None
            }
            BackStep::CommitFiles => {
                if let DrillView::Diff {
                    repo,
                    source,
                    files,
                    file_cursor,
                    ..
                } = &self.drill
                {
                    self.drill = DrillView::Files {
                        repo: repo.clone(),
                        source: source.clone(),
                        files: files.clone(),
                        cursor: *file_cursor,
                    };
                }
                Effect::DropCommitDiff
            }
            BackStep::Graph => {
                self.drill = DrillView::Graph;
                Effect::LoadRightPane
            }
        };
        Some(effect)
    }

    /// `q`: one step back; with none left, close the session tab, or on the
    /// Workspace tab ask for a second `q` and then quit.
    pub(super) fn back_or_quit(&mut self) -> Effect {
        if self.q_quit_is_asked() {
            return self.press_q_to_quit(Q_EXIT_PROMPT, self.input_clock());
        }
        if let Some(effect) = self.step_back() {
            return effect;
        }
        if !self.tabs.is_workspace() {
            return self.close_active_tab();
        }
        self.press_q_to_quit(Q_EXIT_PROMPT, self.input_clock())
    }

    /// True when `q` asks to quit or confirms it: on the Workspace tab with
    /// no step back left, and wherever a `press q again` prompt is live (the
    /// palette Quit row can ask from any pane or tab).
    pub(crate) fn q_quits(&self) -> bool {
        self.q_quit_is_asked() || (self.tabs.is_workspace() && self.back_step().is_none())
    }
}

#[cfg(test)]
mod tests;
