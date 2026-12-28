import { spawnSync } from "node:child_process"
import { resolve } from "node:path"
import { fileURLToPath } from "node:url"

const FLASH = __FLASH__

// Milliseconds Flash has to answer. Amp sets no limit on a plugin, so a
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

// Tools that change named files. Amp's helper knows the edit and patch tools,
// and these are also named here in case it returns nothing for one.
const EDIT_TOOLS = ["edit_file", "create_file", "apply_patch", "delete_file", "undo_edit"]

const quote = (text) => `'${text.replaceAll("'", `'\\''`)}'`

export default function (amp) {
  const toPath = (uri) => amp.helpers.filePathFromURI(uri)

  // What Flash is asked before this call. Every tool is asked about, MCP and
  // plugin tools included: Flash knows which ones only read.
  function request(event, base) {
    const input = event.input ?? {}
    // Amp's helper does not know the background shell tool.
    const shell =
      amp.helpers.shellCommandFromToolCall(event) ??
      (event.tool === "async_shell_command"
        ? { command: input.command ?? input.cmd, dir: input.workdir ?? input.cwd }
        : null)
    if (typeof shell?.command === "string" && shell.command) {
      let command = shell.command
      // A command can run outside the open project. Flash then saves both,
      // since the command may still name the project's files.
      if (shell.dir) {
        const dir = resolve(base, shell.dir)
        if (dir !== base) command = `cd -- ${quote(dir)}; ${command}`
      }
      return { tool_name: "Bash", tool_input: { command } }
    }
    const changed = amp.helpers.filesModifiedByToolCall(event) ?? []
    if (changed.length === 0 && !EDIT_TOOLS.includes(event.tool)) {
      return { tool_name: event.tool, tool_input: input }
    }
    let files = changed.map(toPath)
    const named = input.path ?? input.file_path
    if (files.length === 0 && typeof named === "string" && named) {
      files = [named.startsWith("file:") ? fileURLToPath(named) : named]
    }
    const tool_name = event.tool === "create_file" ? "Write" : "Edit"
    return { tool_name, tool_input: { ...input, files } }
  }

  amp.on("tool.call", async (event) => {
    const reject = (message) => ({ action: "reject-and-continue", message })
    try {
      const root = amp.system?.workspaceRoot
      const base = root ? toPath(root) : process.cwd()
      const call = request(event, base)
      const payload = JSON.stringify({ hook_event_name: "PreToolUse", cwd: base, ...call })
      const result = spawnSync(FLASH, ["hook", "--agent", "amp"], {
        input: payload,
        encoding: "utf8",
        timeout: LIMIT_MS,
        killSignal: "SIGKILL",
      })
      const stopped = unanswered(result)
      if (stopped) return reject(stopped)
      if (result.error) return reject(`Flash hook failed: ${result.error.message}`)
      if (result.status !== 0) {
        return reject((result.stderr || "Flash blocked this tool call").trim())
      }
      return { action: "allow" }
    } catch (error) {
      return reject(`Flash hook failed: ${error}`)
    }
  })
}
