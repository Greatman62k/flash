import { spawnSync } from "node:child_process"
import { resolve } from "node:path"

const FLASH = __FLASH__

// Milliseconds Flash has to answer. OpenCode sets no limit on a plugin, so a
// frozen Flash would hold the call for ever. Flash refuses by itself sooner.
const LIMIT_MS = __LIMIT_MS__

// What to tell the agent when Flash was stopped before it could answer.
function unanswered(result) {
  let reason
  if (result.error?.code === "ETIMEDOUT") reason = `did not answer within ${LIMIT_MS / 1000} s`
  else if (result.signal) reason = `was stopped by ${result.signal} before it answered`
  else return
  return (
    `flash: BLOCKED this tool call\n  reason: Flash ${reason}\n` +
    "  next:   retry once; if it is refused again, ask the user to run `flash doctor`. Do not work around Flash"
  )
}

const quote = (text) => `'${text.replaceAll("'", `'\\''`)}'`

// What Flash is asked before this tool call, or nothing for one that only reads.
function request(tool, args, directory) {
  if (tool === "bash" || tool === "shell") {
    let command = args.command ?? args.cmd
    if (typeof command !== "string" || command.length === 0) return
    // The shell tool can run in another folder than the session's. Flash then
    // saves both, since the command may still name the session's files.
    if (typeof args.workdir === "string" && args.workdir) {
      const workdir = resolve(directory, args.workdir)
      if (workdir !== directory) command = `cd -- ${quote(workdir)}; ${command}`
    }
    return { tool_name: "Bash", tool_input: { command } }
  }
  if ((tool === "apply_patch" || tool === "patch") && typeof args.patchText === "string") {
    return { tool_name: "apply_patch", tool_input: { command: args.patchText } }
  }
  if (["edit", "write", "multiedit", "apply_patch", "patch"].includes(tool)) {
    return { tool_name: "Edit", tool_input: { file_path: args.filePath } }
  }
}

export const FlashGuard = async ({ directory }) => ({
  "tool.execute.before": async (input, output) => {
    const call = request(input.tool, output.args ?? {}, directory)
    if (!call) return
    const payload = JSON.stringify({ hook_event_name: "PreToolUse", cwd: directory, ...call })
    const result = spawnSync(FLASH, ["hook", "--agent", "opencode"], {
      input: payload,
      encoding: "utf8",
      timeout: LIMIT_MS,
      killSignal: "SIGKILL",
    })
    const stopped = unanswered(result)
    if (stopped) throw new Error(stopped)
    if (result.error) {
      throw new Error(`Flash hook failed: ${result.error.message}`)
    }
    if (result.status !== 0) {
      throw new Error((result.stderr || "Flash blocked this tool call").trim())
    }
  },
})
