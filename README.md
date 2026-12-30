<p align="center">
  <img src="docs/images/icon.svg" alt="my-workspace-status icon: three repo rows on a dark tile, each ending in a sync mark: a grey check, a green up arrow and a red down arrow" width="96" height="96">
</p>

<h1 align="center">my-workspace-status</h1>

<p align="center"><strong>Git status for every repo and worktree under the current directory, in one TUI.</strong></p>

<p align="center">A terminal UI (TUI) for multi-repo git status that shows every repository and git worktree in a folder in one tree, with diffs, a commit graph, staging, stash, fetch, pull and branch checkout. The <code>myws</code> command also prints the same snapshot as plain text or JSON for scripts and AI coding agents.</p>

<p align="center">
  <a href="https://github.com/joboyx/my-workspace-status/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/joboyx/my-workspace-status/test.yml?branch=main&label=CI" alt="CI status"></a>
  <a href="https://github.com/joboyx/my-workspace-status/releases/latest"><img src="https://img.shields.io/github/v/release/joboyx/my-workspace-status?label=release" alt="Latest release"></a>
  <a href="https://github.com/joboyx/my-workspace-status/releases"><img src="https://img.shields.io/github/downloads/joboyx/my-workspace-status/total?label=downloads" alt="Total downloads of the release archives"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue.svg" alt="License: Apache 2.0"></a>
</p>

<p align="center">
  <a href="#install"><img src="https://img.shields.io/badge/platform-Linux%20%C2%B7%20macOS%20%C2%B7%20Windows-555.svg" alt="Platform: Linux, macOS and Windows"></a>
  <a href="https://ratatui.rs"><img src="https://img.shields.io/badge/Rust-Ratatui%20TUI-dea584.svg?logo=rust&logoColor=white" alt="Rust Ratatui TUI"></a>
  <a href="docs/configuration.md#pull-request-badges"><img src="https://img.shields.io/badge/PR%20status-GitHub%20%C2%B7%20GitLab-6f42c1.svg" alt="Pull request status from GitHub and GitLab"></a>
  <a href="#agents"><img src="https://img.shields.io/badge/output-TUI%20%C2%B7%20plain%20%C2%B7%20JSON-2ea44f.svg" alt="Output: TUI, plain text and JSON"></a>
</p>

<p align="center">
  <a href="#install"><strong>Install</strong></a> ·
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#workspace-config">Config</a> ·
  <a href="#agents">Agents</a> ·
  <a href="#faq">FAQ</a>
</p>

![The my-workspace-status TUI on a demo workspace. The left pane is a tree of repos, linked worktrees and dirty files; the cursor moves down the dirty files with j and k. The right pane follows the cursor: the diff of the focused file, or the commit graph when a folder is focused.](docs/images/01-tree-diff.gif)

## Why

Cursor and VS Code's source control pane is fine for one repo. It falls apart once you have a folder full of them. Worktrees make that worse: same project, three checkouts, three half-finished agent branches, and the SCM view is just a pile of files with no sense of which tree you are in.

This is the glance I wanted instead. Left pane is the workspace tree (repos, worktrees, dirty files). Right pane is the graph, the diff, or the commit. Fetch, pull, checkout, stash, search, mark files reviewed — without opening each folder in the IDE.

`myws` on a TTY opens that. `--plain` and `--json` print the same snapshot if an agent is calling it.

## Features

