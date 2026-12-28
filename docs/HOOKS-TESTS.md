# Agent hook tests and payload fixtures

Date: 2026-12-21

This file records the payload fixtures and verification behind the agent
pre-command hooks. Each fixture is taken from the agent's official hook
documentation (linked in `docs/AGENT-COMPATIBILITY.md`). Tests use a temporary
`HOME` and `FLASH_TRUST_DIR`; they never touch the real user config or PATH.

## Shared tests

- `crates/flash-cli/src/guard/hook_tests.rs`: shell tokenizer and parser tests
  (absolute paths, `env`, `sudo`, `bash -c`, chains, substitutions, quoted
  text).
- `crates/flash-cli/tests/agent_hooks.rs`: `flash hook` checkpointing through
  the real binary for Claude Code/Codex/OpenCode-style payloads, missing
  command, non-pre-tool event, FIFO block, linked-worktree block, idempotent
  install/remove.
- `crates/flash-cli/tests/agent_hook_setup.rs`: `flash setup --no-service`,
  `flash uninstall` and `doctor_problems` end to end in a temporary home.

- `crates/flash-cli/tests/agent_hook_pending.rs`: what an agent is told while
  dependencies are still being copied.
- `crates/flash-cli/tests/agent_hook_disabled.rs`: `flash doctor` against Claude
  Code settings that turn hooks off.
- `crates/flash-cli/tests/agent_hook_delivery.rs`: what an agent receives
  (warnings as `additionalContext`, Codex `apply_patch` payloads) and the
  timeout and failure settings `flash setup` writes.

- `crates/flash-cli/tests/agent_hook_edit_plugins.rs`: file edits in Copilot CLI
  and OpenCode. The OpenCode tests run the installed plugin under Node, and are
  skipped (with a message) where Node is not installed.

## Per-agent fixtures and tests

All new agents were implemented test-first; the config/doctor tests failed
before the implementation and pass after it. The payload tests that already
passed against the shared parser are kept as regression guards.

| Agent | Fixture (abridged) | Test file |
| --- | --- | --- |
| Gemini CLI | `{hook_event_name:"BeforeTool", tool_name:"run_shell_command", tool_input:{command}, cwd}` | `tests/agent_hook_gemini.rs` |
| GitHub Copilot CLI / VS Code Copilot Chat | `{sessionId, timestamp, cwd, toolName:"bash", toolArgs:{command}}` (also JSON-string `toolArgs`) | `tests/agent_hook_copilot.rs` |
| VS Code Local harness | `{hook_event_name:"PreToolUse", tool_name, tool_input, tool_use_id, cwd}` | `tests/agent_hook_vscode.rs` |
| Cursor | `{command, cwd, sandbox}` (`beforeShellExecution`) and `{tool_name:"Shell", tool_input:{command}, cwd}` (`preToolUse`) | `tests/agent_hook_cursor.rs` |
| Qwen Code | `{hook_event_name:"PreToolUse", tool_name:"run_shell_command", tool_input:{command}, cwd}` | `tests/agent_hook_qwen.rs` |
| Kiro | `{hook_event_name:"PreToolUse", tool_name:"execute_bash", tool_input:{command}, cwd}` | `tests/agent_hook_kiro.rs` |
| Crush | `{event:"PreToolUse", hook_event_name:"PreToolUse", tool_name:"bash", tool_input:{command}, cwd}` | `tests/agent_hook_crush.rs` |
| Google Antigravity | `{hookEventName:"PreToolUse", toolCall:{name:"run_command", args:{CommandLine}}, cwd, workspacePaths}` | `tests/agent_hook_antigravity.rs` |
| Factory Droid | `{hook_event_name:"PreToolUse", tool_name:"Execute", tool_input:{command}, cwd}` | `tests/agent_hook_factory.rs` |
| Amp | `{hook_event_name:"PreToolUse", tool_name:"Bash", tool_input:{command}, cwd}` | `tests/agent_hook_amp.rs` |
| Grok | `{hookEventName:"PreToolUse", toolName, toolInput, cwd, workspaceRoot}` | `tests/agent_hook_grok*.rs` |
| Hermes | `{hook_event_name:"pre_tool_call", tool_name, tool_input, cwd}`, sent by Flash's plugin | `tests/agent_hook_hermes*.rs` |

