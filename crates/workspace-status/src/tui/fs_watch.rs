//! File watcher: tells the event loop which checkout changed.
//!
//! [`FsWatcher::start`] returns at once. One thread owns the system watcher
//! and does all the work: it maps each changed path to its checkouts
//! ([`map`]), drops what git ignores ([`ignored`]), and sends a
//! [`WatchMessage`]. A message the reader has not taken yet is not sent a
//! second time, so a big build leaves one message per checkout.
//!
//! macOS and Windows watch the workspace root with one recursive watch. On
//! Linux a recursive watch costs one kernel watch per folder, so there the
//! thread watches the folders that are not ignored, one by one, and adds
//! new ones as they appear. The Linux watcher is our own ([`linux`]),
//! because `notify` also reports each folder that a `git status` opens.
//!
//! What the caller cannot see from the messages, so a slow timer stays
//! useful: a tracked file that also matches an ignore rule, a repo made in
//! an ignored folder or a write through a memory map on Linux, and events
//! that Windows drops (`notify` does not report them).

mod ignored;
#[cfg(target_os = "linux")]
mod linux;
mod map;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

use ignore::gitignore::gitconfig_excludes_path;
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecursiveMode, Watcher};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

#[cfg(target_os = "linux")]
use linux::InotifyWatcher as SystemWatcher;
#[cfg(not(target_os = "linux"))]
use notify::RecommendedWatcher as SystemWatcher;

use crate::refs_stamp::{common_dir, git_dir};
use map::{Change, Checkout, CheckoutMap, Found};

/// One watch covers a whole folder tree here. Elsewhere (inotify) a watch
/// covers the entries of one folder.
const RECURSIVE: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Events that may wait for the watcher thread. Past this the events are
/// dropped for one [`WatchMessage::Rescan`], which keeps memory small.
const MAX_WAITING_EVENTS: usize = 50_000;

/// What the watcher tells the event loop.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum WatchMessage {
    /// Files or git data of this checkout changed. Holds
    /// [`WatchedCheckout::path`].
    Changed(String),
    /// A repo or a linked worktree may have appeared or gone.
    Layout,
    /// Anything may have changed: the system dropped events, or the watches
    /// were just put in place and an earlier change was not seen. The first
    /// message of a watcher that works is always this one.
    Rescan,
    /// Watching stopped or could not start, and why. The last message.
    Failed(String),
}

/// One checkout to watch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WatchedCheckout {
    /// Path relative to the workspace root, with `/`.
    pub(crate) path: String,
    /// Git dir of this checkout: absolute, or relative to the root.
    pub(crate) git_dir: PathBuf,
    /// Git dir that holds the shared refs. The same as `git_dir` unless the
    /// checkout is a linked worktree.
    pub(crate) common_dir: PathBuf,
}

impl WatchedCheckout {
    /// The checkout at `path` in the workspace at `root`, or `None` when its
    /// git dir cannot be read. Reads files, so not for the loop thread.
    pub(crate) fn read(root: &Path, path: &str) -> Option<Self> {
        let git_dir = git_dir(&root.join(path)).ok()?;
        Some(Self {
            path: path.to_string(),
            common_dir: common_dir(&git_dir).ok()?,
            git_dir,
        })
    }
}

/// A running file watcher. Dropping it stops the watching.
pub(crate) struct FsWatcher {
    inbox: Arc<Inbox>,
}

impl FsWatcher {
    /// Watch `checkouts` in the workspace at `root`. `max_depth` is the
    /// depth to which discovery looks for repos.
    ///
    /// Returns before the watches are in place: [`WatchMessage::Rescan`]
    /// says that they are, [`WatchMessage::Failed`] that they cannot be.
    pub(crate) fn start(
        root: PathBuf,
        checkouts: Vec<WatchedCheckout>,
        max_depth: u32,
    ) -> (Self, WatchMessages) {
        let (outbox, messages) = outbox();
        let inbox = Arc::new(Inbox::default());
        inbox.put(|waiting| waiting.checkouts = Some(checkouts));
        let thread_inbox = Arc::clone(&inbox);
        thread::spawn(move || {
            if let Err(reason) = watch(&root, max_depth, &thread_inbox, &outbox) {
                outbox.send(WatchMessage::Failed(reason));
            }
        });
        (Self { inbox }, messages)
    }

