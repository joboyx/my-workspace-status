//! Session tab strip: permanent Workspace plus compare, Explorer, and PRs
//! tabs.
//!
//! Compare identity is `(checkout_path, base_ref, head_ref, worktree_file)`
//! (`worktree_file` only on a commit-vs-working-tree tab); Explorer
//! identity is the checkout. A file opens as an inner file tab of its
//! checkout's Explorer tab ([`InnerFile`]), never as a strip tab. The PRs
//! tab has one instance ([`PrsTab`]). All kinds share one strip in
//! creation order and one id counter. Tabs are session-only.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use workspace_status_graph::Commit;

use crate::file_index::FileRead;

use super::diff::DiffContent;
use super::drill::{CommitFile, CommitFileSource};
use super::explorer::ExplorerTree;
use super::icons::comment_mark_cols;
use super::pr_groups::GroupKind;
use super::search::{word_wrap_col_starts_capped, SearchPane};
use super::split::diff_paint_width;

/// Palette / overlay copy when the focused row is not a compare target.
pub const FOCUS_A_CHECKOUT: &str = "Focus a checkout to compare";
/// Palette copy when HEAD is unborn.
pub const HEAD_HAS_NO_COMMIT: &str = "HEAD has no commit";
/// Palette copy when the default tip ref does not exist.
pub const DEFAULT_BRANCH_NOT_FOUND: &str = "Default branch not found";
/// Diff commit vs parent refusal when the graph pane does not focus a commit.
pub const FOCUS_A_COMMIT_TO_DIFF: &str = "focus a commit to diff";
/// Diff commit vs parent refusal on a commit with no parent.
pub const ROOT_COMMIT_HAS_NO_PARENT: &str = "root commit has no parent";
/// Compare `x` refusal on a tab with a pinned head: the diff is history.
pub const CANNOT_REVERT_COMMITTED_DIFF: &str = "cannot revert a committed diff";
/// Compare `x` refusal on a commit-vs-working-tree tab.
pub const CANNOT_REVERT_WORKTREE_COMPARE: &str = "cannot revert a working-tree compare";
/// Space refusal on a commit-vs-working-tree tab: a mark keys on a range.
pub const REVIEWED_MARKS_NEED_A_COMMIT_RANGE: &str = "reviewed marks need a commit range";
/// Comment, reference, export, and external-diff refusal on a
/// commit-vs-working-tree tab.
pub const NOT_ON_WORKTREE_COMPARE: &str = "not available on a working-tree compare";
/// Palette copy when Close is run on the Workspace tab.
pub const WORKSPACE_TAB_CANNOT_CLOSE: &str = "Workspace tab cannot be closed";

/// Refusal copy for git writes and Workspace-only actions on an Explorer
/// tab.
pub const EXPLORER_TAB_READ_ONLY: &str = "Explorer tab is read-only · switch to Workspace tab";
/// Explorer preview copy on a folder row.
pub const EXPLORER_FOLDER_HINT: &str = "folder · l / Enter opens or closes it";
/// `[` / `]` copy off an Explorer tab (status line and palette row).
pub const EXPLORER_FILE_TABS_ONLY: &str = "[ ] switch Explorer file tabs";
/// `[` / `]` copy on an Explorer tab with no inner file tab.
pub const NO_EXPLORER_FILE_TABS: &str = "no file tabs open";
/// Ctrl-o copy on an Explorer tab: its diffs are always the whole file.
pub const EXPLORER_DIFFS_SHOW_WHOLE_FILE: &str = "Explorer diffs always show the whole file";
/// Copy for a line key (`;`, `V`, the blame actions) on an Explorer tab
/// while the tree has focus.
pub const TAB_TO_THE_FILE_PANE: &str = "Tab to the file pane first";
/// `-` and Open in Explorer refusal on the Workspace tab when the tree is
/// not focused on a repo, checkout, section, folder, or file row.
pub const FOCUS_A_TREE_ROW_TO_EXPLORE: &str = "focus a checkout, folder, or file in the tree";

/// `gt` / `gT` and the Next / Previous tab palette rows with no compare tab.
pub const ONLY_WORKSPACE_TAB_OPEN: &str = "only the Workspace tab is open";
/// Mutation disable copy on a compare or Explorer tab.
pub const SWITCH_TO_WORKSPACE_TAB: &str = "Switch to Workspace tab";
/// File view body for a file with a NUL byte near the start.
pub const FILE_IS_BINARY: &str = "binary file — e opens it in the editor";
/// Status when the live refresh finds the active Explorer inner file gone.
/// The inner tab stays open on the last content.
pub const FILE_DELETED: &str = "file deleted";

/// File view body for a file over the 2 MiB read cap:
/// `file is over 2 MiB (X.Y MiB) — e opens it in the editor`.
pub fn file_too_large(bytes: u64) -> String {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    format!("file is over 2 MiB ({mib:.1} MiB) — e opens it in the editor")
}
/// Stage disable copy on a compare tab (whole file or highlighted lines).
pub const CANNOT_STAGE_COMPARE: &str = "cannot stage a compare diff";
/// Unstage disable copy on a compare tab (whole file or highlighted lines).
pub const CANNOT_UNSTAGE_COMPARE: &str = "cannot unstage a compare diff";
/// Compare `x` refusal while the range or the open diff is still loading.
pub const COMPARE_STILL_LOADING: &str = "compare diff still loading";
/// Compare `x` refusal when the checkout HEAD is not the loaded compare head.
pub const COMPARE_HEAD_MOVED: &str = "compare is stale: HEAD moved";
/// Compare `x` refusal on a directory row or an empty list.
pub const COMPARE_FOCUS_A_FILE: &str = "focus a file to revert";

/// Compare `x` refusal when `path` differs from HEAD in the worktree or index.
pub fn compare_file_dirty(path: &str) -> String {
    format!("{path} has uncommitted changes")
}

/// Empty compare file list.
pub const NO_COMMITTED_CHANGES: &str = "No committed changes";
/// Empty commit-vs-working-tree file list: the file on disk equals the
/// commit.
pub const NO_CHANGES: &str = "No changes";
/// Empty compare picker.
pub const NO_BRANCHES_TO_COMPARE: &str = "No branches to compare";
/// Empty compare commit picker: HEAD has no ancestor (a root commit).
pub const NO_COMMITS_TO_COMPARE: &str = "No commits to compare";

/// Compare picker copy when no row shows: no rows at all, or none that
/// match the typed filter (`no branch matches <q>` / `no commit matches <q>`).
pub fn compare_picker_empty(picker: &ComparePickerState) -> String {
    match picker {
        ComparePickerState::Branch(picker) if picker.branches.is_empty() => {
            NO_BRANCHES_TO_COMPARE.to_string()
        }
        ComparePickerState::Branch(picker) => format!("no branch matches {}", picker.filter),
        ComparePickerState::Commit(picker) if picker.commits.is_empty() => {
            NO_COMMITS_TO_COMPARE.to_string()
        }
        ComparePickerState::Commit(picker) => format!("no commit matches {}", picker.filter),
    }
}

/// What the compare picker lists: Diff vs branch or Diff vs commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComparePickerKind {
    /// Local + `origin/*` branches.
    Branch,
    /// HEAD's ancestors, HEAD excluded.
    Commit,
}

/// Rows a compare picker job loaded, by [`ComparePickerKind`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComparePickerRows {
    /// Branch rows for Diff vs branch.
    Branches(Vec<crate::git::LocalBranch>),
    /// Ancestor rows for Diff vs commit.
    Commits(Vec<crate::git::AncestorCommit>),
}

/// The one compare picker overlay (`InputMode::ComparePicker`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComparePickerState {
    /// Diff vs branch: picks a branch name as the base.
    Branch(super::branches::BranchPickerState),
    /// Diff vs commit: picks an ancestor's full id as the base.
    Commit(CommitPickerState),
}

impl ComparePickerState {
    /// Checkout the picked base compares against.
    pub fn repo(&self) -> &str {
        match self {
            Self::Branch(picker) => &picker.repo,
            Self::Commit(picker) => &picker.repo,
        }
    }

    /// Typed filter.
    pub fn filter(&self) -> &str {
        match self {
            Self::Branch(picker) => &picker.filter,
            Self::Commit(picker) => &picker.filter,
        }
    }

    /// Highlighted row index into the visible rows.
    pub fn cursor(&self) -> usize {
        match self {
            Self::Branch(picker) => picker.cursor,
            Self::Commit(picker) => picker.cursor,
        }
    }

    /// Painted text of `count` matching rows from `start`: `<name>` or
    /// `<short sha>  <subject>`. Only the painted window is formatted.
    pub fn window_labels(&self, start: usize, count: usize) -> Vec<String> {
        match self {
            Self::Branch(picker) => picker
                .visible()
                .into_iter()
                .skip(start)
                .take(count)
                .map(|branch| branch.name.clone())
                .collect(),
            Self::Commit(picker) => picker
                .visible()
                .into_iter()
                .skip(start)
                .take(count)
                .map(|commit| format!("{}  {}", short_rev(&commit.id), commit.subject))
                .collect(),
        }
    }

