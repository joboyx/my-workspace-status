//! Spawn the real `workspace-status` binary on a PTY.
//!
//! The child runs the live event loop (`tty::poll_event` /
//! `tty::read_event_origin`). Keys and xterm SGR mouse reports are written
//! as bytes on the PTY master — the same path a terminal uses. It does not
//! construct crossterm `Event` values in memory.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};

use super::common::hscroll::{
    is_clipped, is_panned_to_tail, TREE_HSCROLL_PREFIX, TREE_HSCROLL_TAIL,
};
use super::seed::git_env;

pub const COLS: u16 = 140;
pub const ROWS: u16 = 32;

/// xterm SGR button for wheel down (`ScrollDown`, `Cb` 65).
pub const SGR_WHEEL_DOWN: u8 = 65;
/// xterm SGR button for wheel left (trackpad hscroll back).
pub const SGR_WHEEL_LEFT: u8 = 66;
/// xterm SGR button for wheel right (trackpad hscroll).
pub const SGR_WHEEL_RIGHT: u8 = 67;
/// Wheel right with the any-event (1003) motion bit (`67 | 32`). Some
/// terminals send it under any-event tracking. It must pan like `67`.
pub const SGR_WHEEL_RIGHT_MOTION: u8 = 67 | 32;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(12);

/// Process-wide spawn counter for the default UI-state store file name, so
/// each spawn starts with no last-used theme.
static UI_STORE_SEQ: AtomicU64 = AtomicU64::new(0);

/// User config the harness writes before a spawn: the v0.1.244 look
/// (Tokyo Night, boxed panes on the terminal background). Existing PTY and
/// desktop tests assert that look, so a change to the shipped defaults does
/// not move them. `WS_STATUS_THEME` in a test's env still beats this theme.
/// `themeMode` `dark` keeps the terminal background out of it: the desktop
/// xterm is white, and `auto` would pick the light twin there.
/// `WS_STATUS_THEME_MODE` in a test's env beats this pin. A spawn starts
/// with an empty UI-state store, so a last-used theme cannot beat it unless
/// the test passes a seeded `WS_STATUS_UI_STORE`.
pub const BASELINE_USER_CONFIG: &str =
    "{\"theme\":\"tokyo-night\",\"themeMode\":\"dark\",\"viewDefaults\":{\"background\":\"terminal\"}}\n";

/// [`BASELINE_USER_CONFIG`] with flat panes (`viewDefaults.background`
/// `"paint"`, the shipped look). A test writes it to
/// [`user_config_file`] under `<workspace>/.e2e-config` before the spawn;
/// the harness keeps a config file the test wrote.
pub const FLAT_USER_CONFIG: &str =
    "{\"theme\":\"tokyo-night\",\"themeMode\":\"dark\",\"viewDefaults\":{\"background\":\"paint\"}}\n";

/// Which user config file a spawn starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserConfig {
    /// Write [`BASELINE_USER_CONFIG`] unless the file already exists.
    Baseline,
    /// Write nothing. The test writes its own file, or runs on the shipped
    /// defaults.
    Own,
}

/// Spawn choices past the size and env ([`PtySession::spawn`]).
struct SpawnOpts {
    /// Update-check store `lastCheckUnix`; `None` writes "now".
    last_check_unix: Option<u64>,
    /// Wait for the first tree paint before returning.
    wait_ready: bool,
    /// Which user config file the spawn starts with.
    user_config: UserConfig,
    /// Bytes the reader thread writes back when the child asks OSC 11.
    bg_reply: Option<Vec<u8>>,
    /// Bytes the reader thread writes back when the child writes the
    /// Doctor's capability query ([`CAPS_QUERY`]).
    caps_reply: Option<Vec<u8>>,
    /// Command-line arguments of the binary; empty opens the TUI.
    args: Vec<String>,
    /// Binary to spawn; `None` is the cargo-built `workspace-status`.
    bin: Option<PathBuf>,
}

impl Default for SpawnOpts {
    fn default() -> Self {
        Self {
            last_check_unix: None,
            wait_ready: true,
            user_config: UserConfig::Baseline,
            bg_reply: None,
            caps_reply: None,
            args: Vec::new(),
            bin: None,
        }
    }
}

/// OSC 11 background query the TUI writes at startup in `themeMode` `auto`.
const OSC11_QUERY: &[u8] = b"\x1b]11;?";

/// The Doctor's terminal capability query: XTVERSION, DECRQM 1006 / 2004 /
/// 2026, kitty keyboard flags, OSC 11, then DA1.
pub const CAPS_QUERY: &[u8] =
    b"\x1b[>0q\x1b[?1006$p\x1b[?2004$p\x1b[?2026$p\x1b[?u\x1b]11;?\x1b\\\x1b[c";

/// Start of a synchronized update (DEC private mode 2026). The TUI opens
/// one before each frame (and before the clear of a resize).
const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";

/// End of a synchronized update: the frame is complete.
const SYNC_END: &[u8] = b"\x1b[?2026l";

/// A vt100 parser that shows only whole frames, as a terminal with
/// synchronized output does.
///
/// Every byte goes to the live parser when it is read. [`Self::screen`]
/// is a copy of the live screen taken when no update is open: at each
/// update end, before each update start, and at the end of each read
/// outside an update (startup, mode changes, exit). A read therefore never
/// sees a frame half drawn, however the PTY splits the frame's bytes.
///
/// While a record is on ([`PtySession::record_frames`]) it also keeps every
/// whole frame it shows, so a test can check a paint that lasts only a
/// short time without having to poll at the right moment.
struct FrameParser {
    live: vt100::Parser,
    shown: vt100::Screen,
    in_update: bool,
    /// End of the last read when it may be the start of a split marker.
    carry: Vec<u8>,
    /// Whole frames shown since [`PtySession::record_frames`].
    record: Option<FrameRecord>,
    /// A recorded frame that the screen and cell reads see instead of
    /// `shown`, while [`PtySession::wait_recorded_frame`] checks it.
    view: Option<vt100::Screen>,
}

/// Most frames one record keeps. A frame is stored as its formatted
/// contents (glyphs and colours, a few KiB), so the cap bounds memory. A
/// record that fills up fails the wait that reads it; it never drops a
/// frame silently.
const FRAME_RECORD_MAX: usize = 1024;

/// Whole frames in the order they were shown: `(rows, cols, formatted
/// contents)`. A frame equal to the one before it is not stored again.
#[derive(Default)]
struct FrameRecord {
    frames: Vec<(u16, u16, Vec<u8>)>,
    full: bool,
}

impl FrameParser {
    fn new(rows: u16, cols: u16) -> Self {
        let live = vt100::Parser::new(rows, cols, 0);
        let shown = live.screen().clone();
        Self {
            live,
            shown,
            in_update: false,
            carry: Vec::new(),
            record: None,
            view: None,
        }
    }

    /// The screen at the last point no update was open, or the recorded
    /// frame under check.
    fn screen(&self) -> &vt100::Screen {
        self.view.as_ref().unwrap_or(&self.shown)
    }

    /// Resize the live grid. The shown screen keeps its old size until
    /// the TUI paints a frame for the new one.
    fn set_size(&mut self, rows: u16, cols: u16) {
        self.live.set_size(rows, cols);
    }

    /// Show the live screen, and record it while a record is on.
    fn show_live(&mut self) {
        self.shown = self.live.screen().clone();
        let Some(record) = self.record.as_mut() else {
            return;
        };
        let (rows, cols) = self.shown.size();
        let contents = self.shown.contents_formatted();
        let same = record
            .frames
            .last()
            .is_some_and(|(r, c, last)| (*r, *c) == (rows, cols) && *last == contents);
        if same {
            return;
        }
        if record.frames.len() < FRAME_RECORD_MAX {
            record.frames.push((rows, cols, contents));
        } else {
            record.full = true;
        }
    }

