//! Elm-style Action / Effect for the ratatui TUI.

use std::path::PathBuf;

use super::drill::CommitFileSource;
use super::pull_request::PrPage;
use super::remote_view::RemoteTarget;
use super::theme::ThemeId;
use crate::git::StashTarget;

/// User or system input that changes TUI state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Quit at once (the palette Quit row).
    Quit,
    /// `q`: go one step back as [`Self::NavEsc`] does. With no step left it
    /// closes a compare, Explorer, or PRs tab; on the Workspace tab the first
    /// press prompts and a second within
    /// [`super::ctrl_c_exit::CTRL_C_EXIT_MS`] quits.
    BackOrQuit,
    /**
     * Double Ctrl-C quit chord.
     *
     * First press prompts; second within [`super::ctrl_c_exit::CTRL_C_EXIT_MS`]
     * quits, from anywhere.
     */
    CtrlC,
    ToggleHelp,
    /// Scroll the `?` help body by this many rows (positive is down).
    ///
    /// Clamped to the last painted
    /// [`super::state::LayoutHit::help_scroll_max`].
    HelpScroll(i32),
    Move(i32),
    MoveToStart,
    MoveToEnd,
    PageMove(i32),
    FoldToggle,
    /**
     * Second `z` within [`super::keys::DOUBLE_TAP_MS`].
     *
     * Subtree fold. First `z` already applied [`Self::FoldToggle`].
     */
    FoldToggleSubtree,
    /**
     * First `g` of a `gg` chord.
     *
     * Dispatch arms a pending timer and does not move the cursor.
     */
    ArmGChord,
    FoldClose,
    FoldOpen,
    ToggleShowHidden,
    ToggleTreeMode,
    Fetch,
    Pull,
    DefaultBranch,
    Refresh,
    ToggleReviewed,
    FocusLeft,
    FocusRight,
    /// Horizontal pan on the focused pane (tree, graph, commit-files, or diff).
    ///
    /// Positive looks right. Rows stay clipped to the pane; this only
    /// shifts the viewport. Keyboard `h` / `l` / Shift+arrows.
    PanDiff(i32),
    /// Toggle unlimited `-U` context on the focused file diff.
    ToggleFullContext,
    Click {
        col: u16,
        row: u16,
    },
    /// Left mouse button press with Ctrl held.
    ///
    /// On a painted PR badge it selects the row (as [`Action::Click`]) and
    /// opens that row's PR. Anywhere else it is the same as
    /// [`Action::Click`].
    CtrlClick {
        col: u16,
        row: u16,
    },
    /// Pointer motion with no button held (any-event tracking, DECSET 1003).
    ///
    /// The live loop handles it before busy gating and dispatch: it stores
    /// the pointer and redraws only when the hovered tab `[✗]`, icon, or
    /// search option chip changes.
    /// [`super::state::AppState::dispatch`] treats it as a no-op that keeps
    /// `g` / `z` chords armed.
    PointerMove {
        col: u16,
        row: u16,
    },
    Drag {
        col: u16,
        row: u16,
    },
    Release,
    /// Right mouse button press: one step back, the same as Esc.
    ///
    /// Only Normal mode and visual-line highlight map it. A pending `z` /
    /// `g` chord maps it like Esc (no step back). Overlays drop it. Ignored
    /// while mouse capture is off.
    BackClick,
    /// Move the tree / right split by this many 5% steps (`<` / `>`).
    ///
    /// Negative narrows the tree. Clamped and saved per workspace like a
    /// divider drag. Ends a full-width pane ([`Self::ToggleFullWidthPane`]).
    ResizeTree(i32),
    /// Give the focused pane the full width, or bring the split back (`|`).
    ///
    /// Session-only. While it is on, the focused pane is the one shown.
    ToggleFullWidthPane,
    ToggleDiffMode,
    /// Toggle soft word-wrap on file diffs (`\`).
    ///
    /// Session-only, like mouse. Wrap uses display columns.
    /// Horizontal pan is a no-op while wrap is on.
    ToggleDiffWrap,
    /// Ignore or show whitespace changes in every diff (`w`).
    ///
    /// One global setting: every diff load adds `-w` while it is on. The
    /// last-used value is saved to the UI-state store.
    ToggleIgnoreWhitespace,
    /// Toggle expand of the selected commit / stash message (`M`).
    ///
    /// Session-only, like wrap and mouse. Graph list rows stay one line.
    /// The graph selection footer and the commit-files footer wrap the
    /// full subject plus body when this is on.
    ToggleCommitMsgExpand,
    /// Change the expanded commit-message footer height by this many
    /// message rows. Palette only (Shorter / Taller commit message): no key
    /// is bound.
    ///
    /// Session-only, like `<` / `>`: nothing is saved. The launch value is
    /// the UI-state store value a mouse drag of the footer's top rule saved,
    /// else `viewDefaults.commitMessageLines`. Clamped to 1..=20 rows. The
    /// footer keeps this height whatever the selected message is.
    ResizeCommitMsg(i32),
    /// `-`. On an Explorer tab: move the tree cursor to the parent folder.
    /// On the Workspace tab with the tree focused on a row in a checkout
    /// (repo, worktree, folder, or file row): open or focus that checkout's
    /// Explorer tab and reveal the row (also the Open in Explorer palette
    /// row). Anywhere else (a workspace or group row, another pane, a
    /// compare tab) it refuses with a warning on the status line;
    /// the palette row is disabled there and on an Explorer tab.
    ExplorerReveal,
    /// Toggle the current-line blame annotation (`B`).
    ///
    /// Session-only, like wrap. `viewDefaults.lineBlame` sets the launch
    /// value. Runs on Explorer tabs too.
    ToggleLineBlame,
    /// Mouse wheel. Positive `delta` is down / right.
    ///
    /// Vertical (`horizontal: false`) moves the list cursor under the
    /// pointer (tree, graph, commit files, or file-diff rows). The viewport
    /// keeps that focused row near the vertical middle. Horizontal
    /// (wheel left/right, or Shift+wheel) pans the pane under the pointer
    /// without changing the focused row.
    /// Over the workspace tree that matches the right pane: scroll does not
    /// steal the cursor. When a file diff has long lines, trackpad hscroll
    /// over the left pane pans that diff. Click still selects. Keyboard
    /// `h` / `l` are unchanged.
    ScrollWheel {
        col: u16,
        row: u16,
        delta: i32,
        horizontal: bool,
    },
    SearchStart,
    SearchChar(char),
    SearchBackspace,
    SearchSubmit,
    SearchCancel,
    SearchNext,
    SearchPrev,
    Stage,
    Unstage,
    Revert,
    ConfirmYes,
    ConfirmYesClean,
    ConfirmNo,
    /// Enter on a confirm box. It does not confirm; the status names the key that does.
    ConfirmEnter,
    Edit,
    /// Open the focused file in the configured external diff tool (`E`).
    ExternalDiff,
    WatchTick,
    FetchTick,
    RemoveWorktree,
    Push,
    StashMenu,
    StashMenuChar(char),
    StashMenuEnter,
    StashMenuCancel,
    Branch,
    BranchMove(i32),
    BranchChar(char),
    BranchBackspace,
    BranchSubmit,
    BranchCancel,
    CreateBranchChar(char),
    CreateBranchBackspace,
    CreateBranchSubmit,
    CreateBranchCancel,
    /**
     * Focus the tree on the feature of the focused row's branch (`*`): the
     * ticket-like token of the branch name. When the applied focus query is
     * already that token, clear it instead.
     */
    FocusThisFeature,
    /**
     * Focus the tree on the family primary repo path of the focused row
     * (palette only).
     */
    FocusThisRepo,
    /**
     * Clear the tree focus query (palette only; a click on the focus chip
     * does the same).
     */
    FocusClear,
    /**
     * Open the focus prompt, prefilled with the applied focus query
     * (palette only).
     */
    FocusPromptOpen,
    /**
     * Type one character into the focus prompt; the tree previews the
     * draft live.
     */
    FocusPromptChar(char),
    /**
     * Delete the last focus prompt character; the tree previews the draft
     * live.
     */
    FocusPromptBackspace,
    /**
     * Apply the focus prompt draft (Enter). An empty draft clears the
     * focus.
     */
    FocusPromptSubmit,
    /**
     * Close the focus prompt and restore the focus that was applied before
     * it opened (Esc).
     */
    FocusPromptCancel,
    /// Open the comment overlay on the focused row or diff line (`;`).
    CommentStart,
    /// Start visual-line highlight on a focused file diff (`V`).
    DiffVisualStart,
    /// Leave visual-line highlight without commenting (Esc).
    DiffVisualCancel,
    /// A key with no meaning during visual-line highlight. Says Esc exits.
    DiffVisualUnmapped,
    /// Feed one key to the comment textarea (`tui-textarea` map).
    ///
    /// Shift+Enter is a newline. Unmodified Enter is [`Self::CommentSubmit`].
    CommentInput(crossterm::event::KeyEvent),
    CommentSubmit,
    CommentCancel,
    /// Toggle resolve on the open comment overlay (`Ctrl-R`). Enter persists.
    CommentToggleResolved,
    /// Copy focused-scope comments as markdown (`y`).
    ExportComments,
    ExportCommentsCancel,
    /// Copy a pasteable entity reference for the focused row (`'`).
    CopyEntityReference,
    /// Open the PR of the focused branch row in the browser (`gx`).
    ///
    /// The target is a tree checkout row or a graph worktree row with a
    /// branch. Any other row sets the status `no PR for this row`.
    OpenPullRequest,
    /// Open the CI page of the PR of the focused branch row in the browser
    /// (`gc`, palette Open PR CI).
    ///
    /// Same target rule as [`Self::OpenPullRequest`]. A PR the badge already
    /// knows opens its [`super::pr_status::CiLink`] at once; with no answer
    /// yet, a fresh lookup finds the PR first.
    OpenPullRequestCi,
    /// Copy the URL of the PR of the focused branch row (palette Copy PR
    /// URL, the PR popover Copy URL line).
    CopyPullRequestUrl,
    /// Look the PR of the focused branch row up again now ("Refresh this
    /// PR"; `r` inside a pinned PR popover).
    ///
    /// In a pinned popover it refreshes the PRs the popover shows and keeps
    /// the popover open; a pinned popover with no PR section ignores it.
    RefreshPullRequest,
    /// Look the PR of every checkout with a GitHub or GitLab remote up
    /// again now (palette Refresh PRs).
    RefreshPullRequests,
    /// Open the PRs tab, or focus it when it is open (`gp`, palette PRs
    /// tab, a click on the workspace PR total).
    OpenPrsTab,
    /// Fold every finished group of the PRs tab, or unfold them all when
    /// every one is folded (`Z` on the PRs tab).
    ToggleFinishedPrGroups,
    /// Open the forge web page of the focused entity in the browser (`gw`).
    ///
    /// A repository row opens the repository home, a checkout or graph
    /// worktree row its branch, a graph commit its commit page, and a file
    /// or directory row that path at the checkout branch (a file from a
    /// commit or compare list at that commit). A focused diff or Explorer
    /// file line adds its line anchor. A worker checks
    /// that the entity is on the remote first; when it is not, or the row
    /// has nothing with a web page (a stash, uncommitted changes, a group),
    /// the status line says so and nothing opens.
    ViewRemotely,
    /// Pin a popover over every icon of the focused row (`gh`).
    ///
    /// One section per icon, in paint order. A row with no icon sets the
    /// status `no icons on this row`.
    PopoverOpenFocused,
    /// Move the pinned popover focus to the next (`1`) or previous (`-1`)
    /// field or action line (`j` / `k`).
    PopoverMove(i32),
    /// Run the focused action line of the pinned popover (Enter).
    ///
    /// The popover closes, then the line's own [`Action`] dispatches through
    /// the usual gates. A disabled line keeps the popover open and puts the
    /// gate reason on the status line.
    PopoverRun,
    /// Copy the focused line of the pinned popover (`y`).
    PopoverCopyLine,
    /// End a pending `g` chord and do nothing else: a second key the
    /// chord does not bind and that has no action of its own (Esc, an
    /// unbound key; in a pinned popover any key but `x` / `c`).
    GChordCancel,
    /// Close the pinned popover (Esc, right click).
    PopoverClose,
    NavEnter,
    NavEsc,
    GraphStashApply,
    GraphStashPop,
    GraphStashDrop,
    GraphCheckout,
    GraphCreateBranch,
    GraphMerge,
    /// Open the graph branch-focus overlay (`o`).
    ///
    /// Graph list, or a highlighted repo / worktree row. Same overlay.
    GraphFocusBranches,
    /// Restore `--all` history (`O`).
    ///
    /// Graph list, or a highlighted repo / worktree with an active focus.
    GraphFocusClear,
    GraphFocusMove(i32),
    GraphFocusChar(char),
    GraphFocusBackspace,
    GraphFocusToggle,
    GraphFocusSubmit,
    GraphFocusCancel,
    /// Apply this theme and save it as the last-used theme.
    ///
    /// Enter on a palette `Theme: …` row. Focusing that row only previews
    /// the theme; it does not dispatch this action.
    SetTheme(ThemeId),
    ToggleMouse,
    /// Show or hide the tree commit-activity sparkline (palette only, no
    /// key).
    ///
    /// Saves the new value to the UI-state store at once. Turning it on
    /// queues the activity count for every repo.
    ToggleActivitySparkline,
    /// Open the Doctor setup checkup (palette only, no key).
    ///
    /// The overlay opens in a checking state and asks for
    /// [`Effect::RunDoctor`]: the probe runs on a blocking worker. Report
    /// only: opening writes nothing.
    OpenDoctor,
    /// Move the Doctor cursor by this many rows (`j` / `k`, page keys).
    /// Clamped to the rows.
    DoctorMove(i32),
    /// Up (`-1`) / Down (`1`) arrow key in the Doctor: moves the cursor
    /// like [`Action::DoctorMove`] and records arrow keys for the live
    /// mouse wheel test (a terminal with mouse reporting off turns the
    /// wheel into arrow keys).
    DoctorArrow(i32),
    /// Mouse wheel event in the Doctor: records the live mouse wheel test
    /// and moves the cursor by this many rows (wheel down `1`, up `-1`; `0`
    /// for a horizontal wheel, which only records).
    DoctorWheel(i32),
    /// Doctor cursor to the first row (`g`).
    DoctorTop,
    /// Doctor cursor to the last row (`G`).
    DoctorBottom,
    /// `y` in the Doctor: copy the focused row's fix line.
    DoctorCopy,
    /// `r` in the Doctor: run the probe again.
    DoctorRerun,
    /// Esc / `q` in the Doctor: close it. A probe still running is dropped.
    DoctorClose,
    /// Open or close the Quick Open overlay (`:` commands, Ctrl-p / `F` files).
    ///
    /// [`QuickOpenEntry`] picks the starting mode on open. The keymap sends
    /// it only while the overlay is closed (inside it Ctrl-p moves and `:` /
    /// `F` type); a dispatch while it is up closes it with no run.
    ToggleQuickOpen(QuickOpenEntry),
    /// Move the Quick Open highlight (arrows, Ctrl-n / Ctrl-p).
    QuickOpenMove(i32),
    /// Append a query character (`>` first switches to commands mode, `#`
    /// first hands off to search in files).
    QuickOpenChar(char),
    /// Delete the last query character.
    QuickOpenBackspace,
    /// Commands mode: close, then dispatch the highlighted enabled command.
    /// Files mode: act on the highlighted file hit.
    QuickOpenSubmit,
    /// Esc: clear the typed query; on an empty query, close the overlay
    /// with no run.
    ///
    /// Commands mode keeps its `>` prefix, so the first Esc goes back to
    /// `>` and the next one closes.
    QuickOpenEscape,
    /// Open or close the search-in-files dialog (Ctrl-f).
    ///
    /// Opening follows the focused scope and restores the last dialog when
    /// it searched that same scope. Inside the dialog Ctrl-f closes it.
    ToggleSearchFiles,
    /// Append a character to the search query. From the results zone it
    /// goes back to the query zone first.
    SearchFilesChar(char),
    /// Delete the last search query character (back to the query zone).
    SearchFilesBackspace,
    /// Move the highlighted hit by `delta` rows (arrows, Ctrl-n / Ctrl-p,
    /// `j` / `k` in the results zone). Enters the results zone.
    SearchFilesMove(i32),
    /// PgUp / PgDn: move the highlighted hit by `pages` times the painted
    /// results height. Enters the results zone.
    SearchFilesPage(i32),
    /// Tab: widen the dialog to all repos, or back to the focused scope.
    SearchFilesToggleScope,
    /// A click on an option chip (`Aa` / `ab` / `.*`): flip that match
    /// option and search again.
    SearchFilesToggleOption(SearchFilesOption),
    /// Esc: clear the typed query; on an empty query, close the dialog and
    /// park it for the next Ctrl-f.
    SearchFilesEscape,
    /// Enter: park the dialog and open the highlighted hit's file in a file
    /// tab at the hit line, with the in-file search armed on the query
    /// (literal mode only).
    SearchFilesSubmit,
    /// `e` in the results zone: park the dialog and open the highlighted
    /// hit's file in `$EDITOR` at the hit line.
    SearchFilesEdit,
    /// Open or focus a compare tab versus the checkout default tip.
    CompareVsDefault,
    /// Open the compare-only branch picker.
    CompareVsBranch,
    /// Open the compare picker over HEAD's ancestors (HEAD excluded); the
    /// picked commit is the base of a live `<sha>...HEAD` tab.
    CompareVsCommit,
    /// Open or focus a compare tab of the focused graph commit versus its
    /// first parent (`<sha>^...<sha>`, head pinned to `<sha>`).
    CompareCommitVsParent,
    /// Open or focus a compare tab of the focused line's blame commit
    /// versus its first parent (`<sha>^...<sha>`, head pinned to `<sha>`).
    BlameCommitVsParent,
    /// Find the commit that changed the focused line before its blame
    /// commit, then open that commit versus its first parent.
    BlamePreviousChange,
    /// Open or focus a compare tab of the focused line's file at its blame
    /// commit against that file in the working tree now.
    BlameCommitVsWorktree,
    /// Select the focused line's blame commit in the Workspace graph,
    /// loading older pages until it shows.
    BlameRevealGraph,
    /// Open the `A` blame-actions menu for the focused line. Refused with
    /// the blame actions' copy when the line has no committed blame.
    BlameMenu,
    /// A key typed in the blame-actions menu (`c` / `p` / `w` / `g` pick a
    /// row; any other key is ignored).
    BlameMenuChar(char),
    /// Enter in the blame-actions menu: run the first row.
    BlameMenuEnter,
    /// Esc or `q` in the blame-actions menu: close it.
    BlameMenuCancel,
    /// Close the active compare, file, or Explorer tab.
    CloseTab,
    /// Cycle to the next tab (`gt`).
    NextTab,
    /// Cycle to the previous tab (`gT`).
    PreviousTab,
    /// Absolute tab index. `1` is Workspace.
    JumpToTab(u8),
    /// `[` on an Explorer tab: activate the previous inner file tab
    /// (wrapping) and select its file in the tree.
    PreviousFileTab,
    /// `]` on an Explorer tab: activate the next inner file tab (wrapping)
    /// and select its file in the tree.
    NextFileTab,
    /**
     * Put the focused line view's cursor on this 1-based line (`:<n>` in
     * Quick Open commands mode).
     *
     * `0` means line 1; a line past the end means the last line.
     */
    GoToLine(usize),
    /// Move the compare picker highlight.
    ComparePickerMove(i32),
    /// Append a compare picker filter character.
    ComparePickerChar(char),
    /// Delete the last compare picker filter character.
    ComparePickerBackspace,
    /// Open or focus the highlighted compare branch or commit.
    ComparePickerSubmit,
    /// Close the compare picker without opening a tab.
    ComparePickerCancel,
    /// Terminal size changed. Crossterm `Resize` carries the new cols/rows;
    /// ioctl can still report the previous size when the event arrives.
    Resize {
        cols: u16,
        rows: u16,
    },
    None,
}

