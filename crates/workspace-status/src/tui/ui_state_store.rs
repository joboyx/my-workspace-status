//! Persist TUI view state (last-used theme, activity sparkline, commit
//! message rows, ignore whitespace, and per workspace the tree focus, show
//! hidden repos, and the tree pane's share of the width) in a state file.
//!
//! The theme that a palette `Theme: …` row sets, the activity sparkline
//! toggle, the commit-message footer height a mouse drag sets, the
//! last "ignore whitespace" diff setting, and the tree focus query, the
//! "show hidden repos" toggle, and the tree pane's share of the terminal
//! width of each workspace root are state, not config:
//! they live in one JSON file
//! (`$XDG_STATE_HOME/my-workspace-status/ui-state.json`) and the user config
//! file is never written. [`crate::settings::Settings`] loads it at launch;
//! see [`super::theme::theme_id_from`] for the theme precedence. The tree
//! focus, the show-hidden toggle, and the tree share have their own loads
//! and saves ([`load_tree_focus`], [`save_tree_focus`], [`load_show_hidden`],
//! [`save_show_hidden`], [`load_tree_share`], [`save_tree_share`]), keyed by
//! [`super::viewed::workspace_store_id`].
//! So does the `gh` account cache of the PR lookups
//! ([`load_pr_account_cache`], [`save_pr_account_cache`]).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use workspace_status_graph::{COMMIT_MSG_LINES_MAX, COMMIT_MSG_LINES_MIN};

use super::persist::persist_with_lock;
use super::theme::{parse_theme_id, ThemeId};
use super::tree_focus::TreeFocus;

/// On-disk store version written by save. Load accepts only this version.
pub const UI_STATE_STORE_VERSION: u32 = 1;

/// File name under the state directory.
const STORE_FILE_NAME: &str = "ui-state.json";

/// On-disk shape:
/// `{"version": 1, "theme": "<slug>", "activitySparkline": false,
/// "commitMessageLines": 6, "ignoreWhitespace": true,
/// "treeFocus": {"<workspace store id>": "<query>"},
/// "showHidden": {"<workspace store id>": true},
/// "treeShare": {"<workspace store id>": 0.35}}`.
///
/// `version` is required; `theme`, `activitySparkline`,
/// `commitMessageLines`, `ignoreWhitespace`, `treeFocus`, `showHidden`, and
/// `treeShare` are optional. An object with any other key (for example a config file
/// that also has `version` and `theme`) is not a store: load ignores it and
/// save leaves it unchanged. Save keeps the raw `theme` string and the raw
/// `commitMessageLines`, `ignoreWhitespace`, `treeFocus`, `showHidden`, and
/// `treeShare` JSON values, so an unknown slug or a bad value survives a
/// save of another key. Those five take any JSON value here: a bad value is
/// only that key unset ([`saved_commit_msg_lines`],
/// [`saved_ignore_whitespace`], [`saved_tree_focus`], [`saved_show_hidden`],
/// [`saved_tree_share`]), never the whole file foreign. `treeFocus` maps a
/// workspace store id to its raw focus query, `showHidden` maps it to `true`
/// (an absent entry is off), and `treeShare` maps it to a number between 0
/// and 1; a bad entry is only that workspace unset. `prAccountCache` maps `host/owner` to the
/// `gh` login that last could see that owner's repos
/// ([`load_pr_account_cache`]); it holds no token.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StoreFile {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme: Option<String>,
    #[serde(default)]
    activity_sparkline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit_message_lines: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ignore_whitespace: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tree_focus: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    show_hidden: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tree_share: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pr_account_cache: Option<serde_json::Value>,
}

/// The view state the TUI restores at launch.
///
/// The default (no theme, sparkline off, no commit-message rows) is what a
/// missing, unreadable, or foreign file loads as.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UiState {
    /// Last-used theme; `None` when none was saved or the slug is unknown.
    pub theme: Option<ThemeId>,
    /// Paint the tree commit-activity sparkline. Off unless saved on.
    pub activity_sparkline: bool,
    /// Message rows of the expanded commit-message footer that the last
    /// mouse drag of its edge saved. `None` when none was saved or the
    /// saved value is not an integer in
    /// [`COMMIT_MSG_LINES_MIN`]..=[`COMMIT_MSG_LINES_MAX`].
    pub commit_msg_lines: Option<usize>,
    /// Last-used "ignore whitespace" diff setting: `Some(true)` loads diffs
    /// with `git diff -w`, `Some(false)` shows whitespace changes. `None`
    /// when none was saved or the saved value is not a JSON bool.
    pub ignore_whitespace: Option<bool>,
}

/// The saved `ignoreWhitespace` when it is a JSON bool; any other value
/// reads as not saved.
fn saved_ignore_whitespace(value: Option<&serde_json::Value>) -> Option<bool> {
    value?.as_bool()
}

/// The saved focus query of `workspace_id` when `treeFocus` is a JSON
/// object and its entry for that id is a JSON string; any other value reads
/// as not saved.
fn saved_tree_focus(value: Option<&serde_json::Value>, workspace_id: &str) -> Option<String> {
    let query = workspace_entry(value, workspace_id)?.as_str()?;
    Some(query.to_string())
}

/// The saved show-hidden toggle of `workspace_id` when `showHidden` is a
/// JSON object and its entry for that id is a JSON bool; any other value
/// reads as not saved.
fn saved_show_hidden(value: Option<&serde_json::Value>, workspace_id: &str) -> Option<bool> {
    workspace_entry(value, workspace_id)?.as_bool()
}

/// The saved tree share of `workspace_id` when `treeShare` is a JSON object
/// and its entry for that id is a number above 0 and below 1; any other
/// value reads as not saved.
fn saved_tree_share(value: Option<&serde_json::Value>, workspace_id: &str) -> Option<f64> {
    let share = workspace_entry(value, workspace_id)?.as_f64()?;
    (share > 0.0 && share < 1.0).then_some(share)
}

/// The entry of `workspace_id` in a per-workspace key (`treeFocus`,
/// `showHidden`, `treeShare`) when that key is a JSON object; `None` otherwise.
fn workspace_entry<'a>(
    value: Option<&'a serde_json::Value>,
    workspace_id: &str,
) -> Option<&'a serde_json::Value> {
    value?.as_object()?.get(workspace_id)
}

/// Set the entry of `workspace_id` in the per-workspace key `slot`
/// (`treeFocus`, `showHidden`, `treeShare`) and keep the entries of other workspaces.
///
/// `Some(entry)` inserts or replaces the entry; a `slot` that is not a JSON
/// object is replaced by a new object. `None` removes the entry and drops
/// the key when no entry is left; a `slot` that is not a JSON object is
/// left as is.
fn set_workspace_entry(
    slot: &mut Option<serde_json::Value>,
    workspace_id: &str,
    entry: Option<serde_json::Value>,
) {
    match entry {
        Some(entry) => {
            let mut entries = match slot.take() {
                Some(serde_json::Value::Object(entries)) => entries,
                _ => serde_json::Map::new(),
            };
            entries.insert(workspace_id.to_string(), entry);
            *slot = Some(serde_json::Value::Object(entries));
        }
        None => {
            if let Some(serde_json::Value::Object(entries)) = slot.as_mut() {
                entries.remove(workspace_id);
                if entries.is_empty() {
                    *slot = None;
                }
            }
        }
    }
}

