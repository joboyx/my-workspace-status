//! Headless my-workspace-status CLI (`myws`; also installed as `workspace-status` and `ws`).

use std::collections::BTreeSet;
use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::actions::{pull_behind_repos, switch_repo_to_default_branch, SwitchOutcome};
use crate::config::load_workspace_status_config;
use crate::discovery::{collect_snapshots, validate_filter_repos};
use crate::helpers::{normalize_filter_repo, sorted_unique};
use crate::render::render_workspace_status;
use crate::settings::Settings;
use crate::snapshot::{
    build_summary_state, build_verbose_rows, build_workspace_snapshot, non_default_branch_repos,
    repo_snapshots_from_workspace, serialize_workspace_snapshot, visible_workspace_snapshot,
    RepoSnapshot,
};
use crate::update::{run_self_update, run_startup_update};
use crate::update_check::{offer_startup_update, StartupUpdateOffer};
use clap::{Parser, Subcommand};
use std::sync::LazyLock;

/// `--version` text: [`crate::version_label`] without the leading `v`.
static CLI_VERSION: LazyLock<String> = LazyLock::new(|| cli_version_for(&crate::version_label()));

fn cli_version_for(label: &str) -> String {
    label.strip_prefix('v').unwrap_or(label).to_string()
}

#[derive(Parser, Debug)]
#[command(
    name = "myws",
    // The usage line too, whichever installed name started the program.
    bin_name = "myws",
    version = CLI_VERSION.as_str(),
    // `myws help` stays a repo filter, as before `doctor` came.
    disable_help_subcommand = true,
    about = "Workspace git status. TUI on a TTY. --plain / --json for agents.",
    long_about = "Display git repository status across repos in the workspace.\n\n\
On a TTY, this binary opens a ratatui TUI unless you pass --plain, --json,\n\
-v, -p, or -d. -i / --tui forces the TUI even when stdout is not a TTY.\n\
Those headless flags still win over --tui. Agents must pass --plain or --json.\n\
A non-TTY run without those flags prints --plain.\n\n\
--json pretty-prints the snapshot on stdout. Progress from --fetch, --pull,\n\
or --default-branch goes to stderr. --json wins when both --json and --plain\n\
are set. -v applies to --plain only.\n\n\
On a TTY TUI launch, if the last GitHub Release check is older than 6 hours\n\
and a newer published release exists, the process asks whether to update\n\
before the TUI mounts. --plain, --json, and --update skip that check.\n\
y runs the update below. When nothing new was installed, the current\n\
version opens the TUI.\n\n\
--update prints GitHub Release notes for versions newer than this install,\n\
then runs the cargo-dist updater (workspace-status-update). After a new\n\
install it starts the new version with the same arguments minus --update,\n\
so `myws --update` alone opens the TUI in the current folder. When nothing\n\
new was installed (already current, network error, installer failure),\n\
it prints the updater's result and exits with the updater's exit code.\n\
The --update run itself does not open the TUI or apply repo filters. A dev\n\
build (scripts/install-dev.sh) instead rebuilds and reinstalls its checkout.\n\n\
`myws doctor` prints the Doctor setup checkup as plain text to paste, and\n\
exits 1 when a row fails (0 otherwise). It asks the terminal for its\n\
capabilities only when stdin and stdout are both a TTY. To filter a repo\n\
named doctor, pass ./doctor."
)]
struct Cli {
    /// Include hidden repos (`hiddenPaths`) for this launch; the TUI's saved
    /// `.` value is left as is. Never includes `ignoredPaths`.
    #[arg(short = 'a', long = "all")]
    all: bool,

    /// Fetch remotes before status. Progress goes to stderr when --json.
    #[arg(short = 'f', long = "fetch")]
    fetch: bool,

    /// Verbose table in --plain only.
    #[arg(short = 'v', long = "verbose")]
    verbose: bool,

    /// Pull repos that are behind their upstream.
    #[arg(short = 'p', long = "pull")]
    pull: bool,

