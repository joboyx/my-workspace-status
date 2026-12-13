//! Ratatui TUI for `workspace-status` / `ws`.
//!
//! Opens when stdout is a TTY (or `-i` / `--tui`) and the user did not pass
//! `--plain`, `--json`, `-v`, `-p`, or `-d`.

mod action;
mod activity;
pub mod anim;
mod app;
mod bindings;
mod branches;
mod chrome;
mod command_palette;
pub(crate) mod comments;
mod commit_card;
mod commit_files;
mod ctrl_c_exit;
mod diff;
pub(crate) mod diff_tool;
pub(crate) mod doctor;
mod drill;
pub(crate) mod editor;
mod effect;
mod event_loop;
mod event_pump;
pub(crate) mod explorer;
pub(crate) mod fetch;
pub(crate) mod fetch_claim;
mod file_facts;
// Only its tests use it until the event loop starts it.
#[allow(dead_code)]
mod fs_watch;
mod gates;
mod graph_focus;
mod graph_load;
mod help;
mod hyperlink;
mod icons;
mod keys;
mod latest_only;
mod line_blame;
mod ops;
mod outage;
pub(crate) mod persist;
mod pointer_shape;
mod popover;
mod pr_account;
mod pr_groups;
pub(crate) mod pr_poll;
mod pr_status;
mod pull_request;
mod quick_open;
mod remote_view;
mod render;
mod scheduler;
pub(crate) mod search;
mod search_files;
mod selection;
mod split;
mod stash;
mod state;
mod status;
mod store_save;
pub(crate) mod syntax;
mod tabs;
mod term_bg;
pub(crate) mod term_caps;
mod term_progress;
#[cfg(unix)]
mod term_restore;
pub(crate) mod theme;
mod toast;
mod tree;
mod tree_focus;
pub(crate) mod tty;
pub(crate) mod ui_state_store;
pub(crate) mod undercurl;
pub(crate) mod viewed;
pub(crate) mod watch;
mod word_diff;

pub(crate) use app::discover_config;
pub use app::{collect_full_snapshot, run_tui, TuiOpts};
pub use keys::InputMode;

/// Mouse capture when the TUI starts: on, until `m` turns it off. The
/// `ws doctor` CLI reports its Mouse row with this start state.
pub(crate) const MOUSE_CAPTURE_AT_START: bool = true;
/// Test-only path for the `crate::testutil` paint fixture; `render` is private.
#[cfg(test)]
pub(crate) use render::draw;
/// Test-only path for `crate::testutil` app-state fixtures; `state` is private.
#[cfg(test)]
pub(crate) use state::AppState;
pub use viewed::workspace_store_id;

/// CLI flags that decide TUI vs headless. Testable without a real TTY.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeadlessFlags {
    pub plain: bool,
    pub json: bool,
    pub verbose: bool,
    pub pull: bool,
    pub default_branch: bool,
    /// `-i` / `--tui`: open the TUI even when stdout is not a TTY.
    pub force_tui: bool,
}

/// True when the Rust binary should open the ratatui TUI.
///
/// A TTY (or `-i` / `--tui`) with none of `--plain` / `--json` / `-v` / `-p` / `-d`
/// opens the TUI. Those headless flags still win over `--tui`.
/// `-a` and `-f` still open the TUI. `-f` fetches after the first paint.
pub fn should_open_tui(stdout_is_tty: bool, flags: HeadlessFlags) -> bool {
    if flags.plain || flags.json || flags.verbose || flags.pull || flags.default_branch {
        return false;
    }
    stdout_is_tty || flags.force_tui
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tty_without_flags_opens_tui() {
        assert!(should_open_tui(true, HeadlessFlags::default()));
    }

    #[test]
    fn non_tty_stays_headless() {
        assert!(!should_open_tui(false, HeadlessFlags::default()));
    }

    #[test]
    fn force_tui_opens_on_non_tty() {
        assert!(should_open_tui(
            false,
            HeadlessFlags {
                force_tui: true,
                ..HeadlessFlags::default()
            },
        ));
    }

    #[test]
    fn headless_flags_win_over_force_tui() {
        for flags in [
            HeadlessFlags {
                force_tui: true,
                plain: true,
                ..HeadlessFlags::default()
            },
            HeadlessFlags {
                force_tui: true,
                json: true,
                ..HeadlessFlags::default()
            },
            HeadlessFlags {
                force_tui: true,
                verbose: true,
                ..HeadlessFlags::default()
            },
            HeadlessFlags {
                force_tui: true,
                pull: true,
                ..HeadlessFlags::default()
            },
            HeadlessFlags {
                force_tui: true,
                default_branch: true,
                ..HeadlessFlags::default()
            },
        ] {
            assert!(!should_open_tui(false, flags), "{flags:?}");
            assert!(!should_open_tui(true, flags), "{flags:?}");
        }
    }

    #[test]
    fn headless_flags_block_tui_even_on_tty() {
        for flags in [
            HeadlessFlags {
                plain: true,
                ..HeadlessFlags::default()
            },
            HeadlessFlags {
                json: true,
                ..HeadlessFlags::default()
            },
            HeadlessFlags {
                verbose: true,
                ..HeadlessFlags::default()
            },
            HeadlessFlags {
                pull: true,
                ..HeadlessFlags::default()
            },
            HeadlessFlags {
                default_branch: true,
                ..HeadlessFlags::default()
            },
        ] {
            assert!(!should_open_tui(true, flags), "{flags:?}");
        }
    }
}
