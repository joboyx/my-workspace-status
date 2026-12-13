//! Tests of the path rules with no watcher, then of the running watcher.

use std::time::Duration;

use super::*;
use crate::testutil::{commit, git, init_repo, unique_dir};

// ---------------------------------------------------------------------------
// Path rules
// ---------------------------------------------------------------------------

/// Write `text` to `root/rel`, with the folders above it.
fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A map over `app`, its linked worktree `app/.worktrees/feat`, and the repo
/// `app/vendor/lib` inside `app`. Discovery looks three folders deep.
struct Rules {
    root: PathBuf,
    map: CheckoutMap,
}

const NAMES: [&str; 3] = ["app", "app/.worktrees/feat", "app/vendor/lib"];

impl Rules {
    fn new() -> Self {
        let root = unique_dir("ws-fs-watch-rules");
        write(
            &root,
            "app/.gitignore",
            "target/\n/.worktrees/\n*.tmp\n!keep.tmp\n",
        );
        write(&root, "app/sub/.gitignore", "gen\n");
        write(&root, "app/.git/info/exclude", "private/\n");
        write(&root, "global-excludes", ".cache/\n");
        let git_dirs = ["app/.git", "app/.git/worktrees/feat", "app/vendor/lib/.git"];
        let common_dirs = ["app/.git", "app/.git", "app/vendor/lib/.git"];
        let checkouts: Vec<Checkout> = (0..NAMES.len())
            .map(|index| Checkout {
                name: NAMES[index].to_string(),
                dir: root.join(NAMES[index]),
                git_dir: root.join(git_dirs[index]),
                common_dir: root.join(common_dirs[index]),
            })
            .collect();
        let excludes = root.join("global-excludes");
        let map = CheckoutMap::new(root.clone(), 3, &checkouts, Some(&excludes));
        Self { root, map }
    }

    /// What `change` of `path` says: checkout names, then `layout`. A `/` at
    /// the end marks a folder.
    fn says(&mut self, path: &str, change: Change) -> Vec<&'static str> {
        let mut found = Found::default();
        let is_dir = || path.ends_with('/');
        let real = self.root.join(path.trim_end_matches('/'));
        self.map.classify(&real, change, is_dir, &mut found);
        let mut says: Vec<&str> = found.changed.iter().map(|&index| NAMES[index]).collect();
        says.extend(found.layout.then_some("layout"));
        says
    }
}

