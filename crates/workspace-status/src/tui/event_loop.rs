//! One async TTY loop: input, timers, `JoinSet` results, and a small presenter.
//!
//! `run_tui` stays synchronous via a current-thread Tokio runtime. Terminal
//! bytes are read on a dedicated thread through [`super::tty::poll_event`] /
//! [`super::tty::read_event_origin`]. Every git/process effect runs on
//! `spawn_blocking`. [`super::effect::Interpreter`] schedules and applies
//! those jobs. The loop thread only dispatches, applies results, and draws.
//!
//! The Doctor's terminal capability query follows the same split: the draw
//! path writes [`QUERY`] once per request ([`write_caps_query`]), the input
//! thread forwards the replies the reader parsed ([`InputMsg::Replies`]),
//! and a timer arm in [`drive`] ends the wait at the deadline. The loop
//! thread never reads stdin.

use std::io;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use ratatui_crossterm::CrosstermBackend;
use tokio::task::{JoinError, JoinSet};
use tokio::time::{sleep, Duration as TokioDuration};
use unicode_width::UnicodeWidthStr;

use super::action::{Action, Effect, ExternalDiffKind};
use super::activity::activity_targets;
use super::app::{
    apply_terminal_resize, map_event, run_blocking_editor, sync_mouse_capture,
    take_held_nav_backlog, TuiOpts,
};
use super::diff_tool::{cleanup_prepared, diff_tool_command, wait_and_cleanup_in_background};
use super::editor::{editor_command, is_detached_editor, resolve_editor, spawn_detached_editor};
use super::effect::{run_job, DiffLaunch, Interpreter, JobResult, JobWork};
use super::event_pump::{
    action_triggers_graph_autoload, classify_busy_dispatch, keep_held_nav_backlog,
    overlay_blocks_background_ticks, BusyAction,
};
use super::fetch_claim::unix_now_ms;
use super::fs_watch::{FsWatcher, WatchMessage, WatchMessages};
use super::hyperlink::{link_cells, write_links};
use super::keys::{drop_g_chord_echo_at, held_nav_key, is_half_page_chord, KeyStrokeOrigin};
use super::pointer_shape::{shape_for, TermPointer};
use super::pr_account::{EnvTokens, PrAccounts};
use super::render::draw;
use super::state::{AppState, PendingConfirm};
use super::status::StatusMessage;
use super::store_save::{StoreKind, StoreSaved, UnsavedStore};
use super::term_caps::{TermReply, QUERY};
use super::term_progress::{progress_for, TermProgress};
use super::tty::{poll_event, read_event_origin, take_term_replies, TtyEvent};
use super::undercurl::{undercurl_cells, write_undercurls};
use super::watch::WatchMode;

const INPUT_BATCH: usize = 8;

/// Shortest gap between draws, so a burst of keys coalesces into one frame.
///
/// There is no matching maximum: a dirty presenter always redraws once this
/// floor passes. A `DRAW_MAX_MS = 33` constant used to sit here, but both of
/// its branches in `dirty_remain` returned `0`, so it never capped anything.
const DRAW_MIN_MS: u64 = 16;

enum InputCmd {
    Pause,
    Resume,
    Shutdown,
}

/// One terminal event the input thread forwards to the loop thread.
struct InputEvent {
    /// The event as read, with its key origin and read instant.
    event: TtyEvent,
    /// A queued copy of the held nav key read just before it
    /// ([`take_held_nav_backlog`]). The loop thread drops it unless it
    /// types text in the current state ([`keep_held_nav_backlog`]).
    held_backlog: bool,
}

impl InputEvent {
    /// An event that dispatches as read.
    fn read(event: TtyEvent) -> Self {
        Self {
            event,
            held_backlog: false,
        }
    }

    /// A queued copy of a held nav key.
    fn held_backlog(event: TtyEvent) -> Self {
        Self {
            event,
            held_backlog: true,
        }
    }
}

/// One item the input thread forwards to the loop thread, in read order.
enum InputMsg {
    /// A terminal event.
    Event(InputEvent),
    /// Terminal replies the reader parsed ([`take_term_replies`]), tagged
    /// with the Doctor request whose capability query was the last one
    /// written when the input thread took them ([`InputBridge::caps_epoch`]).
    Replies {
        /// The Doctor request id; `0` before any query was written.
        epoch: u64,
        /// The replies, oldest first.
        replies: Vec<TermReply>,
    },
}

struct InputBridge {
    rx: tokio::sync::mpsc::Receiver<InputMsg>,
    cmd: std_mpsc::Sender<InputCmd>,
    ack: std_mpsc::Receiver<()>,
    /// The Doctor request whose capability query the loop thread wrote
    /// last ([`write_caps_query`]). The input thread tags the replies it
    /// forwards with it.
    caps_epoch: Arc<AtomicU64>,
}

impl InputBridge {
    fn spawn() -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let (cmd_tx, cmd_rx) = std_mpsc::channel();
        let (ack_tx, ack_rx) = std_mpsc::channel();
        let caps_epoch = Arc::new(AtomicU64::new(0));
        let epoch = Arc::clone(&caps_epoch);
        thread::spawn(move || input_thread(tx, cmd_rx, ack_tx, &epoch));
        Self {
            rx,
            cmd: cmd_tx,
            ack: ack_rx,
            caps_epoch,
        }
    }

    fn pause(&mut self) {
        let _ = self.cmd.send(InputCmd::Pause);
        let _ = self.ack.recv();
    }

    fn resume(&mut self) {
        let _ = self.cmd.send(InputCmd::Resume);
        let _ = self.ack.recv();
    }

    fn shutdown(&mut self) {
        let _ = self.cmd.send(InputCmd::Shutdown);
    }
}

/// Read terminal events and forward them in read order.
///
/// After a held nav key it also reads the queued copies of that key and
/// the first event after them ([`take_held_nav_backlog`]), and marks the
/// copies. It drops nothing: the loop thread knows the input mode and
/// decides ([`handle_input`]).
///
/// After each poll and read attempt it also forwards the terminal replies
/// the reader parsed ([`forward_replies`]), also when the read ends in
/// `WouldBlock`: a read that brought only replies has no event.
fn input_thread(
    tx: tokio::sync::mpsc::Sender<InputMsg>,
    cmd_rx: std_mpsc::Receiver<InputCmd>,
    ack_tx: std_mpsc::Sender<()>,
    caps_epoch: &AtomicU64,
) {
    let replies = || forward_replies(&tx, caps_epoch, &cmd_rx, &ack_tx);
    loop {
        match cmd_rx.try_recv() {
            Ok(InputCmd::Pause) => {
                let _ = ack_tx.send(());
                if !wait_while_paused(&cmd_rx, &ack_tx) {
                    break;
                }
                continue;
            }
            Ok(InputCmd::Shutdown) => break,
            Ok(InputCmd::Resume) => {}
            Err(std_mpsc::TryRecvError::Empty) => {}
            Err(std_mpsc::TryRecvError::Disconnected) => break,
        }
        let polled = poll_event(Duration::from_millis(16));
        if !replies() {
            return;
        }
        match polled {
            Ok(true) => {}
            Ok(false) => continue,
            Err(_) => break,
        }
        let read = read_event_origin();
        if !replies() {
            return;
        }
        let ready = match read {
            Ok(ready) => ready,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => continue,
            Err(_) => break,
        };
        let (backlog, next) = match held_nav_key(&ready.0) {
            Some(held) => take_held_nav_backlog(held),
            None => (Vec::new(), None),
        };
        let forwarded = std::iter::once(InputEvent::read(ready))
            .chain(backlog.into_iter().map(InputEvent::held_backlog))
            .chain(next.map(InputEvent::read));
        for input in forwarded {
            if !forward(&tx, InputMsg::Event(input), &cmd_rx, &ack_tx) {
                return;
            }
        }
    }
}