    /// Count of rows that match the filter.
    pub fn visible_len(&self) -> usize {
        match self {
            Self::Branch(picker) => picker.visible().len(),
            Self::Commit(picker) => picker.visible().len(),
        }
    }

    /// Base ref under the cursor: a branch name or a full commit id.
    pub fn selected_base(&self) -> Option<String> {
        match self {
            Self::Branch(picker) => picker.selected().map(|branch| branch.name.clone()),
            Self::Commit(picker) => picker.selected().map(|commit| commit.id.clone()),
        }
    }

    /// Move the cursor by `delta` rows, clamped to the visible rows.
    pub fn move_cursor(&mut self, delta: i32) {
        match self {
            Self::Branch(picker) => picker.move_cursor(delta),
            Self::Commit(picker) => picker.move_cursor(delta),
        }
    }

    /// Replace the filter and clamp the cursor to the new rows.
    pub fn set_filter(&mut self, filter: String) {
        match self {
            Self::Branch(picker) => picker.set_filter(filter),
            Self::Commit(picker) => picker.set_filter(filter),
        }
    }
}

/// Diff vs commit picker: HEAD's ancestors, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitPickerState {
    /// Checkout whose HEAD the ancestors belong to.
    pub repo: String,
    /// Ancestors from `git log`, HEAD excluded.
    pub commits: Vec<crate::git::AncestorCommit>,
    /// Typed filter.
    pub filter: String,
    /// Index into [`Self::visible`].
    pub cursor: usize,
    /// Lowercased `<id>\n<subject>` per commit, built once for the filter.
    search: Vec<String>,
}

impl CommitPickerState {
    /// Picker over `commits` with an empty filter.
    pub fn new(repo: String, commits: Vec<crate::git::AncestorCommit>) -> Self {
        let search = commits
            .iter()
            .map(|commit| format!("{}\n{}", commit.id, commit.subject).to_lowercase())
            .collect();
        Self {
            repo,
            commits,
            filter: String::new(),
            cursor: 0,
            search,
        }
    }

    /// Commits whose full id, short id, or subject contains the trimmed
    /// filter, ignoring case. A short id is a prefix of the full id, so the
    /// full id covers both.
    pub fn visible(&self) -> Vec<&crate::git::AncestorCommit> {
        let query = self.filter.trim().to_lowercase();
        if query.is_empty() {
            return self.commits.iter().collect();
        }
        self.commits
            .iter()
            .zip(&self.search)
            .filter(|(_, haystack)| haystack.contains(&query))
            .map(|(commit, _)| commit)
            .collect()
    }

    /// Commit under the cursor.
    pub fn selected(&self) -> Option<&crate::git::AncestorCommit> {
        self.visible().get(self.cursor).copied()
    }

    /// Move the cursor by `delta` rows, clamped to the visible rows.
    pub fn move_cursor(&mut self, delta: i32) {
        let len = self.visible().len();
        if len == 0 {
            self.cursor = 0;
            return;
        }
        let next = self.cursor as i32 + delta;
        self.cursor = next.clamp(0, len as i32 - 1) as usize;
    }

    /// Replace the filter and clamp the cursor to the new rows.
    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        let len = self.visible().len();
        self.cursor = self.cursor.min(len.saturating_sub(1));
    }
}

/// Status after Esc closes the compare picker.
pub const COMPARE_CANCELLED: &str = "compare cancelled";

/// Right-pane empty copy for equal or behind tips.
pub fn no_committed_changes_vs(base_ref: &str) -> String {
    format!("No committed changes vs {}", short_rev(base_ref))
}

/// Right-pane empty copy for a commit-vs-working-tree tab whose file on
/// disk equals the commit.
pub fn no_changes_vs(base_ref: &str) -> String {
    format!("No changes vs {}", short_rev(base_ref))
}

/// Missing base after the tab already exists.
pub fn base_ref_not_found(base_ref: &str) -> String {
    format!("Base ref not found: {}", short_rev(base_ref))
}

/// Pinned head that no longer resolves after the tab already exists.
pub fn head_ref_not_found(head_ref: &str) -> String {
    format!("Head ref not found: {}", short_rev(head_ref))
}

/// Unrelated histories after the tab already exists.
pub fn no_merge_base(base_ref: &str, head_ref: &str) -> String {
    format!(
        "No merge base between {} and {}",
        short_rev(base_ref),
        short_rev(head_ref)
    )
}

/// Compare head of a live tab: the checkout's HEAD at each load.
///
/// Any other [`CompareTab::head_ref`] is a full commit id that pins the head.
pub const COMPARE_HEAD_REF: &str = "HEAD";

/// Display form of a rev: a leading 40- or 64-hex object id shortens to 7
/// chars and keeps any suffix (`<sha>^` → `abc1234^`). Branch names and
/// `HEAD` pass through.
pub fn short_rev(rev: &str) -> String {
    let hex = rev.bytes().take_while(u8::is_ascii_hexdigit).count();
    if hex == 40 || hex == 64 {
        format!("{}{}", &rev[..7], &rev[hex..])
    } else {
        rev.to_string()
    }
}

/// Range copy for chrome and status: `<short base>...<short head>`.
///
/// A live tab reads `main...HEAD`; a pinned tab `abc1234^...abc1234`.
pub fn compare_range_label(base_ref: &str, head_ref: &str) -> String {
    format!("{}...{}", short_rev(base_ref), short_rev(head_ref))
}

/// The pinned head of a `base_ref...head_ref` range of one commit against
/// its first parent (`<sha>^...<sha>`, Diff commit vs parent): `head_ref`
/// when `base_ref` is `head_ref` plus `^` and the head is not the live
/// [`COMPARE_HEAD_REF`], else `None`. The tab ([`CompareTab::commit_vs_parent`])
/// and the range load (which reads that commit for the footer) share it.
pub fn commit_vs_parent_head<'a>(base_ref: &str, head_ref: &'a str) -> Option<&'a str> {
    let parent = base_ref.strip_suffix('^')?;
    (head_ref != COMPARE_HEAD_REF && parent == head_ref).then_some(head_ref)
}

/// Bidirectional separator between checkout leaf and base ref (VS Code-style).
pub const COMPARE_TAB_SEP: &str = " ↔ ";

/// Tab strip label: `<checkout-leaf> ↔ <short base-ref>`.
///
/// Left is the checkout leaf; right is the compare base ref (see
/// [`short_rev`]). Order is fixed.
pub fn compare_tab_label(checkout_path: &str, base_ref: &str) -> String {
    format!(
        "{}{COMPARE_TAB_SEP}{}",
        checkout_leaf(checkout_path),
        short_rev(base_ref)
    )
}

/// The one file a commit-vs-working-tree compare tab diffs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeFile {
    /// Path on disk, relative to the checkout.
    pub path: String,
    /// Path at the base commit when it differs from [`Self::path`].
    pub old_path: Option<String>,
}