    /// Replace the checkout list. Each checkout that was not in the old list
    /// gets one [`WatchMessage::Changed`], for a change made before this.
    pub(crate) fn set_checkouts(&self, checkouts: Vec<WatchedCheckout>) {
        self.inbox
            .put(|waiting| waiting.checkouts = Some(checkouts));
    }

    /// Count one file even when git ignores it, in place of an earlier one.
    /// `path` is absolute, or relative to the root. `None` counts no such
    /// file.
    pub(crate) fn set_always_counted(&self, path: Option<PathBuf>) {
        self.inbox.put(|waiting| waiting.always = Some(path));
    }
}

impl Drop for FsWatcher {
    fn drop(&mut self) {
        self.inbox.put(|waiting| waiting.closed = true);
    }
}

// ---------------------------------------------------------------------------
// To the event loop
// ---------------------------------------------------------------------------

/// The messages of one watcher.
pub(crate) struct WatchMessages {
    queue: UnboundedReceiver<WatchMessage>,
    unread: Arc<Mutex<HashSet<WatchMessage>>>,
}

impl WatchMessages {
    /// The next message; `None` once the watcher stopped. Safe to use in
    /// `select!`: a dropped call loses no message.
    pub(crate) async fn recv(&mut self) -> Option<WatchMessage> {
        let message = self.queue.recv().await?;
        // Before the caller acts on it, so a later change is sent again.
        lock(&self.unread).remove(&message);
        Some(message)
    }
}

/// Sends messages, each only while no equal one is unread.
struct Outbox {
    queue: UnboundedSender<WatchMessage>,
    unread: Arc<Mutex<HashSet<WatchMessage>>>,
}

impl Outbox {
    fn send(&self, message: WatchMessage) {
        if lock(&self.unread).insert(message.clone()) {
            // An error means that nobody reads any more.
            let _ = self.queue.send(message);
        }
    }
}

/// The two ends of the way to the event loop.
fn outbox() -> (Outbox, WatchMessages) {
    let (sender, queue) = unbounded_channel();
    let unread = Arc::default();
    let outbox = Outbox {
        queue: sender,
        unread: Arc::clone(&unread),
    };
    (outbox, WatchMessages { queue, unread })
}

/// Lock `mutex`. Each holder leaves the data whole, also when it panics.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------
// To the watcher thread
// ---------------------------------------------------------------------------

/// What waits for the watcher thread.
#[derive(Default)]
struct Waiting {
    events: Vec<notify::Event>,
    /// Events were dropped.
    lost: bool,
    /// The system watcher reported an error.
    failed: Option<String>,
    /// Newest checkout list.
    checkouts: Option<Vec<WatchedCheckout>>,
    /// Newest always-counted path.
    always: Option<Option<PathBuf>>,
    /// The [`FsWatcher`] was dropped.
    closed: bool,
}

/// Work for the watcher thread, from the event loop and from the system.
/// Putting work in never waits for the thread.
#[derive(Default)]
struct Inbox {
    waiting: Mutex<Waiting>,
    filled: Condvar,
}

impl Inbox {
    /// Change what waits, and wake the watcher thread.
    fn put(&self, change: impl FnOnce(&mut Waiting)) {
        change(&mut lock(&self.waiting));
        self.filled.notify_one();
    }

    /// Put in what the system watcher reports.
    fn put_event(&self, event: notify::Result<notify::Event>) {
        match event {
            Ok(event) => self.put(|waiting| {
                if event.need_rescan() || waiting.events.len() >= MAX_WAITING_EVENTS {
                    waiting.lost = true;
                    waiting.events.clear();
                } else if !waiting.lost {
                    waiting.events.push(event);
                }
            }),
            Err(error) => self.put(|waiting| waiting.failed = Some(describe(&error))),
        }
    }

    /// Wait for work and take all of it.
    fn take(&self) -> Waiting {
        let mut waiting = self
            .filled
            .wait_while(lock(&self.waiting), |waiting| {
                waiting.events.is_empty()
                    && !waiting.lost
                    && waiting.failed.is_none()
                    && waiting.checkouts.is_none()
                    && waiting.always.is_none()
                    && !waiting.closed
            })
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *waiting)
    }
}

// ---------------------------------------------------------------------------
// The watcher thread
// ---------------------------------------------------------------------------