impl Drop for Rules {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_path_maps_to_the_checkouts_it_touches() {
    use Change::{Created, Modified, Removed, Renamed};
    const APP: &str = "app";
    const FEAT: &str = "app/.worktrees/feat";
    const LIB: &str = "app/vendor/lib";
    let none: &[&str] = &[];
    let table: &[(&str, Change, &[&str])] = &[
        // Working trees: the deepest checkout.
        ("app/src/main.rs", Modified, &[APP]),
        ("app/src/main.rs", Removed, &[APP]),
        ("app/vendor/other.txt", Created, &[APP]),
        ("app/vendor/lib/a.txt", Modified, &[LIB]),
        ("app/.worktrees/feat/a.txt", Modified, &[FEAT]),
        ("notes.txt", Created, none),
        ("other/a.txt", Modified, none),
        // Git data of one checkout.
        ("app/.git/HEAD", Renamed, &[APP]),
        ("app/.git/index", Renamed, &[APP]),
        ("app/.git/rebase-merge/done", Created, &[APP]),
        ("app/.git/worktrees/feat/HEAD", Renamed, &[FEAT]),
        ("app/.git/worktrees/feat/index", Modified, &[FEAT]),
        ("app/vendor/lib/.git/HEAD", Renamed, &[LIB]),
        // Git data that every checkout of the repo reads.
        ("app/.git/refs/heads/main", Renamed, &[APP, FEAT]),
        ("app/.git/refs/heads/objects/x", Created, &[APP, FEAT]),
        ("app/.git/refs/remotes/origin/main", Removed, &[APP, FEAT]),
        ("app/.git/packed-refs", Renamed, &[APP, FEAT]),
        ("app/.git/config", Renamed, &[APP, FEAT]),
        ("app/.git/reftable/tables.list", Renamed, &[APP, FEAT]),
        ("app/.git/logs/refs/stash", Renamed, &[APP, FEAT]),
        ("app/vendor/lib/.git/refs/heads/main", Renamed, &[LIB]),
        // Noise in the git dir.
        ("app/.git/index.lock", Created, none),
        ("app/.git/refs/heads/main.lock", Created, none),
        ("app/.git/objects/ab/cdef", Created, none),
        ("app/.git/modules/sub/objects/ab/cdef", Created, none),
        ("app/.git/logs/HEAD", Modified, none),
        ("app/.git/worktrees/feat/logs/HEAD", Modified, none),
        ("app/.git/hooks/pre-commit", Created, none),
        ("app/.git/fsmonitor--daemon/cookies/1", Created, none),
        ("app/.git/fsmonitor--daemon.ipc", Created, none),
        ("app/.git/gc.pid", Created, none),
        ("app/.git/COMMIT_EDITMSG", Modified, none),
        // A linked worktree outside the workspace is no checkout here.
        ("app/.git/worktrees/elsewhere/index", Renamed, none),
        // Repos and worktrees that come and go.
        ("app/.git/worktrees/", Created, &["layout"]),
        ("app/.git/worktrees/new/", Created, &["layout"]),
        ("app/.git/worktrees/new/gitdir", Created, &["layout"]),
        ("app/.git/worktrees/feat/", Removed, &["layout"]),
        ("new/.git/", Created, &["layout"]),
        ("a/b/new/.git/", Created, &["layout"]),
        ("a/b/c/too-deep/.git/", Created, none),
        (".hidden/new/.git/", Created, none),
        ("app/.git/", Removed, &["layout"]),
        ("app/.worktrees/feat/.git", Removed, &["layout"]),
        ("app/.git/", Modified, none),
        ("app/", Removed, &["layout"]),
        ("app/", Created, &["layout"]),
        ("app/.worktrees/", Created, &["layout"]),
        ("app/vendor/", Renamed, &["layout"]),
        ("app/vendor/lib/", Renamed, &["layout"]),
        // Inside a repo that discovery did not list.
        ("app/deep/er/repo/.git/index", Renamed, none),
        ("app/deep/er/repo/a.txt", Modified, &[APP]),
        // Ignored paths.
        ("app/target/", Created, none),
        ("app/target/debug/build/x.o", Created, none),
        ("app/src/target/x", Created, none),
        ("app/target", Created, &[APP]),
        ("app/a.tmp", Modified, none),
        ("app/keep.tmp", Modified, &[APP]),
        ("app/target/keep.tmp", Modified, none),
        ("app/sub/gen/x", Created, none),
        ("app/gen/x", Created, &[APP]),
        ("app/private/x", Created, none),
        ("app/.cache/x", Created, none),
        ("app/.worktrees/scratch/x", Created, none),
        // The rules of `app` end where another checkout starts.
        ("app/vendor/lib/a.tmp", Modified, &[LIB]),
        // The shared `info/exclude` also holds in the linked worktree.
        ("app/.worktrees/feat/private/x", Created, none),
    ];
    let mut rules = Rules::new();
    for (path, change, expected) in table {
        assert_eq!(rules.says(path, *change), *expected, "{change:?} {path}");
    }
}

#[test]
fn a_changed_ignore_file_counts_and_its_new_rules_apply() {
    let mut rules = Rules::new();
    assert!(rules.says("app/target/x", Change::Created).is_empty());

    write(&rules.root, "app/.gitignore", "docs/\n");
    assert_eq!(rules.says("app/.gitignore", Change::Modified), ["app"]);
    assert_eq!(rules.says("app/target/x", Change::Created), ["app"]);
    assert!(rules.says("app/docs/x", Change::Created).is_empty());

    write(&rules.root, "app/.git/info/exclude", "src/\n");
    assert_eq!(
        rules.says("app/.git/info/exclude", Change::Modified),
        ["app", "app/.worktrees/feat"]
    );
    assert!(rules.says("app/src/x", Change::Created).is_empty());
    assert_eq!(rules.says("app/private/x", Change::Created), ["app"]);

    // An ignore file in an ignored folder has no say.
    write(&rules.root, "app/docs/.gitignore", "!*\n");
    assert!(rules
        .says("app/docs/.gitignore", Change::Created)
        .is_empty());
}

#[test]
fn a_replaced_checkout_brings_its_own_ignore_rules() {
    let mut rules = Rules::new();
    assert!(rules.says("app/target/x", Change::Created).is_empty());

    write(&rules.root, "app/.gitignore", "docs/\n");
    assert_eq!(rules.says("app/", Change::Renamed), ["layout"]);
    assert_eq!(rules.says("app/target/x", Change::Created), ["app"]);
}

#[test]
fn the_always_counted_file_counts_in_an_ignored_folder() {
    let mut rules = Rules::new();
    let open = rules.root.join("app/target/out/report.txt");
    rules.map.set_always(Some(open));
    let report = "app/target/out/report.txt";
    assert_eq!(rules.says(report, Change::Modified), ["app"]);
    assert_eq!(rules.says("app/target/", Change::Removed), ["app"]);
    assert!(rules
        .says("app/target/out/other.txt", Change::Modified)
        .is_empty());

    rules.map.set_always(None);
    assert!(rules.says(report, Change::Modified).is_empty());
}

/// Where a watch covers one folder only, these folders get one.
#[test]
fn only_folders_that_can_matter_are_wanted() {
    let mut rules = Rules::new();
    let table = [
        ("app", true),
        ("app/src", true),
        ("app/target", false),
        ("app/sub/gen", false),
        ("app/.git", true),
        ("app/.git/refs/heads", true),
        ("app/.git/objects", false),
        ("app/.git/logs/refs", true),
        ("app/.git/logs/refs/heads", false),
        ("app/.git/worktrees/elsewhere", true),
        ("app/.git/worktrees/elsewhere/logs", false),
        ("app/deep/repo/.git", false),
        ("a/b/c", true),
        ("a/b/c/d", false),
        (".hidden", false),
    ];
    for (dir, wanted) in table {
        assert_eq!(rules.map.wants_dir(&rules.root.join(dir)), wanted, "{dir}");
    }
}

// ---------------------------------------------------------------------------
// Way to the event loop
// ---------------------------------------------------------------------------

/// A runtime like the one of the event loop.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
}

