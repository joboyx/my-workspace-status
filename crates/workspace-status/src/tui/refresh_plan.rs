//! When the live refresh checks which checkout. Pure: the clock is passed
//! in, and nothing here runs git or reads a file.
//!
//! In [`WatchMode::Auto`] a checkout is checked [`CHANGE_DELAY`] after the
//! file watcher reports its first unseen change, and at most once every
//! [`MIN_GAP`]. A safety check behind that finds what the watcher cannot
//! see. A checkout is *busy* when its family is outside the `No updates`
//! group or when it is the focused one; every other checkout is *quiet*.
//!
//! | Safety check | Focused | Other busy | Quiet |
//! | --- | --- | --- | --- |
//! | File events work | 30 s | 30 s | 5 min |
//! | They do not | 5 s | 15 s | 60 s |
//!
//! The quiet check is a full round: a discover, then every checkout.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use super::fs_watch::WatchMessage;
use super::watch::WatchMode;

/// Time from the first unseen change to its check, so one save or one git
/// command costs one check.
const CHANGE_DELAY: Duration = Duration::from_millis(500);
/// Least time between two checks that changes lead to.
const MIN_GAP: Duration = Duration::from_secs(3);

/// Safety check periods.
struct Periods {
    focused: Duration,
    busy: Duration,
    quiet: Duration,
}

/// Safety checks while the file watcher reports changes.
const WITH_EVENTS: Periods = Periods {
    focused: Duration::from_secs(30),
    busy: Duration::from_secs(30),
    quiet: Duration::from_secs(5 * 60),
};
/// Safety checks with no file watcher: they are the only refresh.
const WITHOUT_EVENTS: Periods = Periods {
    focused: Duration::from_secs(5),
    busy: Duration::from_secs(15),
    quiet: Duration::from_secs(60),
};

/// The checkouts that get the short safety check periods.
#[derive(Debug, Default)]
pub(crate) struct Busy<'a> {
    /// The focused checkout.
    pub(crate) focused: Option<String>,
    /// Checkouts whose family is outside the `No updates` group.
    pub(crate) attention: HashSet<&'a str>,
}

/// What is due now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Due {
    Nothing,
    /// These checkouts only, with no discover.
    Checkouts {
        paths: Vec<String>,
        /// A safety check is among them, not only changed checkouts.
        safety: bool,
    },
    /// A discover, then every checkout.
    Everything,
}

/// When something was last checked, and whether it changed since.
#[derive(Debug)]
struct Timer {
    /// Start of the last round that held it. The safety check counts from
    /// here, so what one round checked is due together again.
    round: Instant,
    /// Start of the last check itself. A round can queue it for a while.
    started: Instant,
    /// First change that check did not see.
    changed: Option<Instant>,
}

impl Timer {
    fn new(now: Instant) -> Self {
        Self {
            round: now,
            started: now,
            changed: None,
        }
    }

    fn note_change(&mut self, at: Instant) {
        if at > self.started {
            self.changed.get_or_insert(at);
        }
    }

    fn note_start(&mut self, at: Instant) {
        self.started = at;
        self.changed = self.changed.filter(|changed| *changed > at);
    }

    fn safety_due(&self, period: Duration) -> Instant {
        self.round + period
    }

    fn due(&self, period: Duration) -> Instant {
        let safety = self.safety_due(period);
        match self.changed {
            Some(changed) => safety.min((changed + CHANGE_DELAY).max(self.started + MIN_GAP)),
            None => safety,
        }
    }
}

/// One checkout of the plan.
#[derive(Debug)]
struct Checkout {
    timer: Timer,
    /// The watcher was just told about this checkout and reports it once.
    /// The round that found the checkout checks it, so that report is no
    /// change.
    report_expected: bool,
}

/// The refresh plan of one session.
#[derive(Debug)]
pub(crate) struct RefreshPlan {
    mode: WatchMode,
    /// The file watcher works.
    events: bool,
    /// The full round; in [`WatchMode::Every`] the plain timer.
    full: Timer,
    checkouts: BTreeMap<String, Checkout>,
}

impl RefreshPlan {
    /// Plan for `paths`, which were all checked just before `now`.
    pub(crate) fn new(
        mode: WatchMode,
        paths: impl IntoIterator<Item = String>,
        now: Instant,
    ) -> Self {
        let mut plan = Self {
            mode,
            events: false,
            full: Timer::new(now),
            checkouts: BTreeMap::new(),
        };
        plan.set_checkouts(paths, now);
        plan
    }

    pub(crate) fn mode(&self) -> WatchMode {
        self.mode
    }