/// The saved `commitMessageLines` when it is a JSON integer in
/// [`COMMIT_MSG_LINES_MIN`]..=[`COMMIT_MSG_LINES_MAX`]; any other value
/// reads as not saved.
fn saved_commit_msg_lines(value: Option<&serde_json::Value>) -> Option<usize> {
    let n = value?.as_u64()?;
    let range = COMMIT_MSG_LINES_MIN as u64..=COMMIT_MSG_LINES_MAX as u64;
    range.contains(&n).then_some(n as usize)
}

/// Resolve the store path from an env lookup and the config `uiStore` value.
///
/// A non-blank `WS_STATUS_UI_STORE` wins, then `config`, then
/// `$XDG_STATE_HOME/my-workspace-status/ui-state.json` (else
/// `$HOME/.local/state/...`).
pub fn ui_store_path_from_env<F>(mut get: F, config: Option<&Path>) -> PathBuf
where
    F: FnMut(&str) -> Option<String>,
{
    if let Some(override_path) = get("WS_STATUS_UI_STORE") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(path) = config {
        return path.to_path_buf();
    }
    let state_home = get("XDG_STATE_HOME")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = get("HOME")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/"));
            home.join(".local").join("state")
        });
    state_home.join("my-workspace-status").join(STORE_FILE_NAME)
}

/// Parse `bytes` as this store (any version, any slug).
///
/// `None` unless the bytes are a UTF-8 JSON object with only the store keys
/// and a numeric `version`. The object check keeps a JSON array out, which
/// serde would otherwise accept as a struct.
fn parse_store(bytes: &[u8]) -> Option<StoreFile> {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .filter(serde_json::Value::is_object)
        .and_then(|value| serde_json::from_value::<StoreFile>(value).ok())
}

/// The store at `path` when it is readable, parses as this store, and has
/// [`UI_STATE_STORE_VERSION`]; `None` otherwise.
fn load_current_store(path: &Path) -> Option<StoreFile> {
    fs::read(path)
        .ok()
        .and_then(|bytes| parse_store(&bytes))
        .filter(|parsed| parsed.version == UI_STATE_STORE_VERSION)
}

/// Check the bytes of a present store file the way [`update_store`] does
/// before a save: they must parse as this store (any version). `Err` says
/// why a save would refuse the file and leave it unchanged. Read-only.
pub(crate) fn check_ui_state_bytes(bytes: &[u8]) -> Result<(), String> {
    parse_store(bytes)
        .map(|_| ())
        .ok_or_else(|| "not a UI-state store".to_string())
}

/// View state from the store at `path`.
///
/// [`UiState::default`] when the file is missing or unreadable, is not valid
/// store JSON (extra keys included), or has another version. An unknown
/// theme slug loads as no theme and keeps the other keys; a missing
/// `activitySparkline` is off; a missing or bad `commitMessageLines` (not an
/// integer in [`COMMIT_MSG_LINES_MIN`]..=[`COMMIT_MSG_LINES_MAX`]) or
/// `ignoreWhitespace` (not a bool) loads as not saved and keeps the other
/// keys.
pub fn load_ui_state(path: &Path) -> UiState {
    let Some(parsed) = load_current_store(path) else {
        return UiState::default();
    };
    UiState {
        theme: parsed.theme.as_deref().and_then(parse_theme_id),
        activity_sparkline: parsed.activity_sparkline,
        commit_msg_lines: saved_commit_msg_lines(parsed.commit_message_lines.as_ref()),
        ignore_whitespace: saved_ignore_whitespace(parsed.ignore_whitespace.as_ref()),
    }
}

/// Read-modify-write the store at `path` under its lock.
///
/// A missing file (and its parent directories) is created from an empty
/// store. An existing file must parse as this store (any version); otherwise
/// it is left byte-identical and the result is an
/// [`io::ErrorKind::InvalidData`] error (like the viewed and comment stores,
/// a config path that names some other file never overwrites it). `update`
/// changes one field; the other fields keep their raw values. The write
/// takes the sibling lock and replaces the file atomically as pretty JSON
/// with a trailing newline.
fn update_store(path: &Path, update: impl FnOnce(&mut StoreFile)) -> io::Result<()> {
    persist_with_lock(path, |existing| {
        let mut file = match existing {
            None => StoreFile::default(),
            Some(bytes) => parse_store(bytes).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "not a UI-state store, left unchanged",
                )
            })?,
        };
        file.version = UI_STATE_STORE_VERSION;
        update(&mut file);
        let mut body = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
        body.push('\n');
        Ok(body.into_bytes())
    })
}

/// Persist `theme` as the last-used theme and keep the stored
/// `activitySparkline`.
///
/// See [`update_store`] for the create, foreign-file, and lock rules.
pub fn save_theme(path: &Path, theme: ThemeId) -> io::Result<()> {
    update_store(path, |file| file.theme = Some(theme.as_str().to_string()))
}

/// Persist the activity sparkline toggle and keep the stored `theme` (an
/// unknown slug included).
///
/// With no stored theme the file holds no `theme` key, so the session theme
/// is not pinned. See [`update_store`] for the create, foreign-file, and lock
/// rules.
pub fn save_activity_sparkline(path: &Path, on: bool) -> io::Result<()> {
    update_store(path, |file| file.activity_sparkline = on)
}

/// Persist the commit-message footer rows a drag of its edge set, and keep
/// the stored `theme` (an unknown slug included) and `activitySparkline`.
///
/// `lines` is clamped to [`COMMIT_MSG_LINES_MIN`]..=[`COMMIT_MSG_LINES_MAX`].
/// See [`update_store`] for the create, foreign-file, and lock rules.
pub fn save_commit_msg_lines(path: &Path, lines: usize) -> io::Result<()> {
    let lines = lines.clamp(COMMIT_MSG_LINES_MIN, COMMIT_MSG_LINES_MAX);
    update_store(path, |file| {
        file.commit_message_lines = Some(serde_json::Value::from(lines));
    })
}

/// Persist the "ignore whitespace" diff setting as the last-used value, and
/// keep the other stored keys as they are (an unknown theme slug or a bad
/// `commitMessageLines` included).
///
/// The user config file (`viewDefaults.whitespace`) is never written. See
/// [`update_store`] for the create, foreign-file, and lock rules.
pub fn save_ignore_whitespace(path: &Path, on: bool) -> io::Result<()> {
    update_store(path, |file| {
        file.ignore_whitespace = Some(serde_json::Value::Bool(on));
    })
}

