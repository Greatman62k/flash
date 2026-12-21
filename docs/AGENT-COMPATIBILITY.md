# Agent compatibility plan

Date: 2026-12-18

This document records the gaps found when using Flash with coding agents and the
fixes we implement for them. Each item is implemented with failing tests first,
verified on Linux, and checked by CI on Linux and macOS.

## 1. Shell and agent coverage

### 1a. `env.sh` must not stack `PATH`

`render_env_file` originally prepended the wrapper directory unconditionally, so
nested shells and repeated sourcing add another copy each time. Change it to a
quoted, idempotent guard:

```sh
export FLASH_HOME='...'
_flash_bin='...'
case "${PATH:-}" in
  "${_flash_bin}"|"${_flash_bin}:"*) ;;
  *) export PATH="${_flash_bin}${PATH:+:${PATH}}" ;;
esac
unset _flash_bin
```

The case pattern is quoted so glob characters in the path are literal. If the
wrapper is already first on `PATH`, repeated sourcing does not stack it; if a
later profile reordered `PATH` (macOS `path_helper`), it is prepended again so
real Git cannot win. Tests cover repeated sourcing, nested `bash -c`, `bash -lc`,
and a wrapper path containing glob characters.

### 1b. zsh login shells

On some systems `/etc/zsh/zprofile` resets `PATH` after `.zshenv`, so `zsh -lc`
falls back to the real Git even when `.zshenv` sourced `env.sh`. Add `.zprofile`
to `shell_files_for` so the hook runs after the system profile.

### 1c. Doctor probes

Replace the single "Git on PATH" verdict with separate checks. Each probe runs
under a sanitized environment (`env_clear`, real `HOME`, the current `PATH` with
the user's Flash wrapper directory removed, no `FLASH_HOME`; `BASH_ENV` is
inherited from the current environment so the probe reports whether it is set),
with stdin null, stderr discarded and a 2 second timeout:

- `bash -c`
- `bash -lc`
- `bash -ic`
- `sh -c`
- `zsh -c`
- `zsh -lc`
- `bash -c` as sshd runs a remote command: the same command with `SSH_CLIENT` and
  `SSH_CONNECTION` set. Bash then reads `~/.bashrc` and ignores `BASH_ENV` (when it
  was built with that behaviour, as Debian and Ubuntu builds are; otherwise this probe
  behaves like plain `bash -c`).
- current environment: is `BASH_ENV` set and pointing at this `env.sh`?

Missing shells are reported as skipped, not failed. The resolved `git` path is
canonicalized so a system wrapper symlinked to the Flash binary counts as the
wrapper. Doctor checks gain states `Ok`, `Warn`, `Fail`, and `Skip`, rendered as
`✓`, `!`, `✗`, and `–`.

Fresh `bash -c` and `sh -c` fail unless a system wrapper is installed. Doctor
must not report "no problems" while they fail. Uncovered invocation modes are
reported as problems (non-zero exit) with the remediation: use
`flash run -- <agent>` or install `sudo flash setup --system`. A missing
`BASH_ENV` in the current environment is a warning.

### 1d. `flash run -- <command...>`

Add a launcher that makes the environment correct regardless of where the agent
started:

- Verify `flash setup` has run.
- Prepend the wrapper bin directory to `PATH` (deduped), set `BASH_ENV` and
  `ENV` to `env.sh`, and set `FLASH_HOME`.
- On Unix use `exec` so signals, TTY and exit codes behave like the child.
- Return 127 or 126 with a clear message when the command cannot be executed.

Tests run under a cleared environment and assert `bash -c`, `sh -c` and
`zsh -c` resolve to the wrapper, exit code propagation, arguments with spaces,
and a missing command.

### 1e. `flash setup --system` (opt-in)

Install `/usr/local/bin/git` as a symlink to the canonical Flash binary. This
covers `env -i`, cron, GUI/IDE launches and `sh -c` where `/usr/local/bin`
precedes real Git.

- Refuse to overwrite a non-Flash `/usr/local/bin/git`; idempotent if already
  pointing at this binary.
- If not writable, fail with the exact `sudo` command to run. Do not run
  per-user setup as root.
- `find_real_git` already rejects a candidate whose canonical path equals the
  current executable, so it skips this wrapper. Doctor's fresh-environment probes
  catch PATH-order cases where `/usr/local/bin` loses to another Git.
- The install function is parameterized by target directory so tests use a temp
  directory and never write `/usr/local/bin`.

