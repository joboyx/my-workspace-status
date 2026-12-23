use std::path::{Path, PathBuf};

use super::super::super::action::Action;
use super::super::super::command_palette::PALETTE_COMMANDS;
use super::super::super::diff::DiffContent;
use super::super::super::search::SearchPane;
use super::super::super::status::StatusKind;
use super::super::super::tabs::SWITCH_TO_WORKSPACE_TAB;
use super::*;
use crate::snapshot::{build_workspace_snapshot, WorkspaceSnapshot};
use crate::testutil::{app_state_of, launch_settings, repo, unique_dir};

fn snapshot() -> WorkspaceSnapshot {
    build_workspace_snapshot(&[repo("app", true), repo("lib", false)], &[], false, &[])
}

/// Test state 180 columns wide with the UI-state store in a fresh temp dir.
fn state() -> (AppState, PathBuf) {
    let dir = unique_dir("ws-pane-split");
    let mut app = app_state_of(snapshot());
    app.ui_store_path = dir.join("state").join("ui-state.json");
    app.layout.term_cols = 180;
    app.layout.outer_tree_width = 72;
    (app, dir)
}

fn saved(app: &AppState) -> Option<f64> {
    load_tree_share(&app.ui_store_path, &workspace_store_id(&app.cwd))
}

fn width(app: &AppState, cols: u16) -> u16 {
    pane_widths(cols, app.tree_width_cols(cols)).tree_width
}

/// A real launch at cwd `/tmp` with every store in `dir`.
fn launch(dir: &Path) -> AppState {
    AppState::launch(PathBuf::from("/tmp"), snapshot(), &launch_settings(dir))
}