/// Watch until the [`FsWatcher`] is dropped. The error is the reason for
/// [`WatchMessage::Failed`].
fn watch(root: &Path, max_depth: u32, inbox: &Arc<Inbox>, outbox: &Outbox) -> Result<(), String> {
    let root = fs::canonicalize(root)
        .map_err(|error| format!("cannot open {}: {error}", root.display()))?;
    check_file_system(&root)?;
    let events = Arc::clone(inbox);
    let put_event = move |event| events.put_event(event);
    let system = SystemWatcher::new(put_event, notify::Config::default())
        .map_err(|error| describe(&error))?;
    let mut worker = Worker {
        map: CheckoutMap::new(root.clone(), max_depth, &[], None),
        names: Vec::new(),
        always: None,
        watched: HashSet::new(),
        root,
        max_depth,
        system,
    };
    let mut first = true;
    loop {
        let waiting = inbox.take();
        if waiting.closed {
            return Ok(());
        }
        for message in worker.handle(waiting, first)? {
            outbox.send(message);
        }
        first = false;
    }
}

/// State of the watcher thread.
struct Worker {
    root: PathBuf,
    max_depth: u32,
    system: SystemWatcher,
    map: CheckoutMap,
    /// [`WatchedCheckout::path`] by index in the map.
    names: Vec<String>,
    /// Real path of the always-counted file.
    always: Option<PathBuf>,
    /// Paths with a watch.
    watched: HashSet<PathBuf>,
}

impl Worker {
    /// Do the waiting work; the messages it leads to.
    ///
    /// Watches are put in place before the messages go out: a change made
    /// after the caller reacts is always seen.
    fn handle(&mut self, waiting: Waiting, first: bool) -> Result<Vec<WatchMessage>, String> {
        if let Some(reason) = waiting.failed {
            return Err(reason);
        }
        let mut found = Found::default();
        let mut rescan = waiting.lost || first;
        let mut check_watches = rescan;
        // One of the lost events can be a changed ignore file, or a replaced
        // folder whose watch is gone.
        let renew = waiting.lost;
        if renew {
            self.map.forget_rules();
        }

        if let Some(checkouts) = waiting.checkouts {
            let old: HashSet<String> = self.names.drain(..).collect();
            self.set_checkouts(checkouts)?;
            let names = self.names.iter().enumerate();
            let new = names.filter(|(_, name)| !old.contains(*name));
            found.changed.extend(new.map(|(index, _)| index));
            check_watches = true;
        }
        if let Some(path) = waiting.always {
            self.always = path.map(|path| real_file_path(&self.root.join(path)));
            self.map.set_always(self.always.clone());
            self.watch_way_to_always()?;
        }
        for event in &waiting.events {
            self.classify(event, &mut found);
        }
        // Other folders are ignored now.
        check_watches |= found.rules_changed && !RECURSIVE;
        if check_watches {
            let moved = self.check_watches(renew)?;
            // A new path restarts the one event stream of macOS, and a change
            // made meanwhile is lost.
            rescan |= moved && RECURSIVE;
        }
        self.take_in_new_folders(&mut found)?;

        let mut messages = Vec::new();
        if rescan {
            messages.push(WatchMessage::Rescan);
        }
        if found.layout {
            messages.push(WatchMessage::Layout);
        }
        // A rescan covers every checkout.
        if !rescan {
            let changed = found.changed.iter();
            messages.extend(changed.map(|&index| WatchMessage::Changed(self.names[index].clone())));
        }
        Ok(messages)
    }

    /// Build the map of a new checkout list. A checkout that is gone by now
    /// is left out: its removal was an event.
    fn set_checkouts(&mut self, checkouts: Vec<WatchedCheckout>) -> Result<(), String> {
        let resolved: Vec<Checkout> = checkouts
            .into_iter()
            .filter_map(|checkout| {
                Some(Checkout {
                    dir: fs::canonicalize(self.root.join(&checkout.path)).ok()?,
                    git_dir: fs::canonicalize(self.root.join(checkout.git_dir)).ok()?,
                    common_dir: fs::canonicalize(self.root.join(checkout.common_dir)).ok()?,
                    name: checkout.path,
                })
            })
            .collect();
        for checkout in &resolved {
            for dir in [&checkout.dir, &checkout.git_dir, &checkout.common_dir] {
                check_file_system(dir)?;
            }
        }
        self.map = CheckoutMap::new(
            self.root.clone(),
            self.max_depth,
            &resolved,
            gitconfig_excludes_path().as_deref(),
        );
        self.map.set_always(self.always.clone());
        self.names = resolved.into_iter().map(|it| it.name).collect();
        Ok(())
    }