- **Every repo in one tree.** `myws` finds the git repos under the current folder (3 levels deep by default) and shows each repo, its linked worktrees and its dirty files in one tree.
- **Tree, diff and graph.** The right pane follows the tree cursor: the diff of the focused file, or the commit graph of the focused repo with merges and stashes. Enter a commit to list its files. When the diff pane is 100 columns or wider, the diff shows side by side (`<` / `>` resize the panes).
- **Git actions without leaving the tree.** Stage, unstage, revert, stash, fetch, pull, push, check out or create a branch, merge a commit, and remove a linked worktree. Writes that lose work ask `y` / `n` first.
- **Stays live.** The TUI watches your files and checks a repo when it changes. It also runs `git fetch` in the background every 5 minutes. Changed rows flash.
- **Pull request status.** A branch with an open or merged GitHub pull request or GitLab merge request shows its state (CI failed, CI running, draft, in review, ready to merge, merged). The PRs tab lists them all. Lookups use your own `gh` and `glab` logins.
- **Compare, browse and search.** Compare tabs diff a checkout against a branch or a commit. Quick Open (`Ctrl-p`) finds a file, `Ctrl-f` searches file text, and `:` opens the command palette.
- **Review marks.** Space marks a file as reviewed, so you can work through a large change set file by file.
- **Built for scripts and agents.** `--plain` and `--json` print the same workspace snapshot with no TTY. `--fetch`, `--pull` and `--default-branch` update every repo from the command line.
- **26 themes.** 13 dark themes, each with a light twin that matches the terminal background. The mouse is optional: keys work without it.

## Screenshots

**Git graph** — merge joins and the stash diamond `◇`. Enter a commit to list its files.

![Git graph](docs/images/02-git-graph.gif)

**Stage** — `u` unstages the focused file, `s` stages it again.

![Stage and unstage](docs/images/03-stage-unstage.gif)

**Search** — `/auth` Enter arms the query. `n` steps to the next match.

![Search](docs/images/04-search.gif)

**Reviewed** — Space on a dirty file, or on a file in a compare tab (session-only). Eye `` sits before the status badge.

![Reviewed mark](docs/images/05-reviewed.gif)

**Stash** — `S` on a dirty repo opens the stash menu. On a graph stash, `D` asks `y` / `n` in a boxed overlay.

![Stash](docs/images/06-stash.gif)

**Hidden** — `.` shows or hides `notes` (`hiddenPaths`).

![Show hidden repos](docs/images/07-show-ignored.gif)

**Help** — `?` opens MOVE / GIT / VIEW. On a compare, Explorer or PRs tab, a COMPARE, EXPLORER or PRS column replaces GIT: the keys that work there and the ones that need the Workspace tab.

![Help overlay](docs/images/08-help.gif)

**Quick Open** — `Ctrl-p` or `F` goes to a file: fuzzy match in the focused repo or worktree (all repos on the workspace row), Enter opens it in that checkout's Explorer tab, with the file focused: a file tree with the open files as tabs beside it (`-` on a tree row opens it too, with the tree focused). `:` lists commands (`>` already typed; Backspace over it returns to files): type a name or an alias (`compare`, `checkout`), or a number (`:42`) to go to that line. Every letter types; disabled rows say why. `Ctrl-f` (or `#` first in Quick Open) searches the text of those files instead; Enter opens the hit line there, with the file focused, where `n` / `N` step the matches.

![Command palette](docs/images/09-palette.gif)

**Branch picker** — `b` on a checkout filters local branches. A new name shows an explicit `+ create branch <name>` row.

![Branch picker](docs/images/10-branch-picker.gif)

**Back and quit** — `q` goes back as `Esc` does, then closes a compare, Explorer or PRs tab. At the tree root press it twice to quit. `Ctrl-c` twice quits from anywhere.

**Confirm** — `x` asks in a box with `y` / `n` / `Esc`. Enter does not confirm.

![Revert confirm](docs/images/11-confirm.gif)

**Blocked keys** — a key that cannot run here says why (`focus the tree (Tab) to stage`).

![Blocked key](docs/images/12-blocked-key.gif)

**Resize** — `<` / `>` move the tree / diff split; `|` gives the focused pane the full width. At 100 diff columns the diff turns side-by-side.

![Pane resize and split diff](docs/images/13-split-resize.gif)

**Search position** — the armed chip shows the match position, the count, and the pane (`/auth 2/2 · tree`).