impl Action {
    /// True when this action types one character into a focused text
    /// field.
    ///
    /// The text fields are the search prompt and the help search
    /// ([`Self::SearchChar`]), the Quick Open query, the search-in-files
    /// query, the branch, compare, and graph-focus picker filters, the
    /// new-branch name, the focus prompt, and the comment body ([`Self::CommentInput`] of a
    /// character with no Ctrl or Alt; those chords edit or move in the
    /// textarea). Menu hotkeys ([`Self::StashMenuChar`],
    /// [`Self::BlameMenuChar`]), moves, and edits are not typing.
    pub(crate) fn types_text(&self) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        match self {
            Self::SearchChar(_)
            | Self::QuickOpenChar(_)
            | Self::SearchFilesChar(_)
            | Self::BranchChar(_)
            | Self::ComparePickerChar(_)
            | Self::GraphFocusChar(_)
            | Self::CreateBranchChar(_)
            | Self::FocusPromptChar(_) => true,
            Self::CommentInput(key) => {
                matches!(key.code, KeyCode::Char(_))
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            }
            _ => false,
        }
    }
}

/// Mode the Quick Open overlay starts in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickOpenEntry {
    /// Ctrl-p or `F` from Normal, highlight, or a pending `z` / `g` chord:
    /// files mode, empty query.
    Files,
    /// `:` from Normal, highlight, or a pending `z` / `g` chord: commands
    /// mode with `>` already in the query.
    Commands,
}

