//! [`super::AppState::dispatch`]: map [`Action`] to session updates and [`Effect`].
//!
//! The match here is only a router. List keys live in [`super::dispatch_keymap`],
//! pan / wheel in [`super::pan`], Enter / Esc in [`super::dispatch_drill`],
//! and git writes in [`super::dispatch_write`].

use super::super::action::{Action, Effect};
use super::super::gates::{
    dispatch_is_noop, dispatch_noop_reason, ListFocusTarget, FOCUS_A_FILE_DIFF,
    FOCUS_A_FILE_TO_MARK_REVIEWED,
};
use super::super::status::StatusMessage;
use super::super::tabs::{
    CANNOT_STAGE_COMPARE, CANNOT_UNSTAGE_COMPARE, DEFAULT_BRANCH_NOT_FOUND, FOCUS_A_CHECKOUT,
    HEAD_HAS_NO_COMMIT, NOT_ON_WORKTREE_COMPARE, REVIEWED_MARKS_NEED_A_COMMIT_RANGE,
    SWITCH_TO_WORKSPACE_TAB,
};
use super::{AppState, FocusPane};

impl AppState {
    /// Why `action` refuses as a compare command, or `None` when it may run.
    ///
    /// The one compare gate. [`Self::dispatch`] puts the reason on the status
    /// line, and Quick Open commands mode paints it dimmed at the row's right edge
    /// (and in the footer for the highlighted row) through
    /// `palette_disabled_reason`, so a key press and a palette row always give
    /// the same copy. The commands that open a compare tab are checked on
    /// every tab ([`Self::compare_open_refusal`]); the rest refuse only on a
    /// compare tab, and the Workspace tab refuses nothing else here.
    pub(crate) fn compare_refusal(&self, action: &Action) -> Option<String> {
        if let Some(reason) = self.compare_open_refusal(action) {
            return Some(reason.into());
        }
        if !self.is_compare_tab() {
            return None;
        }
        let worktree_tab = self
            .tabs
            .active_compare()
            .is_some_and(|tab| tab.worktree_file.is_some());
        let reason = match action {
            // A commit-vs-working-tree tab has no commit range to key a
            // mark, a comment, or a reference on, and no blob pair for `E`.
            Action::ToggleReviewed if worktree_tab => REVIEWED_MARKS_NEED_A_COMMIT_RANGE,
            Action::CommentStart
            | Action::CopyEntityReference
            | Action::ExportComments
            | Action::ExternalDiff
                if worktree_tab =>
            {
                NOT_ON_WORKTREE_COMPARE
            }
            // A compare diff is commits only: there is no index side to write.
            Action::Stage => CANNOT_STAGE_COMPARE,
            Action::Unstage => CANNOT_UNSTAGE_COMPARE,
            // Remote, branch, stash, graph, and worktree writes stay on Workspace.
            Action::Fetch
            | Action::Pull
            | Action::Push
            | Action::DefaultBranch
            | Action::Branch
            | Action::BranchSubmit
            | Action::CreateBranchSubmit
            | Action::RemoveWorktree
            | Action::GraphCheckout
            | Action::GraphCreateBranch
            | Action::GraphMerge
            | Action::GraphStashApply
            | Action::GraphStashPop
            | Action::GraphStashDrop
            | Action::GraphFocusBranches
            | Action::GraphFocusClear
            | Action::GraphFocusSubmit
            | Action::StashMenu
            | Action::StashMenuEnter => SWITCH_TO_WORKSPACE_TAB,
            // The tree focus narrows the Workspace tree.
            Action::FocusThisFeature
            | Action::FocusThisRepo
            | Action::FocusClear
            | Action::FocusPromptOpen => SWITCH_TO_WORKSPACE_TAB,
            // `x` writes the worktree only while the compare head is the
            // checked-out working tree for the file.
            Action::Revert => return self.compare_revert_target().err(),
            // Only a confirm the compare tab opened may run here.
            Action::ConfirmYes | Action::ConfirmYesClean => {
                if self
                    .confirm
                    .as_ref()
                    .is_some_and(|pending| pending.is_compare_owned())
                {
                    return None;
                }
                SWITCH_TO_WORKSPACE_TAB
            }
            _ => return None,
        };
        Some(reason.into())
    }