Every per-agent test file also covers malformed input (invalid JSON or YAML)
and checks that invalid config is never rewritten. Config tests check that
setup twice changes nothing, existing user settings/hooks are preserved, and
uninstall removes only Flash's entry.

## Deny shapes verified

- Exit 2 with stderr: Claude Code, Codex CLI, OpenCode, Gemini CLI, Qwen Code,
  Kiro, Crush, Amp.
- Exit 0 with JSON on stdout: GitHub Copilot (`permissionDecision: deny`),
  Cursor (`permission: deny`), Google Antigravity (`decision: deny`; non-zero
  exits fail open), Factory Droid (`hookSpecificOutput.permissionDecision:
  deny`), Grok (`decision: deny`), Hermes (`decision: block`).

## Real agents with a scripted model (2026-12-26, Linux)

OpenCode 1.19.6 and Copilot CLI 1.0.129 (from npm, the latter with
`COPILOT_OFFLINE` and `COPILOT_PROVIDER_BASE_URL`) each ran against a local
OpenAI-compatible server that replied with chosen tool calls, in a temporary
`HOME`, after `flash setup --no-service`.

| Case | OpenCode | Copilot CLI |
| --- | --- | --- |
| Edit and new file: a save before each, original restored | `edit`, `write` | `edit`, `create` |
| Patch (offered to GPT-named models): saved and restored | `apply_patch` | `apply_patch` |
| `rm` in the shell tool: saved and restored | `bash` | `bash` |
| Save made to fail with a FIFO: the file was not changed | `write` | `edit` |
| Shell tool run in another project (`workdir`): that project saved | `bash` | not applicable |

Argument names recorded from those agents: OpenCode `filePath`, `patchText`,
`command`, `workdir`; Copilot `path`, `command`, and for `apply_patch` the patch
itself as `toolArgs`. OpenCode's `multiedit` and `patch` names are handled for
older releases and were not seen here.

## OpenCode with a stuck hook (2026-12-28, Linux)

OpenCode 1.19.6, same scripted-model setup, one `bash` call that overwrites a file. Flash's path in the installed
plugin was replaced by a script for the frozen and killed cases.

| `flash hook` | Before the plugin limit | After |
| --- | --- | --- |
| Normal | call ran | call ran |
| Stopped (`kill -STOP`) | still stalled when the run was ended at 60 s | refused, with the limit shortened to 8 s |
| Killed (`kill -9`) | refused | refused, naming `SIGKILL` |

The full 600 s was not waited out. The Amp plugin was run under Node and Bun 1.5.0 with stand-in helpers
(`tests/agent_hook_plugin_stuck.rs`), not inside Amp.

## Crush with a scripted model (2026-12-26, Linux)

Release binaries of Crush 1.0.0 (npm), 1.1.0 and 1.2.1 (GitHub, checksums verified), each with `crush run` against a
local OpenAI-compatible server that replied with chosen tool calls, in a temporary `HOME`, after
`flash setup --no-service`.

| Case | 1.0.0 | 1.1.0 | 1.2.1 |
| --- | --- | --- | --- |
| `edit`, `write`: a save before each, original restored | yes | yes | yes |
| `agent` whose sub-agent removes `node_modules`: restored from the save before it | yes | yes | yes |
| Sub-agent's own `bash` call ran the hook | **no** | yes | yes |
| `bash` `rm -rf`: a save before it | yes | yes | yes |
| Hung hook (timeout cut to 2 s): command blocked | **no** | yes | yes |
| Save made to fail with a FIFO: `write` did not create the file | not run | not run | yes |

Flash's earlier line (`--on-error deny` on every version) stopped Crush 1.0.0 from starting:
`hook add: unknown flag --on-error`. A `||` fallback in `crushrc` does not help, as that error aborts the file.
`terminal`, `multiedit`, `download`, the LSP writers, custom and MCP tools are covered by payload tests only.

## Factory Droid with a scripted model (2026-12-27, Linux)

Droid 1.33.0 (npm), `droid exec --auto high` with a custom model pointing at a local OpenAI-compatible server, in a
temporary `HOME`, after `flash setup --no-service`. No account was needed. `ApplyPatch` is offered to GPT-named models
in place of `Create` and `Edit`.