/// Match option chip of the search-in-files dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchFilesOption {
    /// `Aa` chip: match case exactly (off is smart case).
    Case,
    /// `ab` chip: whole words only.
    WholeWord,
    /// `.*` chip: the query is a regular expression (off is literal text).
    Regex,
}

/// LEFT/RIGHT pair for [`Effect::ExternalDiff`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternalDiffKind {
    /// HEAD vs worktree (`prepare_worktree_diff`).
    Worktree,
    /// Blob temps at `left_rev` and `right_rev` (`prepare_rev_diff`).
    Rev {
        left_rev: String,
        right_rev: String,
        /// LEFT blob path when it differs from `Effect::ExternalDiff.path` (rename).
        left_path: Option<String>,
    },
}

/// Side effect requested after dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Quit,
    /// Per-repo writes applied in first-seen order when the focused scope
    /// spans more than one repo. A single-repo write stays a plain Stage,
    /// Unstage, or Revert.
    Batch(Vec<Effect>),
    Fetch {
        repos: Vec<String>,
    },
    Pull {
        repos: Vec<String>,
    },
    DefaultBranch {
        repos: Vec<String>,
    },
    /// Reload every checkout (`r` on the workspace row or No-updates group).
    ReloadSnapshot,
    /// Reload one checkout (`r` on a repo, checkout, file, or dir row).
    ReloadRepo {
        repo: String,
    },
    LoadRightPane,
    Stage {
        repo: String,
        paths: Vec<String>,
    },
    Unstage {
        repo: String,
        paths: Vec<String>,
    },
    /// Apply a unified patch to the index (`git apply --cached`).
    ///
    /// `reverse` is `git apply --reverse --cached`. Visual-line `s` / `u`
    /// emit this. Whole-file `s` / `u` stay [`Self::Stage`] / [`Self::Unstage`].
    ApplyCachedPatch {
        repo: String,
        path: String,
        patch: String,
        reverse: bool,
    },
    /// Discard a unified patch from the worktree (`git apply --reverse`).
    ///
    /// Visual-line `x` emits this after its confirm. The index stays
    /// untouched. Whole-file `x` stays [`Self::Revert`].
    RevertPatch {
        repo: String,
        path: String,
        patch: String,
    },
    Revert {
        repo: String,
        tracked: Vec<String>,
        untracked: Vec<String>,
    },
    /// Compare-tab highlight `x`: `git apply --reverse` of a slice of the
    /// committed compare diff onto the worktree (index untouched).
    ///
    /// The worker first checks that HEAD is still `head` and `path` is
    /// clean, and aborts with a status message otherwise.
    CompareRevertPatch {
        repo: String,
        path: String,
        head: String,
        patch: String,
    },
    /// Compare-tab `x` on a file: restore it in the worktree from
    /// `merge_base` (`git restore --source=<merge_base> --worktree`).
    ///
    /// `deletes` is true for a file added on the head side. The worker
    /// checks HEAD and cleanliness first, as [`Self::CompareRevertPatch`].
    CompareRevertFile {
        repo: String,
        path: String,
        old_path: Option<String>,
        deletes: bool,
        merge_base: String,
        head: String,
    },
    /// Open `repo`/`path` in the configured editor.
    EditFile {
        /// Checkout path (snapshot `repo`).
        repo: String,
        /// Path relative to the checkout.
        path: String,
        /// 1-based line to open at, when the editor takes one. An Explorer
        /// file view and a search-in-files hit pass their line; every other
        /// producer passes `None`.
        line: Option<u32>,
    },
    /// Open LEFT/RIGHT in the configured external diff tool (`E`).
    ExternalDiff {
        repo: String,
        path: String,
        kind: ExternalDiffKind,
    },
    WatchRefresh,
    Push {
        repos: Vec<String>,
    },
    /// `P`: read the branch, remote, and first-publish flag off the loop
    /// thread, then open the push confirm for `repo`.
    PreparePush {
        repo: String,
    },
    PrepareStashMenu {
        repo: String,
    },
    StashCreate {
        repo: String,
        paths: Vec<String>,
    },
    /// Apply / pop / drop act on the stash entry that holds `stash.sha` at
    /// run time, not on the `stash@{n}` it had when it was picked.
    StashApply {
        repo: String,
        stash: StashTarget,
    },
    StashPop {
        repo: String,
        stash: StashTarget,
    },
    StashDrop {
        repo: String,
        stash: StashTarget,
    },
    PrepareBranchPicker {
        repo: String,
    },
    /// List local branches for the graph focus overlay (pumped git).
    PrepareGraphFocusPicker {
        repo: String,
    },
    CheckoutBranch {
        repo: String,
        /// Picker or graph selection. May be `origin/<name>`. Confirm Yes uses the local name.
        selected_name: String,
        /// After origin confirm Yes: `merge --ff-only` this already-fetched remote-tracking ref.
        fast_forward_ref: Option<String>,
    },
    CreateBranch {
        repo: String,
        name: String,
    },
    CreateBranchAt {
        repo: String,
        name: String,
        commit_id: String,
    },
    MergeIntoHead {
        repo: String,
        /// Branch name, `origin/…`, or commit SHA (tags resolve to the commit).
        rev: String,
        /// Overlay / status label for `rev`.
        label: String,
    },
    /// Reset confirm `y`: move `branch` to `upstream` with a guarded
    /// `git reset --keep`, as an exclusive write on the checkout's gitdir.
    ResetToUpstream {
        /// Checkout path (snapshot `repo`).
        repo: String,
        /// Local branch the reset moves.
        branch: String,
        /// Upstream ref the branch moves to, for example `origin/main`.
        upstream: String,
        /// Tip the confirm showed; the worker refuses when the branch moved.
        tip: String,
    },
    RemoveWorktree {
        primary: String,
        path: String,
        force: bool,
    },
    LoadCommitFiles {
        repo: String,
        source: CommitFileSource,
    },
    LoadCommitDiff {
        repo: String,
        source: CommitFileSource,
        path: String,
    },
    /// Leave Diff without a new load. Bumps the commit-diff generation so a
    /// late result cannot reopen Diff (Esc Diff→Files). Does not enqueue git.
    DropCommitDiff,
    /// Resolve SHAs and the committed file list for one compare tab.
    LoadCompareRange {
        tab_id: u64,
        repo: String,
        base_ref: String,
        /// `HEAD`, or the full commit id of a pinned head.
        head_ref: String,
        force: bool,
    },
    /// Load one compare-file diff.
    LoadCompareDiff {
        tab_id: u64,
        repo: String,
        source: CommitFileSource,
        path: String,
        old_path: Option<String>,
    },
    /// Find the change to a blamed line before its commit
    /// ([`crate::git::previous_line_change`]). `gen` is the session's
    /// latest request; a stale result is dropped.
    LoadBlamePrevious {
        gen: u64,
        /// Checkout path (snapshot `repo`).
        repo: String,
        /// Blame of the focused line.
        blame: Box<crate::git::LineBlame>,
    },
    /// List the compare picker rows (no checkout): local + `origin/*`
    /// branches, or HEAD's ancestors, by `kind`.
    PrepareComparePicker {
        repo: String,
        kind: super::tabs::ComparePickerKind,
    },
    /// Probe HEAD / base-tip SHAs for one compare tab after watch.
    ProbeCompareTab {
        tab_id: u64,
        repo: String,
        base_ref: String,
        /// `HEAD`, or the full commit id of a pinned head.
        head_ref: String,
        last_head: Option<String>,
        last_base_tip: Option<String>,
    },
    /// List the files of `roots` for Quick Open (`git ls-files` per root).
    /// `gen` is the overlay's index generation; a stale result is dropped.
    LoadFileIndex {
        gen: u64,
        roots: Vec<crate::file_index::IndexRoot>,
    },
    /// Fuzzy-rank `index` against `query` for Quick Open. `gen` is the
    /// overlay's score generation; a stale result is dropped.
    ScoreFiles {
        gen: u64,
        index: std::sync::Arc<crate::file_index::FileIndex>,
        query: String,
    },
    /// List the files of `roots` for the search-in-files dialog
    /// (`git ls-files` per root). `gen` is the dialog's index generation; a
    /// stale result is dropped.
    LoadSearchIndex {
        gen: u64,
        roots: Vec<crate::file_index::IndexRoot>,
    },
    /// Search one chunk of `index` for `query` from entry `start`, at most
    /// `room` more hits. `gen` is the dialog's search generation: a newer
    /// one stops the running chunk between files, and apply drops a stale
    /// result.
    SearchFilesChunk {
        gen: u64,
        index: std::sync::Arc<crate::file_index::FileIndex>,
        query: String,
        options: crate::file_search::SearchOptions,
        start: usize,
        room: usize,
    },
    /// List one Explorer folder on the blocking pool
    /// ([`super::explorer::list_dir`]). `req` is the folder's newest
    /// request id on the tab; a stale result is dropped.
    LoadExplorerDir {
        tab_id: u64,
        req: u64,
        /// Checkout path (snapshot `repo`).
        repo: String,
        /// Folder relative to the checkout (`""` is the root).
        rel_dir: String,
        /// The folder is gitignored: every child is too, and git is not
        /// asked.
        parent_ignored: bool,
    },
    /// Load one Explorer inner file tab on the blocking pool: the
    /// whole-file worktree diff of a changed file (`change` set, the
    /// Workspace diff pane's load at full context) or the body of a clean
    /// one. `gen` is the inner tab's load generation; a stale result is
    /// dropped.
    LoadExplorerPreview {
        tab_id: u64,
        gen: u64,
        /// Checkout path (snapshot `repo`).
        repo: String,
        /// Path relative to the checkout.
        path: String,
        /// Snapshot change of a changed file; `None` reads the file.
        change: Option<crate::snapshot::FileChange>,
    },
    /// Look up the PR of `branch` on a worker, then open its `page` in the
    /// browser.
    ///
    /// The lookup is always fresh and also updates the PR cache. The status
    /// line reports the result.
    OpenPullRequest {
        /// Checkout path (snapshot `repo`).
        repo: PathBuf,
        /// Branch checked out there.
        branch: String,
        /// The PR page (`gx`) or its CI page (`gc`).
        page: PrPage,
    },
    /// Open `page` of the known PR `pr_ref` at `url` in the browser on a
    /// worker: its CI page (`gc` on a row whose PR answer is known), or the
    /// PR itself (Enter or `gx` on a PRs tab row of a stack member that no
    /// checkout has). No lookup runs.
    ///
    /// The status line reports the result.
    OpenKnownPullRequest {
        /// `#318` (GitHub) or `!12` (GitLab), for the status line.
        pr_ref: String,
        /// The PR's URL, or its [`super::pr_status::CiLink::url`].
        url: String,
        /// Which page `url` is.
        page: PrPage,
    },
    /// Check on a worker that `target` is on the remote of `checkout`, then
    /// open its forge page in the browser.
    ///
    /// The status line reports the result: the opened page, or why nothing
    /// opened ([`super::remote_view::resolve`]).
    ViewRemotely {
        /// Checkout path (snapshot `repo`).
        checkout: PathBuf,
        /// The entity whose page opens.
        target: RemoteTarget,
    },
    /// Resolve the remote URL of each `(checkout, branch)` on its known
    /// default branch, with git only (no forge CLI), so commit links work
    /// where no PR is looked up.
    ResolveCheckoutRemotes {
        /// Checkout path (snapshot `repo`) and its default branch.
        targets: Vec<(PathBuf, String)>,
    },
    /// Look up the PR of each `(checkout, branch)` for its row badge.
    ///
    /// At most two lookups run at once. A failed lookup stays silent.
    LookupPullRequests {
        /// Checkout path (snapshot `repo`) and the branch to look up.
        targets: Vec<(PathBuf, String)>,
    },
    /// Count the last 14 days of local-branch commits of each repo for the
    /// tree sparklines, one low-priority worker job per repo.
    LoadActivity {
        /// Activity keys (primary checkout paths) to count, in order.
        checkouts: Vec<String>,
    },
    /// Fetch the popover detail of PR `number` for `branch` of checkout
    /// `repo` at `remote` on a worker.
    ///
    /// Shares the badge lookup slots and the quit cancel flag. The answer
    /// lands only while the cache still waits for it.
    LookupPullRequestDetail {
        /// Checkout path (snapshot `repo`).
        repo: PathBuf,
        /// Branch checked out there.
        branch: String,
        /// Remote URL the badge lookup resolved.
        remote: String,
        /// GitHub PR number or GitLab MR iid from the badge answer.
        number: u64,
        /// Request id; only the answer to the newest request lands.
        request: u64,
    },
    /// Run the PR title command `cmd` for the ticket groups of `groups` on
    /// a blocking worker ([`super::pr_groups::TitleCache::fill`]).
    ///
    /// Latest-only: a newer fill replaces one still queued. The titles
    /// land as one batch and replace the ones on screen.
    FillPrTitles {
        /// The program to run (`prTitleCommand`).
        cmd: PathBuf,
        /// The groups of the PRs tab; only ticket groups run the command.
        groups: Vec<super::pr_groups::PrGroup>,
    },
    /// Run the Doctor probe for request `gen` on a blocking worker.
    ///
    /// Latest-only: a newer request replaces one still queued, and the
    /// answer lands only while the open Doctor waits for `gen`.
    RunDoctor {
        /// Request id ([`super::state::AppState::doctor_awaits`]).
        gen: u64,
    },
    /// Copy `text` to the clipboard (OSC 52 / host tool).
    ///
    /// The interpreter writes OSC 52 on the loop thread and runs the host
    /// tool on a worker with a deadline. The copy succeeds when either path
    /// does.
    CopyClipboard {
        text: String,
        /// When true, the interpreter sets `copied` if the copy succeeds
        /// and `copy failed` if it does not. When false, status is left to
        /// the caller (`y` overlay chrome).
        announce: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn types_text_is_true_only_for_a_character_typed_into_a_text_field() {
        let comment = |code, modifiers| Action::CommentInput(KeyEvent::new(code, modifiers));
        let cases = [
            (Action::SearchChar('l'), true),
            (Action::QuickOpenChar('l'), true),
            (Action::SearchFilesChar('l'), true),
            (Action::BranchChar('l'), true),
            (Action::ComparePickerChar('l'), true),
            (Action::GraphFocusChar('l'), true),
            (Action::CreateBranchChar('l'), true),
            (Action::FocusPromptChar(','), true),
            (Action::FocusPromptBackspace, false),
            (Action::FocusThisFeature, false),
            (comment(KeyCode::Char('l'), KeyModifiers::NONE), true),
            (comment(KeyCode::Char('L'), KeyModifiers::SHIFT), true),
            (comment(KeyCode::Char('a'), KeyModifiers::CONTROL), false),
            (comment(KeyCode::Char('f'), KeyModifiers::ALT), false),
            (comment(KeyCode::Right, KeyModifiers::NONE), false),
            (comment(KeyCode::Enter, KeyModifiers::SHIFT), false),
            (Action::Move(1), false),
            (Action::PanDiff(1), false),
            (Action::HelpScroll(1), false),
            (Action::SearchFilesMove(1), false),
            (Action::QuickOpenMove(1), false),
            (Action::BranchMove(1), false),
            (Action::StashMenuChar('p'), false),
            (Action::BlameMenuChar('c'), false),
            (Action::SearchBackspace, false),
            (Action::None, false),
        ];
        for (action, want) in cases {
            assert_eq!(action.types_text(), want, "{action:?}");
        }
    }
}