/// Last path component of a checkout path.
pub fn checkout_leaf(checkout_path: &str) -> String {
    Path::new(checkout_path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(checkout_path)
        .to_string()
}

/// One session-only compare tab.
#[derive(Clone, Debug)]
pub struct CompareTab {
    /// Stable id for in-flight jobs.
    pub id: u64,
    /// Checkout path (same string as snapshot `repo`).
    pub checkout_path: String,
    /// Picker / default tip ref, or `<sha>^`. Tab identity with
    /// [`Self::checkout_path`] and [`Self::head_ref`].
    pub base_ref: String,
    /// [`COMPARE_HEAD_REF`] for a live tab, else the full commit id that
    /// pins the head (Diff commit vs parent).
    pub head_ref: String,
    /// Set on a commit-vs-working-tree tab: [`Self::base_ref`] (a full
    /// commit id) against this file on disk. Part of the tab identity, so
    /// it never shares a tab with `<sha>...HEAD`. [`Self::head_ref`] stays
    /// [`COMPARE_HEAD_REF`].
    pub worktree_file: Option<WorktreeFile>,
    /// Commit-vs-working-tree only: the checkout's HEAD and the file's
    /// workspace-snapshot entry when the diff last loaded. A watch tick
    /// that sees another stamp reloads the diff.
    pub worktree_stamp: Option<String>,
    /// Immutable endpoints for the current load, when resolved.
    pub source: Option<CommitFileSource>,
    /// Diff commit vs parent only: the head commit as the range load read
    /// it (message, parents, refs, author, date). The commit footer paints
    /// it when the loaded graph has no row for that commit (an old commit
    /// a blame action opened, another checkout's graph, or none loaded).
    /// `None` for a range tab, before the load, and after a load error.
    pub commit: Option<Commit>,
    /// Load or probe error. Tab stays open.
    pub error: Option<String>,
    pub files: Vec<CommitFile>,
    pub file_cursor: usize,
    pub path: Option<String>,
    pub content: DiffContent,
    /// Range and path that [`Self::content`] was loaded for.
    ///
    /// [`Self::path`] moves when a diff load is queued, before the content
    /// arrives, so a write that reads `content` must check this matches.
    pub content_for: Option<(CommitFileSource, String)>,
    /// Left file list when false; right diff when true.
    pub focus_right: bool,
    pub folds: HashSet<String>,
    /// Commit-file directory tree vs flat paths. Independent of Workspace.
    pub tree_mode: bool,
    pub left_col_offset: u16,
    pub diff_col_offset: u16,
    pub diff_cursor: usize,
    pub diff_scroll: u16,
    pub search_mode: bool,
    pub search_active: bool,
    pub search_query: String,
    pub search_hit: Option<usize>,
    pub generation: u64,
    pub last_head: Option<String>,
    pub last_base_tip: Option<String>,
    pub loading: bool,
    /// Latest `LoadCompareDiff` request for this tab.
    pub diff_req: u64,
    /// Path → patch key of the loaded compare list (blob pair, modes,
    /// status and paths of that file's patch). Empty for a
    /// commit-vs-working-tree tab.
    pub patch_keys: HashMap<String, String>,
    /// Session-only reviewed marks: path → that file's patch key at mark time.
    ///
    /// A mark paints only while the file's current patch key matches it,
    /// so new commits that leave the file's diff unchanged keep it. Stale
    /// entries stay hidden, not removed: a later identical diff paints the
    /// mark again.
    pub reviewed: HashMap<String, String>,
}

impl CompareTab {
    fn new(
        id: u64,
        checkout_path: String,
        base_ref: String,
        head_ref: String,
        worktree_file: Option<WorktreeFile>,
        tree_mode: bool,
    ) -> Self {
        Self {
            id,
            checkout_path,
            base_ref,
            head_ref,
            worktree_file,
            worktree_stamp: None,
            source: None,
            commit: None,
            error: None,
            files: Vec::new(),
            file_cursor: 0,
            path: None,
            content: DiffContent::default(),
            content_for: None,
            focus_right: false,
            folds: HashSet::new(),
            tree_mode,
            left_col_offset: 0,
            diff_col_offset: 0,
            diff_cursor: 0,
            diff_scroll: 0,
            search_mode: false,
            search_active: false,
            search_query: String::new(),
            search_hit: None,
            generation: 0,
            last_head: None,
            last_base_tip: None,
            loading: true,
            diff_req: 0,
            patch_keys: HashMap::new(),
            reviewed: HashMap::new(),
        }
    }

    /// Strip label: [`compare_tab_label`], or `<file-leaf> ↔ <short base>`
    /// on a commit-vs-working-tree tab (one file, so the file names it).
    pub fn label(&self) -> String {
        match &self.worktree_file {
            Some(file) => format!(
                "{}{COMPARE_TAB_SEP}{}",
                checkout_leaf(&file.path),
                short_rev(&self.base_ref)
            ),
            None => compare_tab_label(&self.checkout_path, &self.base_ref),
        }
    }

    /// Bump the load generation and mark the tab loading.
    pub fn bump_generation(&mut self) -> u64 {
        self.generation = self.generation.saturating_add(1);
        self.loading = true;
        self.generation
    }

    /// True when the head is a fixed commit, not the checkout's HEAD.
    pub fn is_pinned(&self) -> bool {
        self.head_ref != COMPARE_HEAD_REF
    }

    /// Full id of the one commit a Diff commit vs parent tab shows: the
    /// pinned head when the base is its first parent (`<sha>^...<sha>`).
    /// `None` for any other range (a live head, another base, or a
    /// commit-vs-working-tree tab), which has no single commit message.
    ///
    /// Read from the tab key, so it holds before the range loads and needs
    /// no git call.
    pub fn commit_vs_parent(&self) -> Option<&str> {
        if self.worktree_file.is_some() {
            return None;
        }
        commit_vs_parent_head(&self.base_ref, &self.head_ref)
    }

    /// Diff pane header range (`<base-ref>...HEAD`,
    /// `abc1234^...abc1234` for a pinned head, or
    /// `abc1234 ↔ working tree` for a commit-vs-working-tree tab).
    pub fn range_header(&self) -> String {
        if self.worktree_file.is_some() {
            return format!("{}{COMPARE_TAB_SEP}working tree", short_rev(&self.base_ref));
        }
        compare_range_label(&self.base_ref, &self.head_ref)
    }

    /// File list copy when the loaded range lists no file.
    pub fn empty_files_copy(&self) -> &'static str {
        if self.worktree_file.is_some() {
            NO_CHANGES
        } else {
            NO_COMMITTED_CHANGES
        }
    }

    /// Diff pane copy when the loaded range lists no file.
    pub fn empty_diff_copy(&self) -> String {
        if self.worktree_file.is_some() {
            no_changes_vs(&self.base_ref)
        } else {
            no_committed_changes_vs(&self.base_ref)
        }
    }

    /// Path of the open diff when [`Self::content`] is loaded for the
    /// current range and [`Self::path`], else `None` (still loading).
    pub fn loaded_diff_path(&self) -> Option<&str> {
        if self.loading {
            return None;
        }
        let (source, path) = self.content_for.as_ref()?;
        (self.source.as_ref() == Some(source) && self.path.as_deref() == Some(path.as_str()))
            .then_some(path.as_str())
    }

    /// Patch key of `path` when it is listed in a loaded `base...HEAD`
    /// compare and has a key, else `None`.
    ///
    /// The key is that file's patch, not the commit ids: a new HEAD or
    /// merge base that leaves the file's diff unchanged keeps it.
    fn reviewed_key(&self, path: &str) -> Option<&String> {
        let Some(CommitFileSource::Compare { .. }) = self.source.as_ref() else {
            return None;
        };
        if !self.files.iter().any(|file| file.path == path) {
            return None;
        }
        self.patch_keys.get(path)
    }

    /// True when `path` is marked reviewed and its diff is the one marked.
    pub fn is_reviewed(&self, path: &str) -> bool {
        let Some(marked) = self.reviewed.get(path) else {
            return false;
        };
        self.reviewed_key(path) == Some(marked)
    }

    /// Toggle the reviewed mark on `path`. No-op when `path` is not listed
    /// or has no patch key. A stale mark is marked again with the new key.
    pub fn toggle_reviewed(&mut self, path: &str) {
        let Some(now) = self.reviewed_key(path).cloned() else {
            return;
        };
        if self.reviewed.get(path) == Some(&now) {
            self.reviewed.remove(path);
        } else {
            self.reviewed.insert(path.to_string(), now);
        }
    }
}

/// Columns of the file view line-number gutter: the digits of
/// `line_count` plus one blank separator column.
pub fn file_gutter_width(line_count: usize) -> usize {
    line_count.max(1).to_string().len() + 1
}

/// Columns of the Explorer file view gutter: the comment mark column
/// ([`comment_mark_cols`], always reserved as in the diff gutter, so a new
/// comment never shifts the text) plus [`file_gutter_width`].
pub fn file_view_gutter_width(line_count: usize, ascii: bool) -> usize {
    comment_mark_cols(ascii) + file_gutter_width(line_count)
}

/// A read-only file body: the view of an Explorer inner file tab whose
/// file is clean ([`ExplorerPreview::File`]).
#[derive(Clone, Debug)]
pub struct FileTab {
    /// Id of the Explorer tab that holds this view.
    pub id: u64,
    /// Checkout path (same string as snapshot `repo`).
    pub checkout: String,
    /// Path relative to [`Self::checkout`]. Identity with the checkout.
    pub rel: String,
    /// Pane title: `<checkout>/<rel>` (snapshot `repo` path, unique per
    /// checkout).
    pub display: String,
    /// Loaded body. `None` while an open / `r` / editor-return load is in
    /// flight; a live reload keeps the old body until the new one lands.
    pub body: Option<Arc<FileRead>>,
    /// Load generation (the inner tab's [`InnerFile::gen`]).
    pub generation: u64,
    /// Generation [`Self::body`] loaded at, `None` without a body. It
    /// trails [`Self::generation`] while a live reload is in flight, so
    /// memos keyed by it (search hits, line blame) stay with the painted
    /// body.
    pub body_generation: Option<u64>,
    /// Focused 0-based line.
    pub cursor: usize,
    /// Viewport top: the first painted line, or during a Ctrl-d / Ctrl-u
    /// glide the top the glide lands on.
    pub scroll: usize,
    /// Ctrl-d / Ctrl-u moved the cursor: the next paint puts it near the
    /// vertical middle instead of keeping the sticky [`Self::scroll`] top,
    /// then clears this.
    pub recenter: bool,
    /// Horizontal pan of the code columns.
    pub col_offset: u16,
}