/// Forward the terminal replies the reader parsed since the last call,
/// tagged with the current query epoch. `false` when the loop or the bridge
/// is gone.
///
/// The epoch is read before the replies are taken. The loop thread drops
/// the queued replies, then stores the new epoch, then writes the query
/// ([`write_caps_query`]); only this thread parses stdin, and it parsed
/// every reply it takes here before it read the epoch. So a reply tagged
/// with an older epoch was read before the new query went out, and the
/// loop thread drops it. A late reply to an older query that is parsed
/// after the loop thread dropped the queue still gets the new epoch: the
/// bytes alone cannot tell it apart.
fn forward_replies(
    tx: &tokio::sync::mpsc::Sender<InputMsg>,
    caps_epoch: &AtomicU64,
    cmd_rx: &std_mpsc::Receiver<InputCmd>,
    ack_tx: &std_mpsc::Sender<()>,
) -> bool {
    let epoch = caps_epoch.load(Ordering::SeqCst);
    let replies = take_term_replies();
    replies.is_empty() || forward(tx, InputMsg::Replies { epoch, replies }, cmd_rx, ack_tx)
}

/// Block until the loop thread sends Resume (ack it): `true`. A repeated
/// Pause is acked and waits on; Shutdown or a closed channel is `false`.
fn wait_while_paused(cmd_rx: &std_mpsc::Receiver<InputCmd>, ack_tx: &std_mpsc::Sender<()>) -> bool {
    loop {
        match cmd_rx.recv() {
            Ok(InputCmd::Resume) => {
                let _ = ack_tx.send(());
                return true;
            }
            Ok(InputCmd::Pause) => {
                let _ = ack_tx.send(());
            }
            Ok(InputCmd::Shutdown) | Err(_) => return false,
        }
    }
}

/// Send `item` to the loop thread. `false` when the loop or the bridge is
/// gone.
///
/// While the channel is full, keep answering Pause: the loop thread waits
/// for that ack in [`InputBridge::pause`] before it opens an editor, and
/// does not drain the channel meanwhile, so a blocking send would hang
/// both threads. The item is sent after Resume, in read order.
fn forward<T>(
    tx: &tokio::sync::mpsc::Sender<T>,
    mut item: T,
    cmd_rx: &std_mpsc::Receiver<InputCmd>,
    ack_tx: &std_mpsc::Sender<()>,
) -> bool {
    use tokio::sync::mpsc::error::TrySendError;
    loop {
        match tx.try_send(item) {
            Ok(()) => return true,
            Err(TrySendError::Closed(_)) => return false,
            Err(TrySendError::Full(back)) => item = back,
        }
        match cmd_rx.recv_timeout(Duration::from_millis(5)) {
            Ok(InputCmd::Pause) => {
                let _ = ack_tx.send(());
                if !wait_while_paused(cmd_rx, ack_tx) {
                    return false;
                }
            }
            Ok(InputCmd::Resume) | Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Ok(InputCmd::Shutdown) | Err(std_mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
}

struct Presenter {
    dirty: bool,
    /// `None` until the first frame. An instant before now cannot stand in
    /// for it: on Windows `Instant` counts from boot, so subtracting from
    /// it panics on a host that booted moments ago.
    last_draw: Option<Instant>,
}

impl Presenter {
    fn new() -> Self {
        Self {
            dirty: true,
            last_draw: None,
        }
    }

    fn mark(&mut self) {
        self.dirty = true;
    }

    /// Milliseconds until the next draw: the draw floor when dirty, else
    /// the animation tick `anim_tick` after the last draw
    /// ([`AppState::next_anim_tick_ms`]). `u64::MAX` when clean and idle.
    fn remain_ms(&self, anim_tick: Option<u64>) -> u64 {
        self.remain_ms_after(self.elapsed_ms(), anim_tick)
    }

    /// [`Self::remain_ms`] with `elapsed` ms since the last draw.
    fn remain_ms_after(&self, elapsed: u64, anim_tick: Option<u64>) -> u64 {
        let floor = DRAW_MIN_MS.saturating_sub(elapsed);
        let dirty = if self.dirty { floor } else { u64::MAX };
        let tick = anim_tick.map_or(u64::MAX, |tick| tick.saturating_sub(elapsed).max(floor));
        dirty.min(tick)
    }

    /// Milliseconds since the last draw. With no draw yet, past every floor
    /// and tick, so the first frame draws at once.
    fn elapsed_ms(&self) -> u64 {
        self.last_draw
            .map_or(u64::MAX, |at| at.elapsed().as_millis() as u64)
    }

    /// A draw is due: past the draw floor, and dirty or one animation tick
    /// since the last draw.
    fn should_draw(&self, anim_tick: Option<u64>) -> bool {
        self.should_draw_after(self.elapsed_ms(), anim_tick)
    }

    /// [`Self::should_draw`] with `elapsed` ms since the last draw.
    fn should_draw_after(&self, elapsed: u64, anim_tick: Option<u64>) -> bool {
        elapsed >= DRAW_MIN_MS && (self.dirty || anim_tick.is_some_and(|tick| elapsed >= tick))
    }

    fn painted(&mut self) {
        self.dirty = false;
        self.last_draw = Some(Instant::now());
    }
}

struct LoopCtx<'a> {
    terminal: &'a mut Terminal<CrosstermBackend<io::Stdout>>,
    state: &'a mut AppState,
    opts: &'a TuiOpts,
    interp: Interpreter,
    join: JobJoinSet,
    presenter: Presenter,
    input: InputBridge,
    /// What the file watcher says ([`WatchMode::Auto`]).
    watch: Option<WatchMessages>,
    last_fetch: Instant,
    /// Start of the last PR poll cycle (launch: the first badge lookups).
    last_pr_poll: Instant,
    fetch_ms: u64,
    /// OSC 9;4 progress the terminal shows for the current batch.
    progress: TermProgress,
    /// OSC 22 pointer shape the terminal shows over a resize edge.
    pointer: TermPointer,
    quit: bool,
}

impl Drop for LoopCtx<'_> {
    /// Every exit from [`run`], an error included, ends here before the
    /// caller drops the runtime. That drop waits for running workers, so
    /// stop the PR lookups and opens, which can take many seconds, and the
    /// sparkline counts that have not started.
    fn drop(&mut self) {
        self.interp.cancel_pull_request_jobs();
        self.interp.cancel_activity_jobs();
    }
}

/// What [`run`] ends with: the loop's result, and the viewed or comment
/// stores quit could not save ([`flush_store_saves`]). The caller prints
/// those after it restores the terminal.
pub struct LoopExit {
    /// `Err(code)` when the loop stopped on an error (a draw failed).
    pub result: Result<(), u8>,
    /// Stores whose last changes are not on disk.
    pub unsaved: Vec<UnsavedStore>,
}

/// Run until quit. Caller owns terminal restore.
pub async fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    state: &mut AppState,
    opts: &TuiOpts,
) -> LoopExit {
    let input = InputBridge::spawn();
    let mut presenter = Presenter::new();
    let mut progress = TermProgress::new(opts.settings.term_progress);
    let mut pointer = TermPointer::default();
    if let Err(code) = draw_frame(
        terminal,
        state,
        &mut progress,
        &mut pointer,
        &input.caps_epoch,
    ) {
        return LoopExit {
            result: Err(code),
            unsaved: Vec::new(),
        };
    }
    presenter.painted();

    // The watches are put in place on the watcher's own thread.
    let (watcher, watch) = if opts.settings.watch == WatchMode::Auto {
        let (watcher, messages) = FsWatcher::start(
            opts.cwd.clone(),
            opts.refresh_seed.watched.clone(),
            opts.config.max_depth,
        );
        (Some(watcher), Some(messages))
    } else {
        (None, None)
    };

    let mut ctx = LoopCtx {
        terminal,
        state,
        opts,
        interp: Interpreter::with_fetch_cap(opts.settings.fetch_concurrency),
        join: JoinSet::new(),
        presenter,
        input,
        watch,
        last_fetch: Instant::now(),
        last_pr_poll: Instant::now(),
        fetch_ms: opts.settings.fetch_ms,
        progress,
        pointer,
        quit: false,
    };
    ctx.interp.set_pr_accounts(PrAccounts::new(
        EnvTokens::from_env(|name| std::env::var(name).ok()),
        Some(opts.settings.ui_store.clone()),
    ));
    ctx.interp.start_live_refresh(
        ctx.state,
        opts.settings.watch,
        &opts.refresh_seed,
        watcher,
        Instant::now(),
    );
    ctx.interp
        .schedule(ctx.state, ctx.opts, Effect::LoadRightPane, &Action::None);
    // The live refresh looks up only new or changed branches; the first snapshot
    // is all new. This is the first PR poll cycle: the next one runs one
    // poll period later.
    let lookups = Effect::LookupPullRequests {
        targets: ctx.state.due_pr_lookups(),
    };
    ctx.interp
        .schedule(ctx.state, ctx.opts, lookups, &Action::None);
    // Checkouts on their default branch get no PR lookup; their remote is
    // resolved with git only, for commit links.
    let remotes = Effect::ResolveCheckoutRemotes {
        targets: ctx.state.due_remote_lookups(),
    };
    ctx.interp
        .schedule(ctx.state, ctx.opts, remotes, &Action::None);
    // Sparkline counts run on low-priority workers after the first frame,
    // so they never hold up the first paint or user work.
    let activity = Effect::LoadActivity {
        checkouts: activity_targets(&ctx.state.snapshot, None),
    };
    ctx.interp
        .schedule(ctx.state, ctx.opts, activity, &Action::None);
    if opts.start_fetch {
        let effect = ctx.state.dispatch(Action::Fetch);
        ctx.interp
            .schedule(ctx.state, ctx.opts, effect, &Action::Fetch);
    }

    let result = drive(&mut ctx).await;
    ctx.input.shutdown();
    // Every exit path, an error included: a viewed or comment save asked
    // for just before quit (a comment saved, then `q`) still reaches disk,
    // and one that cannot is reported after the terminal is restored.
    let unsaved = flush_store_saves(
        &mut ctx.interp,
        ctx.state,
        ctx.opts,
        &mut ctx.join,
        STORE_FLUSH_GRACE,
    )
    .await;
    LoopExit { result, unsaved }
}

