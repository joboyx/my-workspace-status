//! Fixture e2e: temp workspace, Rust --json shape and --plain omit hidden repos.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "common/fixture.rs"]
mod fixture;

use fixture::{git_env, unique_root};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_workspace-status"))
}

fn git(cwd: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(cwd);
    for (k, v) in git_env() {
        cmd.env(k, v);
    }
    let status = cmd.status().expect("git runs");
    assert!(status.success(), "git {args:?} failed");
}

fn seed_repo(workspace: &Path, name: &str, branch: &str, dirty: bool) {
    let repo = workspace.join(name);
    fs::create_dir_all(&repo).unwrap();
    let init = Command::new("git")
        .args(["init", "-q", "-b", branch])
        .current_dir(&repo)
        .envs(git_env())
        .status();
    if !init.map(|s| s.success()).unwrap_or(false) {
        git(&repo, &["init", "-q"]);
        git(&repo, &["checkout", "-q", "-b", branch]);
    }
    fs::write(repo.join("README.md"), format!("# {name}\n")).unwrap();
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "-q", "-m", &format!("seed {name}")]);
    if dirty {
        fs::write(repo.join("README.md"), format!("# {name}\ndirty\n")).unwrap();
    }
}

fn fixture() -> (PathBuf, PathBuf) {
    let root = unique_root("workspace-status-rs");
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    seed_repo(&workspace, "app", "main", true);
    seed_repo(&workspace, "lib", "main", false);
    seed_repo(&workspace, "notes", "main", true);
    fs::write(
        workspace.join(".workspace-status-config.json"),
        "{\n  \"hiddenPaths\": [\"notes\"]\n}\n",
    )
    .unwrap();
    (root, workspace)
}

