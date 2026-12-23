# Pane split

The tree pane has a share of the terminal width (`AppState::tree_share`), so a terminal resize keeps the share, not the columns. The default share is 40% of the terminal width, at most 80 columns (`TREE_LAUNCH_MAX_COLS`). `<` / `>` and a divider drag set the share, with no such cap; each key press moves the tree by 5% of the current terminal width, rounded. The share is saved per workspace root in the run's UI-state file (`treeShare`, a map of the workspace id to a number between 0 and 1) and restored at launch. A narrow terminal clamps only the painted tree, so the right pane keeps 20 columns (`MIN_PANE_COLS`) plus its 2 pad columns. `|` gives the focused pane the full width for the session. Detail: `docs/tui-rust.md` (split rule), `crates/workspace-status/src/tui/split.rs`, `crates/workspace-status/src/tui/state/pane_split.rs`.

Conventions and the sweep order: [README.md](README.md).

## Measure the tree width

The pane title row (line 2 of a capture, flat look, the default) starts with ` tree ` and an `_` rule, and the right pane title ` diff ` starts on the first column of the right pane. For a tree `W` columns wide in a terminal `C` columns wide, the whole line is:

```text
 tree <W − 6 × _> diff <C − W − 6 × _>
```

The recipes `wait` for that whole line with an extended regex, for example `'^ tree _{58} diff _{90}$'` for a 64-column tree at 160 columns. The rule length after ` diff ` names the terminal width, so an old frame left from before a resize does not match. To print the tree width of a saved capture:

```bash
awk 'NR == 2 { print index($0, " diff ") - 1 }' "$F"   # $F: evidence/NN-<name>.txt
```

| Terminal | Tree | Title line regex |
| --- | --- | --- |
| 160 | 64 (default, 40%) | `^ tree _{58} diff _{90}$` |
| 91 | 36 (default, 40%) | `^ tree _{30} diff _{49}$` |
| 160 | 72 (`>` at 160, 45%) | `^ tree _{66} diff _{82}$` |
| 91 | 41 (45%) | `^ tree _{35} diff _{44}$` |
| 220 | 99 (45%) | `^ tree _{93} diff _{115}$` |
| 300 | 80 (default cap) | `^ tree _{74} diff _{214}$` |

## SP1 A resize keeps the default share

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
$WS start
trap '$WS stop' EXIT
$WS doctor
$WS wait '^ tree _{58} diff _{90}$'
$WS wait '@@ -2,7 \+2,7 @@'
A=$($WS snap --name sp1-160 | jq -r .txt)
$WS resize 91x45
$WS wait-ready
$WS wait '^ tree _{30} diff _{49}$'
$WS snap --name sp1-91 --raw | grep -E '^ tree _{30} diff _{49}$'
$WS resize 160x45
$WS wait '^ tree _{58} diff _{90}$'
$WS wait '@@ -2,7 \+2,7 @@'
B=$($WS snap --name sp1-back | jq -r .txt)
cmp "$A" "$B"
$WS doctor
```

Expect: at `160x45` the tree has 64 columns and the right pane 96. On `sp1-91` the tree has 36 columns and the right pane 55. Back at `160x45` the screen is the same as before the resize.

**PASS:** every `wait` is ok, the `grep` matches `sp1-91`, `cmp` exits 0, and `doctor` is ok.

## SP2 `>` sets the share, a resize keeps it, a restart starts with it

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
RUN=$($WS start | jq -r .run)
trap '$WS stop' EXIT
$WS doctor
$WS wait --timeout 60 'STAGED'
$WS resize 91x45
$WS wait '^ tree _{30} diff _{49}$'
$WS resize 160x45
$WS wait '^ tree _{58} diff _{90}$'
if [ -e "$RUN/state/ui-state.json" ]; then jq -e 'has("treeShare") | not' "$RUN/state/ui-state.json"; fi
$WS key '>'
$WS wait '^ tree _{66} diff _{82}$'
# A worker writes the file: give it up to 5 s.
for _ in $(seq 50); do grep -qs treeShare "$RUN/state/ui-state.json" && break; sleep 0.1; done
jq -e '.treeShare | to_entries | (length == 1 and .[0].value == 0.45)' "$RUN/state/ui-state.json"
$WS resize 220x45
$WS wait '^ tree _{93} diff _{115}$'
$WS resize 91x45
$WS wait '^ tree _{35} diff _{44}$'
$WS snap --name sp2-91 --raw | grep -E '^ tree _{35} diff _{44}$'
$WS stop
# Same workspace, same UI-state file: the saved share at launch.
$WS start --no-build --workspace "$RUN/workspace" --env WS_STATUS_UI_STORE="$RUN/state/ui-state.json"
$WS wait --timeout 60 'STAGED'
$WS wait '^ tree _{66} diff _{82}$'
$WS snap --name sp2-restored --raw | grep -E '^ tree _{66} diff _{82}$'
```