/// The tree focus query saved for the workspace root `workspace_id` (a
/// [`super::viewed::workspace_store_id`]).
///
/// `None` when the file is missing, unreadable, foreign, or has another
/// version (the [`load_ui_state`] rules), when `treeFocus` is not a JSON
/// object, when the workspace has no entry, when its entry is not a JSON
/// string, or when the query has no terms ([`TreeFocus::is_empty`]). A bad
/// value never changes what the other keys load.
pub fn load_tree_focus(path: &Path, workspace_id: &str) -> Option<String> {
    let parsed = load_current_store(path)?;
    saved_tree_focus(parsed.tree_focus.as_ref(), workspace_id)
        .filter(|query| !TreeFocus::parse(query).is_empty())
}

/// Persist the tree focus `query` of the workspace root `workspace_id` (a
/// [`super::viewed::workspace_store_id`]), and keep the other stored keys
/// and the entries of other workspaces as they are.
///
/// `None`, or a query with no terms ([`TreeFocus::is_empty`]), removes the
/// workspace's entry; when that leaves no entry, the `treeFocus` key is
/// dropped from the file. A `treeFocus` value that is not a JSON object is
/// replaced by a new object on a save of a query, and left as is on a
/// removal. The user config file is never written. See [`update_store`]
/// for the create, foreign-file, and lock rules.
pub fn save_tree_focus(path: &Path, workspace_id: &str, query: Option<&str>) -> io::Result<()> {
    let query = query.filter(|q| !TreeFocus::parse(q).is_empty());
    update_store(path, |file| {
        set_workspace_entry(&mut file.tree_focus, workspace_id, query.map(Into::into));
    })
}

/// The "show hidden repos" toggle (`.`) saved for the workspace root
/// `workspace_id` (a [`super::viewed::workspace_store_id`]).
///
/// `Some(true)` when the workspace's `showHidden` entry is `true`. `None`
/// when the file is missing, unreadable, foreign, or has another version
/// (the [`load_ui_state`] rules), when `showHidden` is not a JSON object,
/// when the workspace has no entry, or when its entry is not a JSON bool.
/// Save never writes `false` ([`save_show_hidden`]), so `None` reads as off.
/// A bad value never changes what the other keys load.
pub fn load_show_hidden(path: &Path, workspace_id: &str) -> Option<bool> {
    let parsed = load_current_store(path)?;
    saved_show_hidden(parsed.show_hidden.as_ref(), workspace_id)
}

/// Persist the "show hidden repos" toggle (`.`) of the workspace root
/// `workspace_id` (a [`super::viewed::workspace_store_id`]), and keep the
/// other stored keys and the entries of other workspaces as they are.
///
/// `on` writes `true` as the workspace's `showHidden` entry. Off is the
/// default, so `!on` removes the entry; when that leaves no entry, the
/// `showHidden` key is dropped from the file. A `showHidden` value that is
/// not a JSON object is replaced by a new object on a save of `true`, and
/// left as is on a removal. The user config file is never written. See
/// [`update_store`] for the create, foreign-file, and lock rules.
pub fn save_show_hidden(path: &Path, workspace_id: &str, on: bool) -> io::Result<()> {
    update_store(path, |file| {
        let entry = on.then_some(serde_json::Value::Bool(true));
        set_workspace_entry(&mut file.show_hidden, workspace_id, entry);
    })
}

/// The tree pane's share of the terminal width saved for the workspace root
/// `workspace_id` (a [`super::viewed::workspace_store_id`]).
///
/// `None` when the file is missing, unreadable, foreign, or has another
/// version (the [`load_ui_state`] rules), when `treeShare` is not a JSON
/// object, when the workspace has no entry, or when its entry is not a
/// number above 0 and below 1. A bad value never changes what the other keys
/// load.
pub fn load_tree_share(path: &Path, workspace_id: &str) -> Option<f64> {
    let parsed = load_current_store(path)?;
    saved_tree_share(parsed.tree_share.as_ref(), workspace_id)
}

/// Persist `share`, the tree pane's share of the terminal width, for the
/// workspace root `workspace_id` (a [`super::viewed::workspace_store_id`]),
/// and keep the other stored keys and the entries of other workspaces as
/// they are.
///
/// A `treeShare` value that is not a JSON object is replaced by a new
/// object. The user config file is never written. See [`update_store`] for
/// the create, foreign-file, and lock rules.
pub fn save_tree_share(path: &Path, workspace_id: &str, share: f64) -> io::Result<()> {
    update_store(path, |file| {
        set_workspace_entry(&mut file.tree_share, workspace_id, Some(share.into()));
    })
}

/// The `host/owner` → `gh` login cache of the PR lookups
/// ([`super::pr_account`]).
///
/// Empty when the file is missing, unreadable, foreign, or has another
/// version (the [`load_ui_state`] rules), or when `prAccountCache` is not a
/// JSON object. An entry whose key is not `host/owner` (two non-empty
/// segments) or whose value is not a non-empty string is dropped; keys are
/// lower-cased.
pub fn load_pr_account_cache(path: &Path) -> BTreeMap<String, String> {
    let Some(parsed) = load_current_store(path) else {
        return BTreeMap::new();
    };
    let Some(entries) = parsed.pr_account_cache.as_ref().and_then(|v| v.as_object()) else {
        return BTreeMap::new();
    };
    entries
        .iter()
        .filter_map(|(key, login)| {
            let key = key.to_ascii_lowercase();
            let owner_key = matches!(key.split_once('/'), Some((host, owner))
                if !host.is_empty() && !owner.is_empty() && !owner.contains('/'));
            let login = login.as_str().filter(|login| !login.is_empty())?;
            owner_key.then(|| (key, login.to_string()))
        })
        .collect()
}