    /// Replace the checkout list by what a discover found. The full round
    /// of that discover checks them all.
    pub(crate) fn set_checkouts(&mut self, paths: impl IntoIterator<Item = String>, now: Instant) {
        let mut old = std::mem::take(&mut self.checkouts);
        self.checkouts = paths
            .into_iter()
            .map(|path| {
                let checkout = old.remove(&path).unwrap_or_else(|| Checkout {
                    timer: Timer::new(now),
                    report_expected: true,
                });
                (path, checkout)
            })
            .collect();
    }

    /// Take in what the file watcher said at `now`.
    pub(crate) fn note_message(&mut self, message: &WatchMessage, now: Instant) {
        match message {
            WatchMessage::Changed(path) => {
                let expected = self
                    .checkouts
                    .get_mut(path)
                    .is_some_and(|checkout| std::mem::take(&mut checkout.report_expected));
                if !expected {
                    self.note_changed(path, now);
                }
            }
            WatchMessage::Layout => self.full.note_change(now),
            WatchMessage::Rescan => {
                self.events = true;
                self.full.note_change(now);
                // It stands for the report of every checkout.
                for checkout in self.checkouts.values_mut() {
                    checkout.report_expected = false;
                }
            }
            WatchMessage::Failed(_) => self.events = false,
        }
    }

    /// Checkout `path` changed at `now`.
    pub(crate) fn note_changed(&mut self, path: &str, now: Instant) {
        if let Some(checkout) = self.checkouts.get_mut(path) {
            checkout.timer.note_change(now);
        }
    }

    /// The check of checkout `path` started at `at`, for whatever reason.
    pub(crate) fn note_check_started(&mut self, path: &str, at: Instant) {
        if let Some(checkout) = self.checkouts.get_mut(path) {
            checkout.timer.note_start(at);
        }
    }

    /// The discover of a full round started at `at`, for whatever reason.
    pub(crate) fn note_full_round_started(&mut self, at: Instant) {
        // The plain timer keeps its own pace.
        if self.mode != WatchMode::Auto {
            return;
        }
        self.full.round = at;
        self.full.note_start(at);
        for checkout in self.checkouts.values_mut() {
            checkout.timer.round = at;
        }
    }

    /// When something is due next; `None` when nothing ever is.
    pub(crate) fn next_due(&self, busy: &Busy) -> Option<Instant> {
        match self.mode {
            WatchMode::Off => None,
            WatchMode::Every(_) => Some(self.full_due()),
            WatchMode::Auto => self
                .checkouts
                .iter()
                .map(|(path, checkout)| checkout.timer.due(self.period(path, busy)))
                .chain([self.full_due()])
                .min(),
        }
    }

    /// Take what is due at `now`. The caller runs it.
    pub(crate) fn take_due(&mut self, busy: &Busy, now: Instant) -> Due {
        if self.mode == WatchMode::Off {
            return Due::Nothing;
        }
        if self.full_due() <= now {
            self.full.round = now;
            return Due::Everything;
        }
        if self.mode != WatchMode::Auto {
            return Due::Nothing;
        }
        let mut paths = Vec::new();
        let mut safety = false;
        for (path, checkout) in &self.checkouts {
            let period = self.period(path, busy);
            if checkout.timer.due(period) <= now {
                paths.push(path.clone());
                safety |= checkout.timer.safety_due(period) <= now;
            }
        }
        if paths.is_empty() {
            return Due::Nothing;
        }
        for path in &paths {
            if let Some(checkout) = self.checkouts.get_mut(path) {
                checkout.timer.round = now;
            }
        }
        Due::Checkouts { paths, safety }
    }

