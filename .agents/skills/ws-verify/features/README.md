# Feature map

One file per feature. Each file lists recipes with steps, the screen text to expect, and a **PASS** rule. A full sweep runs the files in the order below, so the basic surfaces pass before the journeys that cross them.

| # | File | Proves | Driven with |
| --- | --- | --- | --- |
| 1 | [tree-nav](tree-nav.md) | Tree cursor `j` / `k`, `Enter` focuses the right pane, `Esc` comes back, `q` goes back, closes a tab, and quits on the second press, folds `h` / `l` / `z`, long names of one ticket cut with `…` and panned | `wsctl` |
| 2 | [diff](diff.md) | A dirty file row shows its diff: staged and unstaged hunks, inline under 100 diff columns, split at 200 terminal columns, `w` ignore whitespace (saved across a restart), long markdown lines with wrap on (word breaks, one-row hunk header, whitespace marks) | `wsctl` |
| 3 | [pane-split](pane-split.md) | The tree keeps its share of the width when the terminal resizes, `<` / `>` set the share and a restart keeps it, `|` gives the focused pane the full width, a wide launch stops at 80 columns | `wsctl` |
| 4 | [search](search.md) | `/` search: `/merger` Enter (demo clip 02), `/auth` Enter `n` wraps (clips 04, 14), no match and `Esc` clears (clip 12) | `wsctl` |
| 5 | [tree-focus](tree-focus.md) | Tree focus query: `*` feature focus (chip, `k/n wt`, outside row) and toggle, typed query with live preview and `Esc` restore, the four `Focus: …` palette rows, repo focus, the outside row opened, workspace-row `f` on the focused set, the focus restored on relaunch | `wsctl` |
| 6 | [hidden-repos](hidden-repos.md) | `.` shows and hides the hidden `notes` repo, saved per workspace root and restored on relaunch | `wsctl` |
| 7 | [help-overlay](help-overlay.md) | `?` opens the key overlay over the panes, `Esc` closes it | `wsctl` |
| 8 | [doctor](doctor.md) | `Doctor: setup checkup` from the palette: the four-count head, the terminal capability rows inside tmux (answered or unknown, never fail), the live wheel row (wheel → ok, Down arrow → warn, reset on a new open), `myws doctor` text report and exit 0 | `wsctl`, `wsctl run`, driver `mouse wheel` |
| 9 | [json-snapshot](json-snapshot.md) | `--json` and `--plain` of the fixture, run headless with the run's isolation; the refused flags | `wsctl run` |
| 10 | [tree-and-graph](tree-and-graph.md) | PR badges in the tree and the graph pane, the glyph column at wide and narrow widths, the graph chip | `scripts/verify-tui.sh` (fake forge) |
| 11 | [pr-status](pr-status.md) | PR badge states on both forges, `gx` and `gc`, a scripted transition, a failing CLI, the lookup outage, the stack position, live recipe | `scripts/verify-tui.sh` (fake forge, live) |
| 12 | [popovers](popovers.md) | The PR popover and the commit popovers by mouse hover and click | `scripts/verify-tui.sh` (fake forge, mouse) |
| 13 | [prs-tab](prs-tab.md) | The PRs tab (`gp`): groups, detail, folds, actions, narrow layout, outage, empty state, stacked PR chains | `scripts/verify-tui.sh` (fake forge) |
| 14 | [update](update.md) | The three update entry paths (`myws --update`, the startup prompt `y`, `myws-dev --update`): a new install starts the new version with the same args minus `--update`; no install prints and exits, or opens the current TUI after the prompt | `scripts/verify-tui.sh update` (fake updater) |
| 15 | [live-refresh](live-refresh.md) | The automatic live refresh with no key pressed: an outside edit shows, an outside commit shows, a write that git ignores starts no git process | `wsctl` (git wrapper) |
| 16 | [multi-surface-journeys](multi-surface-journeys.md) | One user path across tree → diff → graph (`Tab`) → commit files → back | `wsctl` |

Files 10 to 14 use the driver directly: 10 to 13 need `scenario`, `calls` and `mouse`, which `wsctl` leaves to the driver, and 14 needs `update`, the only command that runs an updater (a fake one). The shared prelude of 10 to 13 is **Setup** in [pr-status.md](pr-status.md); 14 needs none. File 8 is a `wsctl` file that calls the driver only for `mouse` (the run dir comes from `start`).

## Recipe conventions (wsctl files)

- Run from the repository root. Each block is one script: run it with `bash -e` (or paste it into one shell). `WS=.agents/skills/ws-verify/scripts/wsctl`.
- Each block starts its own run with `$WS start` and stops it with an `EXIT` trap, so a failed step still ends the run. Set the trap on the line right after `start`, before `doctor` or any other step that can fail. `start` refuses while this checkout's current run is live.
- Put every `wsctl` call on its own line. Under `bash -e`, a failed call that is not the last one of an `a && b` list does not stop the script.
- Every move is one `key` call followed by a `wait` on the row or text it should produce. `wait --cursor` takes plain text that must be on the focus-bar line; pick text that only the target row has (the tree and the right pane share screen lines).
- A recipe proves a check with `snap --name <id> --raw | grep ...`: the text is read from the capture that is kept in `evidence/`.
- The fixture is the demo seed (`docs/demo.md` § Workspace). The first cursor is `session.ts` (`S`) under `app` → Staged → `src`. The default size is `160x45`: tree 64 columns, diff pane 96 columns (inline, `too narrow` for split).

Report every check as PASS, FAIL (quote what the screen showed) or SKIP (name the missing precondition), with the evidence file: see **Proof** in [../SKILL.md](../SKILL.md).