    /// Switch non-default branches to the default branch and pull.
    #[arg(short = 'd', long = "default-branch")]
    default_branch: bool,

    /// Human text of the workspace snapshot.
    #[arg(long = "plain")]
    plain: bool,

    /// Pretty-printed JSON snapshot on stdout.
    #[arg(long = "json")]
    json: bool,

    /// Force the TUI even when stdout is not a TTY.
    #[arg(short = 'i', long = "tui")]
    tui: bool,

    /// Print GitHub Release notes since this version, run the updater, and
    /// start the new version after a new install.
    #[arg(long = "update")]
    update: bool,

    /// Pin the workspace root (absolute or relative path).
    #[arg(short = 'C', long = "workspace", value_name = "PATH", global = true)]
    workspace: Option<PathBuf>,

    /// Optional workspace-relative repo filters. Named repos bypass hiddenPaths and ignoredPaths.
    #[arg(value_name = "REPO")]
    filter_repos: Vec<String>,

    #[command(subcommand)]
    command: Option<Command>,
}

/// Subcommands. A first word that names one wins over a repo filter of the
/// same name; `./<name>` still filters that repo.
#[derive(Subcommand, Debug, PartialEq, Eq)]
enum Command {
    /// Print the Doctor setup checkup as plain text. Exit 1 when a row fails.
    Doctor,
}

/// Resolve the workspace root to a canonical absolute directory.
///
/// Precedence: CLI `--workspace` / `-C`, then `WS_STATUS_WORKSPACE`, then
/// `current_dir`. Blank or whitespace-only env is unset. A whitespace-only
/// CLI path is an error because the flag was passed. Relative paths join onto
/// `current_dir` before canonicalize. Missing paths and non-directories error;
/// there is no silent fallback.
pub(crate) fn resolve_workspace_root(
    cli_workspace: Option<&Path>,
    env_workspace: Option<&str>,
    current_dir: &Path,
) -> Result<PathBuf, String> {
    let chosen = if let Some(cli) = cli_workspace {
        if cli.as_os_str().is_empty() || cli.to_string_lossy().trim().is_empty() {
            return Err(format!("workspace path is missing: {}", cli.display()));
        }
        join_workspace_path(cli, current_dir)
    } else if let Some(env) = env_workspace.map(str::trim).filter(|s| !s.is_empty()) {
        join_workspace_path(Path::new(env), current_dir)
    } else {
        current_dir.to_path_buf()
    };
    canonicalize_workspace_dir(&chosen)
}

fn join_workspace_path(path: &Path, current_dir: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        current_dir.join(path)
    }
}

fn canonicalize_workspace_dir(path: &Path) -> Result<PathBuf, String> {
    let canonical = path
        .canonicalize()
        .map_err(|_| format!("workspace path is missing: {}", path.display()))?;
    if !canonical.is_dir() {
        return Err(format!(
            "workspace path is not a directory: {}",
            canonical.display()
        ));
    }
    Ok(canonical)
}

/// Carry each checkout's `--fetch` failure from the first status pass into a
/// later pass (after `--pull` or `--default-branch`) that does not fetch.
fn keep_fetch_errors(before: &[RepoSnapshot], after: &mut [RepoSnapshot]) {
    for row in after.iter_mut().filter(|row| row.fetch_error.is_none()) {
        row.fetch_error = before
            .iter()
            .find(|old| old.repo == row.repo)
            .and_then(|old| old.fetch_error.clone());
    }
}

fn say(json: bool, line: &str) {
    if json {
        let _ = writeln!(io::stderr(), "{line}");
    } else {
        let _ = writeln!(io::stdout(), "{line}");
    }
}

/// Id of the `-C` / `--workspace` argument: the only top-level argument
/// that goes with a subcommand.
const WORKSPACE_ARG: &str = "workspace";