### 1f. Agent pre-command hooks

Each supported agent is one row in the adapter table
(`crates/flash-cli/src/agent_hooks/adapters.rs`): how to detect it, where its
hook config lives and how to merge or remove Flash's entry, how to parse its
payload and how to answer "deny". The shell parser, classifier, checkpoint
logic and fail-closed rules are shared.

`flash setup` installs a hook for each detected agent; `flash uninstall`
removes only Flash's entry; `flash doctor` reports a missing, stale, disabled
or untrusted hook. Flash never rewrites invalid JSON, TOML or YAML and preserves
every other setting and hook. Tests use payload fixtures taken from the
official docs plus malformed input, in a temporary `HOME`.

This catches absolute `/usr/bin/git`, `bash -c`, `env`, `sudo`, chains and
command substitutions. Hooks never cover: library calls (libgit2), agents with
hooks disabled, an agent that ignores a block, or agents that have no
pre-command hook. `flash run` and `flash setup --system` remain the fallback.

#### Agent support

| Agent | Hook config | Status | Official docs |
| --- | --- | --- | --- |
| Claude Code | `~/.claude/settings.json` (`PreToolUse`, matcher `Bash`) | config and payload tested only | <https://code.claude.com/docs/en/hooks> |
| Codex CLI | `~/.codex/hooks.json` (`PreToolUse`); trust with `/hooks` | config and payload tested only | <https://developers.openai.com/codex/hooks/> |
| OpenCode | `~/.config/opencode/plugins/flash-guard.js` (`tool.execute.before`) | config and payload tested only | <https://opencode.ai/docs/plugins/> |
| Gemini CLI | `~/.gemini/settings.json` (`hooks.BeforeTool`, matcher `run_shell_command`) | config and payload tested only | <https://github.com/google-gemini/gemini-cli/blob/main/docs/hooks/index.md> |
| GitHub Copilot CLI / VS Code Copilot Chat | `~/.copilot/hooks/flash.json` (`preToolUse`, matcher `bash`) | config and payload tested only | <https://docs.github.com/en/copilot/reference/hooks-reference> |
| Cursor | `~/.cursor/hooks.json` (`beforeShellExecution`) | config and payload tested only | <https://cursor.com/docs/agent/hooks> |
| Qwen Code | `~/.qwen/settings.json` (`hooks.PreToolUse`, matcher `^run_shell_command$`) | config and payload tested only | <https://github.com/QwenLM/qwen-code/blob/main/docs/users/features/hooks.md> |
| Kiro CLI v3 | `~/.kiro/hooks/flash-guard.json` (`trigger: PreToolUse`, matcher `shell`). **Kiro CLI v3 only:** CLI 2.x keeps hooks inside each agent's config (`~/.kiro/agents/*.json`), which Flash does not edit, so a 2.x install is not covered | config and payload tested only | <https://kiro.dev/docs/hooks/> |
| Crush | `~/.config/crush/crushrc` (`hook add PreToolUse`, `--on-error deny`) | config and payload tested only | <https://crush.charm.land/integrations/hooks/reference/> |
| Google Antigravity | `~/.gemini/config/hooks.json` (top-level `flash-guard` group, `PreToolUse`, matcher `run_command`) | config and payload tested only | <https://antigravity.google/docs/hooks> |
| Factory Droid | `~/.factory/settings.json` (`hooks.PreToolUse`, matcher `Execute`, `onFailure: block`); `~/.factory/hooks.json` only when it already defines `PreToolUse` hooks of its own, because that event then overrides `settings.json`. The docs name `hooks.json`, but a reported bug says it is silently ignored; `settings.json` fires in both accounts. **Needs a live check** | config and payload tested only | <https://docs.factory.ai/harness/hooks> |
| Amp | `~/.config/amp/plugins/flash-guard.ts` (`tool.call`, `shell_command`, `reject-and-continue`) | config and payload tested only | <https://ampcode.com/docs/customize/plugins> |
| Grok | `~/.grok/hooks/flash-guard.json` (`hooks.PreToolUse`, matcher `Bash`, `failClosed: true`) | config and payload tested only | <https://docs.grok.com/build/features/hooks> |
| Hermes | `~/.hermes/config.yaml` (`hooks.pre_tool_call`, matcher `terminal`, `fail_closed: true`) | config and payload tested only | <https://hermesagent.com/docs/user-guide/features/hooks> |
| Continue | none | not supported: no official pre-command hook docs; hook code in source is undocumented and reported not to fire in current releases | <https://docs.continue.dev/> |
| Aider | none | not supported: no pre-command hook, only Git hooks | <https://aider.chat/docs/> |