![Search position](docs/images/14-search-count.gif)

Rebuild these clips and their PNG stills (`docs/images/stills/`) with `./scripts/capture-demo-stills.sh` (see [docs/demo.md](./docs/demo.md)).

## Install

### GitHub Release

Installs `myws` and `workspace-status-update` into `~/.local/bin` (already on PATH for Ubuntu login shells). The old names `workspace-status` and `ws` are installed too and run the same app; `ws` says to use `myws`, and a later release removes it. The installer cannot mutate the parent shell PATH, so export it and `hash -r` in the same session:

```bash
curl -LsSf https://github.com/joboyx/my-workspace-status/releases/latest/download/workspace-status-installer.sh | sh
export PATH="$HOME/.local/bin:$PATH" && hash -r
```

Update that install with `myws --update`. That prints GitHub Release notes for versions newer than the installed binary, then runs `workspace-status-update`. After a new install it starts the new version with the same arguments minus `--update`, so `myws --update` alone opens the TUI. When nothing new was installed (already current, network error, installer failure), it exits with the updater's exit code. The installer also places that sidecar next to the binaries. On a TTY, `myws` also checks GitHub Releases at most every 6 hours and asks `my-workspace-status <current> → <latest> available. Update? [y/N]` before the TUI if a newer release exists (blank Enter is no). `y` runs the same update; when nothing new was installed, the current version opens. `--plain` and `--json` skip that check; `WS_STATUS_UPDATE_CHECK=0` or the config key `"updateCheck": false` turns it off.

Windows:

```powershell
irm https://github.com/joboyx/my-workspace-status/releases/latest/download/workspace-status-installer.ps1 | iex
```

Uninstall:

```bash
./scripts/uninstall.sh
```

That removes `~/.local/bin/{myws,ws,workspace-status,workspace-status-update}` (and a leftover `~/.cargo/bin` copy) and the cargo-dist receipt under `${XDG_CONFIG_HOME:-$HOME/.config}/workspace-status/`.

### From source

Requires rustc 1.88 or later. This repository is a Cargo workspace. Name the package when you install from git:

    cargo install --git https://github.com/joboyx/my-workspace-status --locked --package workspace-status

From a local clone:

    cargo install --path crates/workspace-status --locked

### Dev build (side by side)

Install this checkout next to the released `myws` without touching it:

    ./scripts/install-dev.sh

That builds into `target/dev-install` and installs `myws-dev`, `workspace-status-dev`, and `workspace-status-update-dev` into `~/.local/bin` (`WS_DEV_BIN_DIR` overrides). `myws-dev --version` shows the git sha. `myws-dev --update` rebuilds and reinstalls this checkout, then starts the new build the same way. The update shim points at this checkout, so moving or deleting the checkout breaks `myws-dev --update` (run the script again from the new place). Dev builds skip the release update prompt. `./scripts/install-dev.sh --uninstall` removes only the `-dev` names (also a `ws-dev` from before the rename).

## Agents

On a TTY, `myws` without `--plain` or `--json` opens the TUI and waits for keys. That hang is the TUI, not a crash. Agents must pass `--plain` or `--json` on every run. Do not rely on a non-TTY stdin.

`--plain` is the human text of the workspace snapshot. `--json` is the same snapshot as JSON. See [docs/snapshot.md](./docs/snapshot.md).

## Nerd Font

The TUI expects a Nerd Font. Use MesloLGS NF (romkatv/powerlevel10k-media).
MesloLGM Nerd Font Mono letter-spaces in some VTE terminals (xfce4-terminal sizes cells off the widest Nerd glyph).
Set `WS_STATUS_GLYPHS=ascii`, or `"glyphs": "ascii"` in a config file, for plain markers.

## Workspace config