/// Parse the command line. Beyond clap's own checks, a subcommand takes no
/// top-level argument from the command line except `-C` / `--workspace`
/// (and `-h` / `--help` / `-V` / `--version`, which clap answers first). The check reads clap's
/// own argument list, so a new flag is covered without a change here. A
/// usage error exits with clap's code `2`.
fn parse_cli<I, T>(args: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    use clap::parser::ValueSource;
    use clap::{CommandFactory, FromArgMatches};

    let mut command = Cli::command();
    let matches = command.try_get_matches_from_mut(args)?;
    if let Some(sub) = matches.subcommand_name() {
        let given = command.get_arguments().find(|arg| {
            let id = arg.get_id().as_str();
            id != WORKSPACE_ARG
                && matches.try_get_raw(id).is_ok()
                && matches.value_source(id) == Some(ValueSource::CommandLine)
        });
        if let Some(arg) = given {
            let name = match arg.get_long() {
                Some(long) => format!("--{long}"),
                None => "a repo filter".to_string(),
            };
            return Err(command.error(
                clap::error::ErrorKind::ArgumentConflict,
                format!("`{sub}` does not take {name}; only -C / --workspace goes with it"),
            ));
        }
    }
    Cli::from_arg_matches(&matches)
}

pub fn cli_main() -> ExitCode {
    crate::crash_report::install_crash_report_hook();
    let args: Vec<OsString> = env::args_os().collect();
    let cli = parse_cli(args.iter().cloned()).unwrap_or_else(|err| err.exit());
    if cli.update {
        return run_self_update(&args);
    }
    // Git runs in its own process group, out of reach of a terminal signal:
    // make SIGINT / SIGTERM / SIGHUP stop it before `myws` exits.
    #[cfg(unix)]
    crate::git::stop_git_on_exit_signals();
    let cwd = match env::current_dir() {
        Ok(p) => p,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    let env_workspace = env::var("WS_STATUS_WORKSPACE").ok();
    let cwd = match resolve_workspace_root(cli.workspace.as_deref(), env_workspace.as_deref(), &cwd)
    {
        Ok(p) => p,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    if cli.command == Some(Command::Doctor) {
        return ExitCode::from(crate::doctor_cli::run(&cwd));
    }
    match run(cli, cwd, &args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => ExitCode::from(code),
    }
}

/// `args` is the full process argv; the startup update passes it on to the
/// new version.
fn run(cli: Cli, cwd: PathBuf, args: &[OsString]) -> Result<(), u8> {
    let filter_repos = sorted_unique(
        cli.filter_repos
            .iter()
            .map(|r| normalize_filter_repo(r))
            .filter(|r| !r.is_empty()),
    );
    let only_repos: Option<BTreeSet<String>> = if filter_repos.is_empty() {
        None
    } else {
        Some(filter_repos.iter().cloned().collect())
    };

    let loaded = match load_workspace_status_config(&cwd) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("{err}");
            return Err(1);
        }
    };

    // Resolve the env-backed settings once, right after the config loads and
    // before the first git call (repo-filter validation runs git), so the
    // `git` key applies to every git spawn.
    let settings = Settings::from_env(&loaded.runtime);
    crate::git::init_git_binary(settings.git.clone());

    if let Some(only) = &only_repos {
        let named: Vec<String> = only.iter().cloned().collect();
        if let Err(unknown) = validate_filter_repos(&cwd, &loaded, &named) {
            eprintln!("Unknown repo: {unknown}");
            return Err(1);
        }
    }

    let mut config = loaded.clone();
    if cli.all {
        config.hidden_paths = Vec::new();
    }

    let flags = crate::tui::HeadlessFlags {
        plain: cli.plain,
        json: cli.json,
        verbose: cli.verbose,
        pull: cli.pull,
        default_branch: cli.default_branch,
        force_tui: cli.tui,
    };
    if crate::tui::should_open_tui(io::stdout().is_terminal(), flags) {
        if offer_startup_update(&settings) == StartupUpdateOffer::RunUpdater {
            // A new install starts the new version: on Unix it replaces this
            // process; elsewhere its exit code ends this run. No new install,
            // or a failed relaunch, opens the current TUI.
            if let Some(code) = run_startup_update(args) {
                return if code == 0 { Ok(()) } else { Err(code) };
            }
        }
        let launch = crate::tui::collect_full_snapshot(
            &cwd,
            &loaded,
            &filter_repos,
            cli.all,
            settings.fetch_concurrency,
        );
        return crate::tui::run_tui(crate::tui::TuiOpts {
            cwd,
            snapshot: launch.snapshot,
            refresh_seed: launch.refresh_seed,
            config: loaded,
            settings,
            start_fetch: cli.fetch,
        });
    }

    let force_json = cli.json;
    if cli.fetch {
        say(
            force_json,
            "🔄 Fetching from remotes (this may take a moment)...",
        );
        say(force_json, "");
    }

    let mut snapshots = collect_snapshots(
        &cwd,
        cli.fetch,
        &config,
        only_repos.as_ref(),
        settings.fetch_concurrency,
    );
    let prefixes = &config.branch_prefixes;
    let mut summary = build_summary_state(&snapshots, prefixes);

    if cli.pull && !summary.sync_behind.is_empty() {
        say(force_json, "⬇️ Pulling repos that are behind...");
        say(force_json, "");
        for line in pull_behind_repos(&cwd, &sorted_unique(summary.sync_behind.iter().cloned())) {
            say(force_json, &line);
        }
        say(force_json, "");
        say(force_json, "🔄 Re-checking status after pull...");
        say(force_json, "");
        let mut rechecked = collect_snapshots(
            &cwd,
            false,
            &config,
            only_repos.as_ref(),
            settings.fetch_concurrency,
        );
        keep_fetch_errors(&snapshots, &mut rechecked);
        snapshots = rechecked;
        summary = build_summary_state(&snapshots, prefixes);
    }

    if cli.default_branch {
        let to_switch = non_default_branch_repos(&summary);
        if to_switch.is_empty() {
            say(force_json, "  ℹ️ No non-default branches found to switch");
        } else {
            say(force_json, "🔄 Switching to default branch and pulling...");
            say(force_json, "");
            let mut switched = 0u32;
            for repo in &to_switch {
                let Some(snapshot) = snapshots.iter().find(|s| s.repo == *repo) else {
                    continue;
                };
                let (outcome, lines) = switch_repo_to_default_branch(
                    repo,
                    &snapshot.branch,
                    &cwd,
                    snapshot.default_branch_override.as_deref(),
                );
                for line in lines {
                    say(force_json, &line);
                }
                if outcome == SwitchOutcome::Switched {
                    switched += 1;
                }
            }
            if switched > 0 {
                say(force_json, "");
                say(force_json, "🔄 Re-checking status after switch...");
                say(force_json, "");
                let mut rechecked = collect_snapshots(
                    &cwd,
                    false,
                    &config,
                    only_repos.as_ref(),
                    settings.fetch_concurrency,
                );
                keep_fetch_errors(&snapshots, &mut rechecked);
                snapshots = rechecked;
            }
        }
    }

    let workspace =
        build_workspace_snapshot(&snapshots, &loaded.hidden_paths, cli.all, &filter_repos);
    let published = visible_workspace_snapshot(&workspace);

    if force_json {
        print!("{}", serialize_workspace_snapshot(&published));
        return Ok(());
    }

    let visible = repo_snapshots_from_workspace(&published);
    let visible_summary = build_summary_state(&visible, prefixes);
    let verbose = build_verbose_rows(&visible, prefixes);
    for line in render_workspace_status(&visible, &visible_summary, &verbose, cli.verbose) {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn unique_dir(tag: &str) -> PathBuf {
        let dir = crate::testutil::unique_dir(&format!("ws-root-{tag}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn canonical(path: &Path) -> PathBuf {
        path.canonicalize().unwrap()
    }

    #[test]
    fn cli_version_matches_version_label() {
        use clap::CommandFactory;
        assert_eq!(cli_version_for("v0.1.224"), "0.1.224");
        assert_eq!(
            cli_version_for("v0.1.224-dev (abc1234)"),
            "0.1.224-dev (abc1234)"
        );
        assert_eq!(
            Cli::command().get_version(),
            Some(cli_version_for(&crate::version_label()).as_str())
        );
    }

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        parse_cli(std::iter::once("myws").chain(args.iter().copied()))
    }

    #[test]
    fn doctor_subcommand_wins_over_a_repo_filter_named_doctor() {
        let cli = parse(&["doctor"]).unwrap();
        assert_eq!(cli.command, Some(Command::Doctor));
        assert!(cli.filter_repos.is_empty());

        let cli = parse(&["./doctor"]).unwrap();
        assert_eq!(cli.command, None);
        assert_eq!(cli.filter_repos, vec!["./doctor".to_string()]);
        assert_eq!(normalize_filter_repo(&cli.filter_repos[0]), "doctor");

        for args in [&["-C", "ws", "doctor"][..], &["doctor", "-C", "ws"][..]] {
            let cli = parse(args).unwrap();
            assert_eq!(cli.command, Some(Command::Doctor), "{args:?}");
            assert_eq!(cli.workspace.as_deref(), Some(Path::new("ws")), "{args:?}");
        }
    }

    #[test]
    fn doctor_takes_no_repo_filter_and_no_mode_flag() {
        for args in [
            &["doctor", "app"][..],
            &["--json", "doctor"][..],
            &["-a", "doctor"][..],
            &["doctor", "--plain"][..],
        ] {
            let err = parse(args).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{args:?}: {err}");
        }
        let cli = parse(&["app", "doctor"]).unwrap();
        assert_eq!(cli.command, None);
        assert_eq!(
            cli.filter_repos,
            vec!["app".to_string(), "doctor".to_string()]
        );
        assert!(parse(&["--json", "doctor"])
            .unwrap_err()
            .to_string()
            .contains("`doctor` does not take --json"));
        // No `help` subcommand: `help` is still a repo filter.
        let cli = parse(&["help"]).unwrap();
        assert_eq!(cli.command, None);
        assert_eq!(cli.filter_repos, vec!["help".to_string()]);
    }

    /// `-V` / `--version` is a top-level flag: before `doctor` clap prints the
    /// version, after it the subcommand does not know it (usage error, 2).
    #[test]
    fn version_flag_works_only_before_doctor() {
        for args in [&["doctor", "-V"][..], &["doctor", "--version"][..]] {
            let err = parse(args).unwrap_err();
            assert_eq!(
                err.kind(),
                clap::error::ErrorKind::UnknownArgument,
                "{args:?}"
            );
            assert_eq!(err.exit_code(), 2, "{args:?}: {err}");
        }
        for args in [&["-V", "doctor"][..], &["--version", "doctor"][..]] {
            let err = parse(args).unwrap_err();
            assert_eq!(
                err.kind(),
                clap::error::ErrorKind::DisplayVersion,
                "{args:?}"
            );
            assert_eq!(err.exit_code(), 0, "{args:?}");
        }
    }

    /// Every top-level argument clap knows, except `-C` and help / version,
    /// is a usage error with `doctor`, so a new flag is covered here
    /// without a change to the test.
    #[test]
    fn every_top_level_argument_but_workspace_is_a_usage_error_with_doctor() {
        use clap::CommandFactory;
        let mut checked = 0;
        for arg in Cli::command().get_arguments() {
            let id = arg.get_id().as_str();
            if [WORKSPACE_ARG, "help", "version"].contains(&id) {
                continue;
            }
            let args: Vec<String> = if arg.is_positional() {
                // After `doctor` a positional is the subcommand's to refuse.
                vec!["doctor".into(), "app".into()]
            } else {
                let long = arg.get_long().expect("flags have a long name");
                let mut args = vec![format!("--{long}")];
                if arg.get_action().takes_values() {
                    args.push("x".into());
                }
                args.push("doctor".into());
                args
            };
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let err = parse(&refs).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{args:?}: {err}");
            checked += 1;
        }
        assert!(
            checked >= 10,
            "flags and the repo filter were checked: {checked}"
        );
    }

    #[test]
    fn resolve_workspace_root_cli_beats_env_and_cwd() {
        let cli_dir = unique_dir("cli");
        let env_dir = unique_dir("env");
        let cwd_dir = unique_dir("cwd");
        let got = resolve_workspace_root(
            Some(cli_dir.as_path()),
            Some(env_dir.to_str().unwrap()),
            &cwd_dir,
        )
        .unwrap();
        assert_eq!(got, canonical(&cli_dir));
        let _ = fs::remove_dir_all(&cli_dir);
        let _ = fs::remove_dir_all(&env_dir);
        let _ = fs::remove_dir_all(&cwd_dir);
    }

    #[test]
    fn resolve_workspace_root_env_beats_cwd_when_flag_is_none() {
        let env_dir = unique_dir("env");
        let cwd_dir = unique_dir("cwd");
        let got = resolve_workspace_root(None, Some(env_dir.to_str().unwrap()), &cwd_dir).unwrap();
        assert_eq!(got, canonical(&env_dir));
        let _ = fs::remove_dir_all(&env_dir);
        let _ = fs::remove_dir_all(&cwd_dir);
    }

    #[test]
    fn resolve_workspace_root_blank_and_whitespace_env_are_ignored() {
        let cwd_dir = unique_dir("cwd");
        let expected = canonical(&cwd_dir);
        let blank = resolve_workspace_root(None, Some(""), &cwd_dir).unwrap();
        let whitespace = resolve_workspace_root(None, Some(" \t\n"), &cwd_dir).unwrap();
        assert_eq!(blank, expected);
        assert_eq!(whitespace, expected);
        let _ = fs::remove_dir_all(&cwd_dir);
    }

    #[test]
    fn resolve_workspace_root_missing_path_errors() {
        let cwd_dir = unique_dir("cwd");
        let missing = cwd_dir.join("no-such-workspace");
        let err = resolve_workspace_root(Some(missing.as_path()), None, &cwd_dir).unwrap_err();
        assert!(
            err.contains("missing"),
            "missing path should say it is missing: {err}"
        );
        assert!(
            err.contains("no-such-workspace"),
            "missing path error should include the path: {err}"
        );
        let env_err =
            resolve_workspace_root(None, Some(missing.to_str().unwrap()), &cwd_dir).unwrap_err();
        assert!(
            env_err.contains("missing"),
            "missing env path should say it is missing: {env_err}"
        );
        let _ = fs::remove_dir_all(&cwd_dir);
    }

    #[test]
    fn resolve_workspace_root_file_path_errors() {
        let cwd_dir = unique_dir("cwd");
        let file = cwd_dir.join("not-a-dir");
        fs::write(&file, b"x").unwrap();
        let err = resolve_workspace_root(Some(file.as_path()), None, &cwd_dir).unwrap_err();
        assert!(
            err.contains("not a directory"),
            "file path should say it is not a directory: {err}"
        );
        assert!(
            err.contains("not-a-dir"),
            "file path error should include the path: {err}"
        );
        let _ = fs::remove_dir_all(&cwd_dir);
    }

    #[test]
    fn resolve_workspace_root_relative_path_joins_current_dir() {
        let cwd_dir = unique_dir("cwd");
        let child = cwd_dir.join("child");
        fs::create_dir(&child).unwrap();
        let got = resolve_workspace_root(Some(Path::new("child")), None, &cwd_dir).unwrap();
        assert_eq!(got, canonical(&child));
        let env_got = resolve_workspace_root(None, Some("child"), &cwd_dir).unwrap();
        assert_eq!(env_got, canonical(&child));
        let _ = fs::remove_dir_all(&cwd_dir);
    }

    #[test]
    fn resolve_workspace_root_whitespace_cli_is_error() {
        let cwd_dir = unique_dir("cwd");
        let err = resolve_workspace_root(Some(Path::new("   ")), None, &cwd_dir).unwrap_err();
        assert_ne!(err, String::new());
        let _ = fs::remove_dir_all(&cwd_dir);
    }
}