/// Longest time quit waits for the store saves
/// ([`flush_store_saves`]). A save is a lock, a read, and a small write;
/// this only bounds a lock another process holds for ever.
const STORE_FLUSH_GRACE: Duration = Duration::from_secs(2);

/// Run the loop until quit, an input close, or a draw error.
async fn drive(ctx: &mut LoopCtx<'_>) -> Result<(), u8> {
    while !ctx.quit {
        spawn_joinset(ctx);
        let now = Instant::now();
        let refresh_remain = ctx.interp.live_refresh_remain_ms(ctx.state, now);
        let fetch_remain =
            if ctx.fetch_ms == 0 || overlay_blocks_background_ticks(ctx.state.input_mode()) {
                u64::MAX
            } else {
                ctx.fetch_ms
                    .saturating_sub(ctx.last_fetch.elapsed().as_millis() as u64)
            };
        // Hot or calm: the period follows the PR states each loop pass.
        let pr_poll_ms = ctx.state.pr_poll_interval_ms();
        let pr_poll_remain =
            if pr_poll_ms == 0 || overlay_blocks_background_ticks(ctx.state.input_mode()) {
                u64::MAX
            } else {
                pr_poll_ms.saturating_sub(ctx.last_pr_poll.elapsed().as_millis() as u64)
            };
        let ctrl_remain = ctx.state.ctrl_c_remaining_ms(now).unwrap_or(u64::MAX);
        let status_remain = ctx.state.status_expiry_ms(now).unwrap_or(u64::MAX);
        let peek_remain = ctx.state.peek_remaining_ms(now).unwrap_or(u64::MAX);
        let search_remain = ctx.state.search_files_due_ms(now).unwrap_or(u64::MAX);
        let caps_remain = ctx.state.doctor_caps_remain_ms(now).unwrap_or(u64::MAX);
        let present_remain = ctx.presenter.remain_ms(ctx.state.next_anim_tick_ms());
        let status_hold_remain = ctx.interp.status_hold_remain_ms(now);
        let join_empty = ctx.join.is_empty();

        tokio::select! {
            event = ctx.input.rx.recv() => {
                let Some(event) = event else { break; };
                handle_input(ctx, event);
                for _ in 1..INPUT_BATCH {
                    match ctx.input.rx.try_recv() {
                        Ok(next) => handle_input(ctx, next),
                        Err(_) => break,
                    }
                }
            }
            Some(joined) = ctx.join.join_next(), if !join_empty => {
                apply_joined(&mut ctx.interp, ctx.state, ctx.opts, joined);
                if let Some(launch) = ctx.interp.take_pending_diff_launch() {
                    launch_diff(ctx, launch);
                }
                if ctx.interp.take_dirty() {
                    ctx.presenter.mark();
                }
            }
            message = next_watch_message(&mut ctx.watch) => {
                // Also under an overlay: the plan keeps it.
                ctx.interp.note_watch_message(&message, Instant::now());
            }
            _ = sleep_ms(refresh_remain) => {
                ctx.interp.live_refresh_tick(ctx.state, ctx.opts, Instant::now());
                if ctx.interp.take_dirty() {
                    ctx.presenter.mark();
                }
            }
            _ = sleep_ms(fetch_remain) => {
                ctx.last_fetch = Instant::now();
                if !overlay_blocks_background_ticks(ctx.state.input_mode()) {
                    ctx.interp
                        .background_fetch_tick(ctx.state, ctx.opts, ctx.fetch_ms, unix_now_ms());
                    if ctx.interp.take_dirty() {
                        ctx.presenter.mark();
                    }
                }
            }
            _ = sleep_ms(pr_poll_remain) => {
                ctx.last_pr_poll = Instant::now();
                if !overlay_blocks_background_ticks(ctx.state.input_mode()) {
                    ctx.interp.pr_poll_tick(ctx.state, ctx.opts, ctx.last_pr_poll);
                    if ctx.interp.take_dirty() {
                        ctx.presenter.mark();
                    }
                }
            }
            _ = sleep_ms(status_hold_remain) => {
                // A collect's held status results waited
                // `STATUS_BATCH_MAX_HOLD`: apply them before it ends.
                ctx.interp.flush_held_status_if_due(ctx.state, ctx.opts, Instant::now());
                if ctx.interp.take_dirty() {
                    ctx.presenter.mark();
                }
            }
            _ = sleep_ms(ctrl_remain) => {
                if ctx.state.expire_ctrl_c_prompt(Instant::now()) {
                    ctx.presenter.mark();
                }
            }
            _ = sleep_ms(status_remain) => {
                if ctx.state.expire_status(Instant::now()) {
                    ctx.presenter.mark();
                }
            }
            _ = sleep_ms(peek_remain) => {
                let (redraw, effect) = ctx.state.expire_peek_with_details(Instant::now());
                if redraw {
                    ctx.interp.schedule(ctx.state, ctx.opts, effect, &Action::None);
                    let _ = ctx.interp.take_dirty();
                    ctx.presenter.mark();
                }
            }
            _ = sleep_ms(search_remain) => {
                // Search-in-files debounce: the last query edit went quiet.
                if let Some(effect) = ctx.state.fire_search_files_due(Instant::now()) {
                    ctx.interp.schedule(ctx.state, ctx.opts, effect, &Action::None);
                    let _ = ctx.interp.take_dirty();
                    ctx.presenter.mark();
                }
            }
            _ = sleep_ms(present_remain) => {
                let flashing = ctx.state.has_active_flashes();
                ctx.state.prune_expired_flashes();
                if flashing && !ctx.state.has_active_flashes() {
                    // The last flash ended: one more frame clears its tint.
                    ctx.presenter.mark();
                }
                // Animation frames redraw on their own tick (spinner,
                // flash, glide); idle draws only when dirty.
                if ctx.presenter.should_draw(ctx.state.next_anim_tick_ms()) {
                    draw_frame(
                        ctx.terminal,
                        ctx.state,
                        &mut ctx.progress,
                        &mut ctx.pointer,
                        &ctx.input.caps_epoch,
                    )?;
                    ctx.presenter.painted();
                }
            }
            _ = sleep_ms(caps_remain) => {
                // The Doctor's capability query got no DA1 reply in time.
                if ctx.state.expire_doctor_caps_query(Instant::now()) {
                    ctx.presenter.mark();
                }
            }
        }
    }
    Ok(())
}

/// The next message of the file watcher. Waits for ever with no watcher or
/// after its last message. Safe to use in `select!`, as
/// [`WatchMessages::recv`] is.
async fn next_watch_message(watch: &mut Option<WatchMessages>) -> WatchMessage {
    let Some(messages) = watch else {
        return std::future::pending().await;
    };
    match messages.recv().await {
        Some(message) => message,
        // Its thread ended, also by a panic: that thread sends no reason.
        None => {
            *watch = None;
            WatchMessage::Failed("the file watcher stopped".into())
        }
    }
}