`myws` reads `.workspace-status-config.json` from the workspace root. Pin that root with `-C` / `--workspace <path>` or `WS_STATUS_WORKSPACE` (CLI flag > env > process cwd). Missing or non-directory paths error; they do not fall back to cwd.

An optional user file, `~/.config/my-workspace-status/config.json` (`$XDG_CONFIG_HOME` when set), uses the same keys. The workspace file wins per key; `viewDefaults`, `defaultBranches`, and `branchPrefixes` merge per sub-key. Most `WS_STATUS_*` env vars also have a config key (`theme`, `themeMode`, `glyphs`, `watchMs`, `fetchMs`, `fetchConcurrency`, `updateCheck`, `termProgress`, `smoothScroll`, `prPolling`, the store paths, `git`, `prTitleCommand`); a valid env var wins over the key. `editor`, `diffTool`, the store paths, `git`, and `prTitleCommand` pick a program to run or a file to write, so they are allowed only in the user file: a workspace file that sets one fails to load. See [docs/configuration.md](./docs/configuration.md).

```json
{
  "hiddenPaths": ["notes"],
  "ignoredPaths": ["tmp"],
  "maxDepth": 3,
  "defaultBranches": {
    "services/api": "develop"
  },
  "viewDefaults": {
    "diff": "split",
    "wrap": "wrap"
  }
}
```

