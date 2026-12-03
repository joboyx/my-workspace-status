use std::fs;

use workspace_status::tui::workspace_store_id;

use crate::harness::PtySession;
use crate::seed::daily_workspace;
use crate::support::{
    after_ack, documented_launch_first_paint, tree_has, tree_line_containing, WAIT,
};

/// The tree has loaded and shows the hidden `notes` repo.
fn notes_shown(screen: &str) -> bool {
    tree_has(screen, "README.md")
        && tree_has(screen, "merger")
        && tree_line_containing(screen, "notes").is_some()
}

/// The tree has loaded and has no `notes` row.
fn notes_hidden(screen: &str) -> bool {
    tree_has(screen, "README.md") && tree_has(screen, "merger") && !tree_has(screen, "notes")
}

/// The `.` toggle is saved per workspace root and restored at the next
/// launch.
///
/// One UI-state store and one workspace for every launch. The first launch
/// hides the hidden `notes` repo; `.` shows it and saves
/// `"showHidden": {"<workspace id>": true}` at once; quit. A relaunch with
/// no key pressed shows `notes` and says `showing hidden repos`. `.` hides
/// it and drops the `showHidden` key; quit. The next relaunch hides
/// `notes` again.
#[test]
fn pty_dot_hidden_survives_restart() {
    let (_root, workspace) = daily_workspace();
    let ui_store = workspace.join(".e2e-state").join("ui-state-hidden.json");
    let env = [("WS_STATUS_UI_STORE", ui_store.to_str().unwrap())];
    let saved_on = format!("\"{}\": true", workspace_store_id(&workspace));

    let mut tui = PtySession::open_with_env(&workspace, &env);
    tui.wait_pred(
        documented_launch_first_paint,
        "launch on an empty store hides notes",
        WAIT,
    );
    tui.key('.');
    tui.wait_pred(
        after_ack("showing hidden repos", notes_shown),
        "`.` shows the hidden notes repo",
        WAIT,
    );
    tui.key('q');
    tui.wait_exit(WAIT);
    let stored = fs::read_to_string(&ui_store).expect("`.` saves the UI-state store");
    assert!(
        stored.contains("\"showHidden\"") && stored.contains(&saved_on),
        "the store keeps this workspace's toggle:\n{stored}"
    );

    let mut tui = PtySession::open_with_env(&workspace, &env);
    tui.wait_pred(
        after_ack("showing hidden repos", notes_shown),
        "relaunch on the same store shows notes with no key pressed",
        WAIT,
    );
    tui.key('.');
    tui.wait_pred(
        after_ack("hiding hidden repos", notes_hidden),
        "`.` hides notes again",
        WAIT,
    );
    tui.key('q');
    tui.wait_exit(WAIT);
    let stored = fs::read_to_string(&ui_store).unwrap();
    assert!(
        !stored.contains("showHidden"),
        "off drops the key:\n{stored}"
    );

    let tui = PtySession::open_with_env(&workspace, &env);
    tui.wait_pred(
        documented_launch_first_paint,
        "the next relaunch hides notes again",
        WAIT,
    );
}
