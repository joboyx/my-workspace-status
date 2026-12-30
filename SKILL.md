---
name: my-workspace-status
description: Show status of all git repositories in the current directory
triggers:
  - 'status'
  - 'git status'
  - 'repo status'
  - 'workspace status'
  - 'check status'
  - 'show status'
  - 'repository status'
  - 'myws'
  - 'ws'
source: 'joboyx/my-workspace-status'
---

You are helping the user review the status of all git repositories in the current directory.

**Your Task:**

1. Run `myws` to gather repository information
2. Choose flags that match the user request
3. Show the CLI output directly unless the user explicitly asks for extra interpretation

**Instructions:**

- Run `myws` from PATH (an install from before the rename has `workspace-status` instead)
- **Always pass `--plain` or `--json` for agent runs.** On a TTY without one of those flags, the CLI opens an interactive TUI that waits for keyboard input and will hang the agent shell until killed. Do not rely on “non-TTY” alone — some harnesses allocate a TTY. Never use `-i` / `--tui` from an agent. One exception: agents that work on this repository drive the TUI only through `.agents/skills/ws-verify/scripts/wsctl` (or its driver `scripts/verify-tui.sh`), which runs it in an isolated tmux run. `--plain` is the human renderer. `--json` prints the same workspace snapshot. See [docs/snapshot.md](./docs/snapshot.md).
- The CLI reads `.workspace-status-config.json` from the current workspace root; repos at or under a `hiddenPaths` entry are hidden unless `-a` or `--all` is passed; repos under an `ignoredPaths` entry are never shown (unless named on the command line)
- Optional `defaultBranches` map (repo path → branch) overrides the default branch for classification, markers, ordering, and `--default-branch` / TUI `d`; without an entry, defaults are derived as today
- `maxDepth` (default **3**) controls how many path segments below cwd are searched for git repos (so `acme/packages/*` is included by default)
- Optional `editor` for TUI `e` (same shape as `$EDITOR`), in the user config file only (`~/.config/my-workspace-status/config.json`; a workspace file that sets it fails to load). Omit the key or set `"editor": "vim"` for vim (the default). `"editor": "cursor"` opens Cursor IDE. Config overrides `$EDITOR` / `$VISUAL`.
- Optional `diffTool` for TUI `E` (default vimdiff), in the user config file only. `"diffTool": "cursor --diff --wait"` opens Cursor and keeps HEAD temps until the CLI exits. No `$EDITOR` fallback.
- Pass one or more repo paths (e.g. `dotfiles`, `dotfiles notes`) to limit output to those repos; named repos are included even when under `hiddenPaths` or `ignoredPaths`
- The CLI already formats its own output, so prefer showing it as-is

**Output Format:**
The CLI produces:

1. **Summary section** (default output):
   - 📝 Changes: uncommitted, staged, both
   - 🔄 Sync status: behind, ahead, diverged
   - 🌿 Branches: any non-default branch (feature, bugfix, chore, release, unknown)
   - Shows ticket IDs extracted from branch names (e.g., ABCD-1234); otherwise shows `[branch]`

2. **Repository list** (only with `--verbose`):
   - Sorted by: clean repos on default branches first, then clean repos on non-default branches, then repos with changes
   - Clean default-branch repos are ordered by sync priority first, then default-branch priority, then repo name
   - Format: `<repo-name> <branch-emoji> <branch-name>  <sync-emoji>  <changes-emoji>  [optional-note]`
   - Symlinked directories and repos whose `.git` is a file (some submodules / non-dot linked checkouts) are discovered by the directory walk like regular repos
   - Linked worktrees under cwd (via `git worktree list`; walk still skips dot dirs such as `.worktrees/`) also appear, with a `🔗` repo prefix and optional `✅`/`🌱` merge-into-default marks on non-default branches (`✅` only when HEAD is a strict ancestor of the default tip; same-commit is `🌱`); verbose column for dirty/clean state is **Files** (not Worktree)

**Emoji Legend:**

- Branch: 🔥 (main/master), 🚧 (feature), 🐛 (bugfix), 🔧 (chore), 🚀 (release), 🌿 (develop / unknown)
- Merge-into-default (non-default branches): ✅ merged (strict ancestor of the default tip), 🌱 open (including HEAD equal to that tip)
- Sync: ✅ (up-to-date), ⬇️ (behind), ⬆️ (ahead), 🔀 (diverged)
- Files (dirty/clean working tree): 💾 (clean), 📝 (uncommitted), ✨ (staged), ⚠️ (both staged+uncommitted)
- Linked checkout: 🔗 prefix on repo path; summary section `🔗 Linked worktrees`

**Optional Flags:**

