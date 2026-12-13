//! The system watcher on Linux: inotify, for changes only.
//!
//! `notify` also asks for every open of a watched folder. `git status` opens
//! each folder that is not ignored, so with many folders the events of our
//! own status fill the kernel queue. The kernel then reports lost events, and
//! the answer to those is one more status, without an end.

use std::collections::HashMap;
use std::io::{self, PipeReader, PipeWriter};
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use inotify::{EventMask, Inotify, WatchDescriptor, WatchMask, Watches};
use notify::event::{
    CreateKind, DataChange, Flag, MetadataKind, ModifyKind, RemoveKind, RenameMode,
};
use notify::{
    Config, Error, ErrorKind, Event, EventHandler, EventKind, RecursiveMode, Result, Watcher,
    WatcherKind,
};

use super::lock;

/// What a watch reports. `CLOSE_WRITE` is left out: each write is a `MODIFY`
/// already, and only a write through a memory map is not.
const CHANGES: WatchMask = WatchMask::CREATE
    .union(WatchMask::DELETE)
    .union(WatchMask::DELETE_SELF)
    .union(WatchMask::MODIFY)
    .union(WatchMask::ATTRIB)
    .union(WatchMask::MOVED_FROM)
    .union(WatchMask::MOVED_TO)
    .union(WatchMask::MOVE_SELF);

/// Room for many events; one event takes less than 300 bytes.
const BUFFER_SIZE: usize = 64 * 1024;

/// The folder of each watch, as the reader thread names it in an event.
type Folders = Arc<Mutex<HashMap<WatchDescriptor, PathBuf>>>;

/// Watches single folders with inotify.
///
/// One thread reads the events. It ends when this is dropped, also while it
/// waits for an event.
pub(super) struct InotifyWatcher {
    watches: Watches,
    /// The same pairs as `folders`, by path.
    by_path: HashMap<PathBuf, WatchDescriptor>,
    folders: Folders,
    /// Never written to: closing it ends the reader thread.
    _running: PipeWriter,
}

impl Watcher for InotifyWatcher {
    fn new<F: EventHandler>(handler: F, _config: Config) -> Result<Self> {
        let inotify = Inotify::init()?;
        let (stopped, running) = io::pipe()?;
        let folders = Folders::default();
        let watcher = Self {
            watches: inotify.watches(),
            by_path: HashMap::new(),
            folders: Arc::clone(&folders),
            _running: running,
        };
        thread::spawn(move || read_events(inotify, &stopped, &folders, handler));
        Ok(watcher)
    }

    /// Watch the entries of the folder `path`; the mode is always
    /// non-recursive. A folder that has a watch keeps it, under this path.
    fn watch(&mut self, path: &Path, _mode: RecursiveMode) -> Result<()> {
        // Held over both steps, so the reader thread knows the folder of the
        // first event.
        let mut folders = lock(&self.folders);
        let watch = self.watches.add(path, CHANGES).map_err(|error| {
            if error.raw_os_error() == Some(libc::ENOSPC) {
                Error::new(ErrorKind::MaxFilesWatch)
            } else {
                Error::io(error)
            }
        })?;
        if let Some(old_path) = folders.insert(watch.clone(), path.to_path_buf()) {
            // The folder was moved here. The end of its old path must not
            // take this watch away.
            self.by_path.remove(&old_path);
        }
        let old = self.by_path.insert(path.to_path_buf(), watch.clone());
        if let Some(old) = old.filter(|old| *old != watch) {
            // Another folder had this path. An error means that it is gone.
            folders.remove(&old);
            let _ = self.watches.remove(old);
        }
        Ok(())
    }

    fn unwatch(&mut self, path: &Path) -> Result<()> {
        let watch = self
            .by_path
            .remove(path)
            .ok_or_else(Error::watch_not_found)?;
        lock(&self.folders).remove(&watch);
        Ok(self.watches.remove(watch)?)
    }

    fn kind() -> WatcherKind {
        WatcherKind::Inotify
    }
}

/// Give every event to `handler`, until the other end of `stopped` is closed
/// or the system fails.
fn read_events(
    mut inotify: Inotify,
    stopped: &PipeReader,
    folders: &Folders,
    mut handler: impl EventHandler,
) {
    let mut buffer = vec![0; BUFFER_SIZE];
    loop {
        match wait_for_event(inotify.as_raw_fd(), stopped.as_raw_fd()) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => return handler.handle_event(Err(Error::io(error))),
        }
        let events = match inotify.read_events(&mut buffer) {
            Ok(events) => events,
            Err(error) => return handler.handle_event(Err(Error::io(error))),
        };
        for event in events {
            if event.mask.contains(EventMask::Q_OVERFLOW) {
                handler.handle_event(Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan)));
                continue;
            }
            if event.mask.contains(EventMask::IGNORED) {
                // The last event of a watch.
                lock(folders).remove(&event.wd);
                continue;
            }
            // None for an event from before the watch was taken away.
            let path = lock(folders).get(&event.wd).map(|dir| match event.name {
                Some(name) => dir.join(name),
                None => dir.clone(),
            });
            if let (Some(path), Some(kind)) = (path, kind_of(event.mask)) {
                handler.handle_event(Ok(Event::new(kind).add_path(path)));
            }
        }
    }
}

/// Wait until `inotify` has an event (true) or `stopped` is closed (false).
fn wait_for_event(inotify: RawFd, stopped: RawFd) -> io::Result<bool> {
    let mut fds = [inotify, stopped].map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    loop {
        // SAFETY: `fds` is a live array of two `pollfd`, the count passed.
        // `poll` only writes `revents` in them.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } >= 0 {
            return Ok(fds[1].revents == 0);
        }
        let error = io::Error::last_os_error();
        // A signal, such as the one for a new terminal size.
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// What an event with `mask` says about its path. Only folders have a watch,
/// so an event about the watched path itself is about a folder.
fn kind_of(mask: EventMask) -> Option<EventKind> {
    let is_dir = mask.contains(EventMask::ISDIR);
    let has = |any: EventMask| mask.intersects(any);
    Some(if has(EventMask::CREATE) {
        EventKind::Create(if is_dir {
            CreateKind::Folder
        } else {
            CreateKind::File
        })
    } else if has(EventMask::DELETE_SELF) || (is_dir && has(EventMask::DELETE)) {
        EventKind::Remove(RemoveKind::Folder)
    } else if has(EventMask::DELETE) {
        EventKind::Remove(RemoveKind::File)
    } else if has(EventMask::MOVED_FROM | EventMask::MOVE_SELF) {
        EventKind::Modify(ModifyKind::Name(RenameMode::From))
    } else if has(EventMask::MOVED_TO) {
        EventKind::Modify(ModifyKind::Name(RenameMode::To))
    } else if has(EventMask::MODIFY) {
        EventKind::Modify(ModifyKind::Data(DataChange::Any))
    } else if has(EventMask::ATTRIB) {
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any))
    } else {
        return None;
    })
}