Expect: the resizes write no `treeShare`. At `160x45`, `>` adds round(5% of 160) = 8 columns: 72, and saves `"treeShare": {"<workspace id>": 0.45}`. The tree has 99 columns at 220 and 41 at 91, the same 45%. The second run, on the same fixture and file, starts with 72 columns with no key pressed.

**PASS:** every `wait` is ok, both `jq -e` exit 0 (the first one runs only when the file exists), and the `grep` lines match `sp2-91` and `sp2-restored`.

The driver has no mouse drag (`scripts/verify-tui.sh mouse` sends `move`, `click`, and `wheel` only), so no recipe drags the divider. The drag sets the same share and saves it on release: unit tests `flat_divider_pad_press_and_drag_resizes` and `a_drag_saves_once_on_release`, PTY test `pty_divider_scrollbar_drag`. The clamp at a narrow terminal: unit test `terminal_resize_keeps_the_tree_share`.

## SP3 `|` gives the focused pane the full width

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
$WS start
trap '$WS stop' EXIT
$WS doctor
$WS wait --timeout 60 'STAGED'
$WS key '|'
$WS wait '^ tree _{154}$'
$WS wait ' full width '
$WS snap --name sp3-tree
$WS key Tab
$WS wait '^ diff _{154}$'
$WS snap --name sp3-diff --raw | grep -F ' split '
$WS key Escape
$WS wait '^ tree _{154}$'
$WS key '|'
$WS wait '^ tree _{58} diff _{90}$'
[ "$($WS snap --name sp3-split --raw | grep -cF ' full width ')" -eq 0 ]
$WS key '|'
$WS wait '^ tree _{154}$'
$WS key '<'
$WS wait '^ tree _{50} diff _{98}$'
# `n` of a tree search shows the tree, also from the right pane. The search
# lands on the `app` repo row, so the right pane is its graph.
$WS key /
$WS type 'app'
$WS key Enter
$WS key '|'
$WS wait '^ tree _{154}$'
$WS key Tab
$WS wait '^ graph _{153}$'
$WS key n
$WS wait '^ tree _{154}$'
$WS doctor
```

Expect: `|` shows the tree alone across all 160 columns and the status row has a ` full width ` pill. `Tab` shows the diff alone; it is wide enough for side by side, so the header and the pill say `split`. `Esc` goes back to the tree, still at full width. `|` brings the 64-column tree back and the pill goes. After `|` once more, `<` ends the full width and narrows the tree by 8 columns. With a tree search armed and the graph at full width, `n` moves the focus to the tree, so the row it lands on shows.

**PASS:** every `wait` is ok, the `grep` finds `split` on `sp3-diff`, `sp3-split` has no `full width`, and `doctor` is ok.

## SP4 A wide launch stops the tree at 80 columns

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
$WS start --size 300x45
trap '$WS stop' EXIT
$WS doctor
$WS wait '^ tree _{74} diff _{214}$'
$WS snap --name sp4-300 --raw | grep -E '^ tree _{74} diff _{214}$'
```

Expect: on `sp4-300` the tree has 80 columns (`TREE_LAUNCH_MAX_COLS`), not 40% of 300 (120), and the right pane 220.

**PASS:** `doctor` and the `wait` are ok, and the `grep` matches `sp4-300`.