    /// Why a folder summary in the right pane refuses `action`, or `None`.
    ///
    /// The summary hides the last file diff, which stays loaded. Keys that
    /// would act on that hidden diff refuse here, in [`Self::dispatch`] and
    /// in `palette_disabled_reason`, with the same copy. Compare `x` refuses
    /// earlier, in [`Self::compare_revert_target`]. On the focused file list
    /// `;`, `'`, and `y` keep their folder scope.
    pub(crate) fn summary_refusal(&self, action: &Action) -> Option<String> {
        let diff_focused = self.list_focus_target() == ListFocusTarget::None;
        let reason = match action {
            Action::Edit => "focus a file to edit",
            Action::ExternalDiff => "focus a file to diff",
            Action::ToggleFullContext | Action::DiffVisualStart => FOCUS_A_FILE_DIFF,
            // A drill keeps its own copy: marks are for workspace-tree files.
            Action::ToggleReviewed if self.is_compare_tab() => FOCUS_A_FILE_TO_MARK_REVIEWED,
            // A `V` highlight writes the open diff's lines.
            Action::Stage | Action::Unstage | Action::Revert
                if self.diff_visual_anchor.is_some() =>
            {
                FOCUS_A_FILE_DIFF
            }
            Action::CommentStart | Action::CopyEntityReference | Action::ExportComments
                if diff_focused =>
            {
                FOCUS_A_FILE_DIFF
            }
            _ => return None,
        };
        self.folder_summary().is_some().then(|| reason.into())
    }

