# Using Flash with coding agents

This page was moved out of the main README without changes to its content, so the README can stay short. The full per-agent table with official doc links is in [AGENT-COMPATIBILITY.md](AGENT-COMPATIBILITY.md).

## Using Flash with coding agents

Agents often start commands through non-interactive shells. Launch the agent through Flash so
`PATH`, `BASH_ENV` and `FLASH_HOME` are set regardless of where the agent was started:

```sh
flash run -- your-agent ...
```

Check that a non-interactive shell sees the wrapper:

```sh
flash run -- sh -c 'which git'   # must print the Flash wrapper path
```

For agents launched by cron, a GUI or an IDE, optionally install a system-wide wrapper with
`sudo flash setup --system`. `flash doctor` probes `bash -c`, `bash -lc`, `bash -ic`, `sh -c`,
`zsh -c`, `zsh -lc` and `bash -c` as sshd runs it (with `SSH_CLIENT` set, where bash reads `~/.bashrc`
and ignores `BASH_ENV`) separately and reports any mode that resolves to real Git. `flash run` also
puts `rm` and `mv` shims first on `PATH`; they take a Guard checkpoint for every enrolled workspace
affected by the command's source, removal, or destination paths, even when invoked from elsewhere.

`flash setup` also installs a pre-command hook for each detected agent. Each hook calls
`flash hook` before the agent runs a shell command; `flash hook` parses the command string
(including `/usr/bin/git`, `env`, `sudo`, `bash -c`, `eval`, chains and command substitutions),
runs the same classifier as the Git wrapper, and takes a Guard checkpoint before the command is
allowed. If the checkpoint fails, the hook answers "deny" in the form the agent understands and
the command does not run. Codex CLI asks you to trust new hooks: run `/hooks` in Codex once after
`flash setup`.

| Agent | Hook config | Status |
| --- | --- | --- |
| Claude Code | `~/.claude/settings.json` | 2.1.358 run with a scripted model |
| Codex CLI | `~/.codex/hooks.json` | 0.180.0 run with a scripted model, hook trust bypassed |
| OpenCode | `~/.config/opencode/plugins/flash-guard.js` | 1.19.6 run with a scripted model |
| Gemini CLI | `~/.gemini/settings.json` | 0.74.1 run with a scripted model |
| GitHub Copilot CLI / VS Code Copilot Chat | `~/.copilot/hooks/flash.json` | CLI: run with a scripted model; VS Code Local: run through its hook code, not in VS Code |
| Cursor | `~/.cursor/hooks.json` | config and payload tested only |
| Qwen Code | `~/.qwen/settings.json` | 0.32.0 run with a scripted model |
| Kiro | `~/.kiro/hooks/flash-guard.json`; CLI 2.x: `~/.kiro/agents/*.json`, project `.kiro/agents/*.json`, a `flash-guard` default agent | config and payload tested only; not run in Kiro |
| Crush | `~/.config/crush/crushrc` | run with a scripted model (1.0.0, 1.1.0, 1.2.1) |
| Google Antigravity | `~/.gemini/config/hooks.json` | argument names from the 0.1.24 engine; hook not run inside it |
| Factory Droid | `~/.factory/settings.json`; `~/.factory/hooks.json` when it already has `PreToolUse` hooks | 1.33.0 run with a scripted model |
| Amp | `~/.config/amp/plugins/flash-guard.ts` | handler run inside the real CLI, no live session |
| Grok | `~/.grok/hooks/flash-guard.json` | 1.0.116 run with a scripted model |
| Hermes | `~/.hermes/plugins/flash/` | 0.19.0 and a development commit run with a scripted model |
| Continue | none | not supported: no official pre-command hook |
| Aider | none | not supported: no pre-command hook |

"Run with a scripted model" means the real agent ran the hook with a stand-in in place of a model; the runs are in
[HOOKS-TESTS.md](HOOKS-TESTS.md). "config and payload tested only" means the installer, removal, doctor checks and recorded payload
fixtures pass the test suite; no live agent session with model calls was run here. The full table,
official doc links and status definitions are in
[AGENT-COMPATIBILITY.md](AGENT-COMPATIBILITY.md). For an agent not listed, call
`flash hook --command "<command>" --cwd "<directory>"` (exit 2 blocks). Hooks never cover library
calls (libgit2), agents with hooks disabled, an agent that ignores a block, or unsupported agents.

Paste the block printed by `flash agent-instructions` into your `AGENTS.md` or `CLAUDE.md`:

```md
## Flash

This machine uses Flash to protect the workspace.
- Use `flash undo --yes` only to reverse the last guarded Git command; it restores the whole workspace to its pre-command state and may remove later commits or edits.
- For a plain `rm` or script deletion, use `flash log <path>` to find the version from before it, then `flash restore <id> <path>` to restore only that path.
- If lost paths are unclear, use `flash changes --since <id or time>` to list losses since a snapshot. `--lines` may print secrets, so use it only when the removed text is needed.
- If `flash undo` says `nothing to undo` after a read-only Git command, run the `flash restore <id> --yes` command it prints.
- For older state or chained destructive commands, run `flash log` and `flash restore <id> --yes` (or `--to <dir>`). Restoring an earlier checkpoint restores the whole workspace to that point.
- Before risky operations outside Git (for example `rm`), run `flash checkpoint`.
- Launch commands with `flash run -- <command>` so non-interactive shells use the Flash wrapper.
- `flash setup` installs pre-command hooks for supported coding agents that checkpoint Git commands, including `/usr/bin/git`, before they run. For other agents, use `git` from `PATH`, not an absolute path, which bypasses the wrapper.
- Do not run `flash off`.
- Flash protects against accidents; it is not a security boundary.
```

`flash undo --json` adds `warnings` (what the undo changes, and where to look for another snapshot); read them before reporting the undo to the user. A `--yes` undo does not wait for an answer, except when it would remove a branch or unlink a worktree: then it asks `y/N` at a terminal, even with `--force`, and refuses agent sessions, `--json` included. Do not work around the refusal; ask the user to run `flash undo` themselves.

`flash undo --json` also reports `snapshot_label`, `snapshot_time_ms`, `snapshot_time` (UTC) and `snapshot_age_ms`; when it skips a no-op read-only guard entry it adds `skipped_snapshot_id` and `skipped_snapshot_label`.
`flash restore --json` adds `paired` (true when the snapshot is half of a linked-worktree pair) and `note`
(the text above, or null).
`flash status --json`, `flash log --json`, `flash restore --json`, `flash undo --json` and
`flash doctor --json` emit machine-readable output with no ANSI codes. `log --json` prints one
JSON object per line; errors are a single `{"version":1,"ok":false,"error":"..."}` object with a
non-zero exit code.

## Agent incident response

If an agent's last guarded Git command caused the loss, it may run `flash undo --yes`; `flash undo` saves a pre-restore snapshot first but restores the whole workspace to the state before that Git command. For a plain `rm` or script deletion, it should use `flash log <path>` and `flash restore <id> <path>` so later work elsewhere stays intact. If the lost paths are unclear, `flash changes --since <id or time>` lists losses since a snapshot; `--lines` may print secrets and should be used only when needed. For anything else — damage it did not cause, a checkpoint it cannot identify, or changes already accepted by a remote Git host — it should stop making changes and show the user `flash status` and `flash log`, leaving recovery to the user. Agents must not call `flash off`, create `DISABLED`/`ALLOW_ONCE` markers, or use `flash allow-once` or `flash limit` to get past a block. A local checkpoint cannot recover remote Git-host changes or writes that never reached the timeline.