    /// Feed one read from the PTY.
    fn process(&mut self, chunk: &[u8]) {
        let mut data = std::mem::take(&mut self.carry);
        data.extend_from_slice(chunk);
        let mut fed = 0;
        let mut at = 0;
        while at < data.len() {
            let rest = &data[at..];
            if rest.starts_with(SYNC_BEGIN) {
                at += SYNC_BEGIN.len();
                self.live.process(&data[fed..at]);
                fed = at;
                if !self.in_update {
                    self.show_live();
                }
                self.in_update = true;
            } else if rest.starts_with(SYNC_END) {
                at += SYNC_END.len();
                self.live.process(&data[fed..at]);
                fed = at;
                self.in_update = false;
                self.show_live();
            } else if SYNC_BEGIN.starts_with(rest) || SYNC_END.starts_with(rest) {
                // A marker split across two reads: finish it on the next one.
                break;
            } else {
                at += 1;
            }
        }
        self.live.process(&data[fed..at]);
        self.carry = data[at..].to_vec();
        if !self.in_update {
            self.show_live();
        }
    }
}

pub struct PtySession {
    child: Box<dyn portable_pty::Child + Send>,
    /// PTY master writer. The reader thread shares it to answer OSC 11 and
    /// the Doctor's capability query.
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Box<dyn MasterPty + Send>,
    /// Terminal side of the PTY. Every screen and cell read below sees a
    /// whole frame (see [`FrameParser`]).
    parser: Arc<Mutex<FrameParser>>,
    /// Decoded OSC 52 clipboard texts (`ESC ] 52 ; c ; <base64> BEL` / ST).
    clipboard: Arc<Mutex<Vec<String>>>,
    /// Every byte the child wrote, in order (see [`Self::raw_output`]).
    raw: Arc<Mutex<Vec<u8>>>,
    root: PathBuf,
    cols: u16,
    rows: u16,
}

impl PtySession {
    pub fn open(workspace: &Path) -> Self {
        Self::open_with_env(workspace, &[])
    }

    pub fn open_size(workspace: &Path, cols: u16, rows: u16) -> Self {
        Self::open_size_with_env(workspace, cols, rows, &[])
    }

    /// Spawn the binary with extra child env after the watch-off defaults.
    ///
    /// Existing tests keep `WS_STATUS_WATCH_MS=0` / `WS_STATUS_FETCH_MS=0`
    /// unless an override is passed here. `WS_STATUS_COMMENT_STORE`,
    /// `WS_STATUS_VIEWED_STORE`, and `WS_STATUS_UI_STORE` in `extra_env`
    /// replace the `.e2e-state` defaults. Tests that omit those keys still
    /// use those defaults. The default UI-state store is a new file for each
    /// spawn: a `T` cycle in one spawn reaches a later spawn only when the
    /// test passes the same `WS_STATUS_UI_STORE` to both. A parent
    /// `WS_STATUS_THEME` is dropped; pass it here to seed a theme.
    pub fn open_with_env(workspace: &Path, extra_env: &[(&str, &str)]) -> Self {
        Self::open_size_with_env(workspace, COLS, ROWS, extra_env)
    }

    pub fn open_size_with_env(
        workspace: &Path,
        cols: u16,
        rows: u16,
        extra_env: &[(&str, &str)],
    ) -> Self {
        Self::open_size_with_config(workspace, cols, rows, extra_env, UserConfig::Baseline)
    }

    /// Spawn with an explicit user config choice. [`UserConfig::Own`] skips
    /// the [`BASELINE_USER_CONFIG`] pin, for tests of the shipped look.
    pub fn open_size_with_config(
        workspace: &Path,
        cols: u16,
        rows: u16,
        extra_env: &[(&str, &str)],
        user_config: UserConfig,
    ) -> Self {
        Self::spawn(
            workspace,
            cols,
            rows,
            extra_env,
            SpawnOpts {
                user_config,
                ..SpawnOpts::default()
            },
        )
    }

    /// Spawn with a terminal that answers the OSC 11 background query.
    ///
    /// When the child writes `ESC ] 11 ; ?`, the reader thread writes
    /// `ESC ] 11 ; rgb:<rgb> BEL` back on the PTY, like a terminal with that
    /// background. `rgb` is the reply body after `rgb:`, such as
    /// `ffff/ffff/ffff`. The baseline config pins `themeMode` to `dark`, so
    /// pass `WS_STATUS_THEME_MODE=auto` in `extra_env` to make the child ask.
    pub fn open_with_bg_reply(workspace: &Path, extra_env: &[(&str, &str)], rgb: &str) -> Self {
        Self::spawn(
            workspace,
            COLS,
            ROWS,
            extra_env,
            SpawnOpts {
                bg_reply: Some(format!("\x1b]11;rgb:{rgb}\x07").into_bytes()),
                ..SpawnOpts::default()
            },
        )
    }

    /// Spawn a `cols` x `rows` terminal that answers the Doctor's
    /// capability query.
    ///
    /// Each time the child writes [`CAPS_QUERY`], the reader thread writes
    /// `reply` back on the PTY in one write, like a terminal that answers
    /// every part of it. The OSC 11 part of the query gets only what
    /// `reply` holds.
    pub fn open_size_with_caps_reply(
        workspace: &Path,
        cols: u16,
        rows: u16,
        extra_env: &[(&str, &str)],
        reply: &[u8],
    ) -> Self {
        Self::spawn(
            workspace,
            cols,
            rows,
            extra_env,
            SpawnOpts {
                caps_reply: Some(reply.to_vec()),
                ..SpawnOpts::default()
            },
        )
    }

    /// Run the binary with `args` (a CLI subcommand that prints and exits,
    /// such as `doctor`) on a `cols` x `rows` terminal that answers the
    /// Doctor's capability query as [`Self::open_size_with_caps_reply`]
    /// does. Does not wait for a TUI; the spawn env is the same as for the
    /// TUI, plus `extra_env`.
    pub fn run_args_with_caps_reply(
        workspace: &Path,
        cols: u16,
        rows: u16,
        args: &[&str],
        extra_env: &[(&str, &str)],
        reply: &[u8],
    ) -> Self {
        Self::spawn(
            workspace,
            cols,
            rows,
            extra_env,
            SpawnOpts {
                wait_ready: false,
                caps_reply: Some(reply.to_vec()),
                args: args.iter().map(|arg| arg.to_string()).collect(),
                ..SpawnOpts::default()
            },
        )
    }

    /// Spawn without waiting for the TUI. Used when the GitHub Release
    /// prompt must paint on the primary screen first.
    pub fn open_pending(
        workspace: &Path,
        extra_env: &[(&str, &str)],
        last_check_unix: u64,
    ) -> Self {
        Self::spawn(
            workspace,
            COLS,
            ROWS,
            extra_env,
            SpawnOpts {
                last_check_unix: Some(last_check_unix),
                wait_ready: false,
                ..SpawnOpts::default()
            },
        )
    }

    /// [`Self::open_pending`] for a copy of the binary at `bin`, started
    /// with `args`. The update prompt tests copy the binary so a fake
    /// install can replace that copy, never the cargo-built file.
    pub fn open_pending_bin(
        workspace: &Path,
        extra_env: &[(&str, &str)],
        last_check_unix: u64,
        bin: &Path,
        args: &[&str],
    ) -> Self {
        Self::spawn(
            workspace,
            COLS,
            ROWS,
            extra_env,
            SpawnOpts {
                last_check_unix: Some(last_check_unix),
                wait_ready: false,
                args: args.iter().map(|arg| arg.to_string()).collect(),
                bin: Some(bin.to_path_buf()),
                ..SpawnOpts::default()
            },
        )
    }

