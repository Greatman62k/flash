//! Effective Git configuration used by the guard.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use super::aliases::{AliasMap, BAD_ALIAS_TOKEN, split_alias_value};
use super::options::{is_global_attached_option, is_global_value_option};

/// Git configuration entries in application order (later entries win).
#[derive(Debug, Clone, Default)]
pub struct GitConfig {
    entries: Vec<(String, Option<OsString>)>,
}

impl GitConfig {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load the effective configuration seen by a real Git invocation.
    pub fn load(real_git: &Path, globals: &[OsString]) -> Result<Self> {
        let output = Command::new(real_git)
            .args(globals)
            .args(["config", "-z", "--get-regexp", ".*"])
            .output()
            .with_context(|| format!("run real Git config at {}", real_git.display()))?;
        if !output.status.success() {
            if output.status.code() == Some(1) {
                return Ok(Self::default());
            }
            bail!(
                "read Git configuration: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(Self::parse_z(&output.stdout))
    }

    /// Parse command-line (`-c`, `--config-env`) and environment config.
    pub fn from_args_and_env(args: &[OsString]) -> Result<Self> {
        Self::from_args_and_env_with(args, |name| std::env::var_os(name))
    }

    pub fn from_args_and_env_with<F>(args: &[OsString], env: F) -> Result<Self>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let mut config = Self::default();
        config.apply_env_config(&env)?;
        config.apply_args_config(args, &env)?;
        Ok(config)
    }

    pub fn aliases(&self) -> AliasMap {
        let mut aliases = AliasMap::new();
        for (key, value) in &self.entries {
            let Some(name) = key.strip_prefix("alias.") else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let expansion = match value {
                None => Vec::new(),
                Some(value) => {
                    let bytes = value_bytes(value);
                    if bytes.first() == Some(&b'!') {
                        vec![value.clone()]
                    } else {
                        match split_alias_value(value) {
                            Ok(tokens) => tokens,
                            Err(()) => vec![OsString::from(BAD_ALIAS_TOKEN)],
                        }
                    }
                }
            };
            aliases.insert(OsString::from(name), expansion);
        }
        aliases
    }

    /// Return a reason when effective fetch configuration can prune or force.
    pub fn fetch_risk(&self) -> Option<&'static str> {
        if self.is_bool_true("fetch.prune") {
            return Some("fetch.prune configuration");
        }
        if self.is_bool_true("fetch.prunetags") {
            return Some("fetch.pruneTags configuration");
        }
        let mut checked_prune = HashSet::new();
        for (key, value) in &self.entries {
            let Some(rest) = key.strip_prefix("remote.") else {
                continue;
            };
            if rest.ends_with(".fetch") {
                if value
                    .as_ref()
                    .is_some_and(|value| value_bytes(value).first() == Some(&b'+'))
                {
                    return Some("remote fetch force refspec configuration");
                }
            } else if (rest.ends_with(".prune")
                || rest.ends_with(".prunetags")
                || rest.ends_with(".mirror"))
                && checked_prune.insert(key.as_str())
                && self.is_bool_true(key)
            {
                return Some("remote prune configuration");
            }
        }
        None
    }

    fn is_bool_true(&self, key: &str) -> bool {
        match self.entries.iter().rev().find(|(name, _)| name == key) {
            Some((_, None)) => true,
            Some((_, Some(value))) => git_bool(value),
            None => false,
        }
    }

    fn parse_z(bytes: &[u8]) -> Self {
        let mut config = Self::default();
        for record in bytes.split(|byte| *byte == 0) {
            if record.is_empty() {
                continue;
            }
            let (key_bytes, value) = match record.iter().position(|byte| *byte == b'\n') {
                Some(index) => (&record[..index], Some(record[index + 1..].to_vec())),
                None => (record, None),
            };
            let Ok(key) = std::str::from_utf8(key_bytes) else {
                continue;
            };
            if key.is_empty() {
                continue;
            }
            config.entries.push((
                key.to_ascii_lowercase(),
                value.map(|bytes| os_string_from_bytes(&bytes)),
            ));
        }
        config
    }

