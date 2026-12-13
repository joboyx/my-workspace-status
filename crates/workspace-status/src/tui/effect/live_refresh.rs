//! Live refresh: starts the checks that [`RefreshPlan`] says are due, and
//! tells the plan and the file watcher what happened.
//!
//! A full round is the collect of a watch tick (a discover, then a status
//! job per checkout). A partial round is a collect of the due checkouts
//! only, with no discover. Both hold their status results and apply them
//! together.

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::Interpreter;
use crate::tui::action::{Action, Effect};
use crate::tui::app::{RefreshSeed, TuiOpts};
use crate::tui::event_pump::overlay_blocks_background_ticks;
use crate::tui::fs_watch::{FsWatcher, WatchMessage, WatchedCheckout};
use crate::tui::refresh_plan::{Busy, Due, RefreshPlan};
use crate::tui::state::AppState;
use crate::tui::tree::attention_checkouts;
use crate::tui::watch::WatchMode;

/// The live refresh of one session.
pub(super) struct LiveRefresh {
    plan: RefreshPlan,
    /// `None` outside [`WatchMode::Auto`].
    watcher: Option<FsWatcher>,
    /// The file the watcher counts even when git ignores it.
    always_counted: Option<PathBuf>,
}

impl LiveRefresh {
    /// No refresh, until [`Interpreter::start_live_refresh`].
    pub(super) fn off() -> Self {
        Self {
            plan: RefreshPlan::new(WatchMode::Off, [], Instant::now()),
            watcher: None,
            always_counted: None,
        }
    }

    /// The job that checks checkout `path` starts now.
    pub(super) fn check_starts(&mut self, path: &str) {
        self.plan.note_check_started(path, Instant::now());
    }

    /// The discover of a full round starts now.
    pub(super) fn full_round_starts(&mut self) {
        self.plan.note_full_round_started(Instant::now());
    }

    /// Follow the checkouts a discover found.
    pub(super) fn set_checkouts(&mut self, paths: Vec<String>, watched: Vec<WatchedCheckout>) {
        self.plan.set_checkouts(paths, Instant::now());
        if let Some(watcher) = &self.watcher {
            watcher.set_checkouts(watched);
        }
    }

    /// Have the watcher count the file an Explorer tab shows, so the tab
    /// follows the disk also for a file that git ignores.
    pub(super) fn count_shown_file(&mut self, state: &AppState) {
        let Some(watcher) = &self.watcher else {
            return;
        };
        let shown = state.tabs.active_explorer().and_then(|tab| {
            let file = tab.active_inner()?;
            Some(Path::new(&tab.checkout).join(&file.rel))
        });
        if shown != self.always_counted {
            watcher.set_always_counted(shown.clone());
            self.always_counted = shown;
        }
    }

    /// The status of checkout `path` landed. While an overlay holds input,
    /// the Explorer tab did not reload its file
    /// ([`AppState::explorer_live_reload`]), so check once more after it
    /// closes.
    pub(super) fn keep_skipped_reload(&mut self, state: &AppState, path: &str) {
        let shown = state.tabs.active_explorer();
        if shown.is_some_and(|tab| tab.checkout == path)
            && overlay_blocks_background_ticks(state.input_mode())
        {
            self.plan.note_changed(path, Instant::now());
        }
    }
}

/// The checkouts that get the short safety check periods.
fn busy_checkouts(state: &AppState) -> Busy<'_> {
    Busy {
        focused: state.focused_checkout_path(),
        attention: attention_checkouts(&state.snapshot, state.show_hidden),
    }
}

impl Interpreter {
    /// Start the live refresh of `state`'s checkouts, which the launch
    /// collect checked just before `now`. `watcher` runs in
    /// [`WatchMode::Auto`] only.
    pub(crate) fn start_live_refresh(
        &mut self,
        state: &AppState,
        mode: WatchMode,
        seed: &RefreshSeed,
        watcher: Option<FsWatcher>,
        now: Instant,
    ) {
        let paths = state.snapshot.repos.iter().map(|row| row.repo.clone());
        self.refresh = LiveRefresh {
            plan: RefreshPlan::new(mode, paths, now),
            watcher,
            always_counted: None,
        };
        self.refs_checks = seed.refs_checks.clone();
    }

    /// Take in what the file watcher said at `now`.
    pub(crate) fn note_watch_message(&mut self, message: &WatchMessage, now: Instant) {
        self.refresh.plan.note_message(message, now);
    }

    /// Milliseconds from `now` until [`Self::live_refresh_tick`] has work,
    /// rounded up, or `u64::MAX` while nothing can start. The live loop
    /// sleeps on it.
    ///
    /// An open overlay holds every check back. In [`WatchMode::Auto`] a
    /// running collect does too. What is due stays due meanwhile.
    pub(crate) fn live_refresh_remain_ms(&self, state: &AppState, now: Instant) -> u64 {
        let plan = &self.refresh.plan;
        if overlay_blocks_background_ticks(state.input_mode())
            || (plan.mode() == WatchMode::Auto && self.sched.collection_gen().is_some())
        {
            return u64::MAX;
        }
        plan.next_due(&busy_checkouts(state))
            .map_or(u64::MAX, |due| {
                let left = due.saturating_duration_since(now);
                left.as_micros().div_ceil(1000) as u64
            })
    }