/// Persist the `host/owner` → `gh` login cache of the PR lookups as the
/// whole `prAccountCache` key, and keep the other stored keys as they are.
///
/// An empty `cache` drops the key. See [`update_store`] for the create,
/// foreign-file, and lock rules.
pub fn save_pr_account_cache(path: &Path, cache: &BTreeMap<String, String>) -> io::Result<()> {
    update_store(path, |file| {
        file.pr_account_cache = (!cache.is_empty()).then(|| {
            serde_json::Value::Object(
                cache
                    .iter()
                    .map(|(key, login)| (key.clone(), login.as_str().into()))
                    .collect(),
            )
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::unique_dir;
    use crate::tui::theme::THEME_IDS;
    use std::fs;

    /// One of the store saves, for tests that run each.
    type Save = fn(&Path) -> io::Result<()>;

    fn temp_store() -> (PathBuf, PathBuf) {
        let dir = unique_dir("ws-ui-state-store");
        let path = dir.join("state").join(STORE_FILE_NAME);
        (dir, path)
    }

    #[test]
    fn store_path_env_beats_config_then_xdg_then_home() {
        let config = Path::new("/cfg/ui-state.json");
        let env_and_xdg = |k: &str| match k {
            "WS_STATUS_UI_STORE" => Some("/env/ui-state.json".into()),
            "XDG_STATE_HOME" => Some("/xdg/state".into()),
            "HOME" => Some("/home/demo".into()),
            _ => None,
        };
        assert_eq!(
            ui_store_path_from_env(env_and_xdg, Some(config)),
            PathBuf::from("/env/ui-state.json"),
            "env wins"
        );
        for blank in ["", "   "] {
            let blank_env = |k: &str| match k {
                "WS_STATUS_UI_STORE" => Some(blank.to_string()),
                "XDG_STATE_HOME" => Some("/xdg/state".into()),
                _ => None,
            };
            assert_eq!(
                ui_store_path_from_env(blank_env, Some(config)),
                config,
                "blank env {blank:?} falls through to config"
            );
            assert_eq!(
                ui_store_path_from_env(blank_env, None),
                PathBuf::from("/xdg/state/my-workspace-status/ui-state.json"),
                "blank env {blank:?} without config falls through to XDG"
            );
        }
        let xdg_and_home = |k: &str| match k {
            "XDG_STATE_HOME" => Some("/xdg/state".into()),
            "HOME" => Some("/home/demo".into()),
            _ => None,
        };
        assert_eq!(ui_store_path_from_env(xdg_and_home, Some(config)), config);
        assert_eq!(
            ui_store_path_from_env(xdg_and_home, None),
            PathBuf::from("/xdg/state/my-workspace-status/ui-state.json"),
            "XDG beats HOME"
        );
        for blank_xdg in [None, Some(""), Some("  ")] {
            let home_only = |k: &str| match k {
                "XDG_STATE_HOME" => blank_xdg.map(str::to_string),
                "HOME" => Some("/home/demo".into()),
                _ => None,
            };
            assert_eq!(
                ui_store_path_from_env(home_only, None),
                PathBuf::from("/home/demo/.local/state/my-workspace-status/ui-state.json"),
                "XDG {blank_xdg:?} falls through to HOME"
            );
        }
    }

    #[test]
    fn round_trip_every_theme_as_pretty_json() {
        let (dir, path) = temp_store();
        assert!(THEME_IDS.contains(&ThemeId::Slate));
        for id in THEME_IDS {
            save_theme(&path, id).unwrap();
            assert_eq!(
                load_ui_state(&path),
                UiState {
                    theme: Some(id),
                    activity_sparkline: false,
                    commit_msg_lines: None,
                    ignore_whitespace: None,
                },
                "{id:?}"
            );
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                format!(
                    "{{\n  \"version\": 1,\n  \"theme\": \"{}\",\n  \"activitySparkline\": false\n}}\n",
                    id.as_str()
                ),
                "{id:?}"
            );
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn theme_save_keeps_a_stored_sparkline() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{\"version\":1,\"activitySparkline\":true}\n").unwrap();
        save_theme(&path, ThemeId::Nord).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"nord\",\n  \"activitySparkline\": true\n}\n"
        );
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: Some(ThemeId::Nord),
                activity_sparkline: true,
                commit_msg_lines: None,
                ignore_whitespace: None,
            }
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sparkline_save_keeps_a_stored_theme_even_an_unknown_slug() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{\"version\":1,\"theme\":\"dracula\"}\n").unwrap();
        save_activity_sparkline(&path, true).unwrap();
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: Some(ThemeId::Dracula),
                activity_sparkline: true,
                commit_msg_lines: None,
                ignore_whitespace: None,
            }
        );
        save_activity_sparkline(&path, false).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"dracula\",\n  \"activitySparkline\": false\n}\n"
        );

        fs::write(&path, "{\"version\":1,\"theme\":\"solarized\"}\n").unwrap();
        save_activity_sparkline(&path, true).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"solarized\",\n  \"activitySparkline\": true\n}\n",
            "unknown slug kept as is"
        );
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: None,
                activity_sparkline: true,
                commit_msg_lines: None,
                ignore_whitespace: None,
            },
            "unknown slug is no theme; the sparkline still loads"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sparkline_save_on_a_missing_file_writes_no_theme() {
        let (dir, path) = temp_store();
        assert!(!path.exists());
        save_activity_sparkline(&path, true).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"activitySparkline\": true\n}\n"
        );
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: None,
                activity_sparkline: true,
                commit_msg_lines: None,
                ignore_whitespace: None,
            }
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn store_round_trips_a_light_slug() {
        let (dir, path) = temp_store();
        save_theme(&path, ThemeId::CatppuccinLatte).unwrap();
        assert_eq!(load_ui_state(&path).theme, Some(ThemeId::CatppuccinLatte));
        fs::write(&path, "{\"version\":1,\"theme\":\"solarized-light\"}\n").unwrap();
        assert_eq!(load_ui_state(&path).theme, Some(ThemeId::SolarizedLight));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn save_creates_missing_parent_dirs() {
        for save in [
            (|p: &Path| save_theme(p, ThemeId::Nord)) as Save,
            |p: &Path| save_activity_sparkline(p, true),
            |p: &Path| save_commit_msg_lines(p, 6),
            |p: &Path| save_ignore_whitespace(p, true),
        ] {
            let (dir, path) = temp_store();
            let path = path
                .parent()
                .unwrap()
                .join("a")
                .join("b")
                .join(STORE_FILE_NAME);
            assert!(!dir.exists());
            save(&path).unwrap();
            assert_ne!(load_ui_state(&path), UiState::default());
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn load_falls_through_to_the_default() {
        let (dir, path) = temp_store();
        assert_eq!(load_ui_state(&path), UiState::default(), "missing file");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for body in [
            "{not json",
            "",
            "[1, 2]\n",
            "[1, \"dracula\", true]\n",
            "{\"theme\":\"dracula\"}\n",
            "{\"version\":1}\n",
            "{\"version\":1,\"theme\":\"solarized\"}\n",
            "{\"version\":1,\"theme\":\"Dracula\"}\n",
            "{\"version\":2,\"theme\":\"dracula\",\"activitySparkline\":true}\n",
            "{\"version\":0,\"theme\":\"dracula\",\"activitySparkline\":true}\n",
            "{\"version\":1,\"theme\":\"dracula\",\"activitySparkline\":true,\"ignoredRepos\":[]}\n",
            "{\"version\":1,\"activitySparkline\":\"yes\"}\n",
        ] {
            fs::write(&path, body).unwrap();
            assert_eq!(load_ui_state(&path), UiState::default(), "{body:?}");
        }
        fs::write(&path, "{\"version\":1,\"theme\":\"dracula\"}").unwrap();
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: Some(ThemeId::Dracula),
                activity_sparkline: false,
                commit_msg_lines: None,
                ignore_whitespace: None,
            },
            "compact, missing activitySparkline is off"
        );
        fs::write(&path, "{\"version\":1,\"activitySparkline\":true}").unwrap();
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: None,
                activity_sparkline: true,
                commit_msg_lines: None,
                ignore_whitespace: None,
            },
            "no theme, sparkline on"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn save_never_overwrites_a_file_that_is_not_the_store() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let saves: [(&str, Save); 9] = [
            ("theme", |p| save_theme(p, ThemeId::Monokai)),
            ("sparkline", |p| save_activity_sparkline(p, true)),
            ("commit message lines", |p| save_commit_msg_lines(p, 6)),
            ("ignore whitespace", |p| save_ignore_whitespace(p, true)),
            ("tree focus", |p| {
                save_tree_focus(p, "ws-a", Some("ABC-123"))
            }),
            ("tree focus clear", |p| save_tree_focus(p, "ws-a", None)),
            ("show hidden", |p| save_show_hidden(p, "ws-a", true)),
            ("show hidden off", |p| save_show_hidden(p, "ws-a", false)),
            ("PR account cache", |p| {
                save_pr_account_cache(
                    p,
                    &BTreeMap::from([("github.com/acme-corp".into(), "octo-work".into())]),
                )
            }),
        ];
        for (name, save) in saves {
            for body in [
                "{\"theme\":\"dracula\"}\n",
                "{\"ignoredRepos\":[],\"theme\":\"monokai\",\"watchMs\":0}\n",
                "export PATH=$HOME/bin:$PATH\n",
                "",
                "[1, 2]\n",
                "{\"version\":\"1\",\"theme\":\"dracula\"}\n",
                "{\"version\":1,\"theme\":\"dracula\",\"ignoredRepos\":[]}\n",
                "{\"version\":1,\"activitySparkline\":\"yes\"}\n",
            ] {
                fs::write(&path, body).unwrap();
                let err = save(&path).unwrap_err();
                assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{name} {body:?}");
                assert_eq!(
                    fs::read_to_string(&path).unwrap(),
                    body,
                    "{name}: byte-identical"
                );
                assert!(!path.with_extension("json.tmp").exists(), "{name}");
            }
            let bytes = [0xff_u8, 0xfe, 0x00];
            fs::write(&path, bytes).unwrap();
            let err = save(&path).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{name}");
            assert_eq!(
                fs::read(&path).unwrap(),
                bytes,
                "{name}: non-UTF-8 left as is"
            );
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn save_replaces_an_own_store_with_an_unknown_slug_or_version() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for body in [
            "{\"version\":1,\"theme\":\"solarized\"}\n",
            "{\"version\":99,\"theme\":\"dracula\"}\n",
        ] {
            fs::write(&path, body).unwrap();
            assert_eq!(load_ui_state(&path).theme, None, "{body:?}");
            save_theme(&path, ThemeId::Kanagawa).unwrap();
            assert_eq!(
                load_ui_state(&path).theme,
                Some(ThemeId::Kanagawa),
                "{body:?}"
            );
        }
        let _ = fs::remove_dir_all(dir);
    }

    /// A drag's save writes `commitMessageLines` and keeps the theme (an
    /// unknown slug too) and the sparkline; a theme or sparkline save keeps
    /// the saved rows.
    #[test]
    fn commit_msg_lines_round_trip_and_keep_the_other_keys() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "{\"version\":1,\"theme\":\"dracula\",\"activitySparkline\":true}\n",
        )
        .unwrap();
        save_commit_msg_lines(&path, 7).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"dracula\",\n  \"activitySparkline\": true,\n  \"commitMessageLines\": 7\n}\n"
        );
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: Some(ThemeId::Dracula),
                activity_sparkline: true,
                commit_msg_lines: Some(7),
                ignore_whitespace: None,
            }
        );
        save_theme(&path, ThemeId::Nord).unwrap();
        save_activity_sparkline(&path, false).unwrap();
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: Some(ThemeId::Nord),
                activity_sparkline: false,
                commit_msg_lines: Some(7),
                ignore_whitespace: None,
            },
            "theme and sparkline saves keep the rows"
        );

        fs::write(&path, "{\"version\":1,\"theme\":\"solarized\"}\n").unwrap();
        save_commit_msg_lines(&path, 3).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"solarized\",\n  \"activitySparkline\": false,\n  \"commitMessageLines\": 3\n}\n",
            "unknown slug kept as is"
        );

        for (lines, saved) in [(1, 1), (20, 20), (0, 1), (99, 20)] {
            save_commit_msg_lines(&path, lines).unwrap();
            assert_eq!(
                load_ui_state(&path).commit_msg_lines,
                Some(saved),
                "{lines}"
            );
        }
        let _ = fs::remove_dir_all(dir);
    }

    /// A `commitMessageLines` that is not an integer in 1..=20 loads as not
    /// saved; the theme and sparkline still load, and a save of another key
    /// keeps the bad value as is.
    #[test]
    fn bad_commit_msg_lines_is_unset_and_the_rest_still_loads() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in ["0", "21", "-1", "4.5", "\"6\"", "null", "true", "[6]", "{}"] {
            let body = format!(
                "{{\"version\":1,\"theme\":\"nord\",\"activitySparkline\":true,\"commitMessageLines\":{bad}}}\n"
            );
            fs::write(&path, &body).unwrap();
            assert_eq!(
                load_ui_state(&path),
                UiState {
                    theme: Some(ThemeId::Nord),
                    activity_sparkline: true,
                    commit_msg_lines: None,
                    ignore_whitespace: None,
                },
                "{bad}"
            );
            assert_eq!(check_ui_state_bytes(body.as_bytes()), Ok(()), "{bad}");
            save_activity_sparkline(&path, false).unwrap();
            let kept = fs::read_to_string(&path).unwrap();
            if bad == "null" {
                assert!(!kept.contains("commitMessageLines"), "{kept}");
            } else {
                let compact: String = kept.chars().filter(|c| !c.is_whitespace()).collect();
                assert!(
                    compact.contains(&format!("\"commitMessageLines\":{bad}")),
                    "{bad}: kept as is: {kept}"
                );
            }
            save_commit_msg_lines(&path, 5).unwrap();
            assert_eq!(load_ui_state(&path).commit_msg_lines, Some(5), "{bad}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    /// An `ignoreWhitespace` save round-trips both values and keeps the
    /// theme (an unknown slug too), the sparkline, and the rows; the other
    /// saves keep it; an absent key loads as not saved.
    #[test]
    fn ignore_whitespace_round_trips_and_keeps_the_other_keys() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "{\"version\":1,\"theme\":\"dracula\",\"activitySparkline\":true,\"commitMessageLines\":7}\n",
        )
        .unwrap();
        assert_eq!(load_ui_state(&path).ignore_whitespace, None, "absent key");
        save_ignore_whitespace(&path, true).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"dracula\",\n  \"activitySparkline\": true,\n  \"commitMessageLines\": 7,\n  \"ignoreWhitespace\": true\n}\n"
        );
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: Some(ThemeId::Dracula),
                activity_sparkline: true,
                commit_msg_lines: Some(7),
                ignore_whitespace: Some(true),
            }
        );
        save_ignore_whitespace(&path, false).unwrap();
        assert_eq!(load_ui_state(&path).ignore_whitespace, Some(false));

        save_theme(&path, ThemeId::Nord).unwrap();
        save_activity_sparkline(&path, false).unwrap();
        save_commit_msg_lines(&path, 3).unwrap();
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: Some(ThemeId::Nord),
                activity_sparkline: false,
                commit_msg_lines: Some(3),
                ignore_whitespace: Some(false),
            },
            "the other saves keep the setting"
        );

        fs::write(&path, "{\"version\":1,\"theme\":\"solarized\"}\n").unwrap();
        save_ignore_whitespace(&path, true).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"solarized\",\n  \"activitySparkline\": false,\n  \"ignoreWhitespace\": true\n}\n",
            "unknown slug kept as is"
        );

        let (fresh_dir, fresh) = temp_store();
        save_ignore_whitespace(&fresh, true).unwrap();
        assert_eq!(
            fs::read_to_string(&fresh).unwrap(),
            "{\n  \"version\": 1,\n  \"activitySparkline\": false,\n  \"ignoreWhitespace\": true\n}\n",
            "a missing file gets no theme"
        );
        let _ = fs::remove_dir_all(fresh_dir);
        let _ = fs::remove_dir_all(dir);
    }

    /// An `ignoreWhitespace` that is not a JSON bool loads as not saved;
    /// the other keys still load, and a save of another key keeps the bad
    /// value as is (the `commitMessageLines` rule).
    #[test]
    fn bad_ignore_whitespace_is_unset_and_the_rest_still_loads() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in ["\"true\"", "1", "0", "null", "[true]", "{}", "\"ignore\""] {
            let body = format!(
                "{{\"version\":1,\"theme\":\"nord\",\"activitySparkline\":true,\"commitMessageLines\":4,\"ignoreWhitespace\":{bad}}}\n"
            );
            fs::write(&path, &body).unwrap();
            assert_eq!(
                load_ui_state(&path),
                UiState {
                    theme: Some(ThemeId::Nord),
                    activity_sparkline: true,
                    commit_msg_lines: Some(4),
                    ignore_whitespace: None,
                },
                "{bad}"
            );
            assert_eq!(check_ui_state_bytes(body.as_bytes()), Ok(()), "{bad}");
            save_activity_sparkline(&path, false).unwrap();
            let kept = fs::read_to_string(&path).unwrap();
            if bad == "null" {
                assert!(!kept.contains("ignoreWhitespace"), "{kept}");
            } else {
                let compact: String = kept.chars().filter(|c| !c.is_whitespace()).collect();
                assert!(
                    compact.contains(&format!("\"ignoreWhitespace\":{bad}")),
                    "{bad}: kept as is: {kept}"
                );
            }
            save_ignore_whitespace(&path, true).unwrap();
            assert_eq!(load_ui_state(&path).ignore_whitespace, Some(true), "{bad}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    /// The focus of each workspace root is its own entry: two roots share
    /// one file, a clear of one keeps the other, the last clear drops the
    /// `treeFocus` key, and the theme and other keys survive each save.
    #[test]
    fn tree_focus_is_saved_per_workspace_root_and_keeps_the_other_keys() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "{\"version\":1,\"theme\":\"solarized\",\"activitySparkline\":true,\"commitMessageLines\":7}\n",
        )
        .unwrap();
        assert_eq!(load_tree_focus(&path, "ws-a"), None, "absent key");

        save_tree_focus(&path, "ws-a", Some("ABC-123")).unwrap();
        save_tree_focus(&path, "ws-b", Some("app, lib")).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"solarized\",\n  \"activitySparkline\": true,\n  \"commitMessageLines\": 7,\n  \"treeFocus\": {\n    \"ws-a\": \"ABC-123\",\n    \"ws-b\": \"app, lib\"\n  }\n}\n",
            "unknown slug kept as is; raw query kept"
        );
        assert_eq!(load_tree_focus(&path, "ws-a").as_deref(), Some("ABC-123"));
        assert_eq!(load_tree_focus(&path, "ws-b").as_deref(), Some("app, lib"));
        assert_eq!(load_tree_focus(&path, "ws-c"), None);

        save_theme(&path, ThemeId::Nord).unwrap();
        save_ignore_whitespace(&path, true).unwrap();
        assert_eq!(
            load_tree_focus(&path, "ws-a").as_deref(),
            Some("ABC-123"),
            "other saves keep the focus"
        );
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: Some(ThemeId::Nord),
                activity_sparkline: true,
                commit_msg_lines: Some(7),
                ignore_whitespace: Some(true),
            },
            "a focus key does not change the view state"
        );

        save_tree_focus(&path, "ws-a", Some("billing")).unwrap();
        assert_eq!(load_tree_focus(&path, "ws-a").as_deref(), Some("billing"));

        save_tree_focus(&path, "ws-a", None).unwrap();
        assert_eq!(load_tree_focus(&path, "ws-a"), None, "cleared");
        assert_eq!(
            load_tree_focus(&path, "ws-b").as_deref(),
            Some("app, lib"),
            "the other root keeps its focus"
        );

        save_tree_focus(&path, "ws-b", Some(" , ")).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"nord\",\n  \"activitySparkline\": true,\n  \"commitMessageLines\": 7,\n  \"ignoreWhitespace\": true\n}\n",
            "a query with no terms clears; the last clear drops the key"
        );
        save_tree_focus(&path, "ws-b", None).unwrap();
        assert_eq!(load_tree_focus(&path, "ws-b"), None, "clear of no entry");

        let (fresh_dir, fresh) = temp_store();
        save_tree_focus(&fresh, "ws-a", Some("ABC-123")).unwrap();
        assert_eq!(
            fs::read_to_string(&fresh).unwrap(),
            "{\n  \"version\": 1,\n  \"activitySparkline\": false,\n  \"treeFocus\": {\n    \"ws-a\": \"ABC-123\"\n  }\n}\n",
            "a missing file (and its parent dirs) gets only the focus"
        );
        let _ = fs::remove_dir_all(fresh_dir);
        let _ = fs::remove_dir_all(dir);
    }

    /// A `treeFocus` that is not an object, or an entry that is not a
    /// string, loads as no focus; the other keys still load, a save of
    /// another key keeps the bad value as is, a focus save replaces it, and
    /// a clear leaves it.
    #[test]
    fn bad_tree_focus_is_no_focus_and_the_rest_still_loads() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in [
            "\"ABC-123\"",
            "1",
            "true",
            "null",
            "[\"ws-a\"]",
            "{\"ws-a\":1}",
            "{\"ws-a\":null}",
            "{\"ws-a\":[\"ABC-123\"]}",
            "{\"ws-a\":\" , \"}",
        ] {
            let body = format!(
                "{{\"version\":1,\"theme\":\"nord\",\"activitySparkline\":true,\"treeFocus\":{bad}}}\n"
            );
            fs::write(&path, &body).unwrap();
            assert_eq!(load_tree_focus(&path, "ws-a"), None, "{bad}");
            assert_eq!(
                load_ui_state(&path),
                UiState {
                    theme: Some(ThemeId::Nord),
                    activity_sparkline: true,
                    commit_msg_lines: None,
                    ignore_whitespace: None,
                },
                "{bad}"
            );
            assert_eq!(check_ui_state_bytes(body.as_bytes()), Ok(()), "{bad}");

            save_activity_sparkline(&path, false).unwrap();
            save_tree_focus(&path, "ws-a", None).unwrap();
            let kept = fs::read_to_string(&path).unwrap();
            let compact: String = kept.chars().filter(|c| !c.is_whitespace()).collect();
            if bad == "null" {
                assert!(!kept.contains("treeFocus"), "{kept}");
            } else if bad.starts_with('{') {
                assert!(
                    !kept.contains("treeFocus"),
                    "{bad}: the clear drops it: {kept}"
                );
            } else {
                let bad_compact: String = bad.chars().filter(|c| !c.is_whitespace()).collect();
                assert!(
                    compact.contains(&format!("\"treeFocus\":{bad_compact}")),
                    "{bad}: kept as is: {kept}"
                );
            }

            save_tree_focus(&path, "ws-a", Some("ABC-123")).unwrap();
            assert_eq!(
                load_tree_focus(&path, "ws-a").as_deref(),
                Some("ABC-123"),
                "{bad}"
            );
        }

        fs::write(
            &path,
            "{\"version\":1,\"treeFocus\":{\"ws-a\":7,\"ws-b\":\"lib\"}}\n",
        )
        .unwrap();
        assert_eq!(load_tree_focus(&path, "ws-a"), None);
        assert_eq!(
            load_tree_focus(&path, "ws-b").as_deref(),
            Some("lib"),
            "a bad entry is only that workspace unset"
        );
        save_tree_focus(&path, "ws-b", None).unwrap();
        let compact: String = fs::read_to_string(&path)
            .unwrap()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(compact.contains("\"treeFocus\":{\"ws-a\":7}"), "{compact}");

        for body in [
            "{\"version\":2,\"treeFocus\":{\"ws-a\":\"ABC-123\"}}\n",
            "{\"version\":1,\"treeFocus\":{\"ws-a\":\"ABC-123\"},\"ignoredRepos\":[]}\n",
            "{not json",
        ] {
            fs::write(&path, body).unwrap();
            assert_eq!(load_tree_focus(&path, "ws-a"), None, "{body:?}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    /// A focus save never writes the user config file: a config path that
    /// is not a store is left byte-identical.
    #[test]
    fn tree_focus_save_leaves_a_config_file_untouched() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let config = "{\"theme\":\"tokyo-night\",\"hiddenPaths\":[\"vendor\"]}\n";
        fs::write(&path, config).unwrap();
        for query in [Some("ABC-123"), None] {
            let err = save_tree_focus(&path, "ws-a", query).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{query:?}");
            assert_eq!(fs::read_to_string(&path).unwrap(), config, "{query:?}");
        }
        assert_eq!(load_tree_focus(&path, "ws-a"), None);
        let _ = fs::remove_dir_all(dir);
    }

    /// The show-hidden toggle of each workspace root is its own entry: two
    /// roots share one file, off removes only that root's entry, the last
    /// off drops the `showHidden` key, and the other keys survive each
    /// save (and a save of another key keeps the toggle).
    #[test]
    fn show_hidden_is_saved_per_workspace_root_and_keeps_the_other_keys() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "{\"version\":1,\"theme\":\"solarized\",\"activitySparkline\":true,\"commitMessageLines\":7,\"ignoreWhitespace\":true,\"treeFocus\":{\"ws-a\":\"ABC-123\"}}\n",
        )
        .unwrap();
        assert_eq!(load_show_hidden(&path, "ws-a"), None, "absent key");

        save_show_hidden(&path, "ws-a", true).unwrap();
        assert_eq!(load_show_hidden(&path, "ws-a"), Some(true));
        assert_eq!(load_show_hidden(&path, "ws-b"), None, "another root");
        save_show_hidden(&path, "ws-b", true).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"solarized\",\n  \"activitySparkline\": true,\n  \"commitMessageLines\": 7,\n  \"ignoreWhitespace\": true,\n  \"treeFocus\": {\n    \"ws-a\": \"ABC-123\"\n  },\n  \"showHidden\": {\n    \"ws-a\": true,\n    \"ws-b\": true\n  }\n}\n",
            "unknown slug and the other keys kept as is"
        );

        save_theme(&path, ThemeId::Nord).unwrap();
        save_ignore_whitespace(&path, false).unwrap();
        save_tree_focus(&path, "ws-a", Some("billing")).unwrap();
        assert_eq!(
            load_show_hidden(&path, "ws-a"),
            Some(true),
            "other saves keep the toggle"
        );
        assert_eq!(load_tree_focus(&path, "ws-a").as_deref(), Some("billing"));
        assert_eq!(
            load_ui_state(&path),
            UiState {
                theme: Some(ThemeId::Nord),
                activity_sparkline: true,
                commit_msg_lines: Some(7),
                ignore_whitespace: Some(false),
            },
            "a showHidden key does not change the view state"
        );

        save_show_hidden(&path, "ws-a", false).unwrap();
        assert_eq!(load_show_hidden(&path, "ws-a"), None, "off removes it");
        assert_eq!(
            load_show_hidden(&path, "ws-b"),
            Some(true),
            "the other root keeps its toggle"
        );
        save_show_hidden(&path, "ws-b", false).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"nord\",\n  \"activitySparkline\": true,\n  \"commitMessageLines\": 7,\n  \"ignoreWhitespace\": false,\n  \"treeFocus\": {\n    \"ws-a\": \"billing\"\n  }\n}\n",
            "the last off drops the key"
        );
        save_show_hidden(&path, "ws-b", false).unwrap();
        assert_eq!(load_show_hidden(&path, "ws-b"), None, "off of no entry");

        let (fresh_dir, fresh) = temp_store();
        save_show_hidden(&fresh, "ws-a", true).unwrap();
        assert_eq!(
            fs::read_to_string(&fresh).unwrap(),
            "{\n  \"version\": 1,\n  \"activitySparkline\": false,\n  \"showHidden\": {\n    \"ws-a\": true\n  }\n}\n",
            "a missing file (and its parent dirs) gets only the toggle"
        );
        let _ = fs::remove_dir_all(fresh_dir);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn tree_share_is_saved_per_workspace_root_and_keeps_the_other_keys() {
        let (dir, path) = temp_store();
        assert_eq!(load_tree_share(&path, "ws-a"), None, "no file");
        save_theme(&path, ThemeId::Nord).unwrap();
        save_tree_focus(&path, "ws-a", Some("lib")).unwrap();
        save_show_hidden(&path, "ws-a", true).unwrap();

        save_tree_share(&path, "ws-a", 0.35).unwrap();
        save_tree_share(&path, "ws-b", 0.5).unwrap();
        save_tree_share(&path, "ws-a", 0.4125).unwrap();

        assert_eq!(load_tree_share(&path, "ws-a"), Some(0.4125));
        assert_eq!(load_tree_share(&path, "ws-b"), Some(0.5));
        assert_eq!(load_tree_share(&path, "ws-c"), None);
        assert_eq!(load_ui_state(&path).theme, Some(ThemeId::Nord));
        assert_eq!(load_tree_focus(&path, "ws-a").as_deref(), Some("lib"));
        assert_eq!(load_show_hidden(&path, "ws-a"), Some(true));
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn bad_tree_share_is_unset_and_the_rest_still_loads() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in [
            "0.4",
            "null",
            "[0.4]",
            "{\"ws-a\":0}",
            "{\"ws-a\":1}",
            "{\"ws-a\":-0.4}",
            "{\"ws-a\":40}",
            "{\"ws-a\":\"0.4\"}",
            "{\"ws-a\":null}",
        ] {
            let body = format!(
                "{{\"version\":1,\"theme\":\"nord\",\"showHidden\":{{\"ws-a\":true}},\"treeShare\":{bad}}}\n"
            );
            fs::write(&path, &body).unwrap();
            assert_eq!(load_tree_share(&path, "ws-a"), None, "{bad}");
            assert_eq!(check_ui_state_bytes(body.as_bytes()), Ok(()), "{bad}");
            assert_eq!(load_ui_state(&path).theme, Some(ThemeId::Nord), "{bad}");
            assert_eq!(load_show_hidden(&path, "ws-a"), Some(true), "{bad}");

            save_tree_share(&path, "ws-a", 0.3).unwrap();
            assert_eq!(load_tree_share(&path, "ws-a"), Some(0.3), "{bad}");
        }
        fs::remove_dir_all(dir).ok();
    }

    /// A `showHidden` that is not an object, or an entry that is not a
    /// bool, loads as not saved; the other keys still load, the file is
    /// not foreign, a save of another key keeps the bad value as is, a save
    /// of `true` replaces it, and an off leaves a non-object as is.
    #[test]
    fn bad_show_hidden_is_unset_and_the_rest_still_loads() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in [
            "true",
            "\"ws-a\"",
            "1",
            "null",
            "[\"ws-a\"]",
            "{\"ws-a\":1}",
            "{\"ws-a\":\"true\"}",
            "{\"ws-a\":null}",
            "{\"ws-a\":[true]}",
        ] {
            let body = format!(
                "{{\"version\":1,\"theme\":\"nord\",\"activitySparkline\":true,\"treeFocus\":{{\"ws-a\":\"lib\"}},\"showHidden\":{bad}}}\n"
            );
            fs::write(&path, &body).unwrap();
            assert_eq!(load_show_hidden(&path, "ws-a"), None, "{bad}");
            assert_eq!(check_ui_state_bytes(body.as_bytes()), Ok(()), "{bad}");
            assert_eq!(
                load_ui_state(&path),
                UiState {
                    theme: Some(ThemeId::Nord),
                    activity_sparkline: true,
                    commit_msg_lines: None,
                    ignore_whitespace: None,
                },
                "{bad}"
            );
            assert_eq!(
                load_tree_focus(&path, "ws-a").as_deref(),
                Some("lib"),
                "{bad}"
            );

            save_activity_sparkline(&path, false).unwrap();
            let kept = fs::read_to_string(&path).unwrap();
            if bad == "null" {
                assert!(!kept.contains("showHidden"), "{kept}");
            } else {
                let compact: String = kept.chars().filter(|c| !c.is_whitespace()).collect();
                assert!(
                    compact.contains(&format!("\"showHidden\":{bad}")),
                    "{bad}: kept as is: {kept}"
                );
            }

            save_show_hidden(&path, "ws-a", true).unwrap();
            assert_eq!(load_show_hidden(&path, "ws-a"), Some(true), "{bad}");
        }

        fs::write(&path, "{\"version\":1,\"showHidden\":[\"ws-a\"]}\n").unwrap();
        save_show_hidden(&path, "ws-a", false).unwrap();
        let compact: String = fs::read_to_string(&path)
            .unwrap()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(
            compact.contains("\"showHidden\":[\"ws-a\"]"),
            "an off leaves a non-object as is: {compact}"
        );

        fs::write(
            &path,
            "{\"version\":1,\"showHidden\":{\"ws-a\":7,\"ws-b\":true}}\n",
        )
        .unwrap();
        assert_eq!(load_show_hidden(&path, "ws-a"), None);
        assert_eq!(
            load_show_hidden(&path, "ws-b"),
            Some(true),
            "a bad entry is only that workspace unset"
        );

        for body in [
            "{\"version\":2,\"showHidden\":{\"ws-a\":true}}\n",
            "{\"version\":1,\"showHidden\":{\"ws-a\":true},\"ignoredRepos\":[]}\n",
            "{not json",
        ] {
            fs::write(&path, body).unwrap();
            assert_eq!(load_show_hidden(&path, "ws-a"), None, "{body:?}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn pr_account_cache_round_trips_and_keeps_the_other_keys() {
        let (dir, path) = temp_store();
        assert!(load_pr_account_cache(&path).is_empty(), "missing file");
        save_theme(&path, ThemeId::Nord).unwrap();
        let cache = BTreeMap::from([
            ("github.com/acme-corp".to_string(), "octo-work".to_string()),
            (
                "github.example.com/infra".to_string(),
                "octo-admin".to_string(),
            ),
        ]);
        save_pr_account_cache(&path, &cache).unwrap();
        assert_eq!(load_pr_account_cache(&path), cache);
        assert_eq!(load_ui_state(&path).theme, Some(ThemeId::Nord));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"nord\",\n  \"activitySparkline\": false,\n  \
             \"prAccountCache\": {\n    \"github.com/acme-corp\": \"octo-work\",\n    \
             \"github.example.com/infra\": \"octo-admin\"\n  }\n}\n"
        );
        save_pr_account_cache(&path, &BTreeMap::new()).unwrap();
        assert!(load_pr_account_cache(&path).is_empty());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"theme\": \"nord\",\n  \"activitySparkline\": false\n}\n",
            "an empty cache drops the key"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn pr_account_cache_drops_bad_entries_and_bad_files() {
        let (dir, path) = temp_store();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "{\"version\":1,\"prAccountCache\":{\"GitHub.com/Acme-Corp\":\"octo-work\",\
             \"github.com\":\"octo-a\",\"github.com/acme-corp/repo\":\"octo-b\",\
             \"github.com/empty\":\"\",\"github.com/number\":7}}\n",
        )
        .unwrap();
        assert_eq!(
            load_pr_account_cache(&path),
            BTreeMap::from([("github.com/acme-corp".to_string(), "octo-work".to_string())])
        );
        for body in [
            "{\"version\":1,\"prAccountCache\":[\"octo-work\"]}\n",
            "{\"version\":2,\"prAccountCache\":{\"github.com/acme-corp\":\"octo-work\"}}\n",
            "{\"version\":1,\"prAccountCache\":{\"github.com/acme-corp\":\"octo-work\"},\"x\":1}\n",
        ] {
            fs::write(&path, body).unwrap();
            assert!(load_pr_account_cache(&path).is_empty(), "{body:?}");
        }
        let _ = fs::remove_dir_all(dir);
    }
}