/// Finish the store saves (viewed marks, comments, the tree's share) at
/// quit, within `grace`.
///
/// The loop no longer spawns jobs, and the runtime shutdown that follows
/// waits only a short grace for running workers, so a save asked for just
/// before quit would be lost. First a running save lands (other results
/// that come back first are applied too; nothing new is spawned), so the
/// saves of one file stay in order. Then each save still asked for runs on
/// the blocking pool, outside the scheduler (its lanes may be full of git
/// work), and lands. Returns false when `grace` ran out first; the rest
/// is not saved.
///
/// A store whose last save failed (in the session or during this flush)
/// gets one more try: its changes are still in memory, and nothing else
/// would send them.
///
/// Returns the stores whose changes did not reach disk: those still
/// pending when `grace` ran out, and those whose last save failed.
/// `run_tui` prints them to stderr once the terminal is restored; the
/// status line that names a failure is never drawn again after quit.
pub(super) async fn flush_store_saves(
    interp: &mut Interpreter,
    state: &mut AppState,
    opts: &TuiOpts,
    join: &mut JobJoinSet,
    grace: Duration,
) -> Vec<UnsavedStore> {
    let deadline = tokio::time::Instant::now() + grace;
    let mut retried: Vec<StoreKind> = Vec::new();
    loop {
        for kind in StoreKind::ALL {
            if !retried.contains(&kind) && state.retry_failed_store_save(kind) {
                retried.push(kind);
            }
        }
        if !state.store_saves_pending() {
            break;
        }
        if state.store_save_in_flight() {
            match tokio::time::timeout_at(deadline, join.join_next()).await {
                Ok(Some(joined)) => apply_joined(interp, state, opts, joined),
                // Out of time, or no worker left to land it.
                Ok(None) | Err(_) => return state.unsaved_stores(Some(grace)),
            }
            continue;
        }
        let jobs: Vec<_> = StoreKind::ALL
            .into_iter()
            .filter_map(|kind| state.begin_store_save(kind))
            .collect();
        for job in jobs {
            let kind = job.kind();
            let worker = tokio::task::spawn_blocking(move || job.run());
            match tokio::time::timeout_at(deadline, worker).await {
                Ok(Ok(saved)) => state.land_store_save(saved),
                Ok(Err(err)) => {
                    state.land_store_save(StoreSaved::failed(kind, format!("panicked: {err}")));
                }
                Err(_) => return state.unsaved_stores(Some(grace)),
            }
        }
    }
    state.unsaved_stores(None)
}

/// Keep the cells a wide VS16 emoji (`❤️`) covers out of the frame diff.
///
/// Ratatui 0.30 writes such a cell again when it changed. The backend sends no
/// cursor move between two neighbour cells, but the emoji has already moved the
/// cursor two columns on a terminal that draws it wide. The blank then lands one
/// column late, and so does the rest of the row. With `skip` set, the next cell
/// gets its own cursor move, the same bytes as for any other wide character.
/// This restores the 0.29 bytes on purpose: the upstream write lands on the covered
/// cell of a terminal that draws VS16 one column wide, so such a terminal can now
/// keep the old character in that cell.
fn keep_emoji_tails_out_of_diff(buffer: &mut Buffer) {
    for i in 0..buffer.content.len() {
        let symbol = buffer.content[i].symbol();
        if symbol.contains('\u{fe0f}') {
            let width = symbol.width();
            for tail in buffer
                .content
                .iter_mut()
                .skip(i + 1)
                .take(width.saturating_sub(1))
            {
                tail.skip = true;
            }
        }
    }
}

/// Draw one frame, then paint its hyperlinks over it (OSC 8), then its
/// curly underlines (SGR 4:3 + 58), then write the batch's terminal
/// progress (OSC 9;4) and the resize-edge pointer shape (OSC 22) when they
/// changed.
///
/// The links and curls are printed again on every frame: a diff that
/// rewrites such a cell clears its link or curl, and this puts it back.
/// Link cells and curl cells never overlap (`draw` cuts link cells out of
/// the curls), so the two writers' order does not matter. A batch that
/// ends sets `batch` to `None`, so the next frame writes the clear state.
/// The pointer shape follows `hovered_resize_edge` on the layout this
/// frame recorded.
///
/// All of it is one synchronized update (DEC private mode 2026): a
/// terminal that knows the mode shows the frame whole, never half drawn.
/// A terminal resize opens the update before its clear (see
/// [`super::app::apply_terminal_resize`]); this frame closes it. Terminals
/// without the mode ignore both sequences.
///
/// When the open Doctor asks for its capability query, the frame also
/// writes [`QUERY`] ([`write_caps_query`]) and, once the bytes are
/// flushed, records the send instant that starts the query's deadline.
fn draw_frame<W: io::Write>(
    terminal: &mut Terminal<CrosstermBackend<W>>,
    state: &mut AppState,
    progress: &mut TermProgress,
    pointer: &mut TermPointer,
    caps_epoch: &AtomicU64,
) -> Result<(), u8> {
    queue!(terminal.backend_mut(), BeginSynchronizedUpdate).map_err(|_| 1u8)?;
    let completed = terminal
        .draw(|frame| {
            draw(frame, state);
            keep_emoji_tails_out_of_diff(frame.buffer_mut());
        })
        .map_err(|_| 1u8)?;
    let links = link_cells(completed.buffer, &state.layout.links);
    let curls = undercurl_cells(completed.buffer, &state.layout.undercurls);
    write_links(terminal.backend_mut(), &links).map_err(|_| 1u8)?;
    write_undercurls(terminal.backend_mut(), &curls, state.undercurl).map_err(|_| 1u8)?;
    progress
        .write_if_changed(
            terminal.backend_mut(),
            progress_for(state.remote_activity.batch.as_ref()),
        )
        .map_err(|_| 1u8)?;
    pointer
        .write_if_changed(
            terminal.backend_mut(),
            shape_for(state.hovered_resize_edge()),
        )
        .map_err(|_| 1u8)?;
    let caps_sent = write_caps_query(terminal.backend_mut(), state, caps_epoch).map_err(|_| 1u8)?;
    queue!(terminal.backend_mut(), EndSynchronizedUpdate).map_err(|_| 1u8)?;
    io::Write::flush(terminal.backend_mut()).map_err(|_| 1u8)?;
    if let Some(gen) = caps_sent {
        state.doctor_caps_query_sent(gen, Instant::now());
    }
    Ok(())
}

/// Write the Doctor's capability query [`QUERY`] when the open request
/// asks for it ([`AppState::doctor_caps_query_to_send`]). Returns that
/// request; the caller records the send instant once the bytes are
/// flushed, which makes this once per request.
///
/// First it drops the replies the reader still holds: they answer an
/// older query, or the startup background query
/// ([`super::term_bg::query_background`]), whose late DA1 reply would
/// otherwise end this query at once. Then it stores the request in
/// `caps_epoch`, so the input thread tags the replies it takes from now on
/// with it ([`forward_replies`]); the replies already forwarded carry an
/// older epoch and the loop drops them. A few escape bytes on the draw path,
/// like the OSC 8 / OSC 22 / OSC 9;4 writes: no stdin read, no wait.
fn write_caps_query<W: io::Write>(
    out: &mut W,
    state: &AppState,
    caps_epoch: &AtomicU64,
) -> io::Result<Option<u64>> {
    // Only the Unix reader parses the replies; on Windows the Doctor never
    // asks (its `Os` is Windows there), and this keeps the bytes off it too.
    if !cfg!(unix) {
        return Ok(None);
    }
    let Some(gen) = state.doctor_caps_query_to_send() else {
        return Ok(None);
    };
    drop(take_term_replies());
    caps_epoch.store(gen, Ordering::SeqCst);
    out.write_all(QUERY)?;
    Ok(Some(gen))
}

async fn sleep_ms(ms: u64) {
    if ms == u64::MAX {
        std::future::pending::<()>().await;
    } else {
        sleep(TokioDuration::from_millis(ms)).await;
    }
}