VS Code Copilot Chat coverage: the VS Code docs list the same user hook
directory, `~/.copilot/hooks/` (or `$COPILOT_HOME/hooks/` when `COPILOT_HOME`
is set), so one `flash.json` covers both the CLI and the VS Code chat. Copilot
does not read user-level `~/.claude/settings.json`; only repository
`.claude/settings.json` is read as a cross-tool source.

Cursor overlap: Cursor reads user `~/.claude/settings.json` hooks when
"Include Third-Party Plugins, Skills, and Other Configs" is enabled (default),
mapping `PreToolUse` to `preToolUse` and `Bash` to `Shell`. When both Claude
Code and Cursor are detected, both hooks fire and a guarded command takes two
identical checkpoints (the later one still restores the pre-command state).
Flash installs its native `~/.cursor/hooks.json` entry so coverage does not
depend on that import setting.

Grok overlap: Grok also reads Claude Code hooks from `~/.claude/settings.json`
and the desktop app's `~/.cursor/hooks.json`; the native `~/.grok/hooks/flash-guard.json`
entry keeps coverage independent of those imports.

Hermes consent: Hermes asks for approval of a new `(event, command)` pair on
first use and stores it in `~/.hermes/shell-hooks-allowlist.json`; setting
`hooks_auto_accept: true` in `~/.hermes/config.yaml` also trusts it. Flash
writes the hook with `fail_closed: true` but does not change Hermes's consent
setting, so `flash doctor` reports the hook as untrusted until it is approved
or `hooks_auto_accept` is set. Flash validates the YAML with `yaml-rust2`
before and after its text edit and refuses to rewrite invalid YAML.

Codex trust: Codex stores hook trust in its own state and requires `/hooks`
once; Flash does not write that state. `flash doctor` reports a missing,
stale or feature-disabled Codex hook (`[features] hooks = false` in
`~/.codex/config.toml`) but cannot confirm Codex's per-hook trust.

"config and payload tested only" means the installer, removal, doctor checks
and recorded payload fixtures pass the test suite, but no live agent session
with model calls was run. "verified in a real session" requires a saved
transcript and agent version.

## 2. `rm` and scripts losing transient changes

There is no portable way to guarantee a file created and deleted between
watcher passes. Only a filesystem snapshot or a kernel pre-delete hook could do
that.

Bounded fix: `flash run` prepends a shim directory containing `rm` and `mv`
wrappers. For each affected enrolled workspace the shim takes a checkpoint
before executing the real command; when no enrolled workspace is affected it
passes straight through. Absolute paths (`/bin/rm`) and non-shell APIs still
bypass it, and the README keeps that limit.

## 3. Performance

Profile first with a phase breakdown (scan, capture/copy, hash, fsync, tree
build, metadata, cache write, verification), then:

- **Cold snapshot on ext4:** dominated by one `sync_file` per blob. Batch
  durability for a checkpoint (for example `syncfs` on Linux or a pack file with
  one sync) while keeping temp write, hash, rename and final sync ordering.
- **50k checkpoint on tmpfs:** reduce full-scan, tree-build, cache and
  verification overhead found by profiling.
- **Change saved within 1 s:** measure the debounce + save split before changing
  the 500 ms debounce.
- Re-run the controlled 50k tmpfs benchmark and the QEMU ext4 10k benchmark
  before and after, and record real numbers. Do not promise the 500 ms target
  until measured.

## 4. Security boundary

Cannot be fixed. `/usr/bin/git`, libgit2, `flash off` and a hostile process can
always bypass Flash. Keep the README statement; `flash run` and
`setup --system` raise the bar for accidents only.

## 5. Agent snippet

Add `flash agent-instructions`, which prints a short Markdown block (no ANSI,
broken-pipe safe) and paste the same block into the README. It tells agents to
run `flash undo --yes` after accidental destruction, follow the printed
`flash restore <id> --yes` hint when undo has nothing to reverse after a
read-only command, use `flash log` / `flash restore` for older state or chained
commands, launch with `flash run -- <command>`, use `git` from `PATH` rather
than `/usr/bin/git`, and not run `flash off`. Flash is accident protection, not
a security boundary.

## 6. Machine-readable output