| Case | Result |
| --- | --- |
| Before this change: `Edit` and `Create` | no save |
| `Edit`, `Create`, `ApplyPatch`: a save before each, original restored by `flash undo` | yes |
| `Execute` `rm -rf` of a file and `node_modules`: restored | yes |
| Save made to fail with a FIFO: `Edit` and `Create` did not run | yes |
| `flash off` through `Execute`, and an `Edit` removing the hook: blocked | yes |
| `Edit` of another setting in `~/.factory/settings.json` | ran |
| Hung hook (timeout cut to 2 s), and a hook that exits 1: `Edit` and `Execute` did not run | yes |
| `flash doctor` on the earlier `Execute`-only entry reports it; `flash setup` rewrites it | yes |
| Hooks in `settings.json` fire; `hooks.json` fires too and overrides it | yes |

Argument names recorded: `file_path`, `old_str`, `new_str`, `change_all`, `content`, `command`, and for `ApplyPatch`
the patch text as `input`.

Not run: a real model, the interactive screen, sub-agents (`Task` needs a signed-in account), MCP tools, newer Droid
releases, macOS.

## Antigravity engine with a scripted model (2026-12-27, Linux)

`google-antigravity` 0.1.24 (PyPI, `localharness`) ran against a local OpenAI-compatible server in a temporary `HOME`.

- Offered to the model: `write_to_file` (`TargetFile`), `replace_file_content` (`TargetFile`), `run_command`
  (`CommandLine`, `Cwd`), `manage_task` (`Action`: `list`, `kill`, `status`, `send_input`; `Input`), `run_workflow`
  (`Script`, `Cwd`), `view_file`, `generate_image`, `invoke_subagent` and others. Edits are recorded as `CODE_ACTION`
  steps.
- The SDK loads no `hooks.json` (global, workspace and app-data folders were tried), so **Flash's hook was not run by
  the engine**.
- Google's [hooks page](https://antigravity.google/docs/hooks) names `write_file` and `edit_file` (`Path`) and calls
  the engine's names retired. It says `{}` and `allow` still pass through the normal permission checks. **Later public
  reports say agy refuses `{}`**, so Flash now answers `{"decision":"allow"}`.
- The recorded `write_to_file`, `replace_file_content` and `run_command` arguments, sent through the hook command that
  `flash setup` wrote: `flash undo` restored the original each time. With the previous build none of the three could
  be restored. The `run_command` line was changed to `rm` and run with a `Cwd` in a second project.

## Kiro, from documentation only (2026-12-27)

Kiro CLI could not be downloaded here, so **nothing was run in Kiro**.

