//! Agent plugin files that Flash writes itself.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::config::write_config_atomic;
use super::{OPENCODE_MARKER, OPENCODE_PLUGIN};

pub(super) const AMP_MARKER: &str = "// flash-agent-hook amp";
pub(super) const AMP_PLUGIN: &str = "flash-guard.ts";

pub(super) fn amp_config_dir(home: &Path) -> PathBuf {
    let default = home.join(".config/amp");
    let same_home = std::env::var_os("HOME").is_some_and(|value| Path::new(&value) == home);
    if same_home
        && let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty())
    {
        return PathBuf::from(xdg).join("amp");
    }
    default
}

pub(super) fn write_amp_plugin(home: &Path, current_exe: &Path) -> Result<()> {
    let dir = amp_config_dir(home).join("plugins");
    let path = dir.join(AMP_PLUGIN);
    if path.exists() {
        let existing =
            fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        if !existing.contains(AMP_MARKER) {
            bail!(
                "{} exists and was not written by Flash; move it aside before installing the Flash plugin",
                path.display()
            );
        }
    }
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let exe = current_exe
        .to_str()
        .context("Flash binary path is not valid UTF-8")?;
    let literal = serde_json::to_string(exe).context("quote Flash binary path")?;
    let script = format!(
        r#"{AMP_MARKER}
import {{ spawnSync }} from "node:child_process"

const FLASH = {literal}

export default function (amp: any) {{
  amp.on("tool.call", async (event: any) => {{
    if (event.tool !== "shell_command" && event.tool !== "bash") {{
      return {{ action: "allow" }}
    }}
    const shell = amp.helpers.shellCommandFromToolCall(event)
    const command = shell?.command
    if (typeof command !== "string" || command.length === 0) {{
      return {{ action: "allow" }}
    }}
    const payload = JSON.stringify({{
      hook_event_name: "PreToolUse",
      tool_name: "Bash",
      cwd: process.cwd(),
      tool_input: {{ command }},
    }})
    const result = spawnSync(FLASH, ["hook", "--agent", "amp"], {{
      input: payload,
      encoding: "utf8",
    }})
    if (result.error) {{
      return {{
        action: "reject-and-continue",
        message: `Flash hook failed: ${{result.error.message}}`,
      }}
    }}
    if (result.status !== 0) {{
      return {{
        action: "reject-and-continue",
        message: (result.stderr || "Flash blocked this command").trim(),
      }}
    }}
    return {{ action: "allow" }}
  }})
}}
"#
    );
    write_config_atomic(&path, script.as_bytes())
}

pub(super) fn remove_amp_plugin(home: &Path) -> Result<Option<PathBuf>> {
    let path = amp_config_dir(home).join("plugins").join(AMP_PLUGIN);
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if !existing.contains(AMP_MARKER) {
        return Ok(None);
    }
    fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    Ok(Some(path))
}

pub(super) fn amp_plugin_is_current(path: &Path, exe: &str) -> bool {
    fs::read_to_string(path)
        .map(|text| text.contains(AMP_MARKER) && text.contains(exe))
        .unwrap_or(false)
}

pub(super) fn opencode_config_dir(home: &Path) -> PathBuf {
    let default = home.join(".config/opencode");
    let same_home = std::env::var_os("HOME").is_some_and(|value| Path::new(&value) == home);
    if same_home
        && let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty())
    {
        return PathBuf::from(xdg).join("opencode");
    }
    default
}

pub(super) fn write_opencode_plugin(home: &Path, current_exe: &Path) -> Result<()> {
    let dir = opencode_config_dir(home).join("plugins");
    let path = dir.join(OPENCODE_PLUGIN);
    if path.exists() {
        let existing =
            fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        if !existing.contains(OPENCODE_MARKER) {
            bail!(
                "{} exists and was not written by Flash; move it aside before installing the Flash hook",
                path.display()
            );
        }
    }
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let exe = current_exe
        .to_str()
        .context("Flash binary path is not valid UTF-8")?;
    let literal = serde_json::to_string(exe).context("quote Flash binary path")?;
    let script = format!(
        r#"{OPENCODE_MARKER}
import {{ spawnSync }} from "node:child_process"

const FLASH = {literal}

export const FlashGuard = async ({{ directory }}) => ({{
  "tool.execute.before": async (input, output) => {{
    if (input.tool !== "bash" && input.tool !== "shell") return
    const command = output.args?.command ?? output.args?.cmd
    if (typeof command !== "string" || command.length === 0) return
    const payload = JSON.stringify({{
      hook_event_name: "PreToolUse",
      tool_name: "Bash",
      cwd: directory,
      tool_input: {{ command }},
    }})
    const result = spawnSync(FLASH, ["hook", "--agent", "opencode"], {{
      input: payload,
      encoding: "utf8",
    }})
    if (result.error) {{
      throw new Error(`Flash hook failed: ${{result.error.message}}`)
    }}
    if (result.status !== 0) {{
      throw new Error((result.stderr || "Flash blocked this command").trim())
    }}
  }},
}})
"#
    );
    write_config_atomic(&path, script.as_bytes())
}

pub(super) fn remove_opencode_plugin(home: &Path) -> Result<Option<PathBuf>> {
    let path = opencode_config_dir(home)
        .join("plugins")
        .join(OPENCODE_PLUGIN);
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if !existing.contains(OPENCODE_MARKER) {
        return Ok(None);
    }
    fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    Ok(Some(path))
}

pub(super) fn plugin_is_current(path: &Path, exe: &str) -> bool {
    fs::read_to_string(path)
        .map(|text| text.contains(OPENCODE_MARKER) && text.contains(exe))
        .unwrap_or(false)
}
