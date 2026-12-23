use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, ModifierKeyCode, MouseButton, MouseEvent,
    MouseEventKind,
};

use super::super::super::action::{Action, Effect};
use super::super::super::diff::DiffContent;
use super::super::super::drill::{CommitFile, CommitFileSource, DrillView};
use super::super::super::event_loop::decode_input;
use super::super::super::keys::KeyStrokeOrigin;
use super::super::prs_tab::PRS_DETAIL_MIN_TERM_COLS;
use super::super::{AppState, FocusPane};
use crate::testutil::{app_state, ctrl, instant_ago, key, put_cursor, repo};

const PROMPT: &str = "press q again to quit";

fn state() -> AppState {
    app_state(&[repo("app", true), repo("lib", false)])
}

/// One event through the live loop's decode and dispatch, arriving at `at`.
fn send_at(app: &mut AppState, event: &Event, at: Instant) -> Effect {
    send_from(app, event, KeyStrokeOrigin::LegacyByte, at)
}

/// [`send_at`] for bytes that came from `origin`.
fn send_from(app: &mut AppState, event: &Event, origin: KeyStrokeOrigin, at: Instant) -> Effect {
    app.begin_input(at);
    let effect =
        decode_input(app, event, origin, at).map_or(Effect::None, |action| app.dispatch(action));
    app.end_input();
    effect
}

fn send(app: &mut AppState, event: &Event) -> Effect {
    send_at(app, event, Instant::now())
}

fn q(app: &mut AppState) -> Effect {
    send(app, &key(KeyCode::Char('q')))
}

/// The app README diff in the focused right pane.
fn readme_diff(app: &mut AppState) {
    put_cursor(app, "file:app:README.md");
    app.set_diff(
        "app".into(),
        "README.md".into(),
        DiffContent::from_lines(vec![
            "@@ -1,2 +1,2 @@".into(),
            "-old needle".into(),
            "+new needle".into(),
        ]),
    );
    app.dispatch(Action::FocusRight);
}

/// A commit diff (depth 2) with the right pane focused.
fn commit_diff(app: &mut AppState) {
    let source = CommitFileSource::Commit {
        commit_id: "aaa1111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
    };
    let files = vec![CommitFile {
        status: "A".into(),
        path: "src/lib.rs".into(),
        old_path: None,
        stat: None,
    }];
    put_cursor(app, "repo:app");
    app.open_commit_files("app".into(), source.clone(), files.clone());
    app.open_commit_diff(
        "app".into(),
        source,
        files,
        0,
        "src/lib.rs".into(),
        DiffContent::from_lines(vec!["+fn x() {}".into()]),
    );
}

#[test]
fn q_takes_each_step_back_that_esc_takes_and_then_asks_to_quit() {
    let steps = |back: KeyCode| {
        let mut app = state();
        commit_diff(&mut app);
        let mut seen = Vec::new();
        for _ in 0..3 {
            let effect = send(&mut app, &key(back));
            seen.push((effect, app.nav_depth(), app.focus));
        }
        (app, seen)
    };
    let (mut app, with_q) = steps(KeyCode::Char('q'));
    let (_, with_esc) = steps(KeyCode::Esc);
    assert_eq!(with_q, with_esc);
    assert_eq!(
        with_q,
        [
            (Effect::None, 2, FocusPane::Left),
            (Effect::DropCommitDiff, 1, FocusPane::Left),
            (Effect::LoadRightPane, 0, FocusPane::Left),
        ]
    );
    assert_ne!(app.status, PROMPT, "a step back does not ask to quit");

    assert_eq!(q(&mut app), Effect::None);
    assert_eq!(app.status, PROMPT);
    assert_eq!(q(&mut app), Effect::Quit);
}

#[test]
fn q_leaves_the_right_pane_and_keeps_full_width() {
    for full_width in [false, true] {
        let mut app = state();
        readme_diff(&mut app);
        if full_width {
            app.dispatch(Action::ToggleFullWidthPane);
        }
        assert_eq!(q(&mut app), Effect::None);
        assert_eq!(app.focus, FocusPane::Left);
        assert_eq!(
            app.full_width_pane(),
            full_width.then_some(FocusPane::Left),
            "full width {full_width}"
        );
        assert!(app.status.is_empty(), "{}", &*app.status);
    }
}