- Tool IDs (`fs_write`, `fs_append`, `str_replace`, `delete_file`, `execute_bash`): Kiro's
  [migration guide](https://kiro.dev/docs/cli/v3/migration-guide/).
- `timeout` on the hook entry, in seconds, default 60: Kiro's [hooks page](https://kiro.dev/docs/hooks/).
- Argument names (`path`, `text`, `oldStr`, `newStr`, `targetFile`, `command`, `cwd`), exit 2 as the only block, and
  timeouts letting the call run: a third party's reading of the bundled V3 engine
  ([ptuf](https://github.com/watany-dev/ptuf/blob/main/docs/design/kiro-cli.md)) and, for some names, another's
  captured events ([issue](https://github.com/JJChill/agent-skills/issues/176)). `control_bash_process` is a Kiro IDE
  tool whose arguments are assumed.
- Those calls, sent through the hook command `flash setup` wrote, followed by the change: `flash undo` restored the
  original each time (`str_replace`, `fs_write`, `fs_append`, `delete_file`, `execute_bash` `rm` with a `cwd` in
  another project). The previous build restored none of the five.

## Kiro's engines and default agent, from documentation only (2026-12-27)

- Which engine a run gets, and the `chat.agentEngine` and `acp.agentEngine` settings: Kiro's
  [harness page](https://kiro.dev/docs/cli/agent-harness/).
- `chat.defaultAgent`, its project override and `~/.kiro/settings/cli.json`: Kiro's
  [settings page](https://kiro.dev/docs/reference/settings/).
- A `kiro_default.json` no longer replaces the built-in agent on V2 from about CLI 2.26
  ([issue 11729](https://github.com/kirodotdev/Kiro/issues/11729)), although the
  [2.x reference](https://kiro.dev/docs/cli/2x-reference/) still says the name is allowed. Flash does not rely on it.
- A custom agent gets no steering files unless its `resources` name them: Kiro's
  [steering page](https://kiro.dev/docs/steering/).
- `tests/agent_hook_kiro_default.rs` runs `flash setup`, `on`, `doctor` and `uninstall` against settings and agent
  files in these forms, and runs the written hook commands through `sh` with a V2 `write` payload. **Kiro was
  not run**, so which agent and hook a real V2 session loads is not verified.
- The list form a rewritten agent takes is modelled on another project's published, unedited
  [`kiro-cli agent upgrade` output](https://github.com/martin-conur/task-force/tree/main/tests/fixtures/kiro-universal).

## Not verified here

- No live agent session with model calls was run for any agent. A row becomes
  "verified in a real session" only with a saved transcript and agent version.
- The throwaway VM agent-install/run attempt was not completed; no agent was
  installed or run there.
- Interactive terminal sessions of OpenCode and Copilot CLI, their subagents,
  and a live VS Code window.
- Continue and Aider have no documented blocking pre-command hook and are
  marked "not supported".
- libgit2, agents with hooks disabled, and an agent that ignores a block are
  outside the hooks' coverage.

## Hermes with a scripted model (2026-12-27, Linux)

Hermes 0.19.0 (PyPI) and development commit `9fb552fe` (Python 3.14), each with `hermes chat -q --yolo` against a local
OpenAI-compatible server that replied with chosen tool calls, in a temporary `HOME`, after `flash setup --no-service`.

| Case | 0.19.0 | `9fb552fe` |
| --- | --- | --- |
| `write_file`, `patch`: a save before each, original restored | yes | yes |
| `execute_code` removes `node_modules`: restored from the save before it | yes | yes |
| `terminal` `rm -rf` with `workdir` in another project: that project saved and restored | yes | yes |
| After `cd`: relative `write_file` and `rm -rf` saved in the new project and restored | yes | yes |
| Patch `Move File`, typed process input: a save before each | yes (`process`) | yes (`process_manage`) |
| `flash off` through `terminal`: blocked | yes | yes |
| Hung check: command not run | waited 45 s for the answer and obeyed it | blocked at 30 s |

Not run: a real model, `hermes gateway`, profiles, Docker or SSH terminals, MCP tools, macOS.

## Grok with a scripted model (2026-12-27, Linux)

Grok 1.0.116 (npm, published by x.ai), `grok -p --always-approve` with a custom model pointing at a local
OpenAI-compatible server, in a temporary `HOME` with Claude Code's settings folder also present, after
`flash setup --no-service`. No account was needed.

| Case | Result |
| --- | --- |
| `write`, `search_replace`: a save before each, original restored | yes |
| `monitor` `rm -rf`, shell `rm -rf`: a save before each, restored | yes |
| Sub-agent in another project (`cwd`) writes a file: that project saved and restored | yes |
| MCP tool deletes a file: restored from the save before it | yes |
| `flash off` in the shell tool: blocked | yes |
| Hung hook (timeout cut to 3 s): call not run | yes |

Seen there: a command that `cd`s does not move later calls, a command is sent whole however long, and only long
strings such as `write` content are cut.

## Hermes 0.19.0: switching off and upgrading (2026-12-27, Linux)

Tools called through `model_tools.handle_function_call`, with no model, against a debug build with test seams.

- A v10-style shell hook, as written and again after `hermes config set` had rewritten the file without comments:
  `flash setup` removed it and enabled the plugin.
- Refused, with the plugin and config left unchanged: `hermes plugins disable flash`, writing over and deleting the
  plugin from the terminal, `sed` on `config.yaml` (by path and by `workdir`), `write_file` on the config, `patch` on
  the plugin, and `execute_code` removing it.
- Still ran: reading the config, a redirect, `write_file` in the project and `rm`, each change saved first.

## Amp: the handler inside the real CLI (2026-12-27, Linux)

`@ampcode/cli` `0.0.1798358444-gba1ebc` from npm, no account. Its `plugins exec` never calls `tool.call`, and a
`session.start` handler cannot trigger it. So a probe plugin imported the `flash-guard.ts` that `flash setup` wrote,
kept the handler it registered, and called it from `session.start` with made-up tool calls, a temporary `HOME` and a
debug Flash. Amp's own helpers, plugin runtime and child processes were used; Amp's decision to call the handler, and
the names and arguments it sends, were not tested.

| Case | Result |
| --- | --- |
| `shell_command` and `Bash` `rm`: saved first | yes |
| `edit_file`, `create_file`, `apply_patch`, `delete_file`: saved first | yes |
| `mcp__filesystem__write_file`, a plugin tool, `async_shell_command` `rm`: saved first | yes |
| `Read`, `Grep`: no save | yes |
| `flash off` in either shell tool, `create_file` in the Flash home, a shell call with no command: refused | yes |

Seen there: the shell helper returns nothing for `async_shell_command`; the file helper returns nothing for
`delete_file`; `amp.system.workspaceRoot` is `null` under `plugins exec`, and a relative patch path then resolves to
no file.

## VS Code Local harness, through its own code (2026-12-27, Linux)

`microsoft/vscode` at `8234b3c`: `parseHooksFromFile`, `NodeHookExecutor` and `ChatHookService.executePreToolUseHook`
bundled with esbuild, with logging, telemetry and tool validation stubbed. It read the `flash.json` that `flash setup`
wrote in a temporary `HOME` holding only Copilot Chat's storage folder. The script made the tool's change when VS
Code's decision allowed it, then ran `flash undo --yes`.

| Case | Previous build (v19) | This build |
| --- | --- | --- |
| Setup with VS Code and no `~/.copilot` | no hook written | hook written |
| Terminal `rm`, restored | yes | yes |
| `replace_string_in_file`, `apply_patch` delete, `create_and_run_task`, restored | no | yes |
| `flash off`, an edit of the hook file, `chat.useHooks: false` | ran | denied |
| Terminal and edit when the save fails | ran | denied |

Not VS Code itself: no window, model, workspace trust or settings were involved.

## Claude Code, through the real CLI (2026-12-27, Linux)

Claude Code 2.1.358 (`claude -p`, `--allowedTools Bash,Read,Edit,Write`) against a scripted stand-in model,
with the hook `flash setup --no-service` installs. No watcher ran, and each file was written after `flash on`,
so only a snapshot from the hook could hold it. Run again with:

```sh
cargo build --release
scripts/claude-live-test.py target/release/flash "$(command -v claude)"
```

| Case | Result |
| --- | --- |
| `rm`, `cd sub && rm`, `git reset --hard`: restored | yes |
| `Write` and `Edit` tools: old content restored | yes |
| Hook crashes, is killed, times out or is missing: command blocked | yes |
| Control, `onFailure` removed and the hook crashes: command runs | yes |
| Control, hook removed: the restore cases fail | yes |

The last row was a one-off edit of the script. Not covered: a real model, an interactive session, permission
prompts, subagents, `MultiEdit`, `NotebookEdit`, older Claude Code and macOS.

## Codex, Gemini CLI and Qwen Code with a scripted model (2026-12-27, Linux)

Codex 0.180.0, Gemini CLI 0.74.1 and Qwen Code 0.32.0 (all from npm) against a local stand-in model, in a
temporary home, with the hook `flash setup --no-service` installs. No watcher ran. Run again with:

```sh
cargo build --release
scripts/agent-live-test.py target/release/flash codex "$(command -v codex)"   # or gemini, qwen
```

| Case | Codex | Gemini | Qwen |
| --- | --- | --- | --- |
| `rm`, `cd sub && rm`, `git reset --hard`: restored | yes | yes | yes |
| Shell tool's folder argument (`workdir`, `dir_path`, `directory`) in another project: restored | yes | **fixed** | **fixed** |
| File write and edit tools: old content restored | `apply_patch` | `write_file`, `replace` | `write_file`, `edit` |
| Save made to fail with a FIFO: shell command and write did not happen | yes | yes | yes |
| `flash off` through the shell tool: blocked | yes | yes | yes |
| `monitor` command in an interactive session: restored | no such tool | no such tool | **fixed** |
| Control, hook removed: nothing to restore | yes | yes | yes |
| Hook crashes, is killed or times out | command runs | command runs | command runs |
| Hook program missing | command runs | blocked | command runs |

Before the fix, Gemini and Qwen saved the session's project when a command ran in another one, and Qwen's
matcher left `monitor` out, so those deletions could not be restored. Gemini allows a command in another folder
only when it is a workspace folder (`--include-directories`). Codex puts `workdir` into the hook's `cwd`.
Codex skips a hook that has not been trusted with `/hooks`; the script checks that, and otherwise bypasses trust.
`flash doctor` cannot see whether it was given.

Not covered: a real model, the interactive screens (apart from Qwen's `monitor`), approval prompts, sub-agents,
MCP tools, Codex's `/hooks` trust screen, Gemini's folder trust, Qwen's other tools such as `exit_worktree`, and macOS.