#[test]
fn an_unread_message_is_not_sent_twice() {
    let (outbox, mut messages) = outbox();
    let app = || WatchMessage::Changed("app".into());
    let lib = || WatchMessage::Changed("lib".into());
    for message in [app(), app(), lib(), app()] {
        outbox.send(message);
    }
    runtime().block_on(async {
        assert_eq!(messages.recv().await, Some(app()));
        // `app` was read, so a new change counts again.
        outbox.send(app());
        outbox.send(lib());
        drop(outbox);
        assert_eq!(messages.recv().await, Some(lib()));
        assert_eq!(messages.recv().await, Some(app()));
        assert_eq!(messages.recv().await, None);
    });
}

#[test]
fn too_many_waiting_events_become_one_lost_mark() {
    let inbox = Inbox::default();
    let event = || Ok(notify::Event::new(EventKind::Any));
    for _ in 0..MAX_WAITING_EVENTS {
        inbox.put_event(event());
    }
    let waiting = inbox.take();
    assert!(!waiting.lost && waiting.events.len() == MAX_WAITING_EVENTS);
    for _ in 0..=MAX_WAITING_EVENTS {
        inbox.put_event(event());
    }
    let waiting = inbox.take();
    assert!(waiting.lost && waiting.events.is_empty());
}

// ---------------------------------------------------------------------------
// Running watcher
// ---------------------------------------------------------------------------

/// How long a message may take on a busy CI host.
const DEADLINE: Duration = Duration::from_secs(60);

/// A watched workspace of real repos: `app`, plus `mark-1` and `mark-2`
/// that only [`Live::sync`] writes to.
struct Live {
    root: PathBuf,
    runtime: tokio::runtime::Runtime,
    watcher: FsWatcher,
    messages: WatchMessages,
}