impl FileTab {
    fn new(id: u64, checkout: String, rel: String, display: String) -> Self {
        Self {
            id,
            checkout,
            rel,
            display,
            body: None,
            generation: 0,
            body_generation: None,
            cursor: 0,
            scroll: 0,
            recenter: false,
            col_offset: 0,
        }
    }

    /// Painted lines. Empty unless the body loaded as text.
    pub fn lines(&self) -> &[String] {
        match self.body.as_deref() {
            Some(FileRead::Text { lines, .. }) => lines,
            _ => &[],
        }
    }

    /// Code columns the body paints in a `view_width`-column pane: the
    /// pane less the vertical scrollbar column ([`diff_paint_width`], kept
    /// whether or not the bar shows, as the file diff keeps it, so the
    /// chrome stays put between a changed and a clean file) and the
    /// gutter ([`file_view_gutter_width`]). At least 1.
    pub fn code_width(&self, view_width: u16, ascii: bool) -> usize {
        usize::from(diff_paint_width(view_width))
            .saturating_sub(file_view_gutter_width(self.lines().len(), ascii))
            .max(1)
    }

    /// Largest code-column pan in a `view_width`-column pane: the widest
    /// line less [`Self::code_width`], so the end of the longest line
    /// shows. 0 unless the body is text. Shift-←/→, the horizontal wheel,
    /// and the horizontal scrollbar all clamp here.
    pub fn pan_max(&self, view_width: u16, ascii: bool) -> usize {
        let max_cols = match self.body.as_deref() {
            Some(FileRead::Text { max_cols, .. }) => *max_cols,
            _ => 0,
        };
        max_cols.saturating_sub(self.code_width(view_width, ascii))
    }

    /// Painted rows of `line` in `code_w` code columns: 1 with wrap off,
    /// else its word-wrap rows (as `draw_file_body` paints them), counted
    /// to at most `row_cap` so a very long
    /// line scans at most that many rows of its text.
    pub(crate) fn line_rows(
        &self,
        line: usize,
        code_w: usize,
        wrap: bool,
        row_cap: usize,
    ) -> usize {
        match self.lines().get(line) {
            Some(text) if wrap => word_wrap_col_starts_capped(text, code_w, row_cap).len(),
            _ => 1,
        }
    }
}

/// First line to paint so `cursor` shows in `height` rows: the clean-file
/// view's sticky top, which scrolls only at the edge.
///
/// Keeps `scroll` when the cursor already shows. `rows_of(line)` is the
/// painted row count of a line (more than 1 only while wrap is on); the
/// walk reads at most one screen of lines, never the whole file.
pub(crate) fn file_view_scroll(
    scroll: usize,
    cursor: usize,
    height: usize,
    rows_of: impl Fn(usize) -> usize,
) -> usize {
    let height = height.max(1);
    if cursor < scroll {
        return cursor;
    }
    let mut used = 0usize;
    for line in scroll..=cursor {
        used += rows_of(line);
        if used > height {
            break;
        }
    }
    if used <= height {
        return scroll;
    }
    let mut top = cursor;
    let mut used = rows_of(cursor);
    while top > 0 {
        let above = rows_of(top - 1);
        if used + above > height {
            break;
        }
        used += above;
        top -= 1;
    }
    top
}

/// What an Explorer inner file tab shows.
#[derive(Clone, Debug)]
pub enum ExplorerPreview {
    /// A file with git changes: its worktree diff over the whole file
    /// (every line, as with `Ctrl-o` on the Workspace diff).
    Diff {
        /// Path relative to the checkout.
        rel: String,
        /// Loaded diff (empty while `loading`).
        content: DiffContent,
        /// True while the load is in flight.
        loading: bool,
    },
    /// A clean file: a read-only body. Its
    /// [`FileTab::id`] is the Explorer tab id and its
    /// [`FileTab::generation`] the inner tab's load generation.
    File(FileTab),
}

/// One inner file tab of an Explorer tab (VS Code preview-tab rules).
///
/// At most one inner tab of a tab is the preview (`pinned == false`): a
/// tree move onto another file replaces it in place. Enter pins it.
#[derive(Clone, Debug)]
pub struct InnerFile {
    /// Path relative to the checkout. Identity within the Explorer tab.
    pub rel: String,
    /// False for the one reusable preview tab.
    pub pinned: bool,
    /// What the right pane paints while this tab is active.
    pub view: ExplorerPreview,
    /// Load generation of [`Self::view`] (from the tab-wide
    /// [`ExplorerTab::preview_gen`]). A result for another one is dropped.
    pub gen: u64,
    /// Live-reload token as of the last load issued: the file's disk token
    /// (`size:mtimeMs`, or `gone`) and its snapshot change. Recorded when
    /// each load is issued (open, `r`, editor return) and by each
    /// live-reload check that moves it; `None` only before the first.
    pub stamp: Option<String>,
    /// 0-based line the cursor goes to once the load in flight lands (a
    /// search-in-files hit). On a diff view it maps to the row whose new
    /// line number is `line + 1`.
    pub pending_line: Option<usize>,
    /// Parked diff viewport of a diff view while another inner tab is
    /// active.
    pub diff: ParkedDiff,
}

impl InnerFile {
    /// Strip label: the file name of [`Self::rel`].
    pub fn label(&self) -> String {
        checkout_leaf(&self.rel)
    }
}

/// The viewport of one diff view, parked while another view is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParkedDiff {
    /// Diff cursor row.
    pub cursor: usize,
    /// First painted diff row.
    pub scroll: u16,
    /// Columns the diff is panned.
    pub col_offset: u16,
}

/// `/` search of a tab, parked while another tab is active.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParkedSearch {
    /// The `/` prompt was open.
    pub mode: bool,
    /// A query was armed (`n` / `N` step it).
    pub active: bool,
    /// Typed or armed query.
    pub query: String,
    /// Pane the search is bound to: the tree, or the inner file's body or
    /// diff.
    pub target: SearchPane,
    /// Current diff or file match.
    pub hit: Option<usize>,
}

/// One session-only Explorer tab: a file tree of one checkout beside the
/// inner file tabs it opened.
#[derive(Clone, Debug)]
pub struct ExplorerTab {
    /// Stable id for in-flight loads (shared counter with other tabs).
    pub id: u64,
    /// Checkout path (same string as snapshot `repo`). Tab identity.
    pub checkout: String,
    /// Folder listings, expanded set, and cursor.
    pub tree: ExplorerTree,
    /// Folder rel → id of its newest listing request. A listing for any
    /// other id is stale and dropped.
    pub dir_reqs: HashMap<String, u64>,
    /// Last folder listing request id.
    pub dir_req: u64,
    /// Status paths that sent a folder re-list (the Explorer status
    /// re-list), so a path a listing never shows does not re-list on every
    /// check. Only the path that first finds a folder stale is marked;
    /// pruned to the live status paths.
    pub status_relisted: HashSet<String>,
    /// Inner file tabs in paint order.
    pub files: Vec<InnerFile>,
    /// Index into [`Self::files`] of the active inner tab. `None` exactly
    /// when [`Self::files`] is empty.
    pub active_file: Option<usize>,
    /// Last load generation handed out (monotonic over the tab's life).
    pub preview_gen: u64,
    /// First painted tree row.
    pub tree_scroll: usize,
    /// Columns the tree is panned (Shift-←/→, the horizontal wheel, its
    /// horizontal bar), as the Workspace tree's `left_col_offset`.
    pub tree_col_offset: u16,
    /// Rel path of the cursor row in the last paint (the breadcrumb reads
    /// it, so a frame walks the tree once).
    pub painted_rel: Option<String>,
    /// Parked pane focus: true when the right pane has focus.
    pub focus_preview: bool,
    /// Parked `/` search.
    pub search: ParkedSearch,
}

impl ExplorerTab {
    fn new(id: u64, checkout: String) -> Self {
        Self {
            id,
            checkout,
            tree: ExplorerTree::new(),
            dir_reqs: HashMap::new(),
            dir_req: 0,
            status_relisted: HashSet::new(),
            files: Vec::new(),
            active_file: None,
            preview_gen: 0,
            tree_scroll: 0,
            tree_col_offset: 0,
            painted_rel: None,
            focus_preview: false,
            search: ParkedSearch::default(),
        }
    }

    /// Strip label: `Explorer · <checkout leaf>`.
    pub fn label(&self) -> String {
        format!("Explorer · {}", checkout_leaf(&self.checkout))
    }

    /// Record a listing request for folder `rel_dir` and return its id.
    pub fn next_dir_req(&mut self, rel_dir: &str) -> u64 {
        self.dir_req = self.dir_req.saturating_add(1);
        self.dir_reqs.insert(rel_dir.to_string(), self.dir_req);
        self.dir_req
    }