    fn periods(&self) -> &'static Periods {
        if self.events {
            &WITH_EVENTS
        } else {
            &WITHOUT_EVENTS
        }
    }

    fn period(&self, path: &str, busy: &Busy) -> Duration {
        let periods = self.periods();
        if busy.focused.as_deref() == Some(path) {
            periods.focused
        } else if busy.attention.contains(path) {
            periods.busy
        } else {
            periods.quiet
        }
    }

    /// When the next full round is due. [`WatchMode::Off`] has none.
    fn full_due(&self) -> Instant {
        match self.mode {
            WatchMode::Every(ms) => self.full.round + Duration::from_millis(ms),
            WatchMode::Auto | WatchMode::Off => self.full.due(self.periods().quiet),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plan and its fake clock, in ms since the launch.
    struct Clock {
        start: Instant,
        plan: RefreshPlan,
        focused: Option<&'static str>,
        attention: Vec<&'static str>,
    }

    impl Clock {
        /// Checkouts `focus` (focused), `busy` and `quiet`, all checked at 0.
        fn new(mode: WatchMode) -> Self {
            let start = Instant::now();
            let paths = ["busy", "focus", "quiet"].map(String::from);
            Self {
                start,
                plan: RefreshPlan::new(mode, paths, start),
                focused: Some("focus"),
                attention: vec!["busy"],
            }
        }

        /// The watcher works, and the round of its first message is over:
        /// every checkout was checked again at 3000.
        fn with_events() -> Self {
            let mut clock = Self::new(WatchMode::Auto);
            clock.says(100, WatchMessage::Rescan);
            assert_eq!(clock.next(), Some(3000));
            assert_eq!(clock.take(3000), Due::Everything);
            clock.full_round_runs(3000);
            clock
        }

        fn at(&self, ms: u64) -> Instant {
            self.start + Duration::from_millis(ms)
        }

        fn busy(&self) -> Busy<'static> {
            Busy {
                focused: self.focused.map(String::from),
                attention: self.attention.iter().copied().collect(),
            }
        }

        fn says(&mut self, ms: u64, message: WatchMessage) {
            self.plan.note_message(&message, self.at(ms));
        }

        fn changes(&mut self, ms: u64, path: &str) {
            self.says(ms, WatchMessage::Changed(path.into()));
        }

        fn check_starts(&mut self, ms: u64, path: &str) {
            self.plan.note_check_started(path, self.at(ms));
        }

        /// Discover and every check start at `ms`.
        fn full_round_runs(&mut self, ms: u64) {
            self.plan.note_full_round_started(self.at(ms));
            for path in ["busy", "focus", "quiet"] {
                self.check_starts(ms, path);
            }
        }

        /// When something is due next.
        fn next(&self) -> Option<u64> {
            let due = self.plan.next_due(&self.busy())?;
            Some((due - self.start).as_millis() as u64)
        }

        /// What is due at `ms`, with nothing due 1 ms before.
        fn take(&mut self, ms: u64) -> Due {
            let busy = self.busy();
            let before = self.plan.take_due(&busy, self.at(ms - 1));
            assert_eq!(before, Due::Nothing, "just before {ms}");
            self.plan.take_due(&busy, self.at(ms))
        }

        /// Take the partial round at `ms` and start its checks.
        fn run_round(&mut self, ms: u64) -> Vec<String> {
            let Due::Checkouts { paths, .. } = self.take(ms) else {
                panic!("a partial round is due at {ms}");
            };
            for path in &paths {
                self.check_starts(ms, path);
            }
            paths
        }
    }

    fn changed(paths: &[&str]) -> Due {
        Due::Checkouts {
            paths: paths.iter().map(|path| path.to_string()).collect(),
            safety: false,
        }
    }

    fn safety(paths: &[&str]) -> Due {
        Due::Checkouts {
            paths: paths.iter().map(|path| path.to_string()).collect(),
            safety: true,
        }
    }

    #[test]
    fn a_changed_checkout_is_checked_alone_half_a_second_after_its_first_change() {
        for path in ["busy", "focus", "quiet"] {
            let mut clock = Clock::with_events();
            // Later changes do not push the check out.
            for ms in [10_000, 10_200, 10_400, 10_499] {
                clock.changes(ms, path);
                assert_eq!(clock.next(), Some(10_500), "{path}");
            }
            assert_eq!(clock.take(10_500), changed(&[path]));
        }
    }

    #[test]
    fn a_checkout_that_keeps_changing_is_checked_every_three_seconds() {
        let mut clock = Clock::with_events();
        let mut checks = Vec::new();
        for ms in (10_000..20_000).step_by(100) {
            clock.changes(ms, "quiet");
            if clock.next() == Some(ms) {
                assert_eq!(clock.run_round(ms), ["quiet"]);
                checks.push(ms);
            }
        }
        assert_eq!(checks, [10_500, 13_500, 16_500, 19_500]);
    }

    #[test]
    fn with_events_busy_checkouts_have_a_30_s_check_and_the_full_round_is_every_5_min() {
        let mut clock = Clock::with_events();
        let mut rounds = 0;
        while clock.next() != Some(303_000) {
            rounds += 1;
            let ms = 3000 + rounds * 30_000;
            assert_eq!(clock.take(ms), safety(&["busy", "focus"]));
        }
        assert_eq!(rounds, 9, "the tenth is the full round");
        assert_eq!(clock.take(303_000), Due::Everything);
    }

    #[test]
    fn without_events_the_periods_are_5_s_focused_15_s_busy_and_60_s_for_all() {
        let mut clock = Clock::new(WatchMode::Auto);
        let mut checks: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        while clock.next() != Some(60_000) {
            let ms = clock.next().unwrap();
            for path in clock.run_round(ms) {
                checks.entry(path).or_default().push(ms / 1000);
            }
        }
        assert_eq!(checks["focus"], (5..60).step_by(5).collect::<Vec<u64>>());
        assert_eq!(checks["busy"], [15, 30, 45]);
        assert!(!checks.contains_key("quiet"));
        assert_eq!(clock.take(60_000), Due::Everything);
    }

    #[test]
    fn a_failed_watcher_brings_the_short_periods_back() {
        let mut clock = Clock::with_events();
        assert_eq!(clock.next(), Some(33_000));
        clock.says(4000, WatchMessage::Failed("no watches left".into()));
        assert_eq!(clock.take(8000), safety(&["focus"]));
    }

    #[test]
    fn a_checkout_that_gets_the_focus_is_due_by_its_new_period() {
        let mut clock = Clock::new(WatchMode::Auto);
        clock.focused = Some("quiet");
        assert_eq!(clock.take(5000), safety(&["quiet"]));
        clock.focused = None;
        assert_eq!(clock.next(), Some(15_000), "only the busy one is left");
        clock.focused = Some("quiet");
        assert_eq!(clock.next(), Some(10_000));
        // Its last check is older than the new period: due at once.
        clock.focused = Some("focus");
        let due = clock.plan.take_due(&clock.busy(), clock.at(14_000));
        assert_eq!(due, safety(&["focus"]));
    }

    #[test]
    fn a_checkout_moves_between_busy_and_quiet() {
        let mut clock = Clock::with_events();
        clock.focused = None;
        assert_eq!(clock.next(), Some(33_000));
        clock.attention = vec![];
        assert_eq!(clock.next(), Some(303_000), "only the full round");
        clock.attention = vec!["quiet"];
        assert_eq!(clock.take(33_000), safety(&["quiet"]));
    }

    #[test]
    fn a_check_covers_the_changes_before_its_start_and_no_later_one() {
        let mut clock = Clock::with_events();
        clock.changes(10_000, "quiet");
        // `r` checks it before its own check is due.
        clock.check_starts(10_100, "quiet");
        assert_eq!(clock.next(), Some(33_000), "nothing left to check");
        // A change while that check runs needs a second one.
        clock.changes(10_150, "quiet");
        assert_eq!(clock.next(), Some(13_100));
        assert_eq!(clock.take(13_100), changed(&["quiet"]));
    }

    #[test]
    fn a_layout_change_or_a_rescan_leads_to_one_full_round_at_most_every_3_s() {
        for message in [WatchMessage::Layout, WatchMessage::Rescan] {
            let mut clock = Clock::with_events();
            clock.says(10_000, message.clone());
            clock.says(10_300, message.clone());
            clock.changes(10_300, "quiet");
            assert_eq!(clock.take(10_500), Due::Everything);
            clock.full_round_runs(10_500);
            assert_eq!(clock.next(), Some(40_500), "nothing is checked twice");
            clock.says(10_600, message);
            assert_eq!(clock.take(13_500), Due::Everything);
        }
    }

    #[test]
    fn the_watchers_first_report_of_a_new_checkout_is_no_change() {
        let mut clock = Clock::with_events();
        let paths = ["busy", "focus", "new", "quiet"].map(String::from);
        clock.plan.set_checkouts(paths, clock.at(10_000));
        clock.check_starts(10_010, "new");
        clock.changes(10_020, "new");
        assert_eq!(clock.next(), Some(33_000), "the round checked it already");
        clock.changes(10_030, "new");
        assert_eq!(clock.take(13_010), changed(&["new"]));
    }

    #[test]
    fn a_rescan_stands_for_the_first_report_of_a_new_checkout() {
        let mut clock = Clock::with_events();
        clock
            .plan
            .set_checkouts(["new".to_string()], clock.at(10_000));
        clock.says(10_020, WatchMessage::Rescan);
        clock.plan.note_full_round_started(clock.at(13_000));
        clock.check_starts(13_000, "new");
        clock.changes(20_000, "new");
        assert_eq!(clock.take(20_500), changed(&["new"]));
    }

    #[test]
    fn a_checkout_that_is_gone_is_not_checked() {
        let mut clock = Clock::with_events();
        clock.changes(10_000, "quiet");
        clock
            .plan
            .set_checkouts(["busy".to_string()], clock.at(10_100));
        clock.changes(10_200, "quiet");
        assert_eq!(clock.take(33_000), safety(&["busy"]));
    }

    #[test]
    fn the_plain_timer_runs_full_rounds_from_tick_to_tick() {
        let mut clock = Clock::new(WatchMode::Every(2000));
        clock.changes(100, "quiet");
        for ms in [2000, 4000, 6000] {
            assert_eq!(clock.next(), Some(ms));
            assert_eq!(clock.take(ms), Due::Everything);
            // Neither a slow round nor `r` moves the next tick.
            clock.full_round_runs(ms + 700);
        }
    }

    #[test]
    fn off_is_never_due() {
        let mut clock = Clock::new(WatchMode::Off);
        clock.changes(100, "quiet");
        assert_eq!(clock.next(), None);
        let due = clock.plan.take_due(&clock.busy(), clock.at(900_000));
        assert_eq!(due, Due::Nothing);
    }
}