    /// Start the checks that are due at `now`.
    ///
    /// Each round also probes the Compare tabs (a partial round with no
    /// safety check only those of its checkouts) and applies the outcome of
    /// a background fetch that another instance ran.
    pub(crate) fn live_refresh_tick(&mut self, state: &mut AppState, opts: &TuiOpts, now: Instant) {
        if self.live_refresh_remain_ms(state, now) > 0 {
            return;
        }
        if state.apply_background_fetch_record(now) {
            self.mark();
        }
        let due = self.refresh.plan.take_due(&busy_checkouts(state), now);
        let effect = match due {
            Due::Nothing => return,
            Due::Everything => state.dispatch(Action::WatchTick),
            Due::Checkouts { paths, safety } => {
                let mut probes = state.compare_probe_effects();
                probes.retain(|probe| {
                    safety
                        || matches!(probe, Effect::ProbeCompareTab { repo, .. } if paths.contains(repo))
                });
                self.sched
                    .on_watch_checkouts(paths, state.focused_checkout_path());
                Effect::Batch(probes)
            }
        };
        self.schedule(state, opts, effect, &Action::WatchTick);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::super::tests::{capture_jobs, explorer_inner, open_compare_tab, opts};
    use super::*;
    use crate::config::WorkspaceStatusConfig;
    use crate::git::runs_started;
    use crate::testutil::{commit, init_repo, instant_ago, unique_dir};
    use crate::tui::collect_full_snapshot;
    use crate::tui::effect::JobOutcome;
    use crate::tui::state::{rebuild_rows_count, reset_rebuild_rows_count};

    /// Live refresh in automatic mode over real repos, 20 s after launch.
    /// File events work, and no watcher runs: each test says what one
    /// would.
    struct Session {
        root: PathBuf,
        state: AppState,
        interp: Interpreter,
    }

    impl Session {
        /// Repos `app` (dirty and focused), `docs` and `lib`.
        fn launch(tag: &str) -> Self {
            let root = unique_dir(tag);
            for name in ["app", "docs", "lib"] {
                init_repo(&root.join(name));
            }
            fs::write(root.join("app/README.md"), "# dirty\n").unwrap();
            let launch = collect_full_snapshot(
                &root,
                &WorkspaceStatusConfig::with_defaults(),
                &[],
                false,
                4,
            );
            let mut state = AppState::new(root.clone(), launch.snapshot, true);
            state.cursor = state
                .rows
                .iter()
                .position(|row| row.repo.as_deref() == Some("app"))
                .expect("app row");
            let mut interp = Interpreter::with_cap(4);
            let at = instant_ago(Duration::from_secs(20));
            interp.start_live_refresh(&state, WatchMode::Auto, &launch.refresh_seed, None, at);
            // No later than the launch collect, so it needs no round.
            interp.note_watch_message(&WatchMessage::Rescan, at);
            Self {
                root,
                state,
                interp,
            }
        }

        fn changed(&mut self, path: &str, at: Instant) {
            self.interp
                .note_watch_message(&WatchMessage::Changed(path.into()), at);
        }

        fn remain_ms(&self) -> u64 {
            self.interp
                .live_refresh_remain_ms(&self.state, Instant::now())
        }

        fn tick(&mut self, now: Instant) {
            let opts = opts(&self.state);
            self.interp.live_refresh_tick(&mut self.state, &opts, now);
        }

        /// Run every job to the end. Returns the status checks, each with
        /// the git processes it started, then the discovers and the probes.
        fn run_jobs(&mut self) -> (Vec<(String, usize)>, Vec<&'static str>) {
            let mut checks = Vec::new();
            let mut others = Vec::new();
            loop {
                let jobs = capture_jobs(&mut self.interp, &mut self.state);
                if jobs.is_empty() {
                    checks.sort();
                    return (checks, others);
                }
                for (id, work) in jobs {
                    let before = runs_started();
                    let outcome = work();
                    match &outcome {
                        JobOutcome::RepoStatus { path, .. } => {
                            checks.push((path.clone(), runs_started() - before));
                        }
                        JobOutcome::Discovered { .. } => others.push("discover"),
                        JobOutcome::CompareProbe { .. } => others.push("probe"),
                        // The lookup of each branch's PR.
                        _ => {}
                    }
                    let opts = opts(&self.state);
                    self.interp.apply(&mut self.state, &opts, id, outcome);
                }
            }
        }

        fn is_dirty(&self, path: &str) -> bool {
            let row = self.state.snapshot.repos.iter().find(|r| r.repo == path);
            !row.expect("checkout row").changes.is_empty()
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn a_second_ago() -> Instant {
        instant_ago(Duration::from_secs(1))
    }

    fn one_git_each(paths: &[&str]) -> Vec<(String, usize)> {
        paths.iter().map(|path| (path.to_string(), 1)).collect()
    }

    #[test]
    fn a_partial_round_checks_the_changed_checkouts_only_and_rebuilds_the_tree_once() {
        let mut session = Session::launch("ws-live-partial");
        for path in ["docs", "lib"] {
            fs::write(session.root.join(path).join("new.txt"), "new\n").unwrap();
            session.changed(path, a_second_ago());
        }
        assert_eq!(session.remain_ms(), 0);
        reset_rebuild_rows_count();
        session.tick(Instant::now());
        let (checks, others) = session.run_jobs();
        // One git each, because the launch collect read the refs.
        assert_eq!(checks, one_git_each(&["docs", "lib"]));
        assert!(others.is_empty(), "no discover: {others:?}");
        assert_eq!(rebuild_rows_count(), 1);
        assert!(session.is_dirty("docs") && session.is_dirty("lib"));
    }

    #[test]
    fn a_change_during_a_round_is_checked_after_it() {
        let mut session = Session::launch("ws-live-latched");
        session.changed("lib", a_second_ago());
        session.tick(Instant::now());
        let running = capture_jobs(&mut session.interp, &mut session.state);
        assert_eq!(running.len(), 1);
        // The check of `lib` reads its files before this change.
        let outcomes: Vec<_> = running.into_iter().map(|(id, work)| (id, work())).collect();
        fs::write(session.root.join("lib/new.txt"), "new\n").unwrap();
        session.changed("lib", Instant::now());
        assert_eq!(session.remain_ms(), u64::MAX, "one round at a time");
        let tui_opts = opts(&session.state);
        for (id, outcome) in outcomes {
            session
                .interp
                .apply(&mut session.state, &tui_opts, id, outcome);
        }
        assert!(!session.is_dirty("lib"));
        assert!(session.remain_ms() <= 3000, "the change is kept");
        session.tick(Instant::now() + Duration::from_secs(3));
        assert_eq!(session.run_jobs().0, one_git_each(&["lib"]));
        assert!(session.is_dirty("lib"));
    }

    #[test]
    fn an_open_overlay_holds_a_check_back_until_it_closes() {
        let mut session = Session::launch("ws-live-overlay");
        session.state.dispatch(Action::ToggleHelp);
        session.changed("lib", a_second_ago());
        assert_eq!(session.remain_ms(), u64::MAX);
        session.state.dispatch(Action::ToggleHelp);
        assert_eq!(session.remain_ms(), 0);
    }

    #[test]
    fn a_status_that_lands_under_an_overlay_leaves_the_shown_file_a_second_check() {
        let mut session = Session::launch("ws-live-explorer");
        explorer_inner(&mut session.state, "lib", "README.md", false, true);
        session.changed("lib", a_second_ago());
        session.tick(Instant::now());
        session.state.dispatch(Action::ToggleHelp);
        assert_eq!(session.run_jobs().0, one_git_each(&["lib"]));
        session.state.dispatch(Action::ToggleHelp);
        assert!(session.remain_ms() <= 3000);
    }

    #[test]
    fn a_full_round_finds_a_new_repo_and_the_plan_follows_it() {
        let mut session = Session::launch("ws-live-new-repo");
        init_repo(&session.root.join("new"));
        session
            .interp
            .note_watch_message(&WatchMessage::Layout, a_second_ago());
        session.tick(Instant::now());
        let (checks, others) = session.run_jobs();
        let checked: Vec<&str> = checks.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(checked, ["app", "docs", "lib", "new"]);
        assert_eq!(others, ["discover"]);

        // The watcher reports a checkout it did not know. That is no change.
        session.changed("new", Instant::now());
        assert!(session.remain_ms() > 3000);
        commit(&session.root.join("new"), "later.txt");
        session.changed("new", Instant::now());
        assert!(session.remain_ms() <= 3000);
    }

    #[test]
    fn a_reload_covers_the_changes_before_it() {
        let mut session = Session::launch("ws-live-reload");
        session.changed("lib", a_second_ago());
        session
            .interp
            .note_watch_message(&WatchMessage::Layout, a_second_ago());
        let opts = opts(&session.state);
        session.interp.schedule(
            &mut session.state,
            &opts,
            Effect::ReloadSnapshot,
            &Action::Refresh,
        );
        session.run_jobs();
        assert!(session.remain_ms() > 3000, "nothing is left to check");
    }

    #[test]
    fn a_changed_checkout_probes_its_own_compare_tabs_and_a_safety_check_probes_all() {
        let mut session = Session::launch("ws-live-probe");
        open_compare_tab(&mut session.state);
        let tab = session.state.tabs.active_compare_mut().unwrap();
        tab.checkout_path = "docs".into();
        tab.loading = false;
        for (path, probes) in [("lib", vec![]), ("docs", vec!["probe"])] {
            session.changed(path, a_second_ago());
            session.tick(Instant::now());
            let (checks, others) = session.run_jobs();
            assert_eq!(checks, one_git_each(&[path]));
            assert_eq!(others, probes, "a change of {path}");
        }
        // The safety check of `app`, the only busy checkout.
        session.tick(Instant::now() + Duration::from_secs(30));
        let (checks, others) = session.run_jobs();
        assert_eq!(checks, one_git_each(&["app"]));
        assert_eq!(others, ["probe"]);
    }
}