/// Empty `XDG_CONFIG_HOME` beside the workspace (under the test's temp root),
/// so an operator user config file cannot change the result.
fn user_config_home(workspace: &Path) -> PathBuf {
    let dir = workspace
        .parent()
        .expect("workspace parent")
        .join("xdg-config");
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// UI-state store path beside the workspace (under the test's temp root),
/// so an operator `ui-state.json` cannot change the result. Not created.
fn ui_store(workspace: &Path) -> PathBuf {
    workspace
        .parent()
        .expect("workspace parent")
        .join("state")
        .join("ui-state.json")
}

/// Drop a parent `WS_STATUS_WORKSPACE`, and isolate the user config file
/// and the UI-state store.
fn isolate_env(cmd: &mut Command, workspace: &Path) {
    cmd.env_remove("WS_STATUS_WORKSPACE");
    cmd.env("XDG_CONFIG_HOME", user_config_home(workspace));
    cmd.env("WS_STATUS_UI_STORE", ui_store(workspace));
}

fn run_json(workspace: &Path, args: &[&str]) -> serde_json::Value {
    let mut cmd = Command::new(bin());
    cmd.args(args).current_dir(workspace).env("TERM", "dumb");
    isolate_env(&mut cmd, workspace);
    for (k, v) in git_env() {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run binary");
    assert!(
        out.status.success(),
        "command failed: {}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).expect("json stdout")
}

fn run_plain(workspace: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new(bin());
    cmd.args(args).current_dir(workspace).env("TERM", "dumb");
    isolate_env(&mut cmd, workspace);
    for (k, v) in git_env() {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run binary");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn json_and_plain_match_snapshot_fixture() {
    let (root, workspace) = fixture();
    let snapshot = run_json(&workspace, &["--json"]);
    let plain = run_plain(&workspace, &["--plain"]);

    assert_eq!(snapshot["version"], 2);
    assert_eq!(snapshot["showHidden"], false);
    assert_eq!(snapshot["filterRepos"], serde_json::json!([]));
    assert_eq!(snapshot["hiddenPaths"], serde_json::json!(["notes"]));
    let repos: Vec<&str> = snapshot["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["repo"].as_str().unwrap())
        .collect();
    assert_eq!(repos, vec!["app", "lib"]);

    let app = snapshot["repos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["repo"] == "app")
        .unwrap();
    assert_eq!(app["hidden"], false);
    assert_eq!(app["branch"], "main");
    assert_eq!(app["syncStatus"], "no-upstream");
    assert_eq!(app["checkoutKind"], "primary");
    assert_eq!(app["hasUnstaged"], true);
    assert_eq!(
        app["changes"],
        serde_json::json!([{ "path": "README.md", "unstagedStatus": "M" }])
    );

    let lib = snapshot["repos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["repo"] == "lib")
        .unwrap();
    assert_eq!(lib["hasUnstaged"], false);
    assert_eq!(lib["changes"], serde_json::json!([]));

    assert!(!repos.contains(&"notes"));
    assert!(plain.contains("File changes"));
    assert!(plain.contains("app"));
    assert!(plain.contains("README.md"));
    assert!(!plain.contains("notes"));
    assert!(!String::from_utf8_lossy(
        &Command::new(bin())
            .args(["--json"])
            .current_dir(&workspace)
            .env_remove("WS_STATUS_WORKSPACE")
            .env("XDG_CONFIG_HOME", user_config_home(&workspace))
            .output()
            .unwrap()
            .stdout
    )
    .contains("🔄"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn json_all_and_plain_all_include_hidden() {
    let (root, workspace) = fixture();
    let snapshot = run_json(&workspace, &["--json", "--all"]);
    let notes = snapshot["repos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["repo"] == "notes")
        .expect("notes present");
    assert_eq!(notes["hidden"], true);
    assert_eq!(snapshot["showHidden"], true);
    assert_eq!(notes["hasUnstaged"], true);

    let plain = run_plain(&workspace, &["--plain", "--all"]);
    assert!(plain.contains("notes"));
    let _ = fs::remove_dir_all(root);
}

/// The TUI's saved "show hidden repos" toggle never reaches `--json` or
/// `--plain`: they show hidden repos only with `-a`, and leave the store
/// byte-identical.
#[test]
fn json_and_plain_ignore_the_saved_show_hidden_toggle() {
    let (root, workspace) = fixture();
    let store = ui_store(&workspace);
    fs::create_dir_all(store.parent().unwrap()).unwrap();
    let body = format!(
        "{{\n  \"version\": 1,\n  \"activitySparkline\": false,\n  \"showHidden\": {{\n    \"{}\": true\n  }}\n}}\n",
        workspace_status::tui::workspace_store_id(&workspace)
    );
    fs::write(&store, &body).unwrap();

    let snapshot = run_json(&workspace, &["--json"]);
    assert_eq!(snapshot["showHidden"], false);
    assert!(
        !snapshot["repos"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["repo"] == "notes"),
        "hidden notes stays out of --json"
    );
    let plain = run_plain(&workspace, &["--plain"]);
    assert!(
        !plain.contains("notes"),
        "hidden notes stays out of --plain"
    );
    assert_eq!(fs::read_to_string(&store).unwrap(), body, "byte-identical");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn json_fetch_stdout_stays_parseable() {
    let (root, workspace) = fixture();
    let mut cmd = Command::new(bin());
    cmd.args(["--json", "--fetch"])
        .current_dir(&workspace)
        .env("TERM", "dumb")
        .env_remove("WS_STATUS_WORKSPACE")
        .env("XDG_CONFIG_HOME", user_config_home(&workspace))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in git_env() {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success());
    let snapshot: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(snapshot["version"], 2);
    let repos: Vec<&str> = snapshot["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["repo"].as_str().unwrap())
        .collect();
    assert_eq!(repos, vec!["app", "lib"]);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn json_wins_over_plain() {
    let (root, workspace) = fixture();
    let snapshot = run_json(&workspace, &["--json", "--plain"]);
    assert_eq!(snapshot["version"], 2);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn named_filter_includes_hidden_and_unknown_exits() {
    let (root, workspace) = fixture();
    let snapshot = run_json(&workspace, &["--json", "notes"]);
    assert_eq!(snapshot["filterRepos"], serde_json::json!(["notes"]));
    assert_eq!(snapshot["repos"][0]["repo"], "notes");
    assert_eq!(snapshot["repos"][0]["hidden"], true);

    let mut cmd = Command::new(bin());
    cmd.args(["--json", "missing-repo"])
        .current_dir(&workspace)
        .env_remove("WS_STATUS_WORKSPACE")
        .env("XDG_CONFIG_HOME", user_config_home(&workspace));
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Unknown repo: missing-repo"));
    let _ = fs::remove_dir_all(root);
}

/// Every installed name runs the app. Only the old `ws` says to use `myws`,
/// on stderr, so its `--json` stdout stays one JSON document.
#[test]
fn every_installed_name_prints_the_snapshot_and_only_ws_points_to_myws() {
    let (root, workspace) = fixture();
    for (bin, stderr) in [
        (env!("CARGO_BIN_EXE_myws"), ""),
        (env!("CARGO_BIN_EXE_workspace-status"), ""),
        (
            env!("CARGO_BIN_EXE_ws"),
            "ws is now myws. ws still works for now; a later release removes it.\n",
        ),
    ] {
        let out = Command::new(bin)
            .args(["--json"])
            .current_dir(&workspace)
            .env("TERM", "dumb")
            .env_remove("WS_STATUS_WORKSPACE")
            .env("XDG_CONFIG_HOME", user_config_home(&workspace))
            .output()
            .unwrap();
        assert!(out.status.success(), "{bin}");
        let snapshot: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(snapshot["version"], 2, "{bin}");
        assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{bin}");
    }
    let _ = fs::remove_dir_all(root);
}

/// The help and the version name the command `myws`, also when an old name
/// started the program.
#[test]
fn help_and_version_name_the_command_myws() {
    for bin in [env!("CARGO_BIN_EXE_myws"), env!("CARGO_BIN_EXE_ws")] {
        let stdout = |arg: &str| {
            let out = Command::new(bin).arg(arg).output().unwrap();
            assert!(out.status.success(), "{bin} {arg}");
            String::from_utf8(out.stdout).unwrap()
        };
        assert!(stdout("--help").contains("Usage: myws "), "{bin}");
        assert!(stdout("--version").starts_with("myws "), "{bin}");
    }
}

#[test]
fn default_without_flags_is_plain() {
    let (root, workspace) = fixture();
    let plain = run_plain(&workspace, &[]);
    assert!(plain.contains("File changes"));
    assert!(plain.contains("app"));
    let _ = fs::remove_dir_all(root);
}

/// Commit one file in `repo`.
fn commit_file(repo: &Path, name: &str) {
    fs::write(repo.join(name), format!("{name}\n")).unwrap();
    git(repo, &["add", name]);
    git(repo, &["commit", "-q", "-m", name]);
}

#[test]
fn json_names_a_force_pushed_upstream_and_omits_it_elsewhere() {
    let root = unique_root("workspace-status-rewrite");
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    // A maintainer pushes base + 2 bot commits, the checkout clones them,
    // then the maintainer drops the bot commits and force-pushes a release.
    let remote = root.join("remote.git");
    git(&root, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    let maint = root.join("maint");
    fs::create_dir_all(&maint).unwrap();
    git(&maint, &["init", "-q", "-b", "main"]);
    git(
        &maint,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    for name in ["base.txt", "bot1.txt", "bot2.txt"] {
        commit_file(&maint, name);
    }
    git(&maint, &["push", "-q", "-u", "origin", "main"]);
    git(
        &workspace,
        &["clone", "-q", remote.to_str().unwrap(), "rewritten"],
    );
    git(&maint, &["reset", "-q", "--hard", "HEAD~2"]);
    commit_file(&maint, "release.txt");
    git(&maint, &["push", "-q", "--force", "origin", "main"]);
    git(&workspace.join("rewritten"), &["fetch", "-q"]);
    seed_repo(&workspace, "plain", "main", false);

    let snapshot = run_json(&workspace, &["--json"]);
    let repos = snapshot["repos"].as_array().unwrap();
    let rewritten = repos.iter().find(|r| r["repo"] == "rewritten").unwrap();
    assert_eq!(rewritten["syncStatus"], "diverged");
    assert_eq!(rewritten["syncNote"], "diverged (ahead 2, behind 1)");
    let rewrite = rewritten["upstreamRewrite"].as_object().expect("object");
    assert_eq!(rewrite["upstream"], "origin/main");
    assert_eq!(rewrite["dropped"], 2);
    assert_eq!(rewrite["yours"], 0);
    assert_eq!(rewrite["forkPoint"].as_str().unwrap().len(), 40);
    let mut keys: Vec<&str> = rewrite.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["dropped", "forkPoint", "upstream", "yours"]);

    let plain_repo = repos.iter().find(|r| r["repo"] == "plain").unwrap();
    assert!(plain_repo.get("upstreamRewrite").is_none(), "{plain_repo}");

    let plain = run_plain(&workspace, &["--plain"]);
    assert!(
        !plain.contains("force-pushed"),
        "the plain report is unchanged:\n{plain}"
    );
    let _ = fs::remove_dir_all(root);
}

/// New empty temp dir for one test.
fn temp_root(tag: &str) -> PathBuf {
    let root = unique_root(&format!("workspace-status-{tag}"));
    fs::create_dir_all(root.join("workspace")).unwrap();
    root
}

#[test]
fn json_and_plain_name_a_deleted_upstream_gone() {
    let root = temp_root("gone");
    let workspace = root.join("workspace");
    git(&root, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    let remote = root.join("remote.git");
    seed_repo(&workspace, "pruned", "main", false);
    let pruned = workspace.join("pruned");
    git(
        &pruned,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&pruned, &["push", "-q", "-u", "origin", "main"]);
    git(&pruned, &["checkout", "-q", "-b", "feature/merged"]);
    git(&pruned, &["push", "-q", "-u", "origin", "feature/merged"]);
    // The forge deletes the branch after its PR merged; the push --delete
    // also drops origin/feature/merged, as a pruning fetch would.
    git(
        &pruned,
        &["push", "-q", "origin", "--delete", "feature/merged"],
    );

    let snapshot = run_json(&workspace, &["--json"]);
    let row = &snapshot["repos"][0];
    assert_eq!(row["repo"], "pruned");
    assert_eq!(row["syncStatus"], "gone", "{row}");
    assert_eq!(row["syncNote"], "upstream gone", "{row}");

    let plain = run_plain(&workspace, &["--plain", "--verbose"]);
    assert!(plain.contains("upstream gone"), "{plain}");
    assert!(!plain.contains("✅ current"), "{plain}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn plain_groups_fix_branches_and_configured_prefixes() {
    let root = temp_root("branch-prefixes");
    let workspace = root.join("workspace");
    seed_repo(&workspace, "api", "fix/login", false);
    seed_repo(&workspace, "app", "hotfix/crash", false);
    seed_repo(&workspace, "lib", "spike/cache", false);
    seed_repo(&workspace, "web", "try-cache", false);

    let plain = run_plain(&workspace, &["--plain", "--verbose"]);
    assert!(plain.contains("🐛 fix/login"), "{plain}");
    assert!(plain.contains("🐛 hotfix/crash"), "{plain}");
    assert!(
        plain.contains(
            "  🐛 bugfix:\n    - api [fix/login]\n    - app [hotfix/crash]\n  🌿 unknown:\n    - lib [spike/cache]\n    - web [try-cache]\n"
        ),
        "{plain}"
    );

    fs::write(
        workspace.join(".workspace-status-config.json"),
        r#"{"branchPrefixes": {"spike/": "feature"}}"#,
    )
    .unwrap();
    let plain = run_plain(&workspace, &["--plain", "--verbose"]);
    assert!(plain.contains("🚧 spike/cache"), "{plain}");
    assert!(
        plain.contains(
            "  🚧 feature:\n    - lib [spike/cache]\n  🐛 bugfix:\n    - api [fix/login]\n    - app [hotfix/crash]\n  🌿 unknown:\n    - web [try-cache]\n"
        ),
        "{plain}"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn fetch_failure_is_named_in_json_and_plain_and_exit_stays_zero() {
    let root = temp_root("fetch-error");
    let workspace = root.join("workspace");
    seed_repo(&workspace, "offline", "main", false);
    let missing = root.join("missing.git");
    git(
        &workspace.join("offline"),
        &["remote", "add", "origin", missing.to_str().unwrap()],
    );
    seed_repo(&workspace, "local", "main", false);

    // run_json asserts exit 0: a failed fetch is reported, not fatal.
    let snapshot = run_json(&workspace, &["--json", "--fetch"]);
    let repos = snapshot["repos"].as_array().unwrap();
    let offline = repos.iter().find(|r| r["repo"] == "offline").unwrap();
    let reason = offline["fetchError"].as_str().unwrap_or_else(|| {
        panic!("offline must name its fetch failure: {offline}");
    });
    assert!(
        reason.contains("does not appear to be a git repository"),
        "{reason}"
    );
    let local = repos.iter().find(|r| r["repo"] == "local").unwrap();
    assert!(local.get("fetchError").is_none(), "{local}");
    let without_fetch = run_json(&workspace, &["--json"]);
    assert!(
        without_fetch["repos"][0].get("fetchError").is_none(),
        "no fetch, no field: {without_fetch}"
    );

    let plain = run_plain(&workspace, &["--plain", "--fetch"]);
    assert!(
        plain.contains("offline [main] - fetch failed: "),
        "plain must name the failed fetch:\n{plain}"
    );
    assert!(!plain.contains("local [main] - fetch failed"), "{plain}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn merged_into_default_skips_same_commit_as_default_tip() {
    let root = unique_root("workspace-status-merge-mark");
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).unwrap();

    seed_repo(&workspace, "fresh", "main", false);
    git(
        &workspace.join("fresh"),
        &["checkout", "-q", "-b", "feature/just-created"],
    );

    seed_repo(&workspace, "landed", "main", false);
    let landed = workspace.join("landed");
    git(&landed, &["checkout", "-q", "-b", "feature/landed"]);
    fs::write(landed.join("landed.txt"), "unique then merged\n").unwrap();
    git(&landed, &["add", "landed.txt"]);
    git(&landed, &["commit", "-q", "-m", "landed unique"]);
    git(&landed, &["checkout", "-q", "main"]);
    git(
        &landed,
        &[
            "merge",
            "--no-ff",
            "-q",
            "-m",
            "merge landed",
            "feature/landed",
        ],
    );
    git(&landed, &["checkout", "-q", "feature/landed"]);

    let snapshot = run_json(&workspace, &["--json"]);
    let repos = snapshot["repos"].as_array().unwrap();
    let fresh = repos.iter().find(|r| r["repo"] == "fresh").unwrap();
    let landed_row = repos.iter().find(|r| r["repo"] == "landed").unwrap();
    assert_eq!(fresh["branch"], "feature/just-created");
    assert_eq!(
        fresh["mergedIntoDefault"], false,
        "HEAD equal to the default tip is not merged: {fresh}"
    );
    assert_eq!(landed_row["branch"], "feature/landed");
    assert_eq!(
        landed_row["mergedIntoDefault"], true,
        "strict ancestor of default must stay merged: {landed_row}"
    );

    let plain = run_plain(&workspace, &["--plain", "--verbose"]);
    assert!(
        plain.contains("feature/just-created 🌱"),
        "plain must mark a default-tip branch open:\n{plain}"
    );
    assert!(
        !plain.contains("feature/just-created ✅"),
        "plain must not mark a default-tip branch merged:\n{plain}"
    );
    assert!(
        plain.contains("feature/landed ✅"),
        "plain must keep the merged mark on a strict ancestor:\n{plain}"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn user_config_file_layers_under_workspace_file() {
    let (root, workspace) = fixture();
    let workspace_file = workspace.join(".workspace-status-config.json");
    fs::remove_file(&workspace_file).unwrap();
    let user_file = user_config_home(&workspace)
        .join("my-workspace-status")
        .join("config.json");
    fs::create_dir_all(user_file.parent().unwrap()).unwrap();
    fs::write(&user_file, "{\"hiddenPaths\": [\"notes\"]}\n").unwrap();
    let repo_names = |snapshot: &serde_json::Value| -> Vec<String> {
        snapshot["repos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["repo"].as_str().unwrap().to_string())
            .collect()
    };

    let snapshot = run_json(&workspace, &["--json"]);
    assert_eq!(snapshot["hiddenPaths"], serde_json::json!(["notes"]));
    assert_eq!(repo_names(&snapshot), vec!["app", "lib"]);

    let all = run_json(&workspace, &["--json", "--all"]);
    assert_eq!(
        repo_names(&all),
        vec!["app", "lib", "notes"],
        "-a clears hiddenPaths the user file set"
    );

    fs::write(&workspace_file, "{\"hiddenPaths\": [\"lib\"]}\n").unwrap();
    let snapshot = run_json(&workspace, &["--json"]);
    assert_eq!(
        snapshot["hiddenPaths"],
        serde_json::json!(["lib"]),
        "workspace hiddenPaths replaces the user list"
    );
    assert_eq!(repo_names(&snapshot), vec!["app", "notes"]);

    fs::write(&user_file, "{\"hiddenPaths\": [], \"maxDepth\": 0}\n").unwrap();
    let mut cmd = Command::new(bin());
    cmd.args(["--json"])
        .current_dir(&workspace)
        .env("TERM", "dumb");
    isolate_env(&mut cmd, &workspace);
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        format!(
            "{} maxDepth must be a positive integer",
            user_file.display()
        )
    );
    let _ = fs::remove_dir_all(root);
}

/// Write an executable `git` wrapper that touches `marker`, then runs git.
#[cfg(unix)]
fn git_wrapper(path: &Path, marker: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(
        path,
        format!("#!/bin/sh\n: > '{}'\nexec git \"$@\"\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn config_git_key_drives_json_and_env_overrides_it() {
    let (root, workspace) = fixture();
    let cfg_git = root.join("cfg-git");
    let cfg_marker = root.join("cfg-git-used");
    let env_git = root.join("env-git");
    let env_marker = root.join("env-git-used");
    git_wrapper(&cfg_git, &cfg_marker);
    git_wrapper(&env_git, &env_marker);
    let user_file = user_config_home(&workspace)
        .join("my-workspace-status")
        .join("config.json");
    fs::create_dir_all(user_file.parent().unwrap()).unwrap();
    fs::write(
        &user_file,
        format!("{{\"git\": \"{}\"}}\n", cfg_git.display()),
    )
    .unwrap();
    let run_args = |args: &[&str], env_git_value: Option<&str>| {
        let _ = fs::remove_file(&cfg_marker);
        let _ = fs::remove_file(&env_marker);
        let mut cmd = Command::new(bin());
        cmd.args(args)
            .current_dir(&workspace)
            .env("TERM", "dumb")
            .env_remove("WORKSPACE_STATUS_GIT");
        isolate_env(&mut cmd, &workspace);
        if let Some(value) = env_git_value {
            cmd.env("WORKSPACE_STATUS_GIT", value);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        (cfg_marker.exists(), env_marker.exists())
    };
    let run = |env_git_value: Option<&str>| run_args(&["--json"], env_git_value);

    assert_eq!(run(None), (true, false), "config git used when env unset");
    assert_eq!(
        run(Some(env_git.to_str().unwrap())),
        (false, true),
        "WORKSPACE_STATUS_GIT wins over config git"
    );
    assert_eq!(
        run(Some("")),
        (true, false),
        "empty WORKSPACE_STATUS_GIT falls through to config git"
    );
    // A named repo runs git (linked-worktree lookup) before any collect.
    assert_eq!(
        run_args(&["--json", "app"], None),
        (true, false),
        "config git used with a repo filter"
    );
    assert_eq!(
        run_args(&["--json", "app"], Some(env_git.to_str().unwrap())),
        (false, true),
        "WORKSPACE_STATUS_GIT wins with a repo filter"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn invalid_config_runtime_key_fails_naming_file_and_key() {
    let (root, workspace) = fixture();
    let user_file = user_config_home(&workspace)
        .join("my-workspace-status")
        .join("config.json");
    fs::create_dir_all(user_file.parent().unwrap()).unwrap();
    fs::write(&user_file, "{\"viewedStore\": \"relative/viewed.json\"}\n").unwrap();
    let run_plain_err = || {
        let mut cmd = Command::new(bin());
        cmd.args(["--plain"])
            .current_dir(&workspace)
            .env("TERM", "dumb");
        isolate_env(&mut cmd, &workspace);
        let out = cmd.output().unwrap();
        assert!(!out.status.success());
        String::from_utf8_lossy(&out.stderr).trim_end().to_string()
    };
    assert_eq!(
        run_plain_err(),
        format!(
            "{} viewedStore must be an absolute path or a path that starts with ~/",
            user_file.display()
        )
    );
    let _ = fs::remove_dir_all(root);
}

/// A committed workspace file must not pick the git binary: `"git": "sh"`
/// would run a repo file named after the git subcommand.
#[test]
fn workspace_file_git_key_is_rejected() {
    let (root, workspace) = fixture();
    let marker = workspace.join("app").join("ran");
    fs::write(
        workspace.join("app").join("rev-parse"),
        format!(": > '{}'\n", marker.display()),
    )
    .unwrap();
    fs::write(
        workspace.join(".workspace-status-config.json"),
        "{\"hiddenPaths\": [], \"git\": \"sh\"}\n",
    )
    .unwrap();
    let user_file = user_config_home(&workspace)
        .join("my-workspace-status")
        .join("config.json");
    for args in [&["--json"][..], &["--plain"][..]] {
        let mut cmd = Command::new(bin());
        cmd.args(args)
            .current_dir(&workspace)
            .env("TERM", "dumb")
            .env_remove("WORKSPACE_STATUS_GIT");
        isolate_env(&mut cmd, &workspace);
        let out = cmd.output().unwrap();
        assert!(!out.status.success(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim_end(),
            format!(
                ".workspace-status-config.json git is only allowed in the user config file ({}) or WORKSPACE_STATUS_GIT",
                user_file.display()
            ),
            "{args:?}"
        );
        assert!(!marker.exists(), "no repo file ran ({args:?})");
    }
    let _ = fs::remove_dir_all(root);
}

/// Fixture plus dirty repos under `tmp/` and in `tmpfoo`, with
/// `hiddenPaths: ["notes"]` and `ignoredPaths: ["tmp"]`. Dirty so a leak
/// would show in `--plain`.
fn hidden_and_ignored_fixture() -> (PathBuf, PathBuf) {
    let (root, workspace) = fixture();
    fs::create_dir_all(workspace.join("tmp/deep")).unwrap();
    seed_repo(&workspace, "tmp/scratch", "main", true);
    seed_repo(&workspace, "tmp/deep/x", "main", true);
    seed_repo(&workspace, "tmpfoo", "main", true);
    fs::write(
        workspace.join(".workspace-status-config.json"),
        "{\n  \"hiddenPaths\": [\"notes\"],\n  \"ignoredPaths\": [\"tmp\"]\n}\n",
    )
    .unwrap();
    (root, workspace)
}

fn json_repo_names(snapshot: &serde_json::Value) -> Vec<String> {
    snapshot["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["repo"].as_str().unwrap().to_string())
        .collect()
}

/// Run the binary, expect a non-zero exit, return trimmed stderr.
fn run_fail(workspace: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new(bin());
    cmd.args(args).current_dir(workspace).env("TERM", "dumb");
    isolate_env(&mut cmd, workspace);
    for (k, v) in git_env() {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run binary");
    assert!(
        !out.status.success(),
        "{args:?} must fail, stdout:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8_lossy(&out.stderr).trim_end().to_string()
}

#[test]
fn ignored_paths_stay_out_even_with_all() {
    let (root, workspace) = hidden_and_ignored_fixture();
    let snapshot = run_json(&workspace, &["--json"]);
    assert_eq!(json_repo_names(&snapshot), vec!["app", "lib", "tmpfoo"]);

    let all = run_json(&workspace, &["--json", "-a"]);
    assert_eq!(
        json_repo_names(&all),
        vec!["app", "lib", "notes", "tmpfoo"],
        "-a shows hiddenPaths repos, never ignoredPaths repos"
    );

    for args in [&["--plain"][..], &["--plain", "-a"][..]] {
        let plain = run_plain(&workspace, args);
        assert!(!plain.contains("scratch"), "{args:?}:\n{plain}");
        assert!(!plain.contains("deep/x"), "{args:?}:\n{plain}");
        assert!(plain.contains("tmpfoo"), "{args:?}:\n{plain}");
    }
    assert!(run_plain(&workspace, &["--plain", "-a"]).contains("notes"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn named_repo_under_ignored_path_is_shown() {
    let (root, workspace) = hidden_and_ignored_fixture();
    let snapshot = run_json(&workspace, &["--json", "tmp/scratch"]);
    assert_eq!(json_repo_names(&snapshot), vec!["tmp/scratch"]);
    let plain = run_plain(&workspace, &["--plain", "tmp/scratch"]);
    assert!(plain.contains("tmp/scratch"), "{plain}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn named_primary_leaves_out_its_linked_worktree_under_ignored_path() {
    let (root, workspace) = hidden_and_ignored_fixture();
    git(
        &workspace.join("app"),
        &["worktree", "add", "-q", "-b", "feat", "../tmp/app-feat"],
    );
    let snapshot = run_json(&workspace, &["--json", "app"]);
    assert_eq!(json_repo_names(&snapshot), vec!["app"]);
    let snapshot = run_json(&workspace, &["--json", "tmp/app-feat"]);
    assert_eq!(json_repo_names(&snapshot), vec!["tmp/app-feat"]);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn removed_ignored_repos_key_fails_startup() {
    let (root, workspace) = fixture();
    let workspace_file = workspace.join(".workspace-status-config.json");
    let tail = "ignoredRepos is no longer supported: use hiddenPaths (hidden by default) or ignoredPaths (never shown)";
    fs::write(&workspace_file, "{\"ignoredRepos\": [\"notes\"]}\n").unwrap();
    for args in [&["--json"][..], &["--plain"][..]] {
        assert_eq!(
            run_fail(&workspace, args),
            format!(".workspace-status-config.json {tail}"),
            "{args:?}"
        );
    }

    fs::write(&workspace_file, "{\"hiddenPaths\": []}\n").unwrap();
    let user_file = user_config_home(&workspace)
        .join("my-workspace-status")
        .join("config.json");
    fs::create_dir_all(user_file.parent().unwrap()).unwrap();
    fs::write(&user_file, "{\"ignoredRepos\": [\"notes\"]}\n").unwrap();
    assert_eq!(
        run_fail(&workspace, &["--json"]),
        format!("{} {tail}", user_file.display())
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn invalid_ignored_paths_entry_fails_startup() {
    let (root, workspace) = fixture();
    let workspace_file = workspace.join(".workspace-status-config.json");
    for raw in ["../outside", "/abs", "~/notes", "C:\\\\work"] {
        fs::write(
            &workspace_file,
            format!("{{\"hiddenPaths\": [], \"ignoredPaths\": [\"{raw}\"]}}\n"),
        )
        .unwrap();
        let err = run_fail(&workspace, &["--json"]);
        assert!(
            err.starts_with(
                ".workspace-status-config.json ignoredPaths entries must be paths relative to the workspace root"
            ),
            "{raw}: {err}"
        );
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
fn json_and_plain_give_raw_paths_for_odd_file_names() {
    let (root, workspace) = fixture();
    let app = workspace.join("app");
    // git's default; pinned so a user config cannot hide the quoting.
    git(&app, &["config", "core.quotePath", "true"]);
    fs::write(app.join("my file.txt"), "a\n").unwrap();
    fs::write(app.join("old name.txt"), "o\n").unwrap();
    git(&app, &["add", "my file.txt", "old name.txt"]);
    git(&app, &["commit", "-q", "-m", "odd names"]);
    fs::write(app.join("my file.txt"), "a\nb\n").unwrap();
    git(&app, &["mv", "old name.txt", "new name.txt"]);
    fs::write(app.join("café.md"), "c\n").unwrap();

    let snapshot = run_json(&workspace, &["--json"]);
    let app_json = snapshot["repos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["repo"] == "app")
        .unwrap();
    assert_eq!(
        app_json["changes"],
        serde_json::json!([
            { "path": "README.md", "unstagedStatus": "M" },
            { "path": "café.md", "untracked": true },
            { "path": "my file.txt", "unstagedStatus": "M" },
            { "path": "new name.txt", "stagedStatus": "R", "oldPath": "old name.txt" },
        ])
    );

    let plain = run_plain(&workspace, &["--plain"]);
    for name in ["my file.txt", "café.md", "new name.txt"] {
        assert!(plain.contains(name), "{name} in {plain}");
    }
    assert!(!plain.contains('"'), "no C-quoted path: {plain}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn workspace_file_without_hidden_paths_starts() {
    let (root, workspace) = fixture();
    fs::write(
        workspace.join(".workspace-status-config.json"),
        "{\"ignoredPaths\": [\"lib\"], \"maxDepth\": 3}\n",
    )
    .unwrap();
    let snapshot = run_json(&workspace, &["--json"]);
    assert_eq!(json_repo_names(&snapshot), vec!["app", "notes"]);
    assert_eq!(snapshot["hiddenPaths"], serde_json::json!([]));
    let plain = run_plain(&workspace, &["--plain"]);
    assert!(plain.contains("app"), "{plain}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn invalid_workspace_json_fails_startup_with_parser_error() {
    let (root, workspace) = fixture();
    let workspace_file = workspace.join(".workspace-status-config.json");
    for raw in ["{", "[]"] {
        fs::write(&workspace_file, raw).unwrap();
        let err = run_fail(&workspace, &["--json"]);
        assert!(
            err.starts_with(".workspace-status-config.json is not a valid JSON object: "),
            "{raw}: {err}"
        );
    }
    let _ = fs::remove_dir_all(root);
}