    /// The active inner file tab.
    pub fn active_inner(&self) -> Option<&InnerFile> {
        self.files.get(self.active_file?)
    }

    /// Mutable [`Self::active_inner`].
    pub fn active_inner_mut(&mut self) -> Option<&mut InnerFile> {
        self.files.get_mut(self.active_file?)
    }

    /// Index of the inner tab of `rel`.
    pub fn find_inner(&self, rel: &str) -> Option<usize> {
        self.files.iter().position(|file| file.rel == rel)
    }

    /// Index of the one preview (unpinned) inner tab.
    pub fn preview_index(&self) -> Option<usize> {
        self.files.iter().position(|file| !file.pinned)
    }

    /// The inner tab whose load generation is `gen`.
    pub fn inner_by_gen_mut(&mut self, gen: u64) -> Option<&mut InnerFile> {
        self.files.iter_mut().find(|file| file.gen == gen)
    }

    /// True while some inner tab still waits for (or shows) load `gen`.
    pub fn has_gen(&self, gen: u64) -> bool {
        self.files.iter().any(|file| file.gen == gen)
    }

    /// A new inner tab of `rel` at a fresh load generation: a loading
    /// diff view when `changed`, else a loading file body.
    pub fn new_inner(&mut self, rel: &str, changed: bool, pinned: bool) -> InnerFile {
        let gen = self.next_gen();
        InnerFile {
            rel: rel.to_string(),
            pinned,
            view: self.loading_view(rel, changed, gen),
            gen,
            stamp: None,
            pending_line: None,
            diff: ParkedDiff::default(),
        }
    }

    /// Take the next load generation.
    pub fn next_gen(&mut self) -> u64 {
        self.preview_gen = self.preview_gen.saturating_add(1);
        self.preview_gen
    }

    /// A loading view of `rel` at generation `gen`.
    pub fn loading_view(&self, rel: &str, changed: bool, gen: u64) -> ExplorerPreview {
        if changed {
            return ExplorerPreview::Diff {
                rel: rel.to_string(),
                content: DiffContent::default(),
                loading: true,
            };
        }
        let display = format!("{}/{rel}", self.checkout);
        let mut file = FileTab::new(self.id, self.checkout.clone(), rel.to_string(), display);
        file.generation = gen;
        ExplorerPreview::File(file)
    }
}

/// Refusal copy for git writes and Workspace-only actions on the PRs tab.
pub const PRS_TAB_READ_ONLY: &str = "PRs tab is read-only · switch to Workspace tab";
/// `/`, `n`, and `N` on the PRs tab: its list has no pane search.
pub const PRS_TAB_HAS_NO_SEARCH: &str = "PRs tab has no search";
/// `Z` off the PRs tab (status line and palette row).
pub const PRS_TAB_ONLY: &str = "PRs tab only (gp)";

/// Strip label of the PRs tab for `listed` PRs: `PRs 8`, and `PRs 1` for
/// one. The tab's name stays `PRs` whatever the count, like the palette row
/// PRs tab.
pub fn prs_tab_label(listed: usize) -> String {
    format!("PRs {listed}")
}

/// A group of the PRs tab by identity: how its key was found, and the key.
pub type PrGroupId = (GroupKind, String);

/// A line of the PRs tab list by identity, so the cursor and the folds
/// follow it when the list is rebuilt.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PrsLineId {
    /// The header of a group.
    Group(PrGroupId),
    /// The row of the PR with this web URL.
    Pr(String),
}

/// The PRs tab: the PRs of the checked-out branches in groups, beside the
/// detail of the focused one. One instance; the PRs themselves live in the
/// PR cache, so this keeps only the view state.
#[derive(Clone, Debug, Default)]
pub struct PrsTab {
    /// The line under the cursor; `None` before the first paint.
    pub cursor: Option<PrsLineId>,
    /// Index of [`Self::cursor`] in the last built list. When that line
    /// goes away, the cursor stays at this index.
    pub cursor_index: usize,
    /// First list line the last paint showed. A click maps rows with it.
    pub scroll: usize,
    /// Groups the user folded (`true`) or unfolded (`false`). A group with
    /// no entry follows the default: a finished group is folded when more
    /// than [`super::pr_groups::FOLD_FINISHED_ABOVE`] PRs are listed.
    pub folds: HashMap<PrGroupId, bool>,
    /// Narrow layout: the detail pane shows instead of the list (`Tab`).
    pub show_detail: bool,
    /// Detail pane viewport: the web URL of the PR it shows and its first
    /// painted line. The paint starts another PR at the top and clamps
    /// the line to the detail's lines, so a newly focused PR shows its
    /// title and a detail that shrank shows its last page.
    pub detail_scroll: Option<(String, usize)>,
}

/// One tab after Workspace: a compare, Explorer, or PRs tab.
#[derive(Clone, Debug)]
pub enum SessionTab {
    /// Committed-range compare tab.
    Compare(CompareTab),
    /// File tree of one checkout and its inner file tabs.
    Explorer(ExplorerTab),
    /// The PRs of the checked-out branches.
    Prs(PrsTab),
}

impl SessionTab {
    /// Strip label; the PRs tab counts `prs_listed`.
    pub fn label(&self, prs_listed: usize) -> String {
        match self {
            Self::Compare(tab) => tab.label(),
            Self::Explorer(tab) => tab.label(),
            Self::Prs(_) => prs_tab_label(prs_listed),
        }
    }

    /// The compare tab, if this is one.
    pub fn as_compare(&self) -> Option<&CompareTab> {
        match self {
            Self::Compare(tab) => Some(tab),
            _ => None,
        }
    }

    /// Mutable [`Self::as_compare`].
    pub fn as_compare_mut(&mut self) -> Option<&mut CompareTab> {
        match self {
            Self::Compare(tab) => Some(tab),
            _ => None,
        }
    }

    /// The Explorer tab, if this is one.
    pub fn as_explorer(&self) -> Option<&ExplorerTab> {
        match self {
            Self::Explorer(tab) => Some(tab),
            _ => None,
        }
    }

    /// Mutable [`Self::as_explorer`].
    pub fn as_explorer_mut(&mut self) -> Option<&mut ExplorerTab> {
        match self {
            Self::Explorer(tab) => Some(tab),
            _ => None,
        }
    }

    /// The PRs tab, if this is it.
    pub fn as_prs(&self) -> Option<&PrsTab> {
        match self {
            Self::Prs(tab) => Some(tab),
            _ => None,
        }
    }

    /// Mutable [`Self::as_prs`].
    pub fn as_prs_mut(&mut self) -> Option<&mut PrsTab> {
        match self {
            Self::Prs(tab) => Some(tab),
            _ => None,
        }
    }
}

/// Permanent Workspace plus compare, Explorer, and PRs tabs in creation
/// order.
#[derive(Clone, Debug)]
pub struct TabStrip {
    /// 0 is Workspace. Session tabs follow.
    pub active: usize,
    tabs: Vec<SessionTab>,
    /// Commit-file list mode a new compare tab opens in: directory tree
    /// (`true`) or flat paths. The launch `viewDefaults.commitTree`, else
    /// `true`. The `t` toggle changes one tab only, never this default.
    pub commit_tree_default: bool,
    next_id: u64,
}

impl Default for TabStrip {
    fn default() -> Self {
        Self {
            active: 0,
            tabs: Vec::new(),
            commit_tree_default: true,
            next_id: 1,
        }
    }
}

impl TabStrip {
    /// Tab count including Workspace.
    pub fn len(&self) -> usize {
        self.tabs.len() + 1
    }

    /// True when the Workspace tab is active.
    pub fn is_workspace(&self) -> bool {
        self.active == 0
    }

    /// The active session tab; `None` while Workspace is active.
    pub fn active_tab(&self) -> Option<&SessionTab> {
        self.active.checked_sub(1).and_then(|i| self.tabs.get(i))
    }

    /// Mutable [`Self::active_tab`].
    pub fn active_tab_mut(&mut self) -> Option<&mut SessionTab> {
        self.active
            .checked_sub(1)
            .and_then(|i| self.tabs.get_mut(i))
    }

    /// Active compare tab, if any.
    pub fn active_compare(&self) -> Option<&CompareTab> {
        self.active_tab().and_then(SessionTab::as_compare)
    }

    /// Mutable active compare tab, if any.
    pub fn active_compare_mut(&mut self) -> Option<&mut CompareTab> {
        self.active_tab_mut().and_then(SessionTab::as_compare_mut)
    }

    /// Active Explorer tab, if any.
    pub fn active_explorer(&self) -> Option<&ExplorerTab> {
        self.active_tab().and_then(SessionTab::as_explorer)
    }

