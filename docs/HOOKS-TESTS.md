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

## Per-agent fixtures and tests

All new agents were implemented test-first; the config/doctor tests failed
before the implementation and pass after it. The payload tests that already
passed against the shared parser are kept as regression guards.

| Agent | Fixture (abridged) | Test file |
| --- | --- | --- |
| Gemini CLI | `{hook_event_name:"BeforeTool", tool_name:"run_shell_command", tool_input:{command}, cwd}` | `tests/agent_hook_gemini.rs` |
| GitHub Copilot CLI / VS Code Copilot Chat | `{sessionId, timestamp, cwd, toolName:"bash", toolArgs:{command}}` (also JSON-string `toolArgs`) | `tests/agent_hook_copilot.rs` |
| Cursor | `{command, cwd, sandbox}` (`beforeShellExecution`) and `{tool_name:"Shell", tool_input:{command}, cwd}` (`preToolUse`) | `tests/agent_hook_cursor.rs` |
| Qwen Code | `{hook_event_name:"PreToolUse", tool_name:"run_shell_command", tool_input:{command}, cwd}` | `tests/agent_hook_qwen.rs` |
| Kiro | `{hook_event_name:"PreToolUse", tool_name:"execute_bash", tool_input:{command}, cwd}` | `tests/agent_hook_kiro.rs` |
| Crush | `{event:"PreToolUse", hook_event_name:"PreToolUse", tool_name:"bash", tool_input:{command}, cwd}` | `tests/agent_hook_crush.rs` |
| Google Antigravity | `{hookEventName:"PreToolUse", toolCall:{name:"run_command", args:{CommandLine}}, cwd, workspacePaths}` | `tests/agent_hook_antigravity.rs` |
| Factory Droid | `{hook_event_name:"PreToolUse", tool_name:"Execute", tool_input:{command}, cwd}` | `tests/agent_hook_factory.rs` |
| Amp | `{hook_event_name:"PreToolUse", tool_name:"Bash", tool_input:{command}, cwd}` | `tests/agent_hook_amp.rs` |
| Grok | `{hookEventName:"PreToolUse", toolName:"Bash", toolInput:{command}, cwd, workspaceRoot}` | `tests/agent_hook_grok.rs` |
| Hermes | `{hook_event_name:"pre_tool_call", tool_name:"terminal", tool_input:{command}, cwd}` | `tests/agent_hook_hermes.rs` |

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

## Not verified here

- No live agent session with model calls was run for any agent, so every
  support-table row is marked "config and payload tested only". A row becomes
  "verified in a real session" only with a saved transcript and agent version.
- The throwaway VM agent-install/run attempt was not completed; no agent was
  installed or run there.
- Continue and Aider have no documented blocking pre-command hook and are
  marked "not supported".
- libgit2, agents with hooks disabled, and an agent that ignores a block are
  outside the hooks' coverage.