/// Handle one input event on the clock of its arrival.
///
/// The `gg` / `zz` / `gt` chord windows, the typeless CSI-u echo window,
/// and the double-click window measure from the instant the event's bytes
/// were read. A busy loop that takes two keys late must not change what
/// they mean.
///
/// A queued copy of a held nav key is dropped first unless it types text
/// in the current state ([`keep_held_nav_backlog`]): the key read before
/// it is already dispatched, so a `/` that opened the search prompt
/// counts.
///
/// Terminal replies are no input: they go to the open Doctor's capability
/// query ([`AppState::apply_doctor_term_replies`]), which drops them when
/// they do not belong to it.
fn handle_input(ctx: &mut LoopCtx<'_>, msg: InputMsg) {
    let input = match msg {
        InputMsg::Event(input) => input,
        InputMsg::Replies { epoch, replies } => {
            if ctx.state.apply_doctor_term_replies(epoch, replies) {
                ctx.presenter.mark();
            }
            return;
        }
    };
    let InputEvent {
        event: (event, origin, read_at),
        held_backlog,
    } = input;
    if held_backlog && !keep_held_nav_backlog(ctx.state, &event) {
        return;
    }
    ctx.state.begin_input(read_at);
    dispatch_input(ctx, event, origin, read_at);
    ctx.state.end_input();
}

/// Decode one input event the way the live loop does, at its arrival.
///
/// Call it between [`AppState::begin_input`] and [`AppState::end_input`].
/// `None` when the loop must not dispatch the event.
///
/// CSI-u with REPORT_EVENT_TYPES sends a Release after every Press. Do not
/// dispatch it: `dispatch` would clear `GPending`. CSI-u without event
/// types sends that release as another Press. Drop a protocol same-key
/// Press only inside the echo window so `gt` / `gT` stay tab actions and a
/// later typeless `g` still completes `gg`. A raw-byte second `g` is a new
/// tap. Pending expiry clears a stale arming `g`.
pub(crate) fn decode_input(
    state: &mut AppState,
    event: &crossterm::event::Event,
    origin: KeyStrokeOrigin,
    read_at: Instant,
) -> Option<Action> {
    state.expire_stale_g_chord();
    let input_mode = state.input_mode();
    if drop_g_chord_echo_at(&mut state.g_chord_echo, input_mode, event, origin, read_at) {
        return None;
    }
    let action = map_event(state, event);
    if ends_q_quit_arm(event, &action) {
        state.end_q_quit_arm();
    }
    Some(action)
}

/// True when `event` is another key (or a click or the wheel) than the one
/// that answers `press q again to quit`, bound or not.
///
/// `q` and Ctrl-C answer it. So does Enter on the palette Quit row, which
/// arms the same prompt while a git write runs. A key release, a key repeat,
/// a bare modifier key, and pointer motion are not a new key.
fn ends_q_quit_arm(event: &crossterm::event::Event, action: &Action) -> bool {
    use crossterm::event::{Event, KeyCode, KeyEventKind, MouseEventKind};
    let pressed = match event {
        Event::Key(key) => {
            key.kind == KeyEventKind::Press && !matches!(key.code, KeyCode::Modifier(_))
        }
        Event::Mouse(mouse) => !matches!(
            mouse.kind,
            MouseEventKind::Up(_) | MouseEventKind::Drag(_) | MouseEventKind::Moved
        ),
        _ => false,
    };
    pressed
        && !matches!(
            action,
            Action::BackOrQuit | Action::CtrlC | Action::QuickOpenSubmit
        )
}

fn dispatch_input(
    ctx: &mut LoopCtx<'_>,
    event: crossterm::event::Event,
    origin: KeyStrokeOrigin,
    read_at: Instant,
) {
    let Some(action) = decode_input(ctx.state, &event, origin, read_at) else {
        return;
    };
    if let Some(pointer) = pointer_motion(&event, &action) {
        // Any-event motion (DECSET 1003) arrives on every cell the pointer
        // crosses. Store it without dispatch: no chord reset, no status,
        // no effect. Redraw only when the hovered tab `[✗]`, icon, or
        // search option chip changes. The icon peek dwell and grace run on
        // `peek_remain`.
        if ctx.state.set_pointer(pointer) {
            ctx.presenter.mark();
        }
        return;
    }
    // Ctrl-d / Ctrl-u still dispatch `Move(±5)`; only paint glides the
    // viewport to the new top. Any other input ends a live glide.
    if is_half_page_chord(&event) && matches!(action, Action::Move(_)) {
        ctx.state.arm_scroll_glide(Instant::now());
    } else if action != Action::None {
        ctx.state.cancel_scroll_glide();
    }
    if ctx.interp.busy_for_writes() {
        let inner_action = busy_inner_action(ctx.state, &action);
        match classify_busy_dispatch(&action, inner_action.as_ref()) {
            BusyAction::Quit => {
                // A quit mid-write arms the same press-again window as Ctrl-C.
                if matches!(ctx.state.quit_while_busy(read_at), Effect::Quit) {
                    ctx.quit = true;
                }
                ctx.presenter.mark();
                return;
            }
            BusyAction::Resize { cols, rows } => {
                let _ = apply_terminal_resize(ctx.terminal, cols, rows);
                let _ = ctx.state.dispatch(Action::Resize { cols, rows });
                ctx.presenter.mark();
                return;
            }
            BusyAction::Ignore => {
                ctx.state.note_busy_drop(ctx.interp.running_write_op());
                ctx.presenter.mark();
                return;
            }
            BusyAction::Handle => {}
        }
    }
    if ctx.interp.keep_overlay_if_gitdir_busy(ctx.state, &action) {
        ctx.presenter.mark();
        return;
    }
    if let Action::Resize { cols, rows } = &action {
        let _ = apply_terminal_resize(ctx.terminal, *cols, *rows);
    }
    let mouse_before = ctx.state.mouse_enabled;
    let action_for_load = action.clone();
    let effect = ctx.state.dispatch(action);
    if ctx.state.mouse_enabled != mouse_before {
        sync_mouse_capture(ctx.state.mouse_enabled);
    }
    if matches!(effect, Effect::Quit) {
        ctx.quit = true;
        return;
    }
    ctx.interp
        .schedule(ctx.state, ctx.opts, effect, &action_for_load);
    if let Some((repo, path, line)) = ctx.interp.take_pending_edit() {
        schedule_edit(ctx, repo, path, line);
    }
    if let Some((repo, path, kind)) = ctx.interp.take_pending_diff() {
        ctx.interp.enqueue_diff_prepare(repo, path, kind, ctx.opts);
    }
    if action_triggers_graph_autoload(&action_for_load) {
        ctx.interp.maybe_queue_autoload(ctx.state);
    }
    if ctx.interp.take_dirty() {
        ctx.presenter.mark();
    }
    ctx.presenter.mark();
}

/// The action that `action` runs from `state`, for the busy check
/// ([`classify_busy_dispatch`]). `None` when it runs nothing but itself.
fn busy_inner_action(state: &AppState, action: &Action) -> Option<Action> {
    match action {
        Action::QuickOpenSubmit => state
            .command_palette()
            .and_then(|palette| palette.selected_action()),
        Action::PopoverRun => state.popover_run_action(),
        // `q` that goes back or closes a tab runs during a write.
        Action::BackOrQuit if state.q_quits() => Some(Action::Quit),
        Action::Release => state.popover_release_action(),
        // `Y` only keeps the push box open, so Handle is safe for it too.
        Action::ConfirmYes | Action::ConfirmYesClean
            if matches!(state.confirm, Some(PendingConfirm::Push { .. })) =>
        {
            Some(Action::Push)
        }
        _ => None,
    }
}

/// Pointer update for buttonless motion, or `None` for any other input.
///
/// [`Action::PointerMove`] stores the cell. The search-in-files dialog maps
/// motion to it too and keeps the pointer for its option chip hover (the
/// tab `[✗]` and icons ignore it while the dialog is open). Motion inside
/// any other overlay maps to [`Action::None`]; it clears the pointer so no
/// `[✗]` hover shows there.
fn pointer_motion(event: &crossterm::event::Event, action: &Action) -> Option<Option<(u16, u16)>> {
    match action {
        Action::PointerMove { col, row } => Some(Some((*col, *row))),
        Action::None
            if matches!(
                event,
                crossterm::event::Event::Mouse(crossterm::event::MouseEvent {
                    kind: crossterm::event::MouseEventKind::Moved,
                    ..
                })
            ) =>
        {
            Some(None)
        }
        _ => None,
    }
}

fn spawn_joinset(ctx: &mut LoopCtx<'_>) {
    let LoopCtx {
        interp,
        state,
        opts,
        join,
        ..
    } = ctx;
    interp.spawn_ready(state, opts, &mut |id, work| spawn_job(join, id, work));
    // A started remote shows its row spinner and progress at once.
    if ctx.interp.take_dirty() {
        ctx.presenter.mark();
    }
}