    /// Mutable active Explorer tab, if any.
    pub fn active_explorer_mut(&mut self) -> Option<&mut ExplorerTab> {
        self.active_tab_mut().and_then(SessionTab::as_explorer_mut)
    }

    /// The read-only file body the active tab paints: the active inner
    /// file tab of an Explorer tab when it shows a clean file.
    pub fn active_file_view(&self) -> Option<&FileTab> {
        match &self.active_explorer()?.active_inner()?.view {
            ExplorerPreview::File(file) => Some(file),
            ExplorerPreview::Diff { .. } => None,
        }
    }

    /// Mutable [`Self::active_file_view`].
    pub fn active_file_view_mut(&mut self) -> Option<&mut FileTab> {
        match &mut self.active_explorer_mut()?.active_inner_mut()?.view {
            ExplorerPreview::File(file) => Some(file),
            ExplorerPreview::Diff { .. } => None,
        }
    }

    /// Every Explorer tab in strip order.
    pub fn explorer_tabs(&self) -> impl Iterator<Item = &ExplorerTab> {
        self.tabs.iter().filter_map(SessionTab::as_explorer)
    }

    /// Every compare tab in strip order.
    pub fn compare_tabs(&self) -> impl Iterator<Item = &CompareTab> {
        self.tabs.iter().filter_map(SessionTab::as_compare)
    }

    #[cfg(test)]
    /// Count of open compare tabs.
    pub fn compare_count(&self) -> usize {
        self.compare_tabs().count()
    }

    /// Strip labels in paint order; the PRs tab counts `prs_listed`
    /// ([`prs_tab_label`]).
    pub fn labels(&self, prs_listed: usize) -> Vec<String> {
        let mut out = vec!["Workspace".to_string()];
        out.extend(self.tabs.iter().map(|tab| tab.label(prs_listed)));
        out
    }

    /// Active PRs tab, if any.
    pub fn active_prs(&self) -> Option<&PrsTab> {
        self.active_tab().and_then(SessionTab::as_prs)
    }

    /// Mutable active PRs tab, if any.
    pub fn active_prs_mut(&mut self) -> Option<&mut PrsTab> {
        self.active_tab_mut().and_then(SessionTab::as_prs_mut)
    }

    /// Strip index of the PRs tab, when it is open. `0` is never returned
    /// (Workspace).
    pub fn find_prs(&self) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.as_prs().is_some())
            .map(|i| i + 1)
    }

    /// Focus the PRs tab, or append it when it is not open. True when it
    /// was appended.
    pub fn open_or_focus_prs(&mut self) -> bool {
        if let Some(index) = self.find_prs() {
            self.active = index;
            return false;
        }
        self.tabs.push(SessionTab::Prs(PrsTab::default()));
        self.active = self.tabs.len();
        true
    }

    #[cfg(test)]
    /// Find a commit-range compare tab by identity. `0` is never returned
    /// (Workspace). A commit-vs-working-tree tab never matches.
    pub fn find(&self, checkout_path: &str, base_ref: &str, head_ref: &str) -> Option<usize> {
        self.find_compare(checkout_path, base_ref, head_ref, None)
    }

    /// Find a compare tab by its full identity, `worktree_file` included.
    fn find_compare(
        &self,
        checkout_path: &str,
        base_ref: &str,
        head_ref: &str,
        worktree_file: Option<&WorktreeFile>,
    ) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| {
                tab.as_compare().is_some_and(|tab| {
                    tab.checkout_path == checkout_path
                        && tab.base_ref == base_ref
                        && tab.head_ref == head_ref
                        && tab.worktree_file.as_ref() == worktree_file
                })
            })
            .map(|i| i + 1)
    }

    /// Find the Explorer tab of `checkout`. `0` is never returned
    /// (Workspace).
    pub fn find_explorer(&self, checkout: &str) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| {
                tab.as_explorer()
                    .is_some_and(|tab| tab.checkout == checkout)
            })
            .map(|i| i + 1)
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Focus an existing identity or append a new commit-range compare tab.
    pub fn open_or_focus(
        &mut self,
        checkout_path: String,
        base_ref: String,
        head_ref: String,
    ) -> OpenCompare {
        self.open_or_focus_compare(checkout_path, base_ref, head_ref, None)
    }

    /// Focus or append the commit-vs-working-tree tab for commit `base`
    /// (a full id) and `file` in `checkout_path`.
    pub fn open_or_focus_worktree(
        &mut self,
        checkout_path: String,
        base: String,
        file: WorktreeFile,
    ) -> OpenCompare {
        self.open_or_focus_compare(checkout_path, base, COMPARE_HEAD_REF.into(), Some(file))
    }

    fn open_or_focus_compare(
        &mut self,
        checkout_path: String,
        base_ref: String,
        head_ref: String,
        worktree_file: Option<WorktreeFile>,
    ) -> OpenCompare {
        if let Some(index) =
            self.find_compare(&checkout_path, &base_ref, &head_ref, worktree_file.as_ref())
        {
            self.active = index;
            return OpenCompare::Focused;
        }
        let id = self.take_id();
        self.tabs.push(SessionTab::Compare(CompareTab::new(
            id,
            checkout_path,
            base_ref,
            head_ref,
            worktree_file,
            self.commit_tree_default,
        )));
        self.active = self.tabs.len();
        OpenCompare::Created(id)
    }

    /// Focus the Explorer tab of `checkout` or append a new one.
    pub fn open_or_focus_explorer(&mut self, checkout: String) -> OpenFile {
        if let Some(index) = self.find_explorer(&checkout) {
            self.active = index;
            return OpenFile::Focused;
        }
        let id = self.take_id();
        self.tabs
            .push(SessionTab::Explorer(ExplorerTab::new(id, checkout)));
        self.active = self.tabs.len();
        OpenFile::Created(id)
    }

    #[cfg(test)]
    /// Close the active session tab. Workspace is a no-op.
    ///
    /// Activates the tab immediately to the left.
    pub fn close_active(&mut self) -> bool {
        self.close_at(self.active)
    }

    /// Close the session tab at strip `index`. `0` (Workspace) is a no-op.
    ///
    /// Closing the active tab activates the tab immediately to the left.
    /// Closing a tab left of the active tab shifts `active` down by one.
    pub fn close_at(&mut self, index: usize) -> bool {
        let Some(tab_i) = index.checked_sub(1) else {
            return false;
        };
        if tab_i >= self.tabs.len() {
            return false;
        }
        self.tabs.remove(tab_i);
        match self.active.cmp(&index) {
            std::cmp::Ordering::Equal => self.active = tab_i,
            std::cmp::Ordering::Greater => self.active -= 1,
            std::cmp::Ordering::Less => {}
        }
        true
    }

    #[cfg(test)]
    /// Next tab, wrapping.
    pub fn next(&mut self) {
        if self.len() == 0 {
            return;
        }
        self.active = (self.active + 1) % self.len();
    }

    #[cfg(test)]
    /// Previous tab, wrapping.
    pub fn prev(&mut self) {
        let len = self.len();
        if len == 0 {
            return;
        }
        self.active = if self.active == 0 {
            len - 1
        } else {
            self.active - 1
        };
    }

    #[cfg(test)]
    /// Absolute `g1`…`g9`. Missing index is a silent no-op. `1` is Workspace.
    pub fn jump(&mut self, n: u8) {
        if n == 0 {
            return;
        }
        let index = n as usize - 1;
        if index < self.len() {
            self.active = index;
        }
    }

    /// Compare tab by stable id.
    pub fn get_id(&self, id: u64) -> Option<&CompareTab> {
        self.compare_tabs().find(|tab| tab.id == id)
    }

    /// Mutable compare tab by stable id.
    pub fn get_id_mut(&mut self, id: u64) -> Option<&mut CompareTab> {
        self.tabs
            .iter_mut()
            .filter_map(SessionTab::as_compare_mut)
            .find(|tab| tab.id == id)
    }

    /// Explorer tab by stable id.
    pub fn get_explorer_id(&self, id: u64) -> Option<&ExplorerTab> {
        self.tabs
            .iter()
            .filter_map(SessionTab::as_explorer)
            .find(|tab| tab.id == id)
    }

    /// Mutable Explorer tab by stable id.
    pub fn get_explorer_id_mut(&mut self, id: u64) -> Option<&mut ExplorerTab> {
        self.tabs
            .iter_mut()
            .filter_map(SessionTab::as_explorer_mut)
            .find(|tab| tab.id == id)
    }
}

/// Result of [`TabStrip::open_or_focus_explorer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenFile {
    /// Existing identity. State is unchanged.
    Focused,
    /// New tab that still needs a load.
    Created(u64),
}