#[test]
fn q_ends_a_highlight_and_then_clears_a_search_before_it_goes_back() {
    let mut app = state();
    readme_diff(&mut app);
    app.dispatch(Action::SearchStart);
    // In the search field `q` types.
    q(&mut app);
    assert_eq!(app.search_query, "q");
    app.dispatch(Action::SearchBackspace);
    for c in "needle".chars() {
        app.dispatch(Action::SearchChar(c));
    }
    app.dispatch(Action::SearchSubmit);
    app.dispatch(Action::DiffVisualStart);
    assert!(app.diff_visual_anchor.is_some() && app.search_active);

    q(&mut app);
    assert!(app.diff_visual_anchor.is_none(), "the highlight ends");
    assert!(app.search_active);
    q(&mut app);
    assert!(!app.search_active, "the search clears");
    assert_eq!(app.focus, FocusPane::Right);
    q(&mut app);
    assert_eq!(app.focus, FocusPane::Left);
}

#[test]
fn q_drops_a_compare_picker_that_still_loads() {
    let mut app = state();
    app.compare_picker_pending = Some("app".into());
    assert_eq!(q(&mut app), Effect::None);
    assert!(app.compare_picker_pending.is_none());
    assert_ne!(app.status, PROMPT);
}

/// On each session tab `q` first goes back to its left pane and then closes
/// the whole tab. It never asks to quit there.
#[test]
fn q_closes_a_session_tab_once_nothing_is_left_to_go_back_to() {
    let compare = |app: &mut AppState| {
        app.open_compare_tab("app".into(), "main".into(), "HEAD".into());
        app.focus = FocusPane::Right;
    };
    let explorer = |app: &mut AppState| {
        app.open_loaded_inner_file("app", "one.txt", &["alpha"]);
        app.open_loaded_inner_file("app", "two.txt", &["beta"]);
    };
    type Open = fn(&mut AppState);
    for (name, open) in [("compare", compare as Open), ("explorer", explorer)] {
        let mut app = state();
        open(&mut app);
        assert_eq!(app.focus, FocusPane::Right, "{name}");
        q(&mut app);
        assert_eq!(app.focus, FocusPane::Left, "{name}: back to the left pane");
        assert_eq!(app.tabs.len(), 2, "{name}: the tab stays");
        q(&mut app);
        assert_eq!(app.tabs.len(), 1, "{name}: the tab closes");
        assert!(app.tabs.is_workspace(), "{name}");
        assert_ne!(app.status, PROMPT, "{name}");
    }
}

#[test]
fn q_closes_a_session_tab_opened_over_a_drill_without_touching_the_drill() {
    let mut app = state();
    commit_diff(&mut app);
    app.open_compare_tab("app".into(), "main".into(), "HEAD".into());
    app.focus = FocusPane::Left;
    q(&mut app);
    assert!(app.tabs.is_workspace());
    assert!(matches!(app.drill, DrillView::Diff { .. }));
}

#[test]
fn q_on_the_prs_tab_leaves_a_narrow_detail_and_then_closes_the_tab() {
    let mut app = state();
    app.open_prs_tab();
    app.layout.term_cols = PRS_DETAIL_MIN_TERM_COLS - 1;
    app.dispatch(Action::FocusRight);
    let detail = |app: &AppState| app.tabs.active_prs().map(|tab| tab.show_detail);
    assert_eq!(detail(&app), Some(true));
    q(&mut app);
    assert_eq!(detail(&app), Some(false), "back to the list");
    q(&mut app);
    assert!(app.tabs.is_workspace(), "the PRs tab closes");

    // The wide frame shows both panes, so there is no detail to leave.
    app.open_prs_tab();
    app.dispatch(Action::FocusRight);
    app.layout.term_cols = PRS_DETAIL_MIN_TERM_COLS;
    q(&mut app);
    assert!(app.tabs.is_workspace());
}

#[test]
fn esc_at_the_root_of_a_tab_still_does_nothing() {
    let mut app = state();
    assert_eq!(send(&mut app, &key(KeyCode::Esc)), Effect::None);
    assert!(app.status.is_empty());
    app.open_compare_tab("app".into(), "main".into(), "HEAD".into());
    app.focus = FocusPane::Left;
    send(&mut app, &key(KeyCode::Esc));
    assert_eq!(app.tabs.len(), 2);
}