- `hiddenPaths` — optional. Repos at or under an entry are hidden: out of the tree, status checks, fetch, pull, and default-branch switching. `.` in the TUI or `-a` shows them.
- `ignoredPaths` — optional. Repos (and linked worktrees) at or under an entry are never discovered, shown, fetched, pulled, or switched. `.` and `-a` do not bring them back; only naming one on the command line does. A path in both lists follows `ignoredPaths`.
- Entries in both lists are paths relative to the workspace root: a repo folder, or a folder that holds repos (`tmp` matches `tmp` and `tmp/a/b`, not `tmpfoo`). Absolute paths and `..` fail startup. The workspace file replaces the user file list.
- `ignoredRepos` is removed. A config that still has it fails startup: rename it to `hiddenPaths`, and add `ignoredPaths` for folders that must never show.
- `maxDepth` — how many path segments below cwd to search for git repos (default **3**, so `group/app/module` is included)
- `defaultBranches` — optional map of workspace-relative repo path → sole default branch. When set, that branch is used for classification, markers, ordering, and `--default-branch` / TUI `d`. When omitted for a repo, behaviour matches today (classification: `main`/`master`/`develop`; switch target from git).
- `branchPrefixes` — optional map of branch-name prefix → kind (`feature`, `bugfix`, `chore`, `release`) for the Branches groups and badges, for example `"spike/": "feature"`. Built in, with no config: `feature/`, `bugfix/` / `fix/` / `hotfix/`, `chore/`, `release/`. The longest matching prefix wins.
- `editor` — optional command for TUI `e` (same shape as `$EDITOR`), user file only. Omit the key or set `"editor": "vim"` for vim (the default). `"editor": "cursor"` opens Cursor IDE. Order: config `editor`, `$VISUAL`, `$EDITOR`, then vim (git's order).
- `diffTool` — optional command for TUI `E` (default vimdiff), user file only. `"diffTool": "cursor --diff --wait"` opens Cursor and keeps HEAD temps until the CLI exits. No `$EDITOR` fallback.
- `viewDefaults` — optional TUI launch modes: `tree` / `commitTree` (`tree` | `flat`), `diff` (`split` | `inline`), `wrap` (`wrap` | `unwrap`, default `wrap`), `commitMessage` (`expand` | `collapse`), `commitMessageLines` (integer 1 to 20, default 4), `lineBlame` (`show` | `hide`, default `show`), `whitespace` (`show` | `ignore`, default `show`; `ignore` loads diffs with `git diff -w`), `background` (`paint` | `terminal`, default `paint`). Keys and values are checked; a typo is an error. Toggle keys change the session only. A mouse drag of the commit-message footer rule saves its rows in the UI-state file, and that saved value beats `commitMessageLines` at launch. The `w` toggle saves its value the same way, and it beats `whitespace` at launch. Detail: [docs/configuration.md](docs/configuration.md).

Pass `-a` or `--all` to include repos under `hiddenPaths` for that run (`maxDepth` is unchanged; `ignoredPaths` stays excluded). In the TUI, `.` shows or hides those repos at runtime, and the TUI remembers the `.` value per workspace root. `-a` shows them for that launch only and leaves the saved value as is. Hidden repos stay out of workspace operations unless you show them.

In the TUI, `*` focuses the tree on the feature in the current branch name (`feature/ABC-123-x` → `ABC-123`), across repos; `*` again clears it. The palette (`:`) also has `Focus: this repo`, `Focus: type a query…` and `Focus: clear`. Repos outside the focus fold into one dimmed row, and workspace-row fetch, pull and default-branch switch skip them. The focus is saved per workspace root and restored at launch.

Pass one or more repo paths to limit output (e.g. `myws app vendor-docs`). Named repos are included even when under `hiddenPaths` or `ignoredPaths`. Naming a primary does not bring back its linked worktrees under `ignoredPaths`; name such a worktree itself to see it. Named filters may also target linked paths under `.worktrees/` (same discovery as a full collect).

## Plain report markers

- **Files** column — dirty/clean working tree (`💾` / `📝` / `✨` / `⚠️`), not “linked worktree”
- **🔗** — linked git worktree checkout (repo path prefix + `🔗 Linked worktrees` summary)
- **✅** / **🌱** after a non-default branch — tip merged into default (strict ancestor) / still open (including a just-created branch whose HEAD matches the default tip)

## Interactive TUI

On a TTY (without `-v` / `-p` / `-d` / `--plain` / `--json`), `myws` opens the TUI and waits for keys.
`-i` / `--tui` forces the TUI when stdout is not a TTY. Those headless flags still win over `--tui`.
A non-TTY run without those flags prints `--plain`.

The TUI uses the terminal **alternate screen** (DEC 1049, same idea as Vim/less) while running, so frames do not remain in primary scrollback after a normal exit. Before `$EDITOR` (`e`) it leaves that buffer and re-enters on return. `SIGKILL` skips that restore.

Requirements, keymap, and layout details: [docs/configuration.md](./docs/configuration.md).
To check the setup, run `Doctor: setup checkup` from the command palette (`:`), or `myws doctor` for the same rows as text to paste (exit `1` when a row fails).

Themes: 13 built-in dark themes, each with a light twin. Pick one with `WS_STATUS_THEME`, the config `theme` key, or a `Theme: <name>` row in the command palette (`:`). Moving over the rows previews each theme; Enter applies it, and Esc puts the old one back. The next launch keeps the last applied theme unless `WS_STATUS_THEME` is set to a known theme (saved in `$XDG_STATE_HOME/my-workspace-status/ui-state.json`, never in the config file). At launch, `themeMode` (default `auto`) picks the light or dark twin that matches the terminal background.
Slate (`slate`, the default), Tokyo Night (`tokyo-night`), Monokai (`monokai`), Dracula (`dracula`), Gruvbox Dark (`gruvbox-dark`), Catppuccin Mocha (`catppuccin-mocha`), Solarized Dark (`solarized-dark`), Nord (`nord`), Rosé Pine (`rose-pine`), Kanagawa (`kanagawa`), Everforest (`everforest`), One Dark (`one-dark`), GitHub Dark Dimmed (`github-dark-dimmed`).
Light twins: Tokyo Night Day (`tokyo-night-day`), Monokai Light (`monokai-light`), Dracula Light (`dracula-light`), Gruvbox Light (`gruvbox-light`), Catppuccin Latte (`catppuccin-latte`), Slate Light (`slate-light`), Solarized Light (`solarized-light`), Nord Light (`nord-light`), Rosé Pine Dawn (`rose-pine-dawn`), Kanagawa Lotus (`kanagawa-lotus`), Everforest Light (`everforest-light`), One Light (`one-light`), GitHub Light (`github-light`).

Known limits: macOS PageUp needs the terminal to deliver the key (`Fn+Up` / mapped PageUp); search `/` is armed with Enter before `n` / `N` step matches.

Several graph features — including checkout confirm when a local branch is out of sync with `origin/*` — are inspired by [Git Graph](https://github.com/mhutchie/vscode-git-graph) (mhutchie, VS Code).

## FAQ

### How do I see the git status of many repositories at once?

Run `myws` in the folder that holds them. It finds every git repo up to 3 levels below that folder (`maxDepth` changes the depth) and shows them in one tree. `myws app vendor-docs` limits the view to the repos you name.

### Does it show git worktrees?

Yes. Each linked worktree under the folder shows under its repo with a link icon (`🔗` in `--plain`), with its own branch, dirty files and graph. `W` removes a linked worktree after a confirm.

### How do I use it from a script or an AI coding agent?

Pass `--plain` for text or `--json` for JSON on every run. Without them, `myws` on a TTY opens the TUI and waits for keys. Both flags print the same workspace snapshot; see [docs/snapshot.md](./docs/snapshot.md).

### Why do I see boxes instead of icons?

The TUI uses Nerd Font glyphs. Use a Nerd Font in your terminal (see [Nerd Font](#nerd-font)), or set `WS_STATUS_GLYPHS=ascii` for plain markers. `myws doctor` prints sample glyphs, so you can see whether your font draws them.

## Contributing

See [CONTRIBUTING.md](./CONTRIBUTING.md). Report bugs and ideas in [Issues](https://github.com/joboyx/my-workspace-status/issues). Local checks are `cargo test --workspace`.

## Development

The CLI is treated as a black box:

- the output format is the user-facing contract
- behaviour is exercised against real temporary git repositories
- task-branch behaviour is validated with real remotes, not mocked helpers

### Reference contract

- Desired output shapes live in [SAMPLE_OUTPUT.md](./SAMPLE_OUTPUT.md).
- The workspace snapshot contract (`--json` and `--plain`) lives in [docs/snapshot.md](./docs/snapshot.md).
- The snapshot fixture e2e lives in [crates/workspace-status/tests/snapshot_contract.rs](./crates/workspace-status/tests/snapshot_contract.rs).
- Real-TTY TUI e2e lives in [crates/workspace-status/tests/tui_tty_e2e/](./crates/workspace-status/tests/tui_tty_e2e/). See [docs/tui-tty-e2e.md](./docs/tui-tty-e2e.md).

### Running the test suite

```bash
cargo test --workspace                 # fast suites
cargo test --workspace --all-features  # adds the slow suites (PTY e2e, load test), as CI runs it
```

Agent map of PTY vs desktop `#[ignore]`, plus `WS_STATUS_UPDATE_CHECK_STORE`: [AGENTS.md](./AGENTS.md).

### Coverage

`cargo test --workspace --all-features` covers the snapshot contract, CLI flags, discovery, and the real-TTY TUI path (PTY, Unix):

| Area                  | Covered behavior                                                                                                                                                                                |
| --------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Real-TTY TUI e2e      | PTY in `cargo test --all-features` plus the Actions `tui-tty-desktop` job. Tests: [crates/workspace-status/tests/tui_tty_e2e/](./crates/workspace-status/tests/tui_tty_e2e/) |
| CLI contract          | `--help` documents `--all`, `--fetch`, `--verbose`, `--pull`, `--default-branch`, `--plain`, `--json`, `--update`, and `--workspace` (`-C`) |
| Snapshot contract     | `--json` and `--plain` share one workspace snapshot; fixture e2e builds a temp workspace and asserts both without a TTY                                                                         |
| Clean summary         | all-clean default-branch workspaces and mixed clean default/non-default workspaces                                                                                                              |
| Verbose table         | category ordering, default/non-default grouping, `no-upstream` display, detached HEAD display, and mixed-state table output                                                                     |
| File changes          | unstaged-only, untracked-only, staged-only, staged+unstaged, staged+unstaged+untracked, rename, delete, and ticket-aware repo labels                                                            |
| Sync states           | behind-only, ahead-only, diverged-only, and combined sync summaries with branch names and ticket IDs                                                                                            |
| Branch summaries      | clean non-default branch summaries (feature, bugfix, chore, release, unknown) with ticket or `[branch]` labels                                                                                  |
| Combined snapshot     | one end-to-end scenario exercising file changes, sync states, branches, and verbose ordering together                                                                                           |
| Fetch                 | `--fetch` refreshes remote tracking state before status is computed and before the verbose table is rendered                                                                                    |
| Pull                  | `--pull` updates behind repos (auto-stash dirty worktrees) and refreshes the final summary                                                                                                      |
| Default branch switch | `--default-branch` switches clean non-default branches back to default and skips dirty repos                                                                                                    |
| Symlinked / gitfile   | Symlinked directories and repos with a `.git` file (linked worktrees / some submodules) are discovered like regular repos                                                                       |
| Linked worktrees      | `git worktree list` paths under cwd appear with `🔗`; Files column = dirty/clean; `✅`/`🌱` merge marks (`✅` only for a strict ancestor of the default tip); named filters accept `.worktrees/` paths |
| Workspace config      | `hiddenPaths` hides repos (shown by `.` or `-a`); `ignoredPaths` never shows them; `maxDepth` (default 3) caps discovery depth; `defaultBranches` overrides per-repo default; `editor` sets TUI `e` and `diffTool` sets TUI `E` (user file only); `viewDefaults` sets TUI launch view modes; `--all` includes hidden repos |
| Repo filter           | Positional repo paths limit output to named repos; named repos bypass `hiddenPaths` and `ignoredPaths`; unknown repos exit with an error                                                                          |

### Scenario isolation

Each test scenario:

- creates a fresh temp workspace
- creates fresh bare remotes and collaborator clones when needed
- reinitializes git state from scratch
- destroys the scenario after the assertion run

That isolation is deliberate. Refactors should be able to change implementation details while preserving the observable contract.

## Documentation

| Document | Contents |
| --- | --- |
| [docs/architecture.md](./docs/architecture.md) | Module map, data flow, where to add new behaviour |
| [docs/snapshot.md](./docs/snapshot.md) | Workspace snapshot contract for `--plain`, `--json`, and the TUI |
| [docs/tui-model.md](./docs/tui-model.md) | Tree model, row kinds, session state, action registry |
| [docs/git-graph-topology.md](./docs/git-graph-topology.md) | Graph gutter glyphs, junctions, densify rails, stash leaf tips |
| [docs/graph.md](./docs/graph.md) | Ratatui workspace-status-graph widget contract |
| [docs/diff-rendering.md](./docs/diff-rendering.md) | Diff pipeline, syntax highlighting, and word highlight |
| [docs/git-operations.md](./docs/git-operations.md) | Git commands, operation semantics, safety rules |
| [docs/demo.md](./docs/demo.md) | Demo workspace and screenshot clips |
| [docs/tui-rust.md](./docs/tui-rust.md) | Ratatui TUI keys, layout, and chrome |
| [docs/tui-tty-e2e.md](./docs/tui-tty-e2e.md) | Real-TTY TUI e2e (PTY in CI, desktop TTY job: xfce keys + xterm XTEST wheel) |
| [docs/configuration.md](./docs/configuration.md) | Environment variables, workspace config, keymap |

## License

Apache License 2.0. See [LICENSE](./LICENSE).