/// Result of [`TabStrip::open_or_focus`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenCompare {
    /// Existing identity. State is unchanged.
    Focused,
    /// New tab that still needs a range load.
    Created(u64),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_reopen_focuses_without_reset() {
        let mut tabs = TabStrip::default();
        assert_eq!(
            tabs.open_or_focus("app".into(), "origin/main".into(), "HEAD".into()),
            OpenCompare::Created(1)
        );
        tabs.active_compare_mut().unwrap().file_cursor = 3;
        assert_eq!(
            tabs.open_or_focus("app".into(), "origin/main".into(), "HEAD".into()),
            OpenCompare::Focused
        );
        assert_eq!(tabs.active, 1);
        assert_eq!(tabs.active_compare().unwrap().file_cursor, 3);
    }

    #[test]
    fn close_activates_left_and_workspace_never_closes() {
        let mut tabs = TabStrip::default();
        tabs.open_or_focus("app".into(), "origin/main".into(), "HEAD".into());
        tabs.open_or_focus("app".into(), "develop".into(), "HEAD".into());
        assert_eq!(tabs.active, 2);
        assert!(tabs.close_active());
        assert_eq!(tabs.active, 1);
        assert!(tabs.close_active());
        assert!(tabs.is_workspace());
        assert!(!tabs.close_active());
        assert!(tabs.is_workspace());
    }

    #[test]
    fn jump_and_wrap() {
        let mut tabs = TabStrip::default();
        tabs.open_or_focus("app".into(), "a".into(), "HEAD".into());
        tabs.open_or_focus("app".into(), "b".into(), "HEAD".into());
        tabs.jump(1);
        assert!(tabs.is_workspace());
        tabs.jump(9);
        assert!(tabs.is_workspace());
        tabs.next();
        assert_eq!(tabs.active, 1);
        tabs.prev();
        assert!(tabs.is_workspace());
        tabs.prev();
        assert_eq!(tabs.active, 2);
        assert_eq!(tabs.labels(0)[1], "app ↔ a");
    }

    #[test]
    fn close_at_workspace_is_noop_and_inactive_compare_closes() {
        let mut tabs = TabStrip::default();
        tabs.open_or_focus("app".into(), "a".into(), "HEAD".into());
        tabs.open_or_focus("app".into(), "b".into(), "HEAD".into());
        assert_eq!(tabs.active, 2);
        assert!(!tabs.close_at(0));
        assert_eq!(tabs.active, 2);
        assert_eq!(tabs.compare_count(), 2);
        assert!(tabs.close_at(1));
        assert_eq!(tabs.active, 1);
        assert_eq!(tabs.compare_count(), 1);
        assert_eq!(tabs.labels(0)[1], "app ↔ b");
    }

    #[test]
    fn strip_keeps_creation_order_across_kinds() {
        let mut tabs = TabStrip::default();
        assert_eq!(
            tabs.open_or_focus_explorer("app".into()),
            OpenFile::Created(1)
        );
        assert_eq!(
            tabs.open_or_focus("app".into(), "main".into(), COMPARE_HEAD_REF.into()),
            OpenCompare::Created(2),
            "one id counter for both kinds"
        );
        assert_eq!(
            tabs.labels(0),
            vec!["Workspace", "Explorer · app", "app ↔ main"]
        );
        tabs.active = 1;
        assert!(tabs.active_compare().is_none());
        assert!(tabs.active_explorer().is_some());
        tabs.active = 2;
        assert!(tabs.active_compare().is_some());
        assert!(tabs.active_explorer().is_none());
        assert_eq!(tabs.find("app", "main", COMPARE_HEAD_REF), Some(2));
        assert_eq!(
            tabs.get_id(2).map(|tab| tab.base_ref.as_str()),
            Some("main")
        );
        assert!(tabs.get_id(1).is_none(), "id 1 is the Explorer tab");
        assert_eq!(
            tabs.open_or_focus_explorer("app".into()),
            OpenFile::Focused,
            "one Explorer tab per checkout"
        );
        assert_eq!(tabs.active, 1);

        assert!(tabs.close_at(1));
        assert!(tabs.is_workspace(), "closing the active tab activates left");
        assert_eq!(tabs.labels(0), vec!["Workspace", "app ↔ main"]);
        assert_eq!(tabs.compare_count(), 1);
        assert_eq!(tabs.find("app", "main", COMPARE_HEAD_REF), Some(1));
    }

    #[test]
    fn file_view_lines_and_too_large_copy() {
        let mut tabs = TabStrip::default();
        tabs.open_or_focus_explorer("app".into());
        let explorer = tabs.active_explorer_mut().unwrap();
        let inner = explorer.new_inner("a.txt", false, true);
        explorer.files.push(inner);
        explorer.active_file = Some(0);
        assert_eq!(tabs.active_explorer().unwrap().files[0].label(), "a.txt");
        let file = tabs.active_file_view_mut().expect("a clean file view");
        assert_eq!(file.display, "app/a.txt");
        assert!(file.lines().is_empty(), "loading");
        file.body = Some(Arc::new(FileRead::Text {
            lines: vec!["one".into(), "two".into()],
            max_cols: 3,
        }));
        assert_eq!(file.lines(), ["one", "two"]);
        assert_eq!(
            file_too_large(3 * 1024 * 1024 + 512 * 1024),
            "file is over 2 MiB (3.5 MiB) — e opens it in the editor"
        );
        assert_eq!(file_gutter_width(9), 2);
        assert_eq!(file_gutter_width(10), 3);
        assert_eq!(file_gutter_width(0), 2);
    }

    #[test]
    fn compare_tab_label_uses_bidirectional_arrow_not_vs() {
        let label = compare_tab_label("repos/app", "origin/main");
        assert_eq!(label, "app ↔ origin/main");
        assert!(!label.contains("vs"));
        assert!(!label.contains('·'));
        assert!(label.contains(COMPARE_TAB_SEP));
        // Left = checkout leaf, right = base ref (ordering preserved).
        let (left, right) = label.split_once(COMPARE_TAB_SEP).expect("sep");
        assert_eq!(left, "app");
        assert_eq!(right, "origin/main");
    }

    const SHA: &str = "abc1234def5678abc1234def5678abc1234def56";

    #[test]
    fn short_rev_shortens_object_ids_and_keeps_names() {
        assert_eq!(short_rev(SHA), "abc1234");
        assert_eq!(short_rev(&format!("{SHA}^")), "abc1234^");
        let sha256 = "a".repeat(64);
        assert_eq!(short_rev(&sha256), "aaaaaaa");
        assert_eq!(short_rev("origin/main"), "origin/main");
        assert_eq!(short_rev("HEAD"), "HEAD");
        assert_eq!(short_rev("deadbeef"), "deadbeef", "short hex is a name");
        let long = "a".repeat(41);
        assert_eq!(short_rev(&long), long, "41 hex is not an object id");
    }

    #[test]
    fn identity_includes_head_ref() {
        let mut tabs = TabStrip::default();
        let base = format!("{SHA}^");
        assert_eq!(
            tabs.open_or_focus("app".into(), base.clone(), COMPARE_HEAD_REF.into()),
            OpenCompare::Created(1)
        );
        assert_eq!(
            tabs.open_or_focus("app".into(), base.clone(), SHA.into()),
            OpenCompare::Created(2),
            "same base, other head is a second tab"
        );
        tabs.active = 1;
        assert_eq!(
            tabs.open_or_focus("app".into(), base.clone(), SHA.into()),
            OpenCompare::Focused
        );
        assert_eq!(tabs.active, 2);
        assert_eq!(tabs.find("app", &base, SHA), Some(2));
        assert_eq!(tabs.find("app", &base, COMPARE_HEAD_REF), Some(1));
        assert_eq!(tabs.find("app", &base, "other"), None);
    }

    #[test]
    fn pinned_tab_label_range_and_short_label_use_short_shas() {
        let mut tabs = TabStrip::default();
        tabs.open_or_focus("repos/app".into(), format!("{SHA}^"), SHA.into());
        let tab = tabs.active_compare().unwrap();
        assert!(tab.is_pinned());
        assert_eq!(tab.label(), "app ↔ abc1234^");
        assert_eq!(tab.range_header(), "abc1234^...abc1234");
        let source = CommitFileSource::Compare {
            base_ref: format!("{SHA}^"),
            head_ref: SHA.into(),
            base_tip: "b".repeat(40),
            merge_base: "b".repeat(40),
            head: SHA.into(),
        };
        assert_eq!(source.short_label(), "abc1234^...abc1234");
        assert_eq!(source.files_status(2), "2 files in abc1234^...abc1234");

        tabs.open_or_focus("repos/app".into(), "main".into(), COMPARE_HEAD_REF.into());
        let live = tabs.active_compare().unwrap();
        assert!(!live.is_pinned());
        assert_eq!(live.label(), "app ↔ main");
        assert_eq!(live.range_header(), "main...HEAD");
    }

    /// Only the Diff commit vs parent tab (`<sha>^...<sha>`, head pinned)
    /// is one commit against its parent; a live range, a pinned head
    /// against another base, and a commit-vs-working-tree tab are not.
    #[test]
    fn commit_vs_parent_is_the_pinned_head_against_its_first_parent() {
        let mut tabs = TabStrip::default();
        tabs.open_or_focus("app".into(), format!("{SHA}^"), SHA.into());
        assert_eq!(tabs.active_compare().unwrap().commit_vs_parent(), Some(SHA));
        tabs.open_or_focus("app".into(), "main".into(), COMPARE_HEAD_REF.into());
        assert_eq!(tabs.active_compare().unwrap().commit_vs_parent(), None);
        tabs.open_or_focus("app".into(), "main".into(), SHA.into());
        assert_eq!(tabs.active_compare().unwrap().commit_vs_parent(), None);
        tabs.open_or_focus("app".into(), format!("{SHA}^"), COMPARE_HEAD_REF.into());
        assert_eq!(tabs.active_compare().unwrap().commit_vs_parent(), None);
        let file = WorktreeFile {
            path: "a.rs".into(),
            old_path: None,
        };
        tabs.open_or_focus_worktree("app".into(), SHA.into(), file);
        assert_eq!(tabs.active_compare().unwrap().commit_vs_parent(), None);
    }

    #[test]
    fn range_copy_shortens_the_base_and_head() {
        let base = format!("{SHA}^");
        assert_eq!(
            no_committed_changes_vs(&base),
            "No committed changes vs abc1234^"
        );
        assert_eq!(base_ref_not_found(&base), "Base ref not found: abc1234^");
        assert_eq!(head_ref_not_found(SHA), "Head ref not found: abc1234");
        assert_eq!(
            no_merge_base("main", COMPARE_HEAD_REF),
            "No merge base between main and HEAD"
        );
        assert_eq!(
            no_merge_base(&base, SHA),
            "No merge base between abc1234^ and abc1234"
        );
    }

    /// How a test load lists `src/a.rs`.
    enum FileA {
        /// Listed with this patch key.
        Keyed(&'static str),
        /// Listed without a patch key.
        NoKey,
        /// Not in the list.
        Absent,
    }

    /// Tab loaded on `merge_base...head` with `src/a.rs` as `file_a`.
    fn loaded_tab(merge_base: &str, head: &str, base_tip: &str, file_a: FileA) -> CompareTab {
        let mut tab = CompareTab::new(
            1,
            "app".into(),
            "main".into(),
            COMPARE_HEAD_REF.into(),
            None,
            true,
        );
        reload(&mut tab, merge_base, head, base_tip, file_a);
        tab
    }

    /// Replace the loaded range as `apply_compare_range` does, keeping marks.
    fn reload(tab: &mut CompareTab, merge_base: &str, head: &str, base_tip: &str, file_a: FileA) {
        tab.source = Some(CommitFileSource::Compare {
            base_ref: "main".into(),
            head_ref: "HEAD".into(),
            base_tip: base_tip.into(),
            merge_base: merge_base.into(),
            head: head.into(),
        });
        tab.files.clear();
        tab.patch_keys.clear();
        if matches!(file_a, FileA::Absent) {
            return;
        }
        tab.files.push(CommitFile {
            status: "M".into(),
            path: "src/a.rs".into(),
            old_path: None,
            stat: None,
        });
        if let FileA::Keyed(key) = file_a {
            tab.patch_keys.insert("src/a.rs".into(), key.into());
        }
    }

    #[test]
    fn reviewed_toggles_on_listed_file_only() {
        let mut tab = loaded_tab("aaa", "ccc", "bbb", FileA::Keyed("k1"));
        tab.toggle_reviewed("src/missing.rs");
        assert!(tab.reviewed.is_empty());
        tab.toggle_reviewed("src/a.rs");
        assert!(tab.is_reviewed("src/a.rs"));
        tab.toggle_reviewed("src/a.rs");
        assert!(!tab.is_reviewed("src/a.rs"));
    }

    #[test]
    fn reviewed_needs_a_patch_key() {
        let mut tab = loaded_tab("aaa", "ccc", "bbb", FileA::NoKey);
        tab.toggle_reviewed("src/a.rs");
        assert!(tab.reviewed.is_empty());
        assert!(!tab.is_reviewed("src/a.rs"));
    }

    #[test]
    fn reviewed_follows_the_file_patch_not_the_commits() {
        let mut tab = loaded_tab("aaa", "ccc", "bbb", FileA::Keyed("k1"));
        tab.toggle_reviewed("src/a.rs");

        reload(&mut tab, "aaa", "ccc", "bbb2", FileA::Keyed("k1"));
        assert!(tab.is_reviewed("src/a.rs"), "base tip move, same diff");

        reload(&mut tab, "aaa", "ddd", "bbb2", FileA::Keyed("k1"));
        assert!(tab.is_reviewed("src/a.rs"), "new HEAD, same diff");

        reload(&mut tab, "aa2", "eee", "bbb3", FileA::Keyed("k1"));
        assert!(tab.is_reviewed("src/a.rs"), "new merge base, same diff");

        reload(&mut tab, "aa2", "fff", "bbb3", FileA::Keyed("k2"));
        assert!(!tab.is_reviewed("src/a.rs"), "new HEAD, changed diff");

        reload(&mut tab, "aa2", "ggg", "bbb3", FileA::Keyed("k1"));
        assert!(tab.is_reviewed("src/a.rs"), "reverted to the marked diff");
    }

    #[test]
    fn reviewed_comes_back_when_the_file_returns_with_the_same_diff() {
        let mut tab = loaded_tab("aaa", "ccc", "bbb", FileA::Keyed("k1"));
        tab.toggle_reviewed("src/a.rs");

        reload(&mut tab, "aaa", "ddd", "bbb", FileA::Absent);
        assert!(!tab.is_reviewed("src/a.rs"));
        assert!(tab.reviewed.contains_key("src/a.rs"), "stale mark kept");

        reload(&mut tab, "aaa", "eee", "bbb", FileA::Keyed("k1"));
        assert!(tab.is_reviewed("src/a.rs"));
    }

    #[test]
    fn toggle_on_a_stale_mark_marks_the_new_diff() {
        let mut tab = loaded_tab("aaa", "ccc", "bbb", FileA::Keyed("k1"));
        tab.toggle_reviewed("src/a.rs");
        reload(&mut tab, "aaa", "ddd", "bbb", FileA::Keyed("k2"));
        assert!(!tab.is_reviewed("src/a.rs"));
        tab.toggle_reviewed("src/a.rs");
        assert!(tab.is_reviewed("src/a.rs"), "stale mark re-marks");
        reload(&mut tab, "aaa", "eee", "bbb", FileA::Keyed("k1"));
        assert!(!tab.is_reviewed("src/a.rs"), "mark now holds the new diff");
    }

    #[test]
    fn worktree_tab_identity_never_meets_a_sha_head_tab() {
        let mut tabs = TabStrip::default();
        let file = |path: &str| WorktreeFile {
            path: path.into(),
            old_path: None,
        };
        assert_eq!(
            tabs.open_or_focus("app".into(), SHA.into(), COMPARE_HEAD_REF.into()),
            OpenCompare::Created(1)
        );
        assert_eq!(
            tabs.open_or_focus_worktree("app".into(), SHA.into(), file("a.rs")),
            OpenCompare::Created(2)
        );
        assert_eq!(
            tabs.open_or_focus_worktree("app".into(), SHA.into(), file("b.rs")),
            OpenCompare::Created(3)
        );
        assert_eq!(
            tabs.open_or_focus_worktree("app".into(), SHA.into(), file("a.rs")),
            OpenCompare::Focused
        );
        assert_eq!(tabs.active, 2);
        assert_eq!(tabs.find("app", SHA, COMPARE_HEAD_REF), Some(1));
        assert_eq!(
            tabs.open_or_focus("app".into(), SHA.into(), COMPARE_HEAD_REF.into()),
            OpenCompare::Focused
        );
        assert_eq!(tabs.active, 1);

        let live = tabs.get_id(1).unwrap();
        let worktree = tabs.get_id(2).unwrap();
        assert_eq!(live.range_header(), "abc1234...HEAD");
        assert_eq!(worktree.range_header(), "abc1234 ↔ working tree");
        assert_eq!(worktree.label(), "a.rs ↔ abc1234");
        assert_eq!(tabs.get_id(3).unwrap().label(), "b.rs ↔ abc1234");
        assert_eq!(live.label(), "app ↔ abc1234");
        assert!(!worktree.is_pinned());
        assert_eq!(live.empty_files_copy(), NO_COMMITTED_CHANGES);
        assert_eq!(worktree.empty_files_copy(), NO_CHANGES);
        assert_eq!(live.empty_diff_copy(), "No committed changes vs abc1234");
        assert_eq!(worktree.empty_diff_copy(), "No changes vs abc1234");
    }
}