#[test]
fn another_key_ends_the_quit_request_and_does_its_own_job() {
    let mut app = state();
    let start = app.cursor;
    q(&mut app);
    assert_eq!(app.status, PROMPT);
    send(&mut app, &key(KeyCode::Char('j')));
    assert_eq!(app.cursor, start + 1, "j moved");
    assert!(app.status.is_empty(), "{}", &*app.status);
    assert_eq!(q(&mut app), Effect::None, "a fresh request");
    assert_eq!(app.status, PROMPT);

    let mouse = |kind| {
        Event::Mouse(MouseEvent {
            kind,
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        })
    };
    let ends = [
        // An unbound key and Esc do nothing else here.
        key(KeyCode::Char('0')),
        key(KeyCode::Esc),
        mouse(MouseEventKind::Down(MouseButton::Left)),
    ];
    for event in ends {
        let mut app = state();
        q(&mut app);
        send(&mut app, &event);
        assert_ne!(app.status, PROMPT, "{event:?}");
        assert_eq!(q(&mut app), Effect::None, "{event:?}");
    }

    let release = |code| {
        Event::Key(KeyEvent::new_with_kind(
            code,
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ))
    };
    let keeps = [
        release(KeyCode::Char('q')),
        release(KeyCode::Char('j')),
        key(KeyCode::Modifier(ModifierKeyCode::LeftShift)),
        mouse(MouseEventKind::Moved),
    ];
    for event in keeps {
        let mut app = state();
        q(&mut app);
        send(&mut app, &event);
        assert_eq!(app.status, PROMPT, "{event:?}");
        assert_eq!(q(&mut app), Effect::Quit, "{event:?}");
    }
}

/// One tap of `code` on a terminal that reports the key-up as a second
/// press, 2 ms after the first. Returns what the two reports did.
fn typeless_tap(app: &mut AppState, code: KeyCode, at: Instant) -> [Effect; 2] {
    let up = at + Duration::from_millis(2);
    [at, up].map(|at| send_from(app, &key(code), KeyStrokeOrigin::Protocol, at))
}

/// One tap is one `q`, also when the terminal reports the key-up as a press.
#[test]
fn a_key_up_reported_as_a_press_is_not_a_second_q() {
    let t0 = instant_ago(Duration::from_secs(10));
    let later = t0 + Duration::from_millis(100);
    let q = KeyCode::Char('q');

    for pending in [None, Some('z'), Some('g')] {
        let mut app = state();
        if let Some(pending) = pending {
            typeless_tap(&mut app, KeyCode::Char(pending), t0);
        }
        let asked = typeless_tap(&mut app, q, later);
        assert_eq!(asked, [Effect::None, Effect::None], "{pending:?}");
        assert_eq!(app.status, PROMPT, "{pending:?}");
        let second = later + Duration::from_millis(100);
        assert_eq!(typeless_tap(&mut app, q, second)[0], Effect::Quit);
    }

    let mut app = state();
    app.open_compare_tab("app".into(), "main".into(), "HEAD".into());
    app.focus = FocusPane::Right;
    typeless_tap(&mut app, q, t0);
    assert_eq!(app.focus, FocusPane::Left);
    assert_eq!(app.tabs.len(), 2, "the compare tab stays");

    let mut app = state();
    readme_diff(&mut app);
    send(&mut app, &key(KeyCode::Char('V')));
    assert!(app.diff_visual_anchor.is_some());
    typeless_tap(&mut app, q, t0);
    assert!(app.diff_visual_anchor.is_none());
    assert_eq!(app.focus, FocusPane::Right, "only the highlight ends");

    let mut app = state();
    send(&mut app, &key(KeyCode::Char('?')));
    typeless_tap(&mut app, q, t0);
    assert!(!app.help_open);
    assert_ne!(app.status, PROMPT, "only the help closes");
}