/// The main checkout at `path`.
fn main_checkout(path: &str) -> WatchedCheckout {
    let git_dir = Path::new(path).join(".git");
    WatchedCheckout {
        path: path.into(),
        common_dir: git_dir.clone(),
        git_dir,
    }
}

/// The linked worktree `path` of `app`, which git calls `name`.
fn linked_checkout(path: &str, name: &str) -> WatchedCheckout {
    WatchedCheckout {
        path: path.into(),
        git_dir: ["app", ".git", "worktrees", name].iter().collect(),
        common_dir: Path::new("app").join(".git"),
    }
}

fn changed(path: &str) -> WatchMessage {
    WatchMessage::Changed(path.into())
}

impl Live {
    /// Start on a workspace where `prepare` ran after the repos were made.
    /// `more` are checkouts besides the three repos. Returns once the
    /// watches are in place and the events of the setup went by.
    fn start(prepare: impl FnOnce(&Path), more: &[WatchedCheckout]) -> Self {
        let root = unique_dir("ws-fs-watch-live");
        for name in ["app", "mark-1", "mark-2"] {
            init_repo(&root.join(name));
        }
        prepare(&root);
        let (watcher, messages) = FsWatcher::start(root.clone(), Self::checkouts(more), 3);
        let mut live = Self {
            root,
            runtime: runtime(),
            watcher,
            messages,
        };
        assert_eq!(live.next(), WatchMessage::Rescan);
        live.sync("mark-1");
        live
    }

    fn checkouts(more: &[WatchedCheckout]) -> Vec<WatchedCheckout> {
        let mut all = ["app", "mark-1", "mark-2"].map(main_checkout).to_vec();
        all.extend_from_slice(more);
        all
    }

    fn next(&mut self) -> WatchMessage {
        let next = self.messages.recv();
        self.runtime
            .block_on(async { tokio::time::timeout(DEADLINE, next).await })
            .expect("a message before the deadline")
            .expect("the watcher runs")
    }

    /// Read up to `message`; the messages before it.
    fn until(&mut self, message: &WatchMessage) -> Vec<WatchMessage> {
        let mut before = Vec::new();
        loop {
            let next = self.next();
            if next == *message {
                return before;
            }
            before.push(next);
        }
    }

    /// Edit the repo `mark` and wait for it: every earlier change was
    /// handled by then. Returns the messages of those changes.
    fn sync(&mut self, mark: &str) -> Vec<WatchMessage> {
        write(&self.root, &format!("{mark}/mark.txt"), "mark");
        self.until(&changed(mark))
    }