/// The live loop's workers: each result carries its job id, also when the
/// job panicked.
pub(super) type JobJoinSet = JoinSet<(u64, JobResult)>;

/// Put job `id` on the live `JoinSet`: `work` runs on a blocking worker,
/// and a panic in it comes back as that job's result ([`run_job`]).
pub(super) fn spawn_job(join: &mut JobJoinSet, id: u64, work: JobWork) {
    join.spawn_blocking(move || (id, run_job(work)));
}

/// Apply one `JoinSet` result to `interp`: an outcome, a panicked job
/// (its slots are released), or a worker that ended with no job id. Then
/// apply the held status results when their hold ran out
/// ([`Interpreter::flush_held_status_if_due`]).
pub(super) fn apply_joined(
    interp: &mut Interpreter,
    state: &mut AppState,
    opts: &TuiOpts,
    joined: Result<(u64, JobResult), JoinError>,
) {
    match joined {
        Ok((id, Ok(outcome))) => interp.apply(state, opts, id, outcome),
        Ok((id, Err(message))) => interp.apply_panic(state, opts, id, &message),
        Err(err) => interp.apply_lost_job(state, &err),
    }
    // A job that lands after the status hold ran out applies the held
    // results too, even while the hold timer arm waits its turn.
    interp.flush_held_status_if_due(state, opts, Instant::now());
}

fn schedule_edit(ctx: &mut LoopCtx<'_>, repo: String, path: String, line: Option<u32>) {
    let editor = resolve_editor(
        ctx.opts.config.editor.as_deref(),
        std::env::var("VISUAL").ok().as_deref(),
        std::env::var("EDITOR").ok().as_deref(),
    );
    let abs = ctx.opts.cwd.join(&repo).join(&path);
    let (cmd, args) = editor_command(&editor, &abs.to_string_lossy(), line);
    if is_detached_editor(&editor) {
        let spawned = spawn_detached_editor(&cmd, &args, &ctx.opts.cwd.join(&repo));
        ctx.state.status = match spawned {
            Ok(_) => StatusMessage::ok(format!("opened {path}")),
            Err(err) => StatusMessage::error(format!("edit failed: {cmd}: {err}")),
        };
        ctx.presenter.mark();
        return;
    }
    ctx.input.pause();
    let mouse = ctx.state.mouse_enabled;
    let result = run_blocking_editor(
        ctx.terminal,
        &mut ctx.pointer,
        &cmd,
        &args,
        &ctx.opts.cwd.join(&repo),
        mouse,
    );
    ctx.input.resume();
    match result {
        Err(err) => {
            ctx.state.status = StatusMessage::error(format!("edit failed: {err}"));
            ctx.presenter.mark();
        }
        Ok(()) => {
            ctx.state.status = StatusMessage::ok(format!("edited {path}"));
            // An Explorer inner file tab showing this file reads it again.
            if let Some(reload) = ctx.state.reload_explorer_after_edit(&repo, &path) {
                ctx.interp
                    .schedule(ctx.state, ctx.opts, reload, &Action::None);
            }
            ctx.interp.after_edit(ctx.state, repo);
            if ctx.interp.take_dirty() {
                ctx.presenter.mark();
            }
        }
    }
}