    /// Add what one event means to `found`.
    fn classify(&mut self, event: &notify::Event, found: &mut Found) {
        let change = match event.kind {
            EventKind::Modify(ModifyKind::Name(_)) => Change::Renamed,
            EventKind::Create(_) => Change::Created,
            EventKind::Remove(_) => Change::Removed,
            _ => Change::Modified,
        };
        for path in &event.paths {
            if !RECURSIVE && self.watched.contains(path) {
                match change {
                    Change::Removed => self.unwatch(path),
                    // The watches go along with a moved folder, and would
                    // report its changes at the old path.
                    Change::Renamed => {
                        let moved = self.watched.iter().filter(|dir| dir.starts_with(path));
                        for dir in moved.cloned().collect::<Vec<_>>() {
                            self.unwatch(&dir);
                        }
                    }
                    Change::Created | Change::Modified => {}
                }
            }
            let is_dir = || match event.kind {
                EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder) => {
                    true
                }
                EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File) => false,
                // A path that is gone was most likely an ignored folder: the
                // answer is asked for only when a rule names folders only.
                _ => fs::symlink_metadata(path).map_or(true, |meta| meta.is_dir()),
            };
            self.map.classify(path, change, is_dir, found);
        }
    }

    /// Watch the new folders in `found`, and look for a repo in them: a
    /// folder can arrive with its `.git` already inside.
    fn take_in_new_folders(&mut self, found: &mut Found) -> Result<(), String> {
        let mut seen = HashSet::new();
        for path in std::mem::take(&mut found.appeared) {
            if !is_real_dir(&path) {
                continue;
            }
            if !RECURSIVE {
                // A checkout in an ignored folder came along, and is not
                // reached from `path`.
                let starts = self.map.starts().filter(|start| start.starts_with(&path));
                let mut starts: Vec<PathBuf> = starts.cloned().collect();
                if self.map.wants_dir(&path) {
                    starts.push(path.clone());
                }
                for start in starts {
                    // Renewed, because a folder that was replaced has the
                    // path of the old one, and the system dropped its
                    // watches.
                    self.watch_below(start, true, &mut seen)?;
                }
            }
            found.layout |= !found.layout && self.holds_new_repo(&path);
        }
        Ok(())
    }

    /// Whether discovery would find a repo at or below `dir` that is no
    /// known checkout.
    fn holds_new_repo(&self, dir: &Path) -> bool {
        self.map.is_reachable(dir)
            && ((dir.join(".git").exists() && !self.map.is_checkout(dir))
                || sub_dirs(dir).any(|dir| self.holds_new_repo(&dir)))
    }

    /// Make the watches match the map. `renew` sets the ones already there
    /// again. Returns whether a watch was added or removed.
    fn check_watches(&mut self, renew: bool) -> Result<bool, String> {
        let before = self.watched.clone();
        let mut seen = HashSet::new();
        let mut starts: Vec<PathBuf> = self.map.starts().cloned().collect();
        if RECURSIVE {
            let all = starts.clone();
            starts.retain(|dir| !all.iter().any(|it| it != dir && dir.starts_with(it)));
        }
        for start in starts {
            self.watch_below(start, renew, &mut seen)?;
        }
        for old in before.difference(&seen) {
            self.unwatch(old);
        }
        Ok(self.watched != before)
    }

    /// Watch `start` and, where a watch covers one folder only, the wanted
    /// folders below it. Skips what is in `seen` and adds to it.
    ///
    /// Each folder is watched before it is listed, so a folder made in
    /// between is in the list or an event.
    fn watch_below(
        &mut self,
        start: PathBuf,
        renew: bool,
        seen: &mut HashSet<PathBuf>,
    ) -> Result<(), String> {
        let mut todo = vec![start];
        while let Some(dir) = todo.pop() {
            if !seen.insert(dir.clone()) {
                continue;
            }
            if renew || !self.watched.contains(&dir) {
                self.watch_one(&dir)?;
            }
            if !RECURSIVE {
                todo.extend(sub_dirs(&dir).filter(|dir| self.map.wants_dir(dir)));
            }
        }
        Ok(())
    }

    /// Watch the ignored folders between the always-counted file and the
    /// nearest folder with a watch, where a watch covers one folder only.
    fn watch_way_to_always(&mut self) -> Result<(), String> {
        let Some(path) = self.always.clone().filter(|path| self.map.in_tree(path)) else {
            return Ok(());
        };
        if RECURSIVE {
            return Ok(());
        }
        for dir in path.ancestors().skip(1) {
            if self.watched.contains(dir) || !self.map.in_tree(dir) {
                break;
            }
            self.watch_one(dir)?;
        }
        Ok(())
    }

    /// Put one watch on `dir`. A folder that is gone or that the user may
    /// not read is skipped, as git skips it; the root is not.
    fn watch_one(&mut self, dir: &Path) -> Result<(), String> {
        let mode = if RECURSIVE {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        match self.system.watch(dir, mode) {
            Ok(()) => {
                self.watched.insert(dir.to_path_buf());
                Ok(())
            }
            Err(error) if dir != self.root && is_skippable(&error) => Ok(()),
            Err(error) => Err(describe(&error)),
        }
    }

    /// Take the watch on `dir` away.
    fn unwatch(&mut self, dir: &Path) {
        // An error means that the folder, and with it the watch, is gone.
        let _ = self.system.unwatch(dir);
        self.watched.remove(dir);
    }
}