    fn spawn(
        workspace: &Path,
        cols: u16,
        rows: u16,
        extra_env: &[(&str, &str)],
        opts: SpawnOpts,
    ) -> Self {
        let SpawnOpts {
            last_check_unix,
            wait_ready,
            user_config,
            bg_reply,
            caps_reply,
            args,
            bin,
        } = opts;
        assert!(
            workspace.is_dir(),
            "workspace must exist: {}",
            workspace.display()
        );
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("openpty");

        let bin = bin.unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_workspace-status")));
        let mut cmd = CommandBuilder::new(bin);
        cmd.args(&args);
        cmd.cwd(workspace);
        for (k, v) in std::env::vars() {
            if matches!(
                k.as_str(),
                "NO_COLOR"
                    | "FORCE_COLOR"
                    | "WS_STATUS_GLYPHS"
                    | "CLICOLOR_FORCE"
                    | "WS_STATUS_WORKSPACE"
                    | "WS_STATUS_THEME"
                    | "WS_STATUS_THEME_MODE"
                    | "WS_STATUS_TERM_PROGRESS"
                    | "WS_STATUS_PR_POLL_MS"
                    | "WS_STATUS_CAPS_QUERY_TIMEOUT_MS"
                    | "VISUAL"
            ) {
                continue;
            }
            cmd.env(k, v);
        }
        // CommandBuilder starts with the parent env. Skipping the copy
        // above does not drop these; remove them so the TTY paints colour
        // and the fixture cwd wins over an operator WS_STATUS_WORKSPACE.
        // An operator WS_STATUS_THEME or WS_STATUS_THEME_MODE would beat the
        // baseline config theme or theme mode, and an operator
        // WS_STATUS_TERM_PROGRESS would turn off the default-on progress.
        // An operator WS_STATUS_PR_POLL_MS would poll in a test that leaves
        // it unset; a test that wants polling passes it. An operator
        // WS_STATUS_CAPS_QUERY_TIMEOUT_MS would change the `myws doctor`
        // wait; a test that wants another wait passes it.
        // `e` reads $VISUAL before $EDITOR, so an operator VISUAL would
        // outrank the stub EDITOR a test passes.
        // An operator GH_TOKEN (or one of its siblings) would make the TUI
        // skip the `gh` account fallback; a test that wants one passes it.
        cmd.env_remove("NO_COLOR");
        cmd.env_remove("GH_TOKEN");
        cmd.env_remove("GITHUB_TOKEN");
        cmd.env_remove("GH_ENTERPRISE_TOKEN");
        cmd.env_remove("GITHUB_ENTERPRISE_TOKEN");
        cmd.env_remove("FORCE_COLOR");
        cmd.env_remove("WS_STATUS_WORKSPACE");
        cmd.env_remove("WS_STATUS_THEME");
        cmd.env_remove("WS_STATUS_THEME_MODE");
        cmd.env_remove("WS_STATUS_TERM_PROGRESS");
        cmd.env_remove("WS_STATUS_PR_POLL_MS");
        cmd.env_remove("WS_STATUS_CAPS_QUERY_TIMEOUT_MS");
        cmd.env_remove("VISUAL");
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("WS_STATUS_GLYPHS", "ascii");
        cmd.env("WS_STATUS_WATCH_MS", "0");
        cmd.env("WS_STATUS_FETCH_MS", "0");
        cmd.env("LANG", "C.UTF-8");
        cmd.env("LC_ALL", "C.UTF-8");
        for (k, v) in git_env() {
            cmd.env(k, v);
        }
        for (k, v) in extra_env {
            cmd.env(*k, *v);
        }

        let state_home = workspace.join(".e2e-state");
        fs::create_dir_all(&state_home).unwrap();
        cmd.env("XDG_STATE_HOME", &state_home);
        let extra_has = |key: &str| extra_env.iter().any(|(k, _)| *k == key);
        if !extra_has("WS_STATUS_VIEWED_STORE") {
            cmd.env(
                "WS_STATUS_VIEWED_STORE",
                state_home.join("viewed-files.json"),
            );
        }
        if !extra_has("WS_STATUS_COMMENT_STORE") {
            cmd.env("WS_STATUS_COMMENT_STORE", state_home.join("comments.json"));
        }
        // New UI-state store file per spawn: an operator last-used theme cannot
        // leak in, `T` never writes the operator file, and one spawn's
        // theme does not reach the next unless the test passes one path.
        if !extra_has("WS_STATUS_UI_STORE") {
            let seq = UI_STORE_SEQ.fetch_add(1, Ordering::Relaxed);
            let ui_store = state_home.join(format!("ui-state-{seq}.json"));
            cmd.env("WS_STATUS_UI_STORE", &ui_store);
        }
        let update_store = state_home.join("update-check.json");
        write_update_check(&update_store, last_check_unix);
        cmd.env("WS_STATUS_UPDATE_CHECK_STORE", &update_store);
        // Temp user config dir: an operator user config file cannot change
        // the fixture's settings. A test may pass its own dir.
        let config_home = match extra_env.iter().find(|(k, _)| *k == "XDG_CONFIG_HOME") {
            Some((_, dir)) => PathBuf::from(dir),
            None => {
                let config_home = workspace.join(".e2e-config");
                fs::create_dir_all(&config_home).unwrap();
                cmd.env("XDG_CONFIG_HOME", &config_home);
                config_home
            }
        };
        if user_config == UserConfig::Baseline {
            write_baseline_user_config(&config_home);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .expect("spawn workspace-status");
        let mut reader = pair.master.try_clone_reader().expect("clone pty reader");
        let writer: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(pair.master.take_writer().expect("pty writer")));
        let parser = Arc::new(Mutex::new(FrameParser::new(rows, cols)));
        let clipboard = Arc::new(Mutex::new(Vec::<String>::new()));
        let raw = Arc::new(Mutex::new(Vec::<u8>::new()));
        let parser_thread = Arc::clone(&parser);
        let clipboard_thread = Arc::clone(&clipboard);
        let raw_thread = Arc::clone(&raw);
        let writer_thread = Arc::clone(&writer);
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut pending = Vec::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = &buf[..n];
                        push_osc52(&mut pending, chunk, &clipboard_thread);
                        let [bg_queries, caps_queries] =
                            push_raw(&raw_thread, chunk, [OSC11_QUERY, CAPS_QUERY]);
                        for (reply, queries) in
                            [(&bg_reply, bg_queries), (&caps_reply, caps_queries)]
                        {
                            let Some(reply) = reply else {
                                continue;
                            };
                            let mut writer = writer_thread.lock().unwrap();
                            for _ in 0..queries {
                                let _ = writer.write_all(reply);
                            }
                            let _ = writer.flush();
                        }
                        parser_thread.lock().unwrap().process(chunk);
                    }
                    Err(_) => break,
                }
            }
        });

        let session = Self {
            child,
            writer,
            master: pair.master,
            parser,
            clipboard,
            raw,
            root: workspace
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| workspace.to_path_buf()),
            cols,
            rows,
        };
        if wait_ready {
            session.wait_ready();
        }
        session
    }

    /// Wait until the TUI has painted the tree (after the update prompt).
    pub fn wait_ready(&self) {
        self.wait_contains_any(&[" tree", "Flat paths", "app", "README"], DEFAULT_TIMEOUT);
    }

    pub fn send_bytes(&mut self, bytes: &[u8]) {
        let mut writer = self.writer.lock().unwrap();
        writer.write_all(bytes).expect("write pty");
        writer.flush().expect("flush pty");
    }

    pub fn key(&mut self, c: char) {
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        self.send_bytes(s.as_bytes());
    }

    pub fn keys(&mut self, s: &str) {
        for c in s.chars() {
            self.key(c);
        }
    }

    /// Kitty CSI-u one event (`CSI code ; modifier : kind u`).
    ///
    /// The live loop pushes `REPORT_ALL_KEYS_AS_ESCAPE_CODES` plus
    /// `REPORT_EVENT_TYPES`, so Shift+letter is this encoding — not a raw
    /// UTF-8 byte. Kind 1 is press, 3 is release.
    pub fn csi_u(&mut self, codepoint: u32, modifier: u8, kind: u8) {
        let seq = format!("\x1b[{codepoint};{modifier}:{kind}u");
        self.send_bytes(seq.as_bytes());
    }

    /// Shift+letter the way `event::read` sees it with keyboard enhancement
    /// from a terminal that sends no shifted-key field.
    ///
    /// Such terminals report the unshifted codepoint with modifier 2
    /// (Shift) and a press then a release. A raw `'O'` byte is a different path and does
    /// not catch that remap.
    pub fn shift_letter(&mut self, letter: char) {
        let codepoint = u32::from(letter.to_ascii_lowercase());
        self.send_tap(
            &format!("\x1b[{codepoint};2:1u"),
            &format!("\x1b[{codepoint};2:3u"),
        );
    }

    /// Shift+key with the shifted-key field, the way a terminal reports it
    /// once the live loop asks for `REPORT_ALTERNATE_KEYS`
    /// (`CSI base : shifted ; 2 : 1 u`, then `: 3` release). Shift+`;` is
    /// `shift_symbol(';', ':')`.
    pub fn shift_symbol(&mut self, base: char, shifted: char) {
        let (base, shifted) = (u32::from(base), u32::from(shifted));
        self.send_tap(
            &format!("\x1b[{base}:{shifted};2:1u"),
            &format!("\x1b[{base}:{shifted};2:3u"),
        );
    }

    /// Press then release in one write.
    ///
    /// The TUI times key gestures by the stdin read their bytes came in.
    /// The bytes of one small write arrive back to back and, in practice, a
    /// PTY hands them to one read; the arrival-instant rule covers the rest
    /// (a split read changes nothing unless the reader also stalls past the
    /// window between the two reads). Every multi-report helper here sends
    /// its gesture as one write.
    fn send_tap(&mut self, press: &str, release: &str) {
        self.send_bytes(format!("{press}{release}").as_bytes());
    }

    /// Unshifted letter press via CSI-u (kind 1). Traditional bytes stay
    /// [`Self::key`] for printable keys that do not need Repeat.
    pub fn letter_press(&mut self, letter: char) {
        let codepoint = u32::from(letter.to_ascii_lowercase());
        self.csi_u(codepoint, 1, 1);
    }

    /// Held-key Repeat (`CSI code ; 1 : 2 u`). Must fail if Repeat is ignored.
    pub fn letter_repeat(&mut self, letter: char) {
        let codepoint = u32::from(letter.to_ascii_lowercase());
        self.csi_u(codepoint, 1, 2);
    }

    /// `gg` chord: two raw `g` bytes in one write.
    ///
    /// The bytes of one write arrive back to back (in practice in one read,
    /// see [`Self::send_tap`]), so both taps stay inside the 400ms window of
    /// arrival however late the loop handles them. Do not
    /// inject a CSI-u Release between the taps. A human `gg` is two
    /// Presses. The live reader must complete `MoveToStart` on that path.
    pub fn gg(&mut self) {
        self.send_bytes(b"gg");
    }

    /// `zz` chord: two `z` bytes in one write (see [`Self::gg`]).
    ///
    /// First `z` toggles the focused row. The second is `toggleSubtree`.
    pub fn zz(&mut self) {
        self.send_bytes(b"zz");
    }

    /// Home as CSI `1 ; 1 : 1 ~` (press) then `: 3` (release), one write.
    ///
    /// The live loop requested event types. `event::read` maps CSI `1~` to
    /// `KeyCode::Home`. `CSI 1 u` is not Home.
    pub fn home(&mut self) {
        self.send_tap("\x1b[1;1:1~", "\x1b[1;1:3~");
    }

    /// End as CSI `4 ; 1 : 1 ~` (press) then `: 3` (release), one write.
    ///
    /// Same event-type encoding as [`Self::home`]. `CSI 4 u` is not End.
    pub fn end(&mut self) {
        self.send_tap("\x1b[4;1:1~", "\x1b[4;1:3~");
    }

    pub fn enter(&mut self) {
        self.send_bytes(b"\r");
    }

    pub fn esc(&mut self) {
        // CSI-u Escape. A lone `\x1b` is the CSI prefix and is easy to lose
        // against the TUI's keyboard-enhancement flags.
        self.send_bytes(b"\x1b[27u");
    }

    /// xterm CSI PageUp (`ESC [5~`). `event::read` maps this to `KeyCode::PageUp`.
    pub fn page_up(&mut self) {
        self.send_bytes(b"\x1b[5~");
    }

    /// xterm CSI PageDown (`ESC [6~`). `event::read` maps this to `KeyCode::PageDown`.
    pub fn page_down(&mut self) {
        self.send_bytes(b"\x1b[6~");
    }

    pub fn tab(&mut self) {
        self.send_bytes(b"\t");
    }

    /// Ctrl+letter via CSI-u (`CSI code ; 5 : 1 u` press, `: 3` release).
    ///
    /// Modifier 5 is Control. The live loop requested
    /// `REPORT_ALL_KEYS_AS_ESCAPE_CODES` plus event types. A C0 byte
    /// (`\x15` / `\x04`) is a different path. Ctrl-d as `\x04` is also EOT.
    pub fn ctrl_letter(&mut self, letter: char) {
        let codepoint = u32::from(letter.to_ascii_lowercase());
        self.send_tap(
            &format!("\x1b[{codepoint};5:1u"),
            &format!("\x1b[{codepoint};5:3u"),
        );
    }

    pub fn search(&mut self, query: &str) {
        self.key('/');
        self.keys(query);
        self.enter();
    }

    /// Encode one xterm SGR mouse report (`CSI < Cb ; Cx ; Cy M`).
    ///
    /// `col` / `row` are 0-based cells, matching crossterm. The bytes are
    /// 1-based, which is what a TTY sends for trackpad hscroll.
    pub fn sgr_mouse(&mut self, button: u8, col: u16, row: u16) {
        let seq = format!(
            "\x1b[<{button};{};{}M",
            col.saturating_add(1),
            row.saturating_add(1)
        );
        self.send_bytes(seq.as_bytes());
    }

    /// Left press + release in one write. Setup only (focus a short tree
    /// row before hscroll). Not a click-coverage claim: a no-op click still
    /// continues.
    pub fn sgr_click(&mut self, col: u16, row: u16) {
        let (x, y) = (col.saturating_add(1), row.saturating_add(1));
        self.send_tap(&format!("\x1b[<0;{x};{y}M"), &format!("\x1b[<0;{x};{y}m"));
    }

    /// Resize the terminal side, then the PTY, as a terminal does.
    ///
    /// The parser lock is held across both, so the reader thread cannot
    /// parse the TUI's redraw for the new size into the old-size grid.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let mut parser = self.parser.lock().unwrap();
        parser.set_size(rows, cols);
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("resize pty");
        drop(parser);
        self.cols = cols;
        self.rows = rows;
    }

    /// Start a record of every whole frame shown from now on (a new
    /// record replaces an earlier one). Call it before the action whose
    /// paint lasts only a short time (a flash), then read the record with
    /// [`Self::wait_recorded_frame`].
    pub fn record_frames(&self) {
        self.parser.lock().unwrap().record = Some(FrameRecord::default());
    }

    /// Wait until `pred` holds on a whole frame recorded since
    /// [`Self::record_frames`], then end the record.
    ///
    /// Each recorded frame is checked once, in order. While `pred` runs,
    /// every screen and cell read of `self` sees that frame. A paint that
    /// lasts only a short time is therefore found however late this test
    /// thread runs. Panics on timeout, or when the record filled up before
    /// a frame matched.
    pub fn wait_recorded_frame(
        &self,
        pred: impl Fn(&PtySession) -> bool,
        what: &str,
        timeout: Duration,
    ) {
        let start = Instant::now();
        let mut checked = 0;
        loop {
            let (frames, full) = {
                let parser = self.parser.lock().unwrap();
                let record = parser
                    .record
                    .as_ref()
                    .expect("wait_recorded_frame needs record_frames first");
                (record.frames[checked..].to_vec(), record.full)
            };
            for (rows, cols, contents) in frames {
                checked += 1;
                let mut replay = vt100::Parser::new(rows, cols, 0);
                replay.process(&contents);
                self.parser.lock().unwrap().view = Some(replay.screen().clone());
                let hit = pred(self);
                self.parser.lock().unwrap().view = None;
                if hit {
                    self.parser.lock().unwrap().record = None;
                    return;
                }
            }
            if full {
                panic!(
                    "frame record full ({FRAME_RECORD_MAX} frames) before {what}:\n{}",
                    self.screen()
                );
            }
            if start.elapsed() >= timeout {
                panic!(
                    "timeout waiting for {what} in {checked} recorded frames; now:\n{}",
                    self.screen()
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// Text of the last whole frame (see [`FrameParser`]).
    pub fn screen(&self) -> String {
        self.parser.lock().unwrap().screen().contents()
    }

    /// Mouse tracking state the terminal side holds after replaying the
    /// child's DECSET / DECRST output: protocol mode and report encoding.
    pub fn mouse_tracking(&self) -> (vt100::MouseProtocolMode, vt100::MouseProtocolEncoding) {
        let parser = self.parser.lock().unwrap();
        let screen = parser.screen();
        (
            screen.mouse_protocol_mode(),
            screen.mouse_protocol_encoding(),
        )
    }

    /// Glyph in one vt100 cell, or `None` when the cell is empty.
    pub fn grid_cell_char(&self, row: u16, col: u16) -> Option<char> {
        let parser = self.parser.lock().unwrap();
        parser
            .screen()
            .cell(row, col)
            .and_then(|cell| cell.contents().chars().next())
    }

    /// Glyph, 24-bit colours, and bold / italic / underline of one vt100
    /// cell.
    ///
    /// Paint-mode claims read pane fills and the title-row rule colours per
    /// cell.
    /// [`Self::screen`] is glyphs only. `None` when the cell is off-grid.
    pub fn cell_paint(&self, row: u16, col: u16) -> Option<CellPaint> {
        let parser = self.parser.lock().unwrap();
        let cell = parser.screen().cell(row, col)?;
        Some(CellPaint {
            glyph: cell.contents().chars().next(),
            fg: rgb_of(cell.fgcolor()),
            bg: rgb_of(cell.bgcolor()),
            bold: cell.bold(),
            italic: cell.italic(),
            underline: cell.underline(),
        })
    }

    /// Glyphs of `row` over `cols` from the vt100 cell grid, one char per
    /// cell. An empty cell reads as a space, so the char index is the column.
    pub fn grid_row_text(&self, row: u16, cols: std::ops::Range<u16>) -> String {
        let parser = self.parser.lock().unwrap();
        let screen = parser.screen();
        cols.map(|col| {
            screen
                .cell(row, col)
                .and_then(|cell| cell.contents().chars().next())
                .unwrap_or(' ')
        })
        .collect()
    }

    /// Current grid size as `(cols, rows)`.
    pub fn grid_size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// First `█` and last `█`/`═`/`─` on an h-bar row, from the vt100 cell grid.
    ///
    /// [`Self::screen`] concatenates glyphs and can skip empty/wide cells, so
    /// `chars().enumerate()` may not match crossterm mouse columns. Thumb
    /// drag must aim at the cell `hit_split` sees.
    pub fn grid_hbar_span(&self) -> Option<(u16, u16, u16)> {
        let parser = self.parser.lock().unwrap();
        let screen = parser.screen();
        let end = self.rows.saturating_sub(2);
        for y in (0..end).rev() {
            let mut thumbs: Vec<u16> = Vec::new();
            let mut last = None;
            let mut has_track = false;
            for x in 0..self.cols {
                let ch = screen
                    .cell(y, x)
                    .and_then(|cell| cell.contents().chars().next())
                    .unwrap_or('\0');
                if ch == '█' {
                    thumbs.push(x);
                }
                if matches!(ch, '█' | '═' | '─') {
                    last = Some(x);
                    if matches!(ch, '═' | '─') {
                        has_track = true;
                    }
                }
            }
            if thumbs.is_empty() {
                continue;
            }
            if !has_track && thumbs.len() < 2 {
                continue;
            }
            return Some((y, thumbs[0], last?));
        }
        None
    }

    /// Decoded OSC 52 clipboard texts from the PTY master, in arrival order.
    ///
    /// `vt100` strips OSC 52 from [`Self::screen`]. Copy claims must read
    /// these payloads (`ESC ] 52 ; c ; <base64> BEL` or ST).
    pub fn clipboard_payloads(&self) -> Vec<String> {
        self.clipboard.lock().unwrap().clone()
    }

    /// Every byte the child has written to the PTY so far, escapes included.
    ///
    /// `vt100` drops sequences it does not model (OSC 11, OSC 8, OSC 9;4)
    /// from [`Self::screen`]. Claims about those bytes read this tap.
    pub fn raw_output(&self) -> Vec<u8> {
        self.raw.lock().unwrap().clone()
    }

    /// How many times `needle` occurs in [`Self::raw_output`] so far.
    pub fn raw_count(&self, needle: &[u8]) -> usize {
        byte_positions(&self.raw.lock().unwrap(), needle).len()
    }

    /// Process id of the child, for a test that sends it a signal.
    pub fn child_pid(&self) -> u32 {
        self.child.process_id().expect("child process id")
    }

    /// Local modes (`c_lflag`) of the PTY now: the child's raw mode
    /// clears `ICANON` and `ECHO`.
    pub fn local_modes(&self) -> libc::tcflag_t {
        let fd = self.master.as_raw_fd().expect("pty master fd");
        let mut termios = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: `tcgetattr` writes a whole `termios` on success, and the
        // value is read only then.
        unsafe {
            assert_eq!(
                libc::tcgetattr(fd, termios.as_mut_ptr()),
                0,
                "tcgetattr on the pty master"
            );
            termios.assume_init().c_lflag
        }
    }

    /// Most recent decoded OSC 52 clipboard text.
    pub fn last_clipboard(&self) -> Option<String> {
        self.clipboard.lock().unwrap().last().cloned()
    }

    /// Wait until `pred` is true of [`Self::clipboard_payloads`].
    pub fn wait_clipboard_pred(
        &self,
        pred: impl Fn(&[String]) -> bool,
        what: &str,
        timeout: Duration,
    ) {
        let start = Instant::now();
        loop {
            let payloads = self.clipboard_payloads();
            if pred(&payloads) {
                return;
            }
            if start.elapsed() >= timeout {
                panic!(
                    "timeout waiting for {what}; payloads={payloads:?}:\n{}",
                    self.screen()
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// Fingerprint of every cell fg/bg. A theme change must change it.
    ///
    /// `screen()` is glyphs only. A colour-only theme paint can keep the same
    /// text and still fail this.
    pub fn color_fingerprint(&self) -> String {
        let parser = self.parser.lock().unwrap();
        let screen = parser.screen();
        let mut out = String::new();
        for row in 0..self.rows {
            for col in 0..self.cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                out.push_str(&format!("{:?}/{:?};", cell.fgcolor(), cell.bgcolor()));
            }
        }
        out
    }

    /// True when every cell of the first on-screen `needle` uses this 24-bit bg.
    ///
    /// Help `/` highlight paints `pills.filter.bg` on matching overlay rows.
    /// `screen()` is glyphs only, so this is the paint claim.
    pub fn needle_has_bg(&self, needle: &str, r: u8, g: u8, b: u8) -> bool {
        match self.first_needle_bgs(needle) {
            Some(bgs) if !bgs.is_empty() => bgs.iter().all(|bg| *bg == Some((r, g, b))),
            _ => false,
        }
    }

    /// True when `needle` is on screen and no cell of that span uses this bg.
    pub fn needle_lacks_bg(&self, needle: &str, r: u8, g: u8, b: u8) -> bool {
        match self.first_needle_bgs(needle) {
            Some(bgs) if !bgs.is_empty() => bgs.iter().all(|bg| *bg != Some((r, g, b))),
            _ => false,
        }
    }

    /// Background of each cell in the first on-screen `needle`, top to bottom.
    pub fn first_needle_bgs(&self, needle: &str) -> Option<Vec<Option<(u8, u8, u8)>>> {
        self.first_needle_colors(needle, CellColor::Bg)
    }

    /// Foreground of each cell in the first on-screen `needle`, top to bottom.
    ///
    /// File-diff syntax claims: token colours on one JSON span. `screen()` is
    /// glyphs only, so this is the paint claim.
    pub fn first_needle_fgs(&self, needle: &str) -> Option<Vec<Option<(u8, u8, u8)>>> {
        self.first_needle_colors(needle, CellColor::Fg)
    }

    fn first_needle_colors(
        &self,
        needle: &str,
        which: CellColor,
    ) -> Option<Vec<Option<(u8, u8, u8)>>> {
        if needle.is_empty() {
            return None;
        }
        let parser = self.parser.lock().unwrap();
        let screen = parser.screen();
        for row in 0..self.rows {
            let mut text = String::new();
            let mut cols: Vec<u16> = Vec::new();
            for col in 0..self.cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                let contents = cell.contents();
                if contents.is_empty() {
                    continue;
                }
                for _ in contents.chars() {
                    cols.push(col);
                }
                text.push_str(&contents);
            }
            let Some(byte_at) = text.find(needle) else {
                continue;
            };
            let char_at = text[..byte_at].chars().count();
            let nchars = needle.chars().count();
            let mut colors = Vec::with_capacity(nchars);
            for i in 0..nchars {
                let col = *cols.get(char_at + i)?;
                let cell = screen.cell(row, col)?;
                let color = match which {
                    CellColor::Fg => cell.fgcolor(),
                    CellColor::Bg => cell.bgcolor(),
                };
                colors.push(rgb_of(color));
            }
            return Some(colors);
        }
        None
    }

    /// Foreground of the first `glyph` on the same row as `needle`.
    ///
    /// Diff `+` / `-` sit left of the code span. A screen-wide RGB hit is
    /// not enough: lane greens can match `added`.
    pub fn first_glyph_on_needle_row_fg(
        &self,
        needle: &str,
        glyph: char,
    ) -> Option<Option<(u8, u8, u8)>> {
        if needle.is_empty() {
            return None;
        }
        let parser = self.parser.lock().unwrap();
        let screen = parser.screen();
        for row in 0..self.rows {
            let mut text = String::new();
            let mut cols: Vec<u16> = Vec::new();
            for col in 0..self.cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                let contents = cell.contents();
                if contents.is_empty() {
                    continue;
                }
                for ch in contents.chars() {
                    cols.push(col);
                    text.push(ch);
                }
            }
            if !text.contains(needle) {
                continue;
            }
            for (i, ch) in text.chars().enumerate() {
                if ch != glyph {
                    continue;
                }
                let col = *cols.get(i)?;
                let cell = screen.cell(row, col)?;
                return Some(rgb_of(cell.fgcolor()));
            }
        }
        None
    }

    /// True when the first `glyph` after `needle` on that row uses this fg.
    ///
    /// Space-reviewed `*` sits after `README.md`. A screen-wide RGB hit is
    /// not enough: heading/lane colours can match the viewed token.
    pub fn glyph_after_needle_has_fg(
        &self,
        needle: &str,
        glyph: char,
        r: u8,
        g: u8,
        b: u8,
    ) -> bool {
        match self.glyph_after_needle_fg(needle, glyph) {
            Some(fg) => fg == Some((r, g, b)),
            None => false,
        }
    }

    /// Foreground of the first `glyph` after `needle` on that row.
    pub fn glyph_after_needle_fg(&self, needle: &str, glyph: char) -> Option<Option<(u8, u8, u8)>> {
        if needle.is_empty() {
            return None;
        }
        let parser = self.parser.lock().unwrap();
        let screen = parser.screen();
        for row in 0..self.rows {
            let mut text = String::new();
            let mut cols: Vec<u16> = Vec::new();
            for col in 0..self.cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                let contents = cell.contents();
                if contents.is_empty() {
                    continue;
                }
                for ch in contents.chars() {
                    cols.push(col);
                    text.push(ch);
                }
            }
            let Some(byte_at) = text.find(needle) else {
                continue;
            };
            let char_at = text[..byte_at].chars().count();
            let after = char_at + needle.chars().count();
            for i in after..text.chars().count() {
                if text.chars().nth(i) != Some(glyph) {
                    continue;
                }
                let col = *cols.get(i)?;
                let cell = screen.cell(row, col)?;
                return Some(rgb_of(cell.fgcolor()));
            }
        }
        None
    }

    /// True when any cell uses this 24-bit colour as fg or bg.
    pub fn has_rgb(&self, r: u8, g: u8, b: u8) -> bool {
        let parser = self.parser.lock().unwrap();
        let screen = parser.screen();
        for row in 0..self.rows {
            for col in 0..self.cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if color_is_rgb(cell.fgcolor(), r, g, b) || color_is_rgb(cell.bgcolor(), r, g, b) {
                    return true;
                }
            }
        }
        false
    }

    /// Wait until [`Self::has_rgb`] is true.
    pub fn wait_has_rgb(&self, r: u8, g: u8, b: u8, timeout: Duration) {
        self.wait_pred(
            |_| self.has_rgb(r, g, b),
            &format!("cell rgb({r},{g},{b})"),
            timeout,
        );
    }

    pub fn wait_contains(&self, needle: &str, timeout: Duration) {
        self.wait_pred(
            |screen| screen.contains(needle),
            &format!("screen contains `{needle}`"),
            timeout,
        );
    }

    /// Wait for `pred` while `tick` runs each poll (live input, not idle).
    ///
    /// A screen-delta / paint-changed tick is not enough. `pred` must be
    /// the painted result (tree path, chrome, process state).
    pub fn wait_pred_while(
        &mut self,
        pred: impl Fn(&str) -> bool,
        what: &str,
        timeout: Duration,
        mut tick: impl FnMut(&mut Self),
    ) {
        let start = Instant::now();
        loop {
            let screen = self.screen();
            if pred(&screen) {
                return;
            }
            if start.elapsed() >= timeout {
                panic!("timeout waiting for {what}:\n{screen}");
            }
            tick(self);
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn wait_contains_any(&self, needles: &[&str], timeout: Duration) {
        self.wait_pred(
            |screen| needles.iter().any(|n| screen.contains(n)),
            &format!("screen contains one of {needles:?}"),
            timeout,
        );
    }

    pub fn wait_pred(&self, pred: impl Fn(&str) -> bool, what: &str, timeout: Duration) {
        self.wait_screen(pred, what, timeout);
    }

    /// [`Self::wait_pred`], returning the screen that matched `pred`, so
    /// the asserts after the wait read that same frame and not a later one.
    pub fn wait_screen(
        &self,
        pred: impl Fn(&str) -> bool,
        what: &str,
        timeout: Duration,
    ) -> String {
        let start = Instant::now();
        loop {
            let screen = self.screen();
            if pred(&screen) {
                return screen;
            }
            if start.elapsed() >= timeout {
                panic!("timeout waiting for {what}:\n{screen}");
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// Wait until the left tree is clipped and a wheel target row exists.
    ///
    /// Returns the row from that same frame. A later paint must not pass a
    /// prefix check then lose the row on a bare `expect`.
    pub fn wait_clipped_long_path_row(&self, timeout: Duration) -> u16 {
        let start = Instant::now();
        loop {
            let screen = self.screen();
            if let Some(row) = clipped_long_path_row(&screen) {
                return row;
            }
            if start.elapsed() >= timeout {
                panic!("timeout waiting for clipped long path on a tree row:\n{screen}");
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// Fail if the child has already exited.
    pub fn assert_running(&mut self, what: &str) {
        match self.child.try_wait() {
            Ok(None) => {}
            Ok(Some(status)) => panic!(
                "{what}: TUI process exited ({status:?}); screen:\n{}",
                self.screen()
            ),
            Err(err) => panic!("wait child: {err}"),
        }
    }

    /// Wait until the child process exits, with any status, and return
    /// that status. A still-alive process at timeout is a fail.
    pub fn wait_exit_status(&mut self, timeout: Duration) -> portable_pty::ExitStatus {
        let start = Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status,
                Ok(None) => {}
                Err(err) => panic!("wait child: {err}"),
            }
            assert!(
                start.elapsed() < timeout,
                "timeout waiting for the process to exit; screen:\n{}",
                self.screen()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Quit with `q` twice in one write and wait for exit status 0. The
    /// Workspace tab must be at its root (tree focused, no drill, no armed
    /// search), where the first `q` asks and the second one quits. Both
    /// arrive together (see [`Self::gg`]), so a slow machine cannot put the
    /// second one after the 2 s window.
    pub fn quit_from_root(&mut self, timeout: Duration) {
        self.send_bytes(b"qq");
        self.wait_exit(timeout);
    }

    /// Wait until the child process exits with status 0 (second `q` or
    /// second Ctrl+C).
    pub fn wait_exit(&mut self, timeout: Duration) {
        self.wait_exit_without("", timeout);
    }

    /// Wait until the child process exits with status 0.
    ///
    /// Fail if `forbidden` paints while the child is still alive, or if the
    /// last frame after exit still contains it. An empty `forbidden` skips
    /// that check. A still-alive process at timeout is a fail (chrome dump).
    pub fn wait_exit_without(&mut self, forbidden: &str, timeout: Duration) {
        let start = Instant::now();
        loop {
            let screen = self.screen();
            if !forbidden.is_empty() && screen.contains(forbidden) {
                let alive = matches!(self.child.try_wait(), Ok(None));
                panic!(
                    "`{forbidden}` painted ({}); screen:\n{screen}",
                    if alive {
                        "process still alive"
                    } else {
                        "process exited"
                    }
                );
            }
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        panic!("TUI process exited with {status:?}; screen:\n{screen}");
                    }
                    return;
                }
                Ok(None) => {}
                Err(err) => panic!("wait child: {err}"),
            }
            if start.elapsed() >= timeout {
                panic!(
                    "timeout waiting for TUI process to exit; still alive with chrome; screen:\n{}",
                    self.screen()
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Append `chunk` to the raw tap and count, for each of `queries`, the
/// times this read completes it (the fake terminal answers each one). A
/// query split across reads counts once, in the read that ends it.
fn push_raw<const N: usize>(
    raw: &Arc<Mutex<Vec<u8>>>,
    chunk: &[u8],
    queries: [&[u8]; N],
) -> [usize; N] {
    let mut raw = raw.lock().unwrap();
    let start = raw.len();
    raw.extend_from_slice(chunk);
    queries.map(|query| {
        let from = start.saturating_sub(query.len() - 1);
        byte_positions(&raw[from..], query).len()
    })
}

const OSC52_INTRO: &[u8] = b"\x1b]52;";
const OSC52_PENDING_MAX: usize = 64 * 1024;

enum Osc52Take {
    NeedMore,
    Consumed {
        payload: Option<String>,
        skip: usize,
    },
}

/// Scan PTY master bytes for OSC 52 clipboard payloads. Split reads stay
/// in `pending` until BEL or ST.
fn push_osc52(pending: &mut Vec<u8>, chunk: &[u8], dest: &Arc<Mutex<Vec<String>>>) {
    pending.extend_from_slice(chunk);
    loop {
        match take_osc52(pending) {
            Osc52Take::NeedMore => break,
            Osc52Take::Consumed { payload, skip } => {
                if skip == 0 {
                    break;
                }
                pending.drain(..skip);
                if let Some(text) = payload {
                    if !text.is_empty() {
                        dest.lock().unwrap().push(text);
                    }
                }
            }
        }
    }
    if pending.len() > OSC52_PENDING_MAX {
        let keep = osc52_prefix_keep(pending);
        pending.drain(..pending.len() - keep);
    }
}

fn take_osc52(pending: &[u8]) -> Osc52Take {
    match find_bytes(pending, OSC52_INTRO, 0) {
        None => {
            let keep = osc52_prefix_keep(pending);
            let skip = pending.len() - keep;
            if skip == 0 {
                Osc52Take::NeedMore
            } else {
                Osc52Take::Consumed {
                    payload: None,
                    skip,
                }
            }
        }
        Some(start) => {
            if start > 0 {
                return Osc52Take::Consumed {
                    payload: None,
                    skip: start,
                };
            }
            let after = OSC52_INTRO.len();
            let Some(sel_rel) = pending[after..].iter().position(|&b| b == b';') else {
                return Osc52Take::NeedMore;
            };
            let payload_at = after + sel_rel + 1;
            let rest = &pending[payload_at..];
            let bel = rest.iter().position(|&b| b == 0x07);
            let st = find_bytes(rest, b"\x1b\\", 0);
            let term = match (bel, st) {
                (Some(b), Some(s)) if b <= s => Some((b, 1)),
                (Some(_), Some(s)) => Some((s, 2)),
                (Some(b), None) => Some((b, 1)),
                (None, Some(s)) => Some((s, 2)),
                (None, None) => None,
            };
            let Some((end_rel, term_len)) = term else {
                return Osc52Take::NeedMore;
            };
            let payload = decode_base64_utf8(&rest[..end_rel]);
            Osc52Take::Consumed {
                payload,
                skip: payload_at + end_rel + term_len,
            }
        }
    }
}

fn osc52_prefix_keep(buf: &[u8]) -> usize {
    for n in (1..OSC52_INTRO.len()).rev() {
        if buf.len() >= n && buf.ends_with(&OSC52_INTRO[..n]) {
            return n;
        }
    }
    0
}

/// Byte offsets of every `needle` in `hay`, in order (overlaps included).
/// Empty for an empty `needle`.
pub fn byte_positions(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() {
        return Vec::new();
    }
    hay.windows(needle.len())
        .enumerate()
        .filter_map(|(at, w)| (w == needle).then_some(at))
        .collect()
}

/// First offset of `needle` in `hay` at or after `from`. `None` for an
/// empty `needle` or a `from` past the end.
pub fn find_bytes(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let rest = hay.get(from..)?;
    if needle.is_empty() || rest.len() < needle.len() {
        return None;
    }
    rest.windows(needle.len())
        .position(|w| w == needle)
        .map(|at| from + at)
}

fn decode_base64_utf8(input: &[u8]) -> Option<String> {
    let bytes = decode_base64(input)?;
    String::from_utf8(bytes).ok()
}

fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut chars: Vec<u8> = input
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if chars.is_empty() {
        return Some(Vec::new());
    }
    while chars.len() % 4 != 0 {
        chars.push(b'=');
    }
    let mut out = Vec::with_capacity(chars.len() / 4 * 3);
    for chunk in chars.chunks(4) {
        let mut vals = [0u8; 4];
        let mut pads = 0usize;
        for (i, b) in chunk.iter().copied().enumerate() {
            if b == b'=' {
                pads += 1;
                vals[i] = 0;
                continue;
            }
            if pads > 0 {
                return None;
            }
            vals[i] = b64_val(b)?;
        }
        if pads > 2 {
            return None;
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pads < 2 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if pads < 1 {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Some(out)
}

fn b64_val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Fresh update-check store for the Linux-only desktop harness.
#[cfg(target_os = "linux")]
pub(crate) fn write_fresh_update_check(path: &Path) {
    write_update_check(path, None);
}

/// Path of the user config file under `config_home` (`$XDG_CONFIG_HOME`).
pub fn user_config_file(config_home: &Path) -> PathBuf {
    config_home.join("my-workspace-status").join("config.json")
}

/// Write [`BASELINE_USER_CONFIG`] under `config_home`. Skips a file that
/// already exists: a test that writes its own user config owns all of it,
/// theme and background included.
pub(crate) fn write_baseline_user_config(config_home: &Path) {
    let file = user_config_file(config_home);
    if file.exists() {
        return;
    }
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, BASELINE_USER_CONFIG).unwrap();
}

/// Write [`BASELINE_USER_CONFIG`] plus the JSON members `extra` (such as
/// `"diffTool":"vimdiff"`) as the user config of a PTY spawn on
/// `workspace`. Keys that only the user file may set (`editor`,
/// `diffTool`) go here, not in the workspace file.
pub fn write_baseline_user_config_with(workspace: &Path, extra: &str) {
    let file = user_config_file(&workspace.join(".e2e-config"));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let base = BASELINE_USER_CONFIG
        .trim_end()
        .strip_suffix('}')
        .expect("baseline user config is a JSON object");
    fs::write(file, format!("{base},{extra}}}\n")).unwrap();
}

/// Write the update-check store at `path`. `last_check_unix = None` writes
/// "now" so the startup prompt is skipped.
pub(crate) fn write_update_check(path: &Path, last_check_unix: Option<u64>) {
    let unix = last_check_unix.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    });
    let body = format!("{{\n  \"version\": 1,\n  \"lastCheckUnix\": {unix}\n}}\n");
    fs::write(path, body).unwrap();
}

/// One painted vt100 cell ([`PtySession::cell_paint`]). A colour that is
/// not 24-bit (terminal default, indexed) is `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPaint {
    pub glyph: Option<char>,
    pub fg: Option<(u8, u8, u8)>,
    pub bg: Option<(u8, u8, u8)>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

enum CellColor {
    Fg,
    Bg,
}

fn color_is_rgb(color: vt100::Color, r: u8, g: u8, b: u8) -> bool {
    matches!(color, vt100::Color::Rgb(cr, cg, cb) if cr == r && cg == g && cb == b)
}

fn rgb_of(color: vt100::Color) -> Option<(u8, u8, u8)> {
    match color {
        vt100::Color::Rgb(r, g, b) => Some((r, g, b)),
        _ => None,
    }
}

pub fn assert_contains(screen: &str, needle: &str) {
    assert!(
        screen.contains(needle),
        "expected `{needle}` in screen:\n{screen}"
    );
}

pub fn assert_absent(screen: &str, needle: &str) {
    assert!(
        !screen.contains(needle),
        "did not expect `{needle}` in screen:\n{screen}"
    );
}

/// Left list cells, excluding top/bottom chrome.
///
/// A search chip on the status row can contain [`TREE_HSCROLL_TAIL`] without
/// the tree having panned. Split on the pane join so the right pane is out.
pub fn left_tree(screen: &str) -> String {
    let lines: Vec<&str> = screen.lines().collect();
    let end = lines.len().saturating_sub(2);
    let start = pane_body_start(lines.len());
    lines[start..end]
        .iter()
        .map(|line| left_of_split(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Rows above pane bodies: tab strip, then the `tree` / `diff` title row
/// (the box top border when boxed, the one chrome row when flat).
pub fn pane_body_start(line_count: usize) -> usize {
    let end = line_count.saturating_sub(2);
    if end > 2 {
        2
    } else {
        usize::from(end > 1)
    }
}

fn left_of_split(line: &str) -> String {
    for sep in ["││", "┐┌", "┘└"] {
        if let Some(idx) = line.find(sep) {
            return line[..idx].to_string();
        }
    }
    let n = (line.chars().count() * 2 / 5).max(12);
    line.chars().take(n).collect()
}

/// 0-based screen row of a left-tree cell that contains `needle`.
///
/// Uses the same rows as [`left_tree`]: skip the top chrome line and the
/// last two status rows so a search / hint chip cannot match.
pub fn tree_row_containing(screen: &str, needle: &str) -> Option<u16> {
    let lines: Vec<&str> = screen.lines().collect();
    let end = lines.len().saturating_sub(2);
    let start = pane_body_start(lines.len());
    for (i, line) in lines.iter().enumerate().take(end).skip(start) {
        if left_of_split(line).contains(needle) {
            return Some(i as u16);
        }
    }
    None
}

/// Clipped long-path row on the same frame: prefix and `…` visible.
///
/// `None` if the prefix is missing, already panned, or there is no tree
/// row to aim the wheel at. Callers wait on this instead of a bare expect
/// after resize or click.
pub fn clipped_long_path_row(screen: &str) -> Option<u16> {
    let left = left_tree(screen);
    if is_clipped(&left) {
        tree_row_containing(screen, TREE_HSCROLL_PREFIX)
    } else {
        None
    }
}

pub fn assert_tree_clipped_long_path(screen: &str) {
    crate::common::hscroll::assert_clipped(&left_tree(screen));
}

pub fn tree_is_panned_to_tail(screen: &str) -> bool {
    is_panned_to_tail(&left_tree(screen))
}

/// Cursor bar (`▌`) on a 0-based screen row. After tree hscroll the README
/// label clips to `md`, so a label search cannot find the focused row.
pub fn tree_cursor_bar_on_row(screen: &str, row: u16) -> bool {
    screen
        .lines()
        .nth(row as usize)
        .is_some_and(|line| line.contains('\u{258C}'))
}

/// Status / hint chrome (last row). A search chip with [`TREE_HSCROLL_TAIL`]
/// must not count as a tree pan.
pub fn status_has_tree_hscroll_tail(screen: &str) -> bool {
    screen
        .lines()
        .last()
        .is_some_and(|line| line.contains(TREE_HSCROLL_TAIL))
}

/// A frame split over reads shows only once its update ends, also when
/// the end marker itself is split; bytes outside an update show per read.
#[test]
fn frame_parser_shows_only_whole_frames() {
    let mut parser = FrameParser::new(2, 10);
    let text = |parser: &FrameParser| parser.screen().contents();
    parser.process(b"old");
    assert_eq!(text(&parser), "old", "outside an update: shown per read");

    parser.process(b"\x1b[?2026h\x1b[2J\x1b[Hne");
    assert_eq!(
        text(&parser),
        "old",
        "update open: clear and half frame hidden"
    );
    parser.process(b"w\x1b[?20");
    assert_eq!(text(&parser), "old", "end marker split: still hidden");
    parser.process(b"26l");
    assert_eq!(text(&parser), "new", "update end shows the whole frame");

    parser.process(b"\x1b[?2026h\x1b[?2026h\x1b[2J");
    assert_eq!(text(&parser), "new", "a resize update then a frame update");
    parser.process(b"\x1b[Hnext\x1b[?2026l");
    assert_eq!(text(&parser), "next", "one end closes both");
}

/// A record keeps every whole frame once, colours included, so a frame
/// that a later one replaced can still be read back.
#[test]
fn frame_parser_records_each_whole_frame() {
    let mut parser = FrameParser::new(2, 10);
    parser.process(b"\x1b[?2026h\x1b[Hbefore\x1b[?2026l");
    parser.record = Some(FrameRecord::default());
    parser.process(b"\x1b[?2026h\x1b[H\x1b[2K\x1b[48;2;81;102;67mflash\x1b[?2026l");
    parser.process(b"\x1b[?2026h\x1b[H\x1b[0m\x1b[2Kafter\x1b[?2026l");
    parser.process(b"\x1b[?2026h\x1b[?2026l");
    let record = parser.record.as_ref().unwrap();
    let replay = |at: usize| {
        let (rows, cols, contents) = &record.frames[at];
        let mut replay = vt100::Parser::new(*rows, *cols, 0);
        replay.process(contents);
        replay.screen().clone()
    };
    // The frame on screen when the first update opened, then the two new
    // frames; the empty update repeats the last one and is not kept.
    assert_eq!(record.frames.len(), 3, "before, flash, after");
    assert_eq!(replay(0).contents(), "before");
    let flash = replay(1);
    assert_eq!(flash.contents(), "flash");
    assert_eq!(
        flash.cell(0, 0).unwrap().bgcolor(),
        vt100::Color::Rgb(81, 102, 67),
        "the replayed frame keeps its colours"
    );
    assert_eq!(replay(2).contents(), "after");
    assert_eq!(
        parser.screen().contents(),
        "after",
        "the shown frame moved on"
    );
}