    /// Why a command that opens a compare tab cannot run, or `None`.
    ///
    /// Diff vs default / branch / commit need a concrete checkout with a
    /// born HEAD; Diff vs default also needs a default tip. Diff commit vs
    /// parent needs a focused graph commit that has a parent.
    fn compare_open_refusal(&self, action: &Action) -> Option<&'static str> {
        match action {
            Action::CompareVsDefault | Action::CompareVsBranch | Action::CompareVsCommit => {
                let Some(checkout) = self.compare_target_checkout() else {
                    return Some(FOCUS_A_CHECKOUT);
                };
                match self.checkout_head_and_default(&checkout) {
                    None => Some(FOCUS_A_CHECKOUT),
                    Some(("", _)) => Some(HEAD_HAS_NO_COMMIT),
                    Some((_, None)) if matches!(action, Action::CompareVsDefault) => {
                        Some(DEFAULT_BRANCH_NOT_FOUND)
                    }
                    Some(_) => None,
                }
            }
            Action::CompareCommitVsParent => self.commit_vs_parent_target().err(),
            _ => None,
        }
    }

    /// True when `action` is a compare-tab `x`, which the right-pane
    /// no-op gate must let through: it reverts the open diff's file.
    pub(crate) fn compare_revert_runs(&self, action: &Action) -> bool {
        self.is_compare_tab() && matches!(action, Action::Revert)
    }

    /// Apply `action` and return the [`Effect`] the event loop should run.
    pub fn dispatch(&mut self, action: Action) -> Effect {
        if !matches!(action, Action::FoldToggle | Action::PointerMove { .. }) {
            self.z_pending_at = None;
        }
        if !matches!(
            action,
            Action::ArmGChord
                | Action::None
                | Action::PointerMove { .. }
                | Action::WatchTick
                | Action::FetchTick
                | Action::Release
        ) {
            self.g_pending_at = None;
        }
        // Esc with an outage toast showing only dismisses it, on every tab,
        // before any tab handler or gate can step back.
        if self.esc_dismisses_outage_toasts(&action) {
            if matches!(action, Action::BackClick) {
                self.cancel_mouse_drag();
            }
            self.dismiss_outage_toasts();
            return Effect::None;
        }
        // The PRs tab answers its own keys and refuses writes and the
        // Workspace pane keys, before any gate reads the parked tree.
        if self.is_prs_tab() {
            if let Some(reason) = self.prs_tab_refusal(&action) {
                self.status = StatusMessage::warn(reason);
                return Effect::None;
            }
            if let Some(effect) = self.dispatch_prs_tab(&action) {
                return effect;
            }
        }
        // `-` picks its meaning from the tab and the focused row.
        if matches!(action, Action::ExplorerReveal) {
            return self.explorer_reveal();
        }
        // An Explorer tab answers its own keys and refuses writes.
        let explorer_tab = self.is_explorer_tab();
        if explorer_tab {
            if let Some(reason) = self.explorer_tab_refusal(&action) {
                self.status = StatusMessage::warn(reason);
                return Effect::None;
            }
            if let Some(effect) = self.dispatch_explorer_tab(&action) {
                return effect;
            }
        }
        // The Workspace gates below read the parked tree, so an Explorer
        // tab skips them.
        if let Some(reason) = self
            .compare_refusal(&action)
            .or_else(|| self.blame_refusal(&action))
        {
            self.status = StatusMessage::warn(reason);
            return Effect::None;
        }
        if let Some(reason) = self.summary_refusal(&action).filter(|_| !explorer_tab) {
            self.status = StatusMessage::warn(reason);
            return Effect::None;
        }
        let visual_write = self.diff_visual_anchor.is_some()
            && matches!(action, Action::Stage | Action::Unstage | Action::Revert);
        // Compare `x` also runs from the focused diff (the open file).
        let visual_write = visual_write || self.compare_revert_runs(&action);
        let noop = !explorer_tab
            && dispatch_is_noop(
                &action,
                self.nav_depth(),
                self.focus == FocusPane::Right,
                self.list_focus_target(),
            );
        if noop && !matches!(action, Action::FoldToggle) && !visual_write {
            if let Some(reason) = dispatch_noop_reason(
                &action,
                self.nav_depth(),
                self.focus == FocusPane::Right,
                self.list_focus_target(),
            ) {
                self.status = StatusMessage::warn(reason);
            }
            return Effect::None;
        }
        match action {
            // The live loop stores the pointer before dispatch.
            Action::PointerMove { .. } => Effect::None,
            action @ (Action::PanDiff(_) | Action::ScrollWheel { .. }) => {
                self.dispatch_hscroll(action)
            }
            action @ (Action::NavEnter | Action::NavEsc) => self.dispatch_drill(action),
            Action::GoToLine(line) => self.go_to_line(line),
            action @ (Action::PopoverOpenFocused
            | Action::PopoverMove(_)
            | Action::PopoverRun
            | Action::PopoverCopyLine
            | Action::PopoverClose) => self.dispatch_popover(action),
            // `dispatch` already ended the chord above.
            Action::GChordCancel => Effect::None,
            action @ (Action::FocusThisFeature
            | Action::FocusThisRepo
            | Action::FocusClear
            | Action::FocusPromptOpen
            | Action::FocusPromptChar(_)
            | Action::FocusPromptBackspace
            | Action::FocusPromptSubmit
            | Action::FocusPromptCancel) => self.dispatch_focus(action),
            // Report-only, from every tab: no gate above refuses these.
            action @ (Action::OpenDoctor
            | Action::DoctorMove(_)
            | Action::DoctorArrow(_)
            | Action::DoctorWheel(_)
            | Action::DoctorTop
            | Action::DoctorBottom
            | Action::DoctorCopy
            | Action::DoctorRerun
            | Action::DoctorClose) => self.dispatch_doctor(action),
            action @ (Action::Fetch
            | Action::Pull
            | Action::DefaultBranch
            | Action::Refresh
            | Action::Stage
            | Action::Unstage
            | Action::Revert
            | Action::ConfirmYes
            | Action::ConfirmYesClean
            | Action::ConfirmNo
            | Action::ConfirmEnter
            | Action::RemoveWorktree
            | Action::Push
            | Action::StashMenu
            | Action::StashMenuChar(_)
            | Action::StashMenuEnter
            | Action::StashMenuCancel
            | Action::Branch
            | Action::BranchMove(_)
            | Action::BranchChar(_)
            | Action::BranchBackspace
            | Action::BranchSubmit
            | Action::BranchCancel
            | Action::CreateBranchChar(_)
            | Action::CreateBranchBackspace
            | Action::CreateBranchSubmit
            | Action::CreateBranchCancel
            | Action::GraphStashApply
            | Action::GraphStashPop
            | Action::GraphStashDrop
            | Action::GraphCheckout
            | Action::GraphCreateBranch
            | Action::GraphMerge) => self.dispatch_write(action),
            action @ (Action::FoldToggle
            | Action::Quit
            | Action::BackOrQuit
            | Action::CtrlC
            | Action::ToggleHelp
            | Action::HelpScroll(_)
            | Action::Move(_)
            | Action::MoveToStart
            | Action::MoveToEnd
            | Action::PageMove(_)
            | Action::FoldToggleSubtree
            | Action::ArmGChord
            | Action::FoldClose
            | Action::FoldOpen
            | Action::ToggleShowHidden
            | Action::ToggleTreeMode
            | Action::ToggleReviewed
            | Action::FocusLeft
            | Action::FocusRight
            | Action::ToggleFullContext
            | Action::Click { .. }
            | Action::CtrlClick { .. }
            | Action::Drag { .. }
            | Action::Release
            | Action::BackClick
            | Action::ResizeTree(_)
            | Action::ToggleFullWidthPane
            | Action::ToggleDiffMode
            | Action::ToggleDiffWrap
            | Action::ToggleIgnoreWhitespace
            | Action::ToggleCommitMsgExpand
            | Action::ResizeCommitMsg(_)
            | Action::ExplorerReveal
            | Action::ToggleLineBlame
            | Action::ToggleMouse
            | Action::ToggleActivitySparkline
            | Action::SearchStart
            | Action::SearchChar(_)
            | Action::SearchBackspace
            | Action::SearchSubmit
            | Action::SearchCancel
            | Action::SearchNext
            | Action::SearchPrev
            | Action::Edit
            | Action::ExternalDiff
            | Action::WatchTick
            | Action::FetchTick
            | Action::GraphFocusBranches
            | Action::GraphFocusClear
            | Action::GraphFocusMove(_)
            | Action::GraphFocusChar(_)
            | Action::GraphFocusBackspace
            | Action::GraphFocusToggle
            | Action::GraphFocusSubmit
            | Action::GraphFocusCancel
            | Action::SetTheme(_)
            | Action::DiffVisualStart
            | Action::DiffVisualCancel
            | Action::DiffVisualUnmapped
            | Action::CommentStart
            | Action::CommentInput(_)
            | Action::CommentSubmit
            | Action::CommentCancel
            | Action::CommentToggleResolved
            | Action::ExportComments
            | Action::ExportCommentsCancel
            | Action::CopyEntityReference
            | Action::OpenPullRequest
            | Action::OpenPullRequestCi
            | Action::CopyPullRequestUrl
            | Action::RefreshPullRequest
            | Action::RefreshPullRequests
            | Action::OpenPrsTab
            | Action::ToggleFinishedPrGroups
            | Action::ViewRemotely
            | Action::ToggleQuickOpen(_)
            | Action::QuickOpenMove(_)
            | Action::QuickOpenChar(_)
            | Action::QuickOpenBackspace
            | Action::QuickOpenSubmit
            | Action::QuickOpenEscape
            | Action::ToggleSearchFiles
            | Action::SearchFilesChar(_)
            | Action::SearchFilesBackspace
            | Action::SearchFilesMove(_)
            | Action::SearchFilesPage(_)
            | Action::SearchFilesToggleScope
            | Action::SearchFilesToggleOption(_)
            | Action::SearchFilesEscape
            | Action::SearchFilesSubmit
            | Action::SearchFilesEdit
            | Action::CompareVsDefault
            | Action::CompareVsBranch
            | Action::CompareVsCommit
            | Action::CompareCommitVsParent
            | Action::BlameCommitVsParent
            | Action::BlamePreviousChange
            | Action::BlameCommitVsWorktree
            | Action::BlameRevealGraph
            | Action::BlameMenu
            | Action::BlameMenuChar(_)
            | Action::BlameMenuEnter
            | Action::BlameMenuCancel
            | Action::CloseTab
            | Action::NextTab
            | Action::PreviousTab
            | Action::JumpToTab(_)
            | Action::PreviousFileTab
            | Action::NextFileTab
            | Action::ComparePickerMove(_)
            | Action::ComparePickerChar(_)
            | Action::ComparePickerBackspace
            | Action::ComparePickerSubmit
            | Action::ComparePickerCancel
            | Action::Resize { .. }
            | Action::None) => self.dispatch_keymap(action, noop),
        }
    }
}
