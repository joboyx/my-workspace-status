use std::path::{Path, PathBuf};

use super::super::super::action::Action;
use super::super::super::status::StatusKind;
use super::*;
use crate::snapshot::{build_workspace_snapshot, WorkspaceSnapshot};
use crate::testutil::{app_state_of, launch_settings, repo, row_ids, unique_dir};

/// `app` and `notes` dirty, `lib` clean, `notes` hidden. `all` is the `-a`
/// flag: the launch snapshot already shows hidden repos.
fn snapshot(all: bool) -> WorkspaceSnapshot {
    build_workspace_snapshot(
        &[repo("app", true), repo("notes", true), repo("lib", false)],
        &["notes".into()],
        all,
        &[],
    )
}

fn shows_notes(app: &AppState) -> bool {
    app.rows.iter().any(|row| row.label.contains("notes"))
}

fn cursor_id(app: &AppState) -> &str {
    app.focused_row().map_or("", |row| row.id.as_str())
}

/// The toggle the UI-state file of `app` holds for its workspace root.
fn saved(app: &AppState) -> Option<bool> {
    load_show_hidden(&app.ui_store_path, &workspace_store_id(&app.cwd))
}

/// Test state over [`snapshot`] with hidden repos off and the UI-state
/// store in a fresh temp dir.
fn state() -> (AppState, PathBuf) {
    let dir = unique_dir("ws-show-hidden");
    let mut app = app_state_of(snapshot(false));
    app.ui_store_path = dir.join("state").join("ui-state.json");
    (app, dir)
}

/// A real launch at cwd `/tmp` with every store in `dir`.
fn launch(dir: &Path, all: bool) -> AppState {
    AppState::launch(PathBuf::from("/tmp"), snapshot(all), &launch_settings(dir))
}

fn ui_store(dir: &Path) -> PathBuf {
    dir.join("ui-state.json")
}

fn tmp_root_id() -> String {
    workspace_store_id(Path::new("/tmp"))
}

#[test]
fn dot_saves_the_toggle_for_this_workspace_root() {
    let (mut app, dir) = state();
    assert_eq!(saved(&app), None);

    assert_eq!(
        app.dispatch(Action::ToggleShowHidden),
        Effect::LoadRightPane
    );
    assert!(shows_notes(&app));
    assert_eq!(app.status, "showing hidden repos");
    assert_eq!(saved(&app), Some(true));
    assert_eq!(
        load_show_hidden(&app.ui_store_path, "another-root"),
        None,
        "only this root is saved"
    );

    app.dispatch(Action::ToggleShowHidden);
    assert!(!shows_notes(&app));
    assert_eq!(app.status, "hiding hidden repos");
    assert_eq!(saved(&app), None);
    let text = std::fs::read_to_string(&app.ui_store_path).unwrap();
    assert!(!text.contains("showHidden"), "off drops the key: {text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_save_keeps_the_toggle_and_says_so() {
    let (mut app, dir) = state();
    std::fs::create_dir_all(&dir).unwrap();
    // A directory where the store file should be: the save fails.
    app.ui_store_path = dir.clone();
    app.dispatch(Action::ToggleShowHidden);
    assert!(app.show_hidden);
    assert!(shows_notes(&app));
    assert_eq!(app.status.kind(), StatusKind::Error);
    assert!(
        app.status.starts_with("hidden repos save failed: "),
        "{}",
        &*app.status
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn launch_restores_saved_hidden_repos_like_an_all_launch() {
    let dir = unique_dir("ws-show-hidden-launch");
    save_show_hidden(&ui_store(&dir), &tmp_root_id(), true).unwrap();
    let saved_bytes = std::fs::read(ui_store(&dir)).unwrap();

    let app = launch(&dir, false);
    assert!(app.show_hidden);
    assert!(app.snapshot.show_hidden);
    assert!(shows_notes(&app));
    assert_eq!(cursor_id(&app), "file:app:README.md", "the launch row");
    assert_eq!(app.status, "showing hidden repos");
    assert_eq!(app.status.kind(), StatusKind::Info);
    assert_eq!(
        std::fs::read(ui_store(&dir)).unwrap(),
        saved_bytes,
        "a restore writes nothing"
    );

    let all_dir = unique_dir("ws-show-hidden-launch-all");
    let all = launch(&all_dir, true);
    assert_eq!(row_ids(&app), row_ids(&all), "the same tree as -a");
    assert_eq!(app.folds, all.folds, "the same folds as -a");
    assert_eq!(app.cursor, all.cursor);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&all_dir);
}

#[test]
fn a_value_saved_for_another_root_leaves_this_launch_hidden() {
    let dir = unique_dir("ws-show-hidden-other");
    save_show_hidden(&ui_store(&dir), "another-root", true).unwrap();
    let app = launch(&dir, false);
    assert!(!app.show_hidden);
    assert!(!shows_notes(&app));
    assert_ne!(app.status, "showing hidden repos");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_all_launch_shows_hidden_repos_and_leaves_the_store_alone() {
    let dir = unique_dir("ws-show-hidden-all");
    let app = launch(&dir, true);
    assert!(app.show_hidden);
    assert!(shows_notes(&app));
    assert!(!ui_store(&dir).exists(), "nothing saved: not created");
    std::fs::create_dir_all(&dir).unwrap();

    for body in [
        "{\"version\":1,\"theme\":\"nord\"}\n".to_string(),
        format!(
            "{{\"version\":1,\"showHidden\":{{\"{}\":true}}}}\n",
            tmp_root_id()
        ),
    ] {
        std::fs::write(ui_store(&dir), &body).unwrap();
        let app = launch(&dir, true);
        assert!(shows_notes(&app), "{body}");
        assert_ne!(app.status, "showing hidden repos", "{body}: no notice");
        assert_eq!(
            std::fs::read_to_string(ui_store(&dir)).unwrap(),
            body,
            "byte-identical"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