fn launch_diff(ctx: &mut LoopCtx<'_>, launch: DiffLaunch) {
    let DiffLaunch {
        repo,
        path,
        kind,
        tool,
        repo_abs,
        prepared,
    } = launch;
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(err) => {
            ctx.state.status = StatusMessage::error(format!("diff failed: {err}"));
            ctx.presenter.mark();
            return;
        }
    };
    let left = prepared.left.to_string_lossy().into_owned();
    let right = prepared.right.to_string_lossy().into_owned();
    let (cmd, args) = diff_tool_command(&tool, &left, &right);
    if is_detached_editor(&tool) {
        match Command::new(&cmd)
            .args(&args)
            .current_dir(&repo_abs)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => {
                wait_and_cleanup_in_background(child, prepared);
                ctx.state.status = StatusMessage::ok(format!("opened diff {path}"));
            }
            Err(err) => {
                cleanup_prepared(&prepared);
                ctx.state.status = StatusMessage::error(format!("diff failed: {err}"));
            }
        }
        ctx.presenter.mark();
        return;
    }
    ctx.input.pause();
    let mouse = ctx.state.mouse_enabled;
    let result = run_blocking_editor(
        ctx.terminal,
        &mut ctx.pointer,
        &cmd,
        &args,
        &repo_abs,
        mouse,
    );
    ctx.input.resume();
    cleanup_prepared(&prepared);
    match result {
        Err(err) => {
            ctx.state.status = StatusMessage::error(format!("diff failed: {err}"));
            ctx.presenter.mark();
        }
        Ok(()) => {
            ctx.state.status = StatusMessage::ok(format!("diffed {path}"));
            if matches!(kind, ExternalDiffKind::Worktree) {
                ctx.interp.after_edit(ctx.state, repo);
                if ctx.interp.take_dirty() {
                    ctx.presenter.mark();
                }
            } else {
                ctx.presenter.mark();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{app_state, repo};
    use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    /// During a git write `q` asks to quit only at the root of the Workspace
    /// tab. Elsewhere it goes back or closes the tab at once.
    #[test]
    fn q_during_a_git_write_asks_only_where_it_quits() {
        let mut state = app_state(&[repo("app", true)]);
        let classify = |state: &AppState| {
            let action = Action::BackOrQuit;
            classify_busy_dispatch(&action, busy_inner_action(state, &action).as_ref())
        };
        assert_eq!(classify(&state), BusyAction::Quit);
        state.dispatch(Action::FocusRight);
        assert_eq!(classify(&state), BusyAction::Handle);
        state.dispatch(Action::BackOrQuit);
        state.dispatch(Action::OpenPrsTab);
        assert_eq!(classify(&state), BusyAction::Handle);
    }

    /// A full input channel does not stop the input thread from acking
    /// Pause, so the loop thread pauses before an editor without a hang.
    /// The event read before the pause is sent after Resume.
    #[test]
    fn pause_is_acked_while_the_input_channel_is_full() {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<u32>(1);
        tx.try_send(0).unwrap();
        let (cmd_tx, cmd_rx) = std_mpsc::channel();
        let (ack_tx, ack_rx) = std_mpsc::channel();
        let input = thread::spawn(move || forward(&tx, 1, &cmd_rx, &ack_tx));
        cmd_tx.send(InputCmd::Pause).unwrap();
        ack_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("pause acked while the channel is full");
        assert_eq!(rx.try_recv().ok(), Some(0));
        assert!(rx.try_recv().is_err(), "held event not sent while paused");
        cmd_tx.send(InputCmd::Resume).unwrap();
        ack_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("resume acked");
        assert!(input.join().unwrap(), "forward goes on after resume");
        assert_eq!(rx.try_recv().ok(), Some(1), "held event sent after resume");
    }

    /// A watcher thread that panics sends no reason, its channel just ends.
    #[test]
    fn a_file_watcher_that_ends_without_a_word_has_failed() {
        let root = crate::testutil::unique_dir("ws-watcher-ends");
        std::fs::create_dir_all(&root).unwrap();
        let (watcher, messages) = FsWatcher::start(root.clone(), Vec::new(), 2);
        drop(watcher);
        let mut watch = Some(messages);
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                while !matches!(
                    next_watch_message(&mut watch).await,
                    WatchMessage::Failed(_)
                ) {}
            });
        assert!(watch.is_none(), "the loop stops reading the dead channel");
        let _ = std::fs::remove_dir_all(root);
    }

    fn mouse(kind: MouseEventKind) -> Event {
        Event::Mouse(MouseEvent {
            kind,
            column: 7,
            row: 0,
            modifiers: KeyModifiers::NONE,
        })
    }

    /// A presenter with the given dirty flag. Tests pass the elapsed time
    /// since the last draw explicitly, so a stalled thread cannot move it.
    fn presenter(dirty: bool) -> Presenter {
        Presenter {
            dirty,
            last_draw: Some(Instant::now()),
        }
    }

    #[test]
    fn the_first_frame_is_due_at_once_then_the_floor_applies() {
        let mut presenter = Presenter::new();
        assert!(presenter.should_draw(None));
        assert_eq!(presenter.remain_ms(None), 0);
        presenter.painted();
        assert!(!presenter.should_draw(None), "clean after the first frame");
        presenter.mark();
        assert!(
            !presenter.should_draw_after(0, None),
            "the floor holds a dirty frame back"
        );
        assert!(presenter.should_draw_after(DRAW_MIN_MS, None));
    }

    /// Bytes the backend writes, readable after the draw.
    #[derive(Clone, Default)]
    struct Sink(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);
    impl io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Text the backend prints for `next` painted over `previous`.
    fn repaint_bytes(previous: &str, next: &str) -> String {
        use ratatui::layout::Rect;
        use ratatui::style::Style;
        use ratatui::{TerminalOptions, Viewport};

        let sink = Sink::default();
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(sink.clone()),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 10, 1)),
            },
        )
        .unwrap();
        for text in [previous, next] {
            sink.0.borrow_mut().clear();
            terminal
                .draw(|frame| {
                    frame.buffer_mut().set_string(0, 0, text, Style::default());
                    keep_emoji_tails_out_of_diff(frame.buffer_mut());
                })
                .unwrap();
        }
        let bytes = sink.0.borrow();
        String::from_utf8(bytes.clone()).unwrap()
    }

    #[test]
    fn the_text_after_a_wide_emoji_gets_its_own_cursor_move() {
        let out = repaint_bytes("abcd", "❤️.t");
        assert!(out.contains("❤️\x1b[1;3H.t"), "{out:?}");
    }

    #[test]
    fn a_wide_character_without_vs16_paints_the_same_way() {
        let out = repaint_bytes("abcd", "全.t");
        assert!(out.contains("全\x1b[1;3H.t"), "{out:?}");
    }

    #[test]
    fn text_painted_over_a_wide_emoji_reaches_the_cell_it_covered() {
        let out = repaint_bytes("❤️.t", "abcd");
        assert!(out.contains("abcd"), "{out:?}");
    }

    #[test]
    fn shorter_text_painted_over_a_wide_emoji_blanks_the_cells_it_left() {
        let out = repaint_bytes("❤️.t", "a");
        assert!(out.contains("a   "), "{out:?}");
    }

    /// A frame is one synchronized update: the begin sequence is the first
    /// byte written and the end sequence the last, so a terminal never
    /// shows the frame half drawn.
    #[test]
    fn a_frame_is_one_synchronized_update() {
        use ratatui::layout::Rect;
        use ratatui::{TerminalOptions, Viewport};

        const BEGIN: &[u8] = b"\x1b[?2026h";
        const END: &[u8] = b"\x1b[?2026l";
        let mut state = crate::testutil::app_state(&[]);
        let sink = Sink::default();
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(sink.clone()),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
            },
        )
        .unwrap();
        let mut progress = TermProgress::new(true);
        let mut pointer = TermPointer::default();
        let epoch = AtomicU64::new(0);
        for _ in 0..2 {
            sink.0.borrow_mut().clear();
            draw_frame(
                &mut terminal,
                &mut state,
                &mut progress,
                &mut pointer,
                &epoch,
            )
            .unwrap();
            let out = sink.0.borrow();
            let count = |seq: &[u8]| out.windows(seq.len()).filter(|w| *w == seq).count();
            assert!(out.starts_with(BEGIN), "frame opens the update first");
            assert!(out.ends_with(END), "frame closes the update last");
            assert_eq!((count(BEGIN), count(END)), (1, 1), "one update per frame");
            assert_eq!(count(QUERY), 0, "no Doctor: no capability query");
        }
        assert_eq!(epoch.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn presenter_has_no_timer_when_clean_and_not_animating() {
        let clean = presenter(false);
        assert_eq!(clean.remain_ms_after(10_000, None), u64::MAX);
        assert_eq!(clean.remain_ms_after(0, None), u64::MAX);
        assert!(!clean.should_draw_after(10_000, None));
        let dirty = presenter(true);
        assert_eq!(
            dirty.remain_ms_after(10_000, None),
            0,
            "dirty past the floor draws now"
        );
        assert_eq!(dirty.remain_ms_after(0, None), DRAW_MIN_MS);
        assert!(dirty.should_draw_after(DRAW_MIN_MS, None));
        assert!(!dirty.should_draw_after(DRAW_MIN_MS - 1, None));
    }

    #[test]
    fn presenter_ticks_at_spinner_rate_while_animating() {
        use super::super::anim::SPINNER_FRAME_MS;
        let tick = Some(SPINNER_FRAME_MS);
        let clean = presenter(false);
        assert_eq!(
            clean.remain_ms_after(0, tick),
            SPINNER_FRAME_MS,
            "just painted: next frame one spinner tick away, not at the draw floor"
        );
        assert_eq!(clean.remain_ms_after(30, tick), SPINNER_FRAME_MS - 30);
        assert!(!clean.should_draw_after(SPINNER_FRAME_MS - 1, tick));

        assert_eq!(clean.remain_ms_after(SPINNER_FRAME_MS, tick), 0);
        assert!(
            clean.should_draw_after(SPINNER_FRAME_MS, tick),
            "one tick after the last draw"
        );
        assert!(
            !clean.should_draw_after(SPINNER_FRAME_MS, None),
            "the same clean presenter idles"
        );

        assert_eq!(
            clean.remain_ms_after(0, Some(1)),
            DRAW_MIN_MS,
            "a tick never beats the draw floor"
        );
        assert!(!clean.should_draw_after(DRAW_MIN_MS - 1, Some(1)));
        assert_eq!(
            presenter(true).remain_ms_after(0, tick),
            DRAW_MIN_MS,
            "dirty draws at the floor even while animating"
        );
    }

    #[test]
    fn pointer_motion_stores_moves_and_clears_on_overlay_motion() {
        let moved = mouse(MouseEventKind::Moved);
        assert_eq!(
            pointer_motion(&moved, &Action::PointerMove { col: 7, row: 0 }),
            Some(Some((7, 0)))
        );
        assert_eq!(
            pointer_motion(&moved, &Action::None),
            Some(None),
            "overlay motion clears the hover"
        );
        let click = mouse(MouseEventKind::Down(MouseButton::Left));
        assert_eq!(pointer_motion(&click, &Action::None), None);
        assert_eq!(
            pointer_motion(&click, &Action::Click { col: 7, row: 0 }),
            None
        );
    }

    mod quit_flush {
        use super::*;
        use crate::config::WorkspaceStatusConfig;
        use crate::snapshot::{build_workspace_snapshot, RepoSnapshot};
        use crate::testutil::{repo, unique_dir};
        use crate::tui::comments::{load_comment_store, CommentKey};
        use crate::tui::store_save::UnsavedReason;
        use crate::tui::tree::NodeKind;
        use crate::tui::ui_state_store::load_tree_share;
        use crate::tui::viewed::workspace_store_id;
        use crossterm::event::{KeyCode, KeyEvent};
        use std::path::PathBuf;

        /// Checkout `app` on branch `feature` in a fresh workspace, cursor
        /// on its checkout row (a branch comment target); the stores sit in
        /// `<root>/state`.
        fn workspace(prefix: &str) -> (PathBuf, AppState, TuiOpts) {
            let root = unique_dir(prefix);
            let cwd = root.join("ws");
            std::fs::create_dir_all(cwd.join("app")).unwrap();
            let feature = RepoSnapshot {
                branch: "feature".into(),
                ..repo("app", true)
            };
            let snapshot = build_workspace_snapshot(&[feature], &[], false, &[]);
            let mut state = AppState::with_viewed_path(
                cwd.clone(),
                snapshot.clone(),
                true,
                root.join("state/viewed.json"),
            );
            state.cursor = state
                .rows
                .iter()
                .position(|row| {
                    row.repo.as_deref() == Some("app")
                        && matches!(row.kind, NodeKind::Repo | NodeKind::Checkout)
                })
                .expect("checkout row");
            let opts = TuiOpts {
                cwd,
                snapshot,
                refresh_seed: Default::default(),
                config: WorkspaceStatusConfig::with_defaults(),
                settings: crate::settings::Settings::resolve(&Default::default(), |_| None),
                start_fetch: false,
            };
            (root, state, opts)
        }

        /// `;`, type `text` after the body already there, Enter, the way
        /// the live loop dispatches and schedules each key.
        fn save_comment(
            interp: &mut Interpreter,
            state: &mut AppState,
            opts: &TuiOpts,
            text: &str,
        ) {
            let mut actions = vec![Action::CommentStart];
            actions.extend(
                text.chars()
                    .map(|c| Action::CommentInput(KeyEvent::from(KeyCode::Char(c)))),
            );
            actions.push(Action::CommentSubmit);
            for action in actions {
                let effect = state.dispatch(action.clone());
                interp.schedule(state, opts, effect, &action);
            }
        }

        fn stored_bodies(state: &AppState) -> Vec<String> {
            load_comment_store(&state.comment_path, &workspace_store_id(&state.cwd))
                .into_iter()
                .filter(|(key, _)| matches!(key, CommentKey::Branch { .. }))
                .map(|(_, entry)| entry.body)
                .collect()
        }

        fn runtime() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("current-thread runtime")
        }

        /// A comment saved, then `q` in the same input batch: the loop
        /// never spawned the save. Quit runs it before the runtime shuts
        /// down.
        #[test]
        fn quit_saves_a_comment_whose_save_never_started() {
            let (root, mut state, opts) = workspace("ws-quit-flush");
            let mut interp = Interpreter::with_fetch_cap(4);
            save_comment(&mut interp, &mut state, &opts, "before-quit");
            assert!(
                stored_bodies(&state).is_empty(),
                "the save waits for a worker"
            );
            let mut join = JobJoinSet::new();
            let unsaved = runtime().block_on(flush_store_saves(
                &mut interp,
                &mut state,
                &opts,
                &mut join,
                Duration::from_secs(10),
            ));
            assert_eq!(unsaved, Vec::new());
            assert_eq!(stored_bodies(&state), vec!["before-quit".to_string()]);
            assert_eq!(state.status, "comment saved");
            let _ = std::fs::remove_dir_all(root);
        }

        /// `>` and then `q` in the same input batch: quit saves the share
        /// the loop never got to.
        #[test]
        fn quit_saves_a_tree_share_whose_save_never_started() {
            let (root, mut state, opts) = workspace("ws-quit-flush-share");
            state.ui_store_path = root.join("state/ui-state.json");
            state.layout.term_cols = 200;
            let mut interp = Interpreter::with_fetch_cap(4);
            let effect = state.dispatch(Action::ResizeTree(1));
            interp.schedule(&mut state, &opts, effect, &Action::ResizeTree(1));
            assert!(!state.ui_store_path.exists(), "the save waits for a worker");
            let mut join = JobJoinSet::new();
            let unsaved = runtime().block_on(flush_store_saves(
                &mut interp,
                &mut state,
                &opts,
                &mut join,
                Duration::from_secs(10),
            ));
            assert_eq!(unsaved, Vec::new());
            assert_eq!(
                load_tree_share(&state.ui_store_path, &workspace_store_id(&state.cwd)),
                Some(0.45)
            );
            let _ = std::fs::remove_dir_all(root);
        }

        /// A save runs on a worker when the comment changes again, then
        /// `q`: quit lands the running save first, then saves the change,
        /// so the file ends on the last body.
        #[test]
        fn quit_lands_the_running_save_before_the_last_change() {
            let (root, mut state, opts) = workspace("ws-quit-flush-order");
            let mut interp = Interpreter::with_fetch_cap(4);
            let rt = runtime();
            let mut join = JobJoinSet::new();
            save_comment(&mut interp, &mut state, &opts, "first");
            {
                let _enter = rt.enter();
                let mut started = 0;
                interp.spawn_ready(&mut state, &opts, &mut |id, work| {
                    started += 1;
                    spawn_job(&mut join, id, work);
                });
                assert_eq!(started, 1, "the first save runs on a worker");
            }
            save_comment(&mut interp, &mut state, &opts, "-second");
            let unsaved = rt.block_on(flush_store_saves(
                &mut interp,
                &mut state,
                &opts,
                &mut join,
                Duration::from_secs(10),
            ));
            assert_eq!(unsaved, Vec::new());
            assert_eq!(stored_bodies(&state), vec!["first-second".to_string()]);
            assert!(!state.store_saves_pending());
            let _ = std::fs::remove_dir_all(root);
        }

        /// Point the comment store under a regular file, so every save of
        /// it fails (`Not a directory`). Returns the blocking file.
        fn unwritable_comment_store(root: &std::path::Path, state: &mut AppState) -> PathBuf {
            let blocker = root.join("not-a-dir");
            std::fs::write(&blocker, "x").unwrap();
            state.comment_path = blocker.join("comments.json");
            blocker
        }

        /// A comment saved, then `q`, on a store that cannot be written:
        /// the flush (its retry included) fails, and it returns the
        /// failure so `run_tui` can print it after the screen is gone.
        #[test]
        fn quit_reports_a_comment_save_that_failed() {
            let (root, mut state, opts) = workspace("ws-quit-flush-fail");
            unwritable_comment_store(&root, &mut state);
            let mut interp = Interpreter::with_fetch_cap(4);
            save_comment(&mut interp, &mut state, &opts, "lost");
            let mut join = JobJoinSet::new();
            let unsaved = runtime().block_on(flush_store_saves(
                &mut interp,
                &mut state,
                &opts,
                &mut join,
                Duration::from_secs(10),
            ));
            assert_eq!(unsaved.len(), 1, "{unsaved:?}");
            assert_eq!(unsaved[0].kind, StoreKind::Comments);
            let UnsavedReason::Failed(err) = &unsaved[0].reason else {
                panic!("a failed save, not a timeout: {unsaved:?}");
            };
            assert!(!err.is_empty());
            assert!(
                unsaved[0].message().starts_with("comment save failed: "),
                "{}",
                unsaved[0].message()
            );
            assert!(!state.store_saves_pending());
            let _ = std::fs::remove_dir_all(root);
        }

        /// A comment save failed during the session and nothing changed
        /// since, so the loop asked for no new save. Quit tries it once
        /// more: once the disk is writable again, the comment lands.
        #[test]
        fn quit_retries_a_save_that_failed_before_quit() {
            let (root, mut state, opts) = workspace("ws-quit-flush-retry");
            let blocker = unwritable_comment_store(&root, &mut state);
            let mut interp = Interpreter::with_fetch_cap(4);
            save_comment(&mut interp, &mut state, &opts, "kept");
            state.flush_store_saves();
            assert!(
                state.status.to_string().starts_with("comment save failed"),
                "{}",
                state.status
            );
            assert!(!state.store_saves_pending(), "no retry inside the loop");
            std::fs::remove_file(&blocker).unwrap();
            let mut join = JobJoinSet::new();
            let unsaved = runtime().block_on(flush_store_saves(
                &mut interp,
                &mut state,
                &opts,
                &mut join,
                Duration::from_secs(10),
            ));
            assert_eq!(unsaved, Vec::new());
            assert_eq!(stored_bodies(&state), vec!["kept".to_string()]);
            assert_eq!(state.status, "comment saved");
            let _ = std::fs::remove_dir_all(root);
        }

        /// Another process holds the comment store lock past the grace:
        /// the flush gives up and reports the save as timed out.
        #[test]
        fn quit_reports_a_comment_save_that_timed_out() {
            use fs4::FileExt;
            let (root, mut state, opts) = workspace("ws-quit-flush-timeout");
            // Made before the lock, so a failed assert drops the lock first
            // and the runtime drop does not wait for ever on the save.
            let rt = runtime();
            std::fs::create_dir_all(root.join("state")).unwrap();
            let lock = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(root.join("state/comments.json.lock"))
                .unwrap();
            assert_eq!(state.comment_path, root.join("state/comments.json"));
            FileExt::lock(&lock).unwrap();
            let mut interp = Interpreter::with_fetch_cap(4);
            save_comment(&mut interp, &mut state, &opts, "late");
            let mut join = JobJoinSet::new();
            let grace = Duration::from_millis(200);
            let unsaved = rt.block_on(flush_store_saves(
                &mut interp,
                &mut state,
                &opts,
                &mut join,
                grace,
            ));
            assert_eq!(
                unsaved,
                vec![UnsavedStore {
                    kind: StoreKind::Comments,
                    reason: UnsavedReason::TimedOut(grace),
                }]
            );
            // Let the blocked save finish, so the runtime drop does not wait.
            FileExt::unlock(&lock).unwrap();
            drop(rt);
            let _ = std::fs::remove_dir_all(root);
        }
    }
}