- `[REPO...]`: Limit status to specific repos (relative to workspace root); bypasses `hiddenPaths` and `ignoredPaths` for named repos
- `-C` / `--workspace <path>`: Pin the workspace root (config, discovery). Also `WS_STATUS_WORKSPACE`; the flag wins, then the env var, then the process cwd
- `--all`: Include repos under `.workspace-status-config.json` `hiddenPaths` (never `ignoredPaths`)
- `--fetch`: Fetch from remotes before checking status (slower but more accurate)
- `--verbose`: Show the aligned table before the summary
- `--pull`: Pull repos that are behind their upstream (auto-stashes dirty worktrees, then reapplies)
- `--default-branch`: Switch non-default branches to their default branch, then pull
- `--plain`: Force plain text report (required for agent runs unless `--json` — avoids interactive TUI hang)
- `--json`: Print the workspace snapshot as JSON (also disables the TUI)
- `--update`: Print GitHub Release notes newer than this install, then run the cargo-dist updater (`workspace-status-update`). After a new install it starts the new version with the same args minus `--update` (so `myws --update` alone opens the TUI); with no new install it exits with the updater's code (humans only: a new install can open the TUI)
- `-i` / `--tui`: Force interactive TUI (humans only; never from agents)

**Interactive TUI (humans only):** On a TTY (without `-v` / `-p` / `-d` / `--plain` / `--json`), the CLI opens a ratatui TUI and blocks on keyboard input. Agents must always pass `--plain` or `--json` (see Instructions). Force TUI with `-i` / `--tui` only for interactive human use.

The TUI requires a **Nerd Font** — recommended `MesloLGS NF` (romkatv/powerlevel10k-media; see [docs/configuration.md](./docs/configuration.md)). In VS Code / Cursor set `terminal.integrated.fontFamily` in **User Settings**, since the terminal font is resolved on the client rather than in WSL. `WS_STATUS_GLYPHS=ascii` swaps in plain markers.