    fn apply_env_config<F>(&mut self, env: &F) -> Result<()>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        if let Some(count) = env("GIT_CONFIG_COUNT") {
            let count = count
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("GIT_CONFIG_COUNT is not valid UTF-8"))?
                .parse::<usize>()
                .map_err(|_| anyhow::anyhow!("GIT_CONFIG_COUNT is not a number"))?;
            for index in 0..count {
                let key_name = format!("GIT_CONFIG_KEY_{index}");
                let value_name = format!("GIT_CONFIG_VALUE_{index}");
                let key = env(&key_name)
                    .ok_or_else(|| anyhow::anyhow!("{key_name} is missing from the environment"))?;
                let value = env(&value_name).ok_or_else(|| {
                    anyhow::anyhow!("{value_name} is missing from the environment")
                })?;
                self.push_key_value(key.as_os_str(), Some(value))?;
            }
        }
        if let Some(parameters) = env("GIT_CONFIG_PARAMETERS") {
            let words = split_alias_value(&parameters)
                .map_err(|()| anyhow::anyhow!("GIT_CONFIG_PARAMETERS cannot be parsed"))?;
            for word in words {
                let bytes = value_bytes(&word);
                match bytes.iter().position(|byte| *byte == b'=') {
                    Some(index) => {
                        let key = os_string_from_bytes(&bytes[..index]);
                        let value = os_string_from_bytes(&bytes[index + 1..]);
                        self.push_key_value(&key, Some(value))?;
                    }
                    None => self.push_key_value(&word, None)?,
                }
            }
        }
        Ok(())
    }

    fn apply_args_config<F>(&mut self, args: &[OsString], env: &F) -> Result<()>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let mut index = 0;
        while index < args.len() {
            let arg = &args[index];
            let bytes = arg.as_encoded_bytes();
            if bytes == b"--" {
                break;
            }
            if bytes == b"-c" {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| anyhow::anyhow!("missing value after -c"))?;
                self.apply_c_value(value)?;
                index += 2;
                continue;
            }
            if let Some(rest) = bytes.strip_prefix(b"-c")
                && !rest.is_empty()
            {
                let value = os_string_from_bytes(rest);
                self.apply_c_value(&value)?;
                index += 1;
                continue;
            }
            if bytes == b"--config-env" {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| anyhow::anyhow!("missing value after --config-env"))?;
                self.apply_config_env_value(value, env)?;
                index += 2;
                continue;
            }
            if let Some(rest) = bytes.strip_prefix(b"--config-env=") {
                let value = os_string_from_bytes(rest);
                self.apply_config_env_value(&value, env)?;
                index += 1;
                continue;
            }
            if is_global_value_option(arg) {
                index += 2;
                continue;
            }
            if is_global_attached_option(arg) {
                index += 1;
                continue;
            }
            if bytes.starts_with(b"-") && bytes.len() > 1 {
                index += 1;
                continue;
            }
            break;
        }
        Ok(())
    }

    fn apply_c_value(&mut self, value: &OsStr) -> Result<()> {
        let bytes = value_bytes(value);
        match bytes.iter().position(|byte| *byte == b'=') {
            Some(index) => {
                let key = os_string_from_bytes(&bytes[..index]);
                let value = os_string_from_bytes(&bytes[index + 1..]);
                self.push_key_value(&key, Some(value))
            }
            None => self.push_key_value(value, None),
        }
    }

    fn apply_config_env_value<F>(&mut self, value: &OsStr, env: &F) -> Result<()>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let bytes = value_bytes(value);
        let Some(index) = bytes.iter().position(|byte| *byte == b'=') else {
            bail!("--config-env value must be <name>=<envvar>");
        };
        let key = os_string_from_bytes(&bytes[..index]);
        let env_name = std::str::from_utf8(&bytes[index + 1..])
            .map_err(|_| anyhow::anyhow!("--config-env variable name is not valid UTF-8"))?;
        if env_name.is_empty() {
            bail!("--config-env variable name is empty");
        }
        let resolved = env(env_name)
            .ok_or_else(|| anyhow::anyhow!("environment variable {env_name} is not set"))?;
        self.push_key_value(&key, Some(resolved))
    }

    fn push_key_value(&mut self, key: &OsStr, value: Option<OsString>) -> Result<()> {
        let key = key
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Git config key is not valid UTF-8"))?;
        if key.is_empty() {
            bail!("Git config key is empty");
        }
        self.entries.push((key.to_ascii_lowercase(), value));
        Ok(())
    }
}

fn git_bool(value: &OsStr) -> bool {
    let Some(text) = value.to_str() else {
        return true;
    };
    !matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "" | "false" | "no" | "off" | "0"
    )
}

#[cfg(unix)]
fn value_bytes(value: &OsStr) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;

    value.as_bytes()
}

#[cfg(not(unix))]
fn value_bytes(value: &OsStr) -> &[u8] {
    value.to_str().map(str::as_bytes).unwrap_or(&[])
}

#[cfg(unix)]
pub(super) fn os_string_from_bytes(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;

    OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
pub(super) fn os_string_from_bytes(bytes: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(bytes).into_owned())
}