/// Whether a watch failed because of its folder, not because of the system.
fn is_skippable(error: &notify::Error) -> bool {
    match &error.kind {
        notify::ErrorKind::PathNotFound => true,
        notify::ErrorKind::Io(error) => matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
        ),
        _ => false,
    }
}

/// `error` as the reason of a [`WatchMessage::Failed`].
fn describe(error: &notify::Error) -> String {
    match error.kind {
        notify::ErrorKind::MaxFilesWatch => {
            "the system limit of file watches is reached (fs.inotify.max_user_watches)".to_string()
        }
        _ => format!("file watcher error: {error}"),
    }
}

/// Whether `path` is a folder, and no symlink to one.
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// The folders directly in `dir`, without symlinks. None when `dir` cannot
/// be read: it is gone, or the user may not.
fn sub_dirs(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
}

/// `path` with the symlinks in its folder resolved. The file itself can be
/// missing, or be a symlink that gets replaced.
fn real_file_path(path: &Path) -> PathBuf {
    match (path.parent().map(fs::canonicalize), path.file_name()) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => path.to_path_buf(),
    }
}

// ---------------------------------------------------------------------------
// File systems without events
// ---------------------------------------------------------------------------

/// Fail when the file system of `path` does not report the changes another
/// machine or the host makes. A `path` that cannot be read passes: the watch
/// on it says why.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn check_file_system(path: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;

    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return Ok(());
    };
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `c_path` is a NUL-terminated string and `stat` is writable
    // memory of the right size; both live through the call.
    if unsafe { libc::statfs(c_path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Ok(());
    }
    // SAFETY: `statfs` returned 0, so it filled `stat`.
    let stat = unsafe { stat.assume_init() };
    match silent_file_system(&stat) {
        Some(name) => Err(format!(
            "{} is on {name}, which does not report file changes",
            path.display()
        )),
        None => Ok(()),
    }
}

/// `ReadDirectoryChangesW` also works on network drives.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn check_file_system(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Name of the file system in `stat` when it does not report every change.
#[cfg(target_os = "linux")]
fn silent_file_system(stat: &libc::statfs) -> Option<&'static str> {
    // The type of `f_type` differs per target; every magic number is 32 bit.
    match stat.f_type as u32 {
        0x0102_1997 => Some("a 9p file system"),
        0x6969 => Some("an NFS file system"),
        0x517b | 0xff53_4d42 | 0xfe53_4d42 => Some("an SMB file system"),
        0x6573_5546 => Some("a FUSE file system"),
        _ => None,
    }
}

/// Name of the file system in `stat` when it does not report every change.
#[cfg(target_os = "macos")]
fn silent_file_system(stat: &libc::statfs) -> Option<&'static str> {
    (stat.f_flags & libc::MNT_LOCAL as u32 == 0).then_some("a network file system")
}

#[cfg(test)]
mod tests;