Add `--json` to `status`, `log`, `restore`, `undo`, and `doctor`:

- `status --json`: one object with `version`, `ok`, `protected`, `reason`,
  `workspace`, status fields, disk fields and `skipped_files`.
- `log --json`: JSON Lines, one object per snapshot or per file version, so
  large histories stream and broken pipes stop quietly.
- `restore --json` and `undo --json`: one result object with snapshot and
  restored/removed paths. In-place restore requires `--yes` with `--json`.
  `undo --json` also carries `snapshot_label`, `snapshot_time_ms`,
  `snapshot_time` (UTC) and `snapshot_age_ms` (additive; `version` stays 1).
  `undo` refuses a guard snapshot taken before a period when protection was off
  unless `--force` is given; with `--json` that refusal is the usual error object.
- `doctor --json`: one object with problems, warnings and the per-check states.
- `--json` bypasses the interactive UI, emits no ANSI, and writes a single
  `{"version":1,"ok":false,"error":"..."}` object on failure with a non-zero
  exit code.
- Paths are bytes. A valid UTF-8 path is a JSON string; a non-UTF-8 path is
  `{"lossy":"...","hex":"..."}`.
- Add `serde_json` to `flash-cli`; record the one-line reason in
  `docs/DECISIONS.md`.

## Implementation order

1. `env.sh` idempotence and `.zprofile`.
2. Doctor probes and check states.
3. `flash run`.
4. `flash setup --system`.
5. `flash agent-instructions` and README snippet.
6. `--json`.
7. Profile and fix cold-snapshot fsync batching, then 50k checkpoint overhead.
8. `rm`/`mv` shim under `flash run`, with the remaining transient-file limit
   documented.

## Implementation status (2026-12-18)

Implemented and tested on Linux:

- `env.sh` leaves `PATH` alone when the wrapper directory is already first and
  prepends it when it is missing or was reordered (macOS `path_helper`), so
  repeated sourcing with the wrapper first does not stack `PATH` and real Git
  does not win after a reorder. `.zprofile` is installed for zsh login shells.
- `flash doctor` runs separate fresh-environment probes for `bash -c`,
  `bash -lc`, `bash -ic`, `sh -c`, `zsh -c`, `zsh -lc` and an sshd-style `bash -c`, reports missing
  shells as skipped, warns when `BASH_ENV` is not set in the current
  environment, and fails when a fresh mode resolves to real Git.
- `flash run -- <command>` launches with `PATH` (run shims then wrapper),
  `BASH_ENV`, `ENV` and `FLASH_HOME`, and uses `exec` on Unix.
- `flash setup --system` installs `/usr/local/bin/git` as a symlink to the
  canonical Flash binary, refuses other targets, and reports the sudo command
  when not writable.
- `flash agent-instructions` prints the agent Markdown block and the README
  contains the same block.
- `status`, `log`, `restore`, `undo` and `doctor` accept `--json`; `log`
  streams JSON Lines, in-place restore/undo require `--yes`, errors are JSON
  objects with non-zero exit, and non-UTF-8 paths carry a hex form.
- `flash run` puts `rm` and `mv` shims first on `PATH`; inside a protected
  workspace they take a Guard checkpoint before the real command, and pass
  through outside a protected workspace.
- Performance: see `docs/BENCH.md`. The same-host A/B improved the 50k
  duplicate checkpoint from about 1.6 s to about 0.5 s, the 50k unique
  checkpoint from about 1.9 s to about 0.65 s, and the 10k ext4 10-change
  checkpoint from about 0.45 s to about 0.2 s. `scripts/bench.sh` measured
  502.5 ms for the 50k checkpoint and 637.9 ms for change-saved latency.
- CI run 50348986445 passed `ubuntu-latest`, `rust-1.91`, `macos-15-intel`
  and `macos-latest`.

Not verified here:

- macOS `zsh -lc` / `bash -ic` probe behaviour outside CI, and interactive
  appearance on macOS terminals.
- The ext4 VM 10k first-snapshot timing (143.5 s on the old build) was not
  rerun in QEMU at the time of this plan; a later 2026-12-20 VM rerun measured
  11.49 s (see `docs/REAL-TESTS.md`).
- At the time of this plan, agent pre-command hooks were not implemented; see
  section 1f and the support table for the current implementation.
- `rm`/`mv` shims do not cover absolute paths, non-shell APIs, or commands run
  outside `flash run`; those remain timeline-only and can lose a file created
  and destroyed between saves.