    /// Read every message of the changes so far. After the first mark they
    /// were all handled, and after the second they were all read.
    fn settle(&mut self) {
        self.sync("mark-1");
        self.sync("mark-2");
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn an_edit_is_seen_also_in_a_new_folder() {
    let mut live = Live::start(|_| {}, &[]);
    write(&live.root, "app/README.md", "edited\n");
    live.until(&changed("app"));

    fs::create_dir_all(live.root.join("app/new/deep")).unwrap();
    live.sync("mark-2");
    write(&live.root, "app/new/deep/a.txt", "a\n");
    live.until(&changed("app"));
}

#[test]
fn a_commit_is_seen_by_every_checkout_of_the_repo() {
    let mut live = Live::start(
        |root| git(&root.join("app"), &["worktree", "add", "-q", "../feat"]),
        &[linked_checkout("feat", "feat")],
    );
    commit(&live.root.join("app"), "a.txt");
    let mut seen = live.until(&changed("feat"));
    commit(&live.root.join("feat"), "b.txt");
    seen.extend(live.until(&changed("app")));
    seen.extend(live.sync("mark-2"));
    assert!(!seen.contains(&WatchMessage::Layout), "{seen:?}");
}

#[test]
fn an_ignored_folder_is_silent_until_the_rules_change() {
    let mut live = Live::start(
        |root| {
            write(root, "app/.gitignore", "target/\n");
            write(root, "app/target/old.o", "o\n");
        },
        &[],
    );
    write(&live.root, "app/target/old.o", "changed\n");
    write(&live.root, "app/target/debug/new.o", "o\n");
    let before = live.sync("mark-2");
    assert!(!before.contains(&changed("app")), "{before:?}");

    write(&live.root, "app/.gitignore", "\n");
    live.until(&changed("app"));
    write(&live.root, "app/target/debug/new.o", "changed\n");
    live.until(&changed("app"));
}

#[test]
fn the_always_counted_file_is_seen_in_an_ignored_folder() {
    let mut live = Live::start(
        |root| {
            write(root, "app/.gitignore", "target/\n");
            write(root, "app/target/out/report.txt", "1\n");
        },
        &[],
    );
    let report = "app/target/out/report.txt";
    live.watcher.set_always_counted(Some(report.into()));
    live.sync("mark-2");
    write(&live.root, report, "2\n");
    live.until(&changed("app"));
}

#[test]
fn a_new_repo_changes_the_layout() {
    let mut live = Live::start(|_| {}, &[]);
    init_repo(&live.root.join("group/new"));
    live.until(&WatchMessage::Layout);
}

#[test]
fn a_repo_moved_in_or_away_changes_the_layout() {
    let outside = unique_dir("ws-fs-watch-outside");
    init_repo(&outside.join("group/moved"));
    let mut live = Live::start(|_| {}, &[]);
    fs::rename(outside.join("group"), live.root.join("group")).unwrap();
    live.until(&WatchMessage::Layout);
    live.sync("mark-2");

    fs::rename(live.root.join("app"), outside.join("app")).unwrap();
    live.until(&WatchMessage::Layout);
    let _ = fs::remove_dir_all(outside);
}

/// On Linux the watches go along with a moved folder.
#[test]
fn a_folder_moved_out_of_a_checkout_is_silent() {
    let outside = unique_dir("ws-fs-watch-outside");
    fs::create_dir_all(&outside).unwrap();
    let mut live = Live::start(|root| write(root, "app/sub/deep/a.txt", "a\n"), &[]);
    fs::rename(live.root.join("app/sub"), outside.join("sub")).unwrap();
    live.until(&changed("app"));
    live.settle();

    write(&outside, "sub/deep/a.txt", "edited\n");
    let before = live.sync("mark-1");
    assert!(!before.contains(&changed("app")), "{before:?}");
    let _ = fs::remove_dir_all(outside);
}

/// The checkout list stays the same in the tests of a replaced checkout.
#[test]
fn a_checkout_moved_away_and_back_is_still_watched() {
    let feat = "app/.worktrees/feat";
    let mut live = Live::start(
        |root| {
            write(root, "app/.gitignore", "/.worktrees/\n");
            let add = ["worktree", "add", "-q", ".worktrees/feat"];
            git(&root.join("app"), &add);
        },
        &[linked_checkout(feat, "feat")],
    );
    let (app, away) = (live.root.join("app"), live.root.join("away"));
    fs::rename(&app, &away).unwrap();
    fs::rename(&away, &app).unwrap();
    live.until(&WatchMessage::Layout);
    live.settle();

    write(&live.root, "app/README.md", "edited\n");
    live.until(&changed("app"));
    write(&live.root, "app/.worktrees/feat/README.md", "edited\n");
    live.until(&changed(feat));
}

#[test]
fn a_new_repo_in_place_of_a_checkout_is_watched() {
    let mut live = Live::start(|_| {}, &[]);
    let app = live.root.join("app");
    fs::remove_dir_all(&app).unwrap();
    live.until(&WatchMessage::Layout);
    live.settle();

    init_repo(&app);
    live.until(&WatchMessage::Layout);
    live.settle();
    git(&app, &["commit", "-q", "--allow-empty", "-m", "empty"]);
    live.until(&changed("app"));
    live.settle();
    write(&live.root, "app/README.md", "edited\n");
    live.until(&changed("app"));
}

#[test]
fn a_new_linked_worktree_is_watched_once_it_is_listed() {
    let mut live = Live::start(|root| write(root, "app/.gitignore", "/.worktrees/\n"), &[]);
    let path = "app/.worktrees/feat";
    git(
        &live.root.join("app"),
        &["worktree", "add", "-q", ".worktrees/feat"],
    );
    live.until(&WatchMessage::Layout);

    let more = [linked_checkout(path, "feat")];
    live.watcher.set_checkouts(Live::checkouts(&more));
    live.until(&changed(path));
    live.sync("mark-2");
    write(&live.root, "app/.worktrees/feat/a.txt", "a\n");
    live.until(&changed(path));
}

#[test]
fn a_root_that_cannot_be_opened_fails_and_ends_the_messages() {
    let root = unique_dir("ws-fs-watch-missing");
    let (_watcher, mut messages) = FsWatcher::start(root, Vec::new(), 3);
    runtime().block_on(async {
        let first = messages.recv().await;
        assert!(matches!(first, Some(WatchMessage::Failed(_))), "{first:?}");
        assert_eq!(messages.recv().await, None);
    });
}

/// A `git status` opens every folder. Were each open an event, the status
/// after a message would lead to lost events, and those to the next status.
#[cfg(target_os = "linux")]
#[test]
fn opening_watched_folders_and_files_is_no_event() {
    let root = unique_dir("ws-fs-watch-open");
    let dirs: Vec<PathBuf> = (0..100).map(|n| root.join(format!("d{n}"))).collect();
    for dir in &dirs {
        write(dir, "a.txt", "a\n");
    }
    let (sender, events) = std::sync::mpsc::channel();
    let mut system = SystemWatcher::new(sender, notify::Config::default()).unwrap();
    for dir in &dirs {
        system.watch(dir, RecursiveMode::NonRecursive).unwrap();
    }
    for dir in &dirs {
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        fs::read(dir.join("a.txt")).unwrap();
    }
    let new = dirs[0].join("new.txt");
    fs::write(&new, "new\n").unwrap();
    // Events come in order, so an open would be the first one.
    let first = events.recv_timeout(DEADLINE).unwrap().unwrap();
    assert_eq!(first.kind, EventKind::Create(CreateKind::File));
    assert_eq!(first.paths, [new]);
    let _ = fs::remove_dir_all(root);
}

#[cfg(target_os = "linux")]
#[test]
fn events_lost_by_a_full_kernel_queue_ask_for_a_rescan() {
    let root = unique_dir("ws-fs-watch-overflow");
    write(&root, "a.txt", "a\n");
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (sender, events) = std::sync::mpsc::channel();
    // The thread that reads the events waits at the first one until the
    // release, so the kernel has to queue the others.
    let handler = move |event: notify::Result<notify::Event>| {
        let _ = released.recv();
        let _ = sender.send(event);
    };
    let mut system = SystemWatcher::new(handler, notify::Config::default()).unwrap();
    system.watch(&root, RecursiveMode::NonRecursive).unwrap();

    let queue_size = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events").unwrap();
    let queue_size: usize = queue_size.trim().parse().unwrap();
    // Four events each time, so twice the queue.
    for _ in 0..queue_size / 2 {
        fs::rename(&a, &b).unwrap();
        fs::rename(&b, &a).unwrap();
    }
    drop(release);
    let mut seen = std::iter::from_fn(|| events.recv_timeout(DEADLINE).ok());
    assert!(seen.any(|event| event.unwrap().need_rescan()));
    let _ = fs::remove_dir_all(root);
}

#[cfg(target_os = "linux")]
#[test]
fn a_dropped_system_watcher_stops_while_it_waits() {
    let root = unique_dir("ws-fs-watch-drop");
    fs::create_dir_all(&root).unwrap();
    let (sender, events) = std::sync::mpsc::channel();
    let mut system = SystemWatcher::new(sender, notify::Config::default()).unwrap();
    system.watch(&root, RecursiveMode::NonRecursive).unwrap();
    drop(system);
    // The thread that reads the events held the only sender.
    let end = events.recv_timeout(DEADLINE);
    assert_eq!(
        end.unwrap_err(),
        std::sync::mpsc::RecvTimeoutError::Disconnected
    );
    let _ = fs::remove_dir_all(root);
}