/// Two presses that arrive in one read are two presses when the bytes say
/// so: raw bytes, or a report with a release between them.
#[test]
fn two_q_presses_in_one_read_quit() {
    let now = Instant::now();
    let press = key(KeyCode::Char('q'));
    let mut app = state();
    send_at(&mut app, &press, now);
    assert_eq!(send_at(&mut app, &press, now), Effect::Quit);

    let release = Event::Key(KeyEvent::new_with_kind(
        KeyCode::Char('q'),
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    let mut app = state();
    send_from(&mut app, &press, KeyStrokeOrigin::Protocol, now);
    send_from(&mut app, &release, KeyStrokeOrigin::Protocol, now);
    let second = send_from(&mut app, &press, KeyStrokeOrigin::Protocol, now);
    assert_eq!(second, Effect::Quit);
}

/// During a git write the palette Quit row closes the palette and asks.
/// The `q` that the prompt names then quits, also off the root.
#[test]
fn the_palette_quit_row_during_a_write_closes_the_palette_and_asks() {
    for off_root in [false, true] {
        let mut app = state();
        if off_root {
            readme_diff(&mut app);
        }
        for c in ":quit".chars() {
            send(&mut app, &key(KeyCode::Char(c)));
        }
        let row = app.command_palette().and_then(|p| p.selected_action());
        assert_eq!(row, Some(Action::Quit));
        assert_eq!(app.quit_while_busy(Instant::now()), Effect::None);
        assert!(app.quick_open.is_none(), "the palette closes");
        assert_eq!(app.status, "git write running · press q again to exit");
        assert!(app.q_quits(), "the write check sees a quit");
        assert_eq!(q(&mut app), Effect::Quit, "off the root: {off_root}");
    }
}

/// The window is the one of Ctrl-c, and it runs on the arrival instants.
#[test]
fn the_second_q_quits_only_inside_the_ctrl_c_window() {
    let first = instant_ago(Duration::from_secs(10));
    let press = key(KeyCode::Char('q'));
    for (gap_ms, want) in [(1999, Effect::Quit), (2000, Effect::None)] {
        let mut app = state();
        assert_eq!(send_at(&mut app, &press, first), Effect::None);
        assert!(app.expire_ctrl_c_prompt(Instant::now()), "the timer fired");
        assert!(app.status.is_empty());
        let at = first + Duration::from_millis(gap_ms);
        assert_eq!(send_at(&mut app, &press, at), want, "{gap_ms} ms");
    }

    // A key between them ends the request, also after the timer fired.
    let mut app = state();
    send_at(&mut app, &press, first);
    app.expire_ctrl_c_prompt(Instant::now());
    let at = first + Duration::from_millis(500);
    send_at(&mut app, &key(KeyCode::Char('j')), at);
    assert_eq!(send_at(&mut app, &press, at), Effect::None);
}

#[test]
fn q_and_ctrl_c_confirm_each_other() {
    let ctrl_c = ctrl(KeyCode::Char('c'));
    let mut app = state();
    q(&mut app);
    assert_eq!(send(&mut app, &ctrl_c), Effect::Quit);

    let mut app = state();
    assert_eq!(send(&mut app, &ctrl_c), Effect::None);
    assert_eq!(q(&mut app), Effect::Quit);

    // Off the root `q` still goes back, and Ctrl-c twice quits.
    let mut app = state();
    readme_diff(&mut app);
    send(&mut app, &ctrl_c);
    assert_eq!(q(&mut app), Effect::None);
    assert_eq!(app.focus, FocusPane::Left);
    assert_eq!(send(&mut app, &ctrl_c), Effect::Quit);
}

#[test]
fn q_types_in_a_text_field_and_closes_the_overlays_that_close_on_it() {
    let mut app = state();
    send(&mut app, &key(KeyCode::Char(':')));
    q(&mut app);
    assert_eq!(
        app.quick_open.as_ref().map(|open| open.query.as_str()),
        Some(">q")
    );

    let mut app = state();
    send(&mut app, &key(KeyCode::Char('?')));
    assert!(app.help_open);
    assert_eq!(q(&mut app), Effect::None);
    assert!(!app.help_open);
    assert_ne!(app.status, PROMPT, "closing the help does not ask to quit");
}

#[test]
fn q_at_the_root_asks_even_with_a_failure_toast() {
    use crate::tui::outage::OutageSource;
    let mut app = state();
    let source = OutageSource::PrLookup {
        tool: "glab",
        host: "gitlab.com".into(),
    };
    app.note_outage(source, "glab: HTTP 401".into(), Instant::now());
    q(&mut app);
    assert_eq!(app.status, PROMPT, "only Esc dismisses the toast");
    assert_eq!(q(&mut app), Effect::Quit);
}