Defaults: directory tree (`t` toggles flat), split diff (`i` toggles inline), wrap on (`\` toggles wrap), commit messages expanded (`M` collapses), line blame on (`B` hides the note at the end of the focused line), whitespace changes shown (`w` hides them; saved for the next launch), hidden repos not shown (`.` toggles; `-a` starts shown), and live refresh on (a checkout is checked when its files change; `WS_STATUS_WATCH_MS=0` disables). `viewDefaults` in `.workspace-status-config.json` sets the launch tree, diff, wrap, commit-message, line-blame, and whitespace modes; toggles change the session only, except `w`, whose saved value beats `viewDefaults.whitespace`. Tree status letters are `A` added, `M` modified, `S` staged, `MS` staged+modified, `D` deleted, `R` renamed, `C` copied, `U` conflicted. The emoji legend above applies to the plain report only.

Live TUI keymap (full overlay detail in [docs/configuration.md](./docs/configuration.md)):

| Keys                                  | Action                                                                                                                                                 |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `j` / `k` · `↓` / `↑`                 | next / prev visible row (scrolls a focused diff)                                                                                                       |
| `l` / `→` · `h` / `←`                 | tree: expand / collapse. graph / commit-files / diff: pan. Shift+Left / Shift+Right pan the focused pane |
| `z`                                   | toggle fold immediately; `zz` toggles subtree. No-op when the graph or a diff is focused                                                               |
| `gg` / `G`                            | first / last visible row on the focused list; on a focused **diff**, scroll to start / end                                                             |
| `t`                                   | flat ↔ directory tree (view-mode; works when right-focused)                                                                                            |
| `gt` / `gT` / `g1`-`g9`                 | next tab / previous tab / jump to tab (`1` is Workspace) |
| `gx`                                  | open the PR of the focused branch row in the browser |
| `:`                                   | Quick Open in commands mode (named commands, including palette-only rows) |
| `Ctrl-p` / `F`                        | Quick Open in files mode (fuzzy go to file) |
| `o`                                   | graph list or a highlighted repo / worktree: `o` opens the branch-focus overlay (filter, space toggles, Enter applies); `Ctrl-o` clears inside it |
| `<` / `>`                             | narrow / widen the tree pane (saved per workspace) |
| `\|`                                  | focused pane at full width / split again |
| `.`                                   | show / hide hidden repos (view-mode; works whether the app started with `-a`). Remembered per workspace root; `-a` shows them for that launch only |
| Focus file                            | load diff (lazy)                                                                                                                                       |
| `s` / `u` / `x`                       | stage / unstage / revert (`x` confirms; untracked deletes from disk). On a `V` highlight, `s` / `u` apply only that range, not the whole file           |
| `S`                                   | stash menu (Shift+s; `s` stays stage)                                                                                                                  |
| `W`                                   | remove linked worktree (confirm). Unshifted `w` does not                                                               |
| `i`                                   | inline ↔ split                                                                                                                                         |
| `\`                                   | wrap ↔ unwrap file-diff lines (on by default; session toggle)                                                                                          |
| `B`                                   | line blame note on ↔ off (on by default; session toggle)                                                                                               |
| `w`                                   | ignore ↔ show whitespace changes in every diff (`git diff -w`; header ` · -w`; saved). `V` stage / unstage / revert refuse while on                    |
| `A`                                   | blame menu: `c` commit changes, `p` previous change, `w` vs working tree, `g` graph                                                                    |
| `r`                                   | refresh focused repo; full workspace if on workspace / “No updates” group                                                                              |
| `f`                                   | `git fetch` for the focused checkout, or primary checkouts on the workspace / family row. Linked worktrees only when that row is focused               |
| `p`                                   | pull behind primaries (workspace / family) or the focused checkout (including a linked worktree)                                                       |
| `P`                                   | push ahead\|diverged\|no-upstream (repo/checkout only; family uses the primary; first publish uses `-u`)                                               |
| `d`                                   | switch primaries (or the focused checkout) to the default branch and pull when clean; dirty checkouts skipped                                          |
| `e`                                   | open focused file in configured editor (default vim; config overrides `$EDITOR` / `$VISUAL`). vim leaves the alternate screen; Cursor stays mounted     |
| `E`                                   | open focused file in configured diff tool (default vimdiff; config `diffTool`). vimdiff leaves the alternate screen; Cursor stays mounted. Same file focus as `e` |
| `space`                               | toggle reviewed on a dirty file row (eye mark). Stays until that file's diff or contents change. Non-file rows no-op (do not fold)                     |
| `;`                                   | comment overlay on the focused numbered diff line, or an object comment on a commit / non-default branch / worktree. Without highlight, `;` opens the stored span that covers that line. Empty Enter deletes that span. Shift+Enter inserts a newline. Left / Right / Home / End move the caret (Home / End are the current line). Ctrl-A / Ctrl-E are line start / end. Ctrl-Left / Ctrl-Right move by word; insert and delete apply at the caret. Overlay Ctrl-R toggles resolved |
| `V`                                   | visual-line highlight on a focused file diff. `j` / `k` and arrows extend or shrink the range. `;` comments that line span. `s` / `u` stage / unstage the highlighted add/del lines. Esc leaves highlight without commenting. Watch reload, split/inline, or a painted-row change drops highlight. No-op on the tree, graph, or a commit-file list. |
| `y`                                   | copy comments for the focused row and its descendants as markdown (after GC) and show them in an overlay. A line comment with a newline stays one bullet. Confirm-mode `y` is still revert-yes |
| `b`                                   | depth 0: local branch picker. Graph commit: checkout local or `origin/*` (confirm when local is out of sync, then fast-forward to that `origin/*` ref) |
| `c`                                   | graph commit: create branch at commit (name overlay; ref only, no checkout)                                                                            |
| `Ctrl-o`                              | toggle full-file diff context (does not open editor)                                                                                                   |
| `/`                                   | search the focused pane (substring; does not hide rows). Enter arms the query; `Esc` clears                                                            |
| `n` / `N`                             | next / previous search match (only while a search is active; otherwise `p` is pull)                                                                    |
| `?`                                   | keymap help overlay                                                                                                                                    |
| `PgUp` / `PgDn` / `Ctrl-u` / `Ctrl-d` | page the **focused** pane (list or diff)                                                                                                               |
| `m`                                   | graph commit: boxed confirm, then merge that ref into HEAD (`--ff-only`, else `--no-ff --no-edit`; a dirty tracked worktree refuses). Everywhere else: toggle mouse reporting (on by default). Drag pane / in-diff split / graph and file-diff h-bar thumbs. Drag inside a pane selects its text and copies it on release |
| `Enter`                               | left: focus right; right: drill (stay on right). Double-click a list row runs Enter                                                                    |
| `Ctrl-C` twice                        | quit (first press prompts; second within ~2s exits)                                                                                                    |
| `q`                                   | back, as `Esc`; closes a compare, Explorer, or PRs tab at its root; at the root of the Workspace tab press it twice within ~2s to quit                  |
| `Esc`                                 | back (right → left, then pop depth). Never quits. Cancels overlays / chords / visual-line highlight first                                              |

When the right pane loads a new view, rows, or dataset (repo, pane kind, graph contents, or commit-file list key), it resets to the top — first selectable graph row, first commit-file row, or diff scroll 0. A file-diff viewport belongs to one identity (workspace `repo`+`path`, or commit `repo`+source+`path`). A new identity resets vertical and horizontal offsets. Same-view graph rebuilds (width/theme, autoload older) keep the cursor. `Ctrl-o` still keeps the hunk in view. The left tree still restores by id.

**Known limits:**

- macOS PageUp: the terminal must deliver the key (`Fn+Up` / mapped PageUp). Use `Ctrl-u` / `Ctrl-d` when PageUp does not arrive.
- `SIGKILL` skips alternate-screen restore (leave hooks do not run).
- Search Enter-to-arm: `/` opens a query; Enter arms it so `n` / `N` step matches. Esc clears.

**Your Task:**
Run `myws` with the smallest set of flags that matches the request, **always including `--plain`**, then display the output directly. Only add your own summary when the user asks for analysis instead of raw output. Skipping `--plain` on a TTY can hang the shell on the interactive TUI.
