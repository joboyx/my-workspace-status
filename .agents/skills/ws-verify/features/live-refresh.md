# Live refresh

With `WS_STATUS_WATCH_MS` not set, the TUI watches the workspace for file events and checks only the checkout that changed, 0.5 s after the change. Rules and periods: `docs/configuration.md` § Live refresh.

Conventions and the sweep order: [README.md](README.md). No recipe here presses `r`.

Facts the recipes use:

- **The driver pins `WS_STATUS_WATCH_MS=0`.** `--env WS_STATUS_WATCH_MS=` (empty) gives the automatic mode, the shipped default. A number gives the plain timer, which proves nothing about file events.
- **The watcher works once `lib` has its second `git status`.** The launch runs the first. The watcher's first message starts a full round about 3 s after launch, which runs the second. Change nothing before that.
- **Each `wait` is shorter than the safety check** that would show the same change with no file event (30 s for a busy checkout, 5 min for a quiet one). Do not raise a timeout past 20 s.

## Setup

Paste this at the top of each recipe block. It seeds the demo fixture with an ignored folder `build/` in `lib`, and logs each git process of the TUI as `<folder><tab><arguments>`.

```bash
WS=.agents/skills/ws-verify/scripts/wsctl
ROOT="${WS_VERIFY_ROOT:-${TMPDIR:-/tmp}/ws-verify}"
mkdir -p "$ROOT"
DIR=$(mktemp -d "$ROOT/live-refresh.XXXXXX")
FIX="$DIR/workspace"
scripts/seed-demo-workspace.sh "$FIX" >/dev/null 2>&1
echo 'build/' >>"$FIX/lib/.git/info/exclude"
printf '#!/bin/sh\nprintf "%%s\\t%%s\\n" "$(pwd)" "$*" >>"%s"\nexec git "$@"\n' "$DIR/git.log" >"$DIR/git"
chmod +x "$DIR/git"
status_runs() { grep -cE "/$1[[:space:]].* status " "$DIR/git.log" || true; }
outside_git() { git -c user.name=demo -c user.email=demo@example.com -c commit.gpgsign=false "$@"; }
$WS start --workspace "$FIX" --env WS_STATUS_WATCH_MS= --env WORKSPACE_STATUS_GIT="$DIR/git"
trap '$WS stop' EXIT
$WS doctor
$WS wait --timeout 60 'STAGED'
for _ in $(seq 100); do [ "$(status_runs lib)" -ge 2 ] && break; sleep 0.2; done
[ "$(status_runs lib)" -ge 2 ]
```

## LR1 An outside edit shows

```bash
[ "$($WS snap --name lr1-before --raw | grep -cF outside.txt)" -eq 0 ]
echo edited >"$FIX/lib/outside.txt"
$WS wait --timeout 20 'outside\.txt'
$WS snap --name lr1-after --raw | grep -F outside.txt
```

Expect: `lib` is in the folded `No updates` group on `lr1-before`. On `lr1-after` it has its own row with the new file `outside.txt` under it. No key was pressed.

**PASS:** the `wait` is ok, `lr1-before` has no `outside.txt` and `lr1-after` has it.

## LR2 An outside commit shows

```bash
$WS snap --name lr2-before --raw | grep -F auth.ts
outside_git -C "$FIX/app" add -A
outside_git -C "$FIX/app" commit -q -m 'outside commit'
$WS wait --timeout 20 --gone 'auth\.ts'
$WS wait --timeout 20 'outside commit'
$WS snap --name lr2-after --raw | grep -F 'outside commit'
```

Expect: the changed files of `app` (`auth.ts`, `login.ts`, `session.ts`) leave the tree, and the graph in the right pane shows `outside commit`.

**PASS:** both `wait` calls are ok, `lr2-before` lists `auth.ts` and `lr2-after` shows the commit subject.

## LR3 An ignored write starts no git process

```bash
BEFORE=$(status_runs lib)
mkdir "$FIX/lib/build"
echo object >"$FIX/lib/build/out.o"
echo control >"$FIX/merger/control.txt"
$WS wait --timeout 20 'control\.txt'
$WS snap --name lr3-after --raw | grep -F control.txt
[ "$(status_runs lib)" -eq "$BEFORE" ]
```

`control.txt` is the proof that the watcher saw the same moment: `lib` and `merger` were last checked in the same round, so a check of `lib` would have run together with the one that shows `control.txt`.

Expect: `control.txt` shows under `merger`, and the log has no new `git status` in `lib`.

**PASS:** the `wait` is ok and the last line exits 0.
