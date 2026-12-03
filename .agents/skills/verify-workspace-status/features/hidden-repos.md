# Hidden repos

`.` shows or hides the repos under `hiddenPaths` (the demo seed hides `notes`, a dirty repo). The status line says `showing hidden repos` or `hiding hidden repos`. The value is saved per workspace root in the run's UI-state file (`showHidden`, a map of the workspace id to `true`; hiding removes the entry) and restored at launch with `showing hidden repos`. `-a` shows hidden repos for one launch and does not read or write the saved value. Rules: `docs/configuration.md` § Keymap and `WS_STATUS_UI_STORE`.

Conventions and the sweep order: [README.md](README.md).

Absence checks read only the tree columns of a capture (`cut -c1-60`; the tree is 64 columns), because the right pane shares the screen lines.

Each run waits for the first diff (`STAGED`, the `session.ts` diff header) before its first key: the app reads keys only after its first load.

`wsctl start` cannot pass app arguments, so no recipe here launches with `-a`. The `-a` rule is proved by the state test `an_all_launch_shows_hidden_repos_and_leaves_the_store_alone` (`tui/state/show_hidden/tests.rs`).

## HR1 `.` is saved per workspace and restored on relaunch

```bash
WS=.agents/skills/verify-workspace-status/scripts/wsctl
RUN=$($WS start | jq -r .run)
trap '$WS stop' EXIT
$WS doctor
$WS wait --timeout 60 'STAGED'
[ "$($WS snap --name hr1-launch --raw | cut -c1-60 | grep -cF notes)" -eq 0 ]
$WS key .
$WS wait 'showing hidden repos'
$WS snap --name hr1-shown --raw | cut -c1-60 | grep -F notes
jq -e '.showHidden | to_entries | (length == 1 and .[0].value == true)' "$RUN/state/ui-state.json"
$WS stop
# Same workspace, same UI-state file: hidden repos show at launch.
$WS start --no-build --workspace "$RUN/workspace" --env WS_STATUS_UI_STORE="$RUN/state/ui-state.json"
$WS wait 'showing hidden repos'
$WS wait --timeout 60 'STAGED'
$WS snap --name hr1-restored --raw | cut -c1-60 | grep -F notes
$WS key .
$WS wait 'hiding hidden repos'
jq -e 'has("showHidden") | not' "$RUN/state/ui-state.json"
$WS stop
# Once more: the cleared value launches hidden.
$WS start --no-build --workspace "$RUN/workspace" --env WS_STATUS_UI_STORE="$RUN/state/ui-state.json"
$WS wait --timeout 60 'STAGED'
[ "$($WS snap --name hr1-hidden-again --raw | cut -c1-60 | grep -cF notes)" -eq 0 ]
```

Expect: the first run starts with no `notes` row in the tree. `.` shows `notes` and saves `"showHidden": {"<workspace id>": true}` in its UI-state file (the id is the SHA-256 of the workspace root path). The second run, on the same fixture and file, shows `notes` with no key pressed and says `showing hidden repos` once. `.` then hides it and removes the key from the file. The third run starts with `notes` hidden again.

**PASS:** every `wait` is ok, the `grep` lines match `hr1-shown` and `hr1-restored`, `hr1-launch` and `hr1-hidden-again` have no `notes` in the tree columns, and both `jq -e` exit 0.
