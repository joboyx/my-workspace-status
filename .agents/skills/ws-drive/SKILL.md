---
name: ws-drive
description: Drive the my-workspace-status TUI like a user from tmux: start an isolated run, send keys, read the screen, stop. Use when an agent must operate or inspect `myws` interactively.
---

# Drive workspace-status

Use the controller of the verify skill, [`../ws-verify/scripts/wsctl`](../ws-verify/scripts/wsctl): `wsctl --help` lists the commands, `wsctl <command> --help` gives the options. The loop, the rules, isolation and the feature recipes are in the verify skill: [../ws-verify/SKILL.md](../ws-verify/SKILL.md) (**wsctl loop**).

## Learned gotchas

When a step in this skill fails or misleads and you verify the fix in the same session, add one dated line here: the symptom, then the fix. When gotchas collect around one cause, fix the cause in the tool and delete them.