#[test]
fn a_step_saves_the_share_and_the_next_launch_starts_with_it() {
    let dir = unique_dir("ws-pane-split-launch");
    let mut app = launch(&dir);
    assert_eq!(width(&app, 180), 72, "the default share");
    app.dispatch(Action::Resize {
        cols: 180,
        rows: 40,
    });
    app.dispatch(Action::ResizeTree(-1));
    assert_eq!(width(&app, 180), 63);
    app.flush_store_saves();

    let next = launch(&dir);
    assert_eq!(width(&next, 180), 63);
    assert_eq!(width(&next, 91), 32, "35% at every width");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_drag_saves_once_on_release() {
    let (mut app, dir) = state();
    app.dispatch(Action::Click { col: 71, row: 5 });
    app.dispatch(Action::Drag { col: 80, row: 5 });
    app.dispatch(Action::Drag { col: 89, row: 5 });
    assert!(!app.store_saves_pending(), "no save while dragging");
    app.dispatch(Action::Release);
    app.flush_store_saves();
    assert_eq!(saved(&app), Some(0.5));
    assert_eq!(
        load_tree_share(&app.ui_store_path, "another-root"),
        None,
        "only this root is saved"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_resize_a_refused_step_and_full_width_write_nothing() {
    let (mut app, dir) = state();
    for cols in [91, 300, 180] {
        app.dispatch(Action::Resize { cols, rows: 40 });
    }
    app.dispatch(Action::ToggleFullWidthPane);
    app.dispatch(Action::ToggleFullWidthPane);
    // 40% of 46 columns paints at the minimum, so `<` is refused.
    app.dispatch(Action::Resize { cols: 46, rows: 40 });
    app.dispatch(Action::ResizeTree(-1));
    assert_eq!(app.status, "tree pane is at its narrowest");
    assert!(!app.store_saves_pending());
    assert!(!app.ui_store_path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_save_keeps_the_split_and_the_next_step_tries_again() {
    let (mut app, dir) = state();
    std::fs::create_dir_all(&dir).unwrap();
    let store = std::mem::replace(&mut app.ui_store_path, dir.clone());
    // A directory where the store file should be: the save fails.
    app.dispatch(Action::ResizeTree(1));
    app.flush_store_saves();
    assert_eq!(width(&app, 180), 81);
    assert_eq!(app.status.kind(), StatusKind::Error);
    assert!(
        app.status.starts_with("tree width save failed: "),
        "{}",
        &*app.status
    );
    app.ui_store_path = store;
    app.dispatch(Action::ResizeTree(1));
    app.flush_store_saves();
    assert_eq!(saved(&app), Some(0.5));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_full_width_pane_is_the_focused_one() {
    let (mut app, dir) = state();
    assert_eq!(app.full_width_pane(), None);
    app.dispatch(Action::ToggleFullWidthPane);
    assert_eq!(app.full_width_pane(), Some(FocusPane::Left));
    app.dispatch(Action::NavEnter);
    assert_eq!(app.full_width_pane(), Some(FocusPane::Right), "Enter");
    app.dispatch(Action::NavEsc);
    assert_eq!(app.full_width_pane(), Some(FocusPane::Left), "Esc");
    app.dispatch(Action::FocusRight);
    assert_eq!(app.full_width_pane(), Some(FocusPane::Right), "Tab");
    app.dispatch(Action::ToggleFullWidthPane);
    assert_eq!(app.full_width_pane(), None);
    assert_eq!(app.focus, FocusPane::Right, "the focus stays");
    assert_eq!(width(&app, 180), 72, "the split comes back at its share");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_step_ends_full_width_and_moves_the_split() {
    for (steps, want) in [(-1, 63), (1, 81)] {
        let (mut app, dir) = state();
        app.dispatch(Action::ToggleFullWidthPane);
        app.dispatch(Action::ResizeTree(steps));
        assert_eq!(app.full_width_pane(), None, "{steps}");
        assert_eq!(width(&app, 180), want, "{steps}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The PRs tab lays out its own panes (one in a narrow frame): the key
/// refuses with the reason its palette row shows.
#[test]
fn the_prs_tab_refuses_full_width_with_the_palette_reason() {
    let (mut app, dir) = state();
    let command = PALETTE_COMMANDS
        .iter()
        .find(|command| command.title == "Full width pane")
        .expect("a palette row");
    assert_eq!(app.palette_disabled_reason(command), None);
    app.open_prs_tab();
    for cols in [80, 180] {
        app.layout.term_cols = cols;
        assert_eq!(
            app.palette_disabled_reason(command).as_deref(),
            Some(SWITCH_TO_WORKSPACE_TAB),
            "{cols}"
        );
        app.status.clear();
        app.dispatch(Action::ToggleFullWidthPane);
        assert_eq!(&*app.status, SWITCH_TO_WORKSPACE_TAB, "{cols}");
    }
    app.dispatch(Action::JumpToTab(1));
    assert_eq!(app.full_width_pane(), None, "nothing toggled");
    let _ = std::fs::remove_dir_all(&dir);
}

/// [`state`] with the tree cursor on `app`'s dirty README and its diff (two
/// lines with `needle`) in the right pane.
fn readme_diff_state() -> (AppState, PathBuf) {
    let (mut app, dir) = state();
    app.cursor = app
        .rows
        .iter()
        .position(|row| row.id == "file:app:README.md")
        .expect("README row");
    app.set_diff(
        "app".into(),
        "README.md".into(),
        DiffContent::from_lines(vec![
            "@@ -1,2 +1,2 @@".into(),
            "-old needle".into(),
            "+new needle".into(),
        ]),
    );
    (app, dir)
}

fn arm_search(app: &mut AppState, query: &str) {
    app.dispatch(Action::SearchStart);
    for c in query.chars() {
        app.dispatch(Action::SearchChar(c));
    }
    app.dispatch(Action::SearchSubmit);
}

#[test]
fn a_tree_search_step_from_a_full_width_diff_shows_the_tree() {
    for full_width in [true, false] {
        let (mut app, dir) = readme_diff_state();
        arm_search(&mut app, "lib");
        assert_eq!(app.search_target, SearchPane::Tree);
        app.dispatch(Action::FocusRight);
        if full_width {
            app.dispatch(Action::ToggleFullWidthPane);
        }
        let focus = app.focus;
        app.dispatch(Action::SearchNext);
        let want = if full_width { FocusPane::Left } else { focus };
        assert_eq!(app.focus, want, "full width {full_width}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_diff_search_step_from_a_full_width_tree_shows_the_diff() {
    for full_width in [true, false] {
        let (mut app, dir) = readme_diff_state();
        app.dispatch(Action::FocusRight);
        arm_search(&mut app, "needle");
        assert_eq!(app.search_target, SearchPane::Diff);
        app.dispatch(Action::FocusLeft);
        if full_width {
            app.dispatch(Action::ToggleFullWidthPane);
        }
        let before = app.diff_cursor;
        app.dispatch(Action::SearchPrev);
        assert_ne!(app.diff_cursor, before, "the diff cursor moved");
        let want = if full_width {
            FocusPane::Right
        } else {
            FocusPane::Left
        };
        assert_eq!(app.focus, want, "full width {full_width}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A step with nothing to step to keeps the pane on screen.
#[test]
fn a_search_step_without_a_match_keeps_the_full_width_pane() {
    let (mut app, dir) = readme_diff_state();
    arm_search(&mut app, "no such row");
    app.dispatch(Action::FocusRight);
    app.dispatch(Action::ToggleFullWidthPane);
    for step in [Action::SearchNext, Action::SearchPrev] {
        app.status.clear();
        app.dispatch(step.clone());
        assert_eq!(app.status, "no match", "{step:?}");
        assert_eq!(app.full_width_pane(), Some(FocusPane::Right), "{step:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Keys that rebuild the hidden tree show it, and a refused one stays.
#[test]
fn tree_view_keys_from_a_full_width_diff_show_the_tree() {
    for (action, shown) in [
        (Action::ToggleTreeMode, FocusPane::Left),
        (Action::ToggleShowHidden, FocusPane::Left),
        (Action::FocusThisRepo, FocusPane::Left),
        (Action::FocusPromptOpen, FocusPane::Left),
        // No focus is set, so there is none to clear.
        (Action::FocusClear, FocusPane::Right),
    ] {
        let (mut app, dir) = readme_diff_state();
        app.dispatch(Action::FocusRight);
        app.dispatch(action.clone());
        assert_eq!(app.focus, FocusPane::Right, "{action:?} in the split");
        app.dispatch(Action::FocusPromptCancel);

        let (mut app, full_dir) = readme_diff_state();
        app.dispatch(Action::FocusRight);
        app.dispatch(Action::ToggleFullWidthPane);
        app.dispatch(action.clone());
        assert_eq!(app.full_width_pane(), Some(shown), "{action:?}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&full_dir);
    }
}

#[test]
fn full_file_context_from_a_full_width_tree_shows_the_diff() {
    let (mut app, dir) = readme_diff_state();
    app.dispatch(Action::ToggleFullContext);
    assert_eq!(app.focus, FocusPane::Left, "the split keeps the focus");
    app.dispatch(Action::ToggleFullWidthPane);
    app.dispatch(Action::ToggleFullContext);
    assert_eq!(app.full_width_pane(), Some(FocusPane::Right));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_graph_focus_change_from_a_full_width_tree_shows_the_graph() {
    let (mut app, dir) = state();
    app.cursor = app
        .rows
        .iter()
        .position(|row| row.id == "repo:app")
        .unwrap_or_else(|| panic!("app row in {:?}", app.rows));
    app.dispatch(Action::ToggleFullWidthPane);
    app.graph_branch_focus = Some(("app".into(), vec!["main".into()]));
    app.dispatch(Action::GraphFocusClear);
    assert_eq!(app.full_width_pane(), Some(FocusPane::Right));
    let _ = std::fs::remove_dir_all(&dir);
}
