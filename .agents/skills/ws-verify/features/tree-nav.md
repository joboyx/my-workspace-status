# Tree navigation

The left pane is the workspace tree. `j` / `k` move the cursor one row; the focus bar `▌` marks the cursor row of the focused pane, and the other pane shows a thin `▏`. The right pane follows the cursor: a file row shows its diff, a folder or checkout row shows the commit graph. `Enter` on a file focuses the diff, `Esc` or `q` goes back. At the tree root `q` twice quits; the last chip of the status row says which one it is (`q   back`, `q q   quit`). `h` folds the folder under the cursor and `l` opens it; `z` toggles the fold of any row. Key map: `crates/workspace-status/src/tui/keys.rs`, `docs/tui-model.md`.

Conventions and the sweep order: [README.md](README.md). Rows of the demo fixture from the first cursor down:

```text
    v app                                           @ ^1 2 wt 4
      v & feature/auth-refresh                             ^1 3
        v # Staged
          v / src
▌             · session.ts                                   S      first cursor
        v ~ Changes
          v / src
              · auth.ts                                      M
              · login.ts                                     A
```

## TN1 `j` / `k` move one row per press

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
$WS start
trap '$WS stop' EXIT
$WS doctor
$WS wait --cursor 'session.ts'
$WS key j
$WS wait --cursor '~ Changes'
$WS key j
$WS wait --cursor '/ src'
$WS key j
$WS wait --cursor 'auth.ts'
$WS key j
$WS wait --cursor 'login.ts'
$WS key k
$WS wait --cursor 'auth.ts'
$WS snap --name tn1-auth --raw | grep -E '▌ +· auth\.ts +M'
```

Expect: each `wait` is ok; on `tn1-auth` the focus bar is on the `auth.ts` row (`▌             · auth.ts   M`) and the right pane shows the diff of `app/src/auth.ts`.

**PASS:** every `wait` is ok and the `grep` finds the focus bar on `auth.ts` in `evidence/NN-tn1-auth.txt`. Four `j` and one `k` moved exactly five rows: a held-key repeat that moved two rows would put the bar on another row and fail a `wait`.

## TN2 `Enter` focuses the diff, `Esc` comes back

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
$WS start
trap '$WS stop' EXIT
$WS key j j j
$WS wait --cursor 'auth.ts'
$WS wait 'app/src/auth\.ts'
$WS key Enter
$WS wait --cursor 'UNSTAGED'
$WS snap --name tn2-diff-focus --raw | grep -E '▏ +· auth\.ts'
$WS key Escape
$WS wait --cursor 'auth.ts'
$WS snap --name tn2-back --raw | grep -E '▌ +· auth\.ts'
```

Expect on `tn2-diff-focus`: the focus bar `▌` is on the first diff line (`UNSTAGED`) and the tree row `auth.ts` has the thin `▏`. On `tn2-back` the bar is on `auth.ts` again.

**PASS:** both `grep` lines match their captures.

## TN3 Folds: `h` / `l` on a folder, `z` on a checkout

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
$WS start
trap '$WS stop' EXIT
$WS key j
$WS wait --cursor '~ Changes'
$WS key j
$WS wait --cursor 'v / src'
$WS key h
$WS wait --cursor '> / src'
$WS wait --gone 'login\.ts'
$WS snap --name tn3-folder-folded --raw | grep -E '▌ +> / src'
$WS key l
$WS wait --cursor 'v / src'
$WS wait 'login\.ts'
$WS key --chord g g
$WS wait --cursor '# workspace'
$WS key j
$WS wait --cursor 'v app'
$WS key z
$WS wait --cursor '> app'
$WS wait --gone 'session\.ts'
$WS snap --name tn3-app-folded --raw | grep -E '▌ +> app'
sleep 0.5    # past the 400 ms zz window: a second z inside it is zz (fold subtree)
$WS key z
$WS wait --cursor 'v app'
$WS wait 'session\.ts'
```

Expect: `h` on the `Changes` → `src` folder turns `v / src` into `> / src` and hides `auth.ts` and `login.ts`; `l` shows them again. `gg` (a chord: two keys in one write) jumps to the `# workspace` row. `z` on `app` folds the whole checkout (`> app`, no `session.ts` on screen), and the next `z` opens it. The two `z` presses are more than 400 ms apart: a second `z` inside that window is the `zz` chord (fold the subtree), not a second fold toggle.

**PASS:** every `wait` is ok and both `grep` lines match: the folded rows are on captured screens.

## TN4 Long names of one ticket stay tellable apart

Two worktrees with long branch names of one ticket, at 91 terminal columns (a 36-column tree):

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
ROOT="${WS_VERIFY_ROOT:-${TMPDIR:-/tmp}/ws-verify}"
mkdir -p "$ROOT"
FIX="$(mktemp -d "$ROOT/tree-nav.XXXXXX")/workspace"
scripts/seed-demo-workspace.sh "$FIX" >/dev/null 2>&1
for kind in export import; do
  git -C "$FIX/app" worktree add -q -b "feature/ABC-123-monthly-invoice-$kind-for-accounts" \
    "$FIX/app/.worktrees/$kind" main
done
$WS start --workspace "$FIX" --size 91x40
trap '$WS stop' EXIT
$WS wait 'ABC-123.*exp.*…'
$WS wait 'ABC-123.*imp.*…'
$WS snap --name tn4-cut --raw | grep -E 'L ABC-123.*…'
$WS key S-Right S-Right
$WS wait 'feature/ABC-123-'
$WS snap --name tn4-pan --raw | grep -E 'feature/ABC-123-.*…'
$WS key S-Left S-Left
$WS wait 'L ABC-123.*…'
```

Expect on `tn4-cut`: the two rows start with `ABC-123`, have no `feature/`, show `…`, and read different from each other (`exp` in one, `imp` in the other). Their merge mark stays at the right edge. On `tn4-pan` the same rows show the branch from `feature/` on.

**PASS:** every `wait` is ok, `tn4-cut` holds two different `ABC-123` rows, and `tn4-pan` shows the prefix.

## TN5 `q` goes back, closes a tab, and asks before it quits

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
$WS start
trap '$WS stop' EXIT
$WS wait 'q q   quit'
$WS key Enter
$WS wait --cursor 'STAGED'
$WS wait 'q   back'
$WS key q
$WS wait --cursor 'session.ts'
$WS key -- -
$WS wait 'file tabs'
$WS snap --name tn5-tab --raw | grep -E 'q   back'
$WS key q
$WS wait --gone 'file tabs'
$WS wait 'q q   quit'
$WS key q
$WS wait 'press q again to quit'
$WS key j
$WS wait --gone 'press q again to quit'
$WS wait --cursor '~ Changes'
$WS key q
$WS wait 'press q again to quit'
$WS snap --name tn5-asked --raw | grep 'press q again to quit'
$WS doctor
$WS key q
sleep 1
! $WS doctor
```

Expect: `q` on the diff goes back to the tree. `-` opens the Explorer tab with its tree focused, and one `q` closes it. At the root the first `q` shows `press q again to quit` on its own row, `j` clears it and moves the cursor, and `q` twice ends the TUI.

**PASS:** every `wait` is ok, both `grep` lines match, the first `doctor` is ok, and the last one fails with `the TUI exited (status 0)`.
