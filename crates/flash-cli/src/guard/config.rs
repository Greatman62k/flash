//! Effective Git configuration used by the guard.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use super::aliases::{AliasMap, BAD_ALIAS_TOKEN, split_alias_value};
use super::ambient::{self, AmbientRisk};
use super::options::{is_global_attached_option, is_global_value_option};

mod risk;

/// Git configuration entries in application order (later entries win).
#[derive(Debug, Clone, Default)]
pub struct GitConfig {
    entries: Vec<(String, Option<OsString>)>,
    current_branch: Option<OsString>,
    common_git_dir: Option<PathBuf>,
    // Preserve subsection case for URL rewrite bases and branch names. Git
    // normalizes section/variable names, but subsection values may be
    // case-sensitive (and URL paths certainly are).
    url_rewrites: Vec<(OsString, OsString, bool)>,
    branch_config: Vec<(OsString, String, Option<OsString>)>,
    // Remote names are config subsections and therefore case-sensitive.
    remote_config: Vec<(OsString, String, Option<OsString>)>,
    // Set when the environment this config was built for would make Git start
    // another program. Captured at construction so that tests can inject an
    // environment instead of reading the real one.
    ambient_risk: AmbientRisk,
    // Whether the guard's own standard output is a terminal, which is what
    // decides whether Git starts a pager. `None` means unknown, and is treated
    // as a terminal so that a pager setting still counts.
    stdout_is_terminal: Option<bool>,
}

/// Internal Git probes must not inherit variables that launch helpers, pagers,
/// or write trace files before the user command has been classified and
/// checkpointed. The guard inspects these variables in its own process and
/// refuses the user invocation when they are active.
pub(crate) fn sanitize_git_probe(command: &mut Command) {
    for name in [
        "GIT_EXTERNAL_DIFF",
        "GIT_SSH",
        "GIT_SSH_COMMAND",
        "GIT_ASKPASS",
        "SSH_ASKPASS",
        "GIT_PAGER",
        "PAGER",
    ] {
        command.env_remove(name);
    }
    // Git adds trace variables over time. Strip the entire namespace from
    // internal probes so an unrecognized GIT_TRACE_* variable cannot write a
    // file before the user command has been classified.
    let trace_variables = std::env::vars_os()
        .filter_map(|(name, _)| {
            name.to_str()
                .is_some_and(|name| name.starts_with("GIT_TRACE"))
                .then_some(name)
        })
        .collect::<Vec<_>>();
    for name in trace_variables {
        command.env_remove(name);
    }
}

impl GitConfig {
    pub fn new() -> Self {
        Self::default()
    }

    /// Say whether the guard's standard output is a terminal. Tests use this to
    /// stand in for a real terminal or pipe.
    #[must_use]
    pub fn with_terminal_output(mut self, terminal: bool) -> Self {
        self.stdout_is_terminal = Some(terminal);
        self
    }

    /// Whether Git, started from here, would see a terminal on standard output.
    /// Unknown counts as a terminal: the pager is the thing that cannot be ruled
    /// out.
    pub(super) fn stdout_is_terminal(&self) -> bool {
        self.stdout_is_terminal.unwrap_or(true)
    }

    /// Whether the effective configuration sets `key` at all.
    pub(super) fn has_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(name, _)| name == key)
    }

    /// Whether the repository fetches missing objects on demand, which lets
    /// almost any command reach a remote.
    pub(super) fn is_partial_clone(&self) -> bool {
        self.has_nonempty_value("extensions.partialclone")
            || self.has_nonempty_value("extensions.partialclonefilter")
            || self.entries.iter().any(|(key, value)| {
                key.starts_with("remote.")
                    && key.ends_with(".promisor")
                    && value.as_deref().is_none_or(git_bool)
            })
    }

    /// Load the effective configuration seen by a real Git invocation.
    pub fn load(real_git: &Path, globals: &[OsString]) -> Result<Self> {
        flash_engine::perf::add("subprocess.git", 1);
        let mut command = Command::new(real_git);
        sanitize_git_probe(&mut command);
        let output = command
            .args(globals)
            .args(["config", "-z", "--get-regexp", ".*"])
            .output()
            .with_context(|| format!("run real Git config at {}", real_git.display()))?;
        let mut config = if output.status.success() {
            Self::parse_z(&output.stdout)
        } else if output.status.code() == Some(1) {
            // `git config --get-regexp` exits 1 when the repository has no
            // matching entries. Continue resolving branch/common-dir context
            // instead of returning an incomplete default configuration.
            Self::default()
        } else {
            bail!(
                "read Git configuration: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        };
        config.ambient_risk = ambient::risk_from_process();
        config.stdout_is_terminal = Some(std::io::stdout().is_terminal());
        // Resolve the current branch with Git itself. Push remote selection has
        // branch-specific precedence and cannot safely be inferred from
        // remote.pushDefault alone.
        flash_engine::perf::add("subprocess.git", 1);
        let mut command = Command::new(real_git);
        sanitize_git_probe(&mut command);
        let branch = command
            .args(globals)
            .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
            .output()
            .with_context(|| format!("resolve current Git branch at {}", real_git.display()))?;
        if branch.status.success() {
            let value = branch.stdout.strip_suffix(b"\n").unwrap_or(&branch.stdout);
            if !value.is_empty() {
                config.current_branch = Some(os_string_from_bytes(value));
            }
        }
        // A linked worktree has its own working-tree root but shares refs and
        // objects with its main repository. Record the common Git directory so
        // pushes to the main checkout or another linked worktree are not
        // mistaken for pushes to an unrelated remote.
        flash_engine::perf::add("subprocess.git", 1);
        let mut command = Command::new(real_git);
        sanitize_git_probe(&mut command);
        let common_dir = command
            .args(globals)
            .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .output()
            .with_context(|| format!("resolve common Git directory at {}", real_git.display()))?;
        if common_dir.status.success() {
            let value = common_dir
                .stdout
                .strip_suffix(b"\n")
                .unwrap_or(&common_dir.stdout);
            if !value.is_empty() {
                config.common_git_dir = Some(PathBuf::from(os_string_from_bytes(value)));
            }
        }
        Ok(config)
    }

    /// Parse command-line (`-c`, `--config-env`) and environment config.
    pub fn from_args_and_env(args: &[OsString]) -> Result<Self> {
        let mut config = Self::from_args_and_env_with(args, |name| std::env::var_os(name))?;
        config.ambient_risk = ambient::risk_from_process();
        config.stdout_is_terminal = Some(std::io::stdout().is_terminal());
        Ok(config)
    }

    pub fn from_args_and_env_with<F>(args: &[OsString], env: F) -> Result<Self>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let mut config = Self {
            ambient_risk: ambient::risk_from_lookup(&env),
            ..Self::default()
        };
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

    /// Whether supported commands would recursively update submodules by default.
    /// Paired worktree undo does not yet restore submodule administrative state.
    pub fn submodule_recurse_enabled(&self) -> bool {
        self.is_bool_true("submodule.recurse")
    }

    /// Whether a rebase updates local branches beyond the branch checked out in
    /// this worktree. The pair record deliberately scopes undo to the checked-out
    /// branch, so `--update-refs` must remain blocked there.
    pub fn rebase_update_refs_enabled(&self) -> bool {
        self.is_bool_true("rebase.updaterefs")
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

    /// Push URLs of a configured remote: its `pushurl` values, or its `url`
    /// values when it has no `pushurl`. `None` when no such remote is configured.
    pub fn remote_push_urls(&self, name: &OsStr) -> Option<Vec<OsString>> {
        self.remote_push_urls_with_policy(name)
            .map(|(urls, _)| urls)
    }

    /// Return push destinations and whether Git may apply `pushInsteadOf`.
    /// `pushInsteadOf` is only used when falling back to `remote.<name>.url`;
    /// an explicit `remote.<name>.pushurl` is rewritten with ordinary
    /// `insteadOf` rules only. This distinction is security-critical because
    /// applying the wrong rewrite can hide a local push destination.
    pub fn remote_push_urls_with_policy(&self, name: &OsStr) -> Option<(Vec<OsString>, bool)> {
        let name = name.to_str()?;
        let values = |suffix: &str| -> Vec<OsString> {
            self.remote_config
                .iter()
                .filter(|(remote, key, _)| remote == name && key == suffix)
                .filter_map(|(_, _, value)| value.clone())
                .collect()
        };
        let push = values("pushurl");
        if !push.is_empty() {
            return Some((push, false));
        }
        let urls = values("url");
        (!urls.is_empty()).then_some((urls, true))
    }

    /// The remote named by `remote.pushDefault`, when set.
    fn push_default_remote(&self) -> Option<OsString> {
        self.entries
            .iter()
            .rev()
            .find(|(key, _)| key == "remote.pushdefault")
            .and_then(|(_, value)| value.clone())
    }

    /// Whether a custom hooks directory can affect hook execution. The value
    /// is treated conservatively because Git resolves relative paths at hook
    /// invocation time.
    pub(super) fn has_core_hooks_path(&self) -> bool {
        self.has_nonempty_value("core.hookspath")
    }

    /// Determine Git's default push remote using the documented precedence.
    /// An unknown/detached branch deliberately returns `None` so the caller
    /// can fail closed rather than guessing `origin`.
    pub fn common_git_dir(&self) -> Option<&Path> {
        self.common_git_dir.as_deref()
    }

    pub fn effective_push_remote(&self) -> Option<OsString> {
        let branch = self.current_branch.as_ref()?;
        let branch_value = |suffix: &str| {
            self.branch_config
                .iter()
                .rev()
                .find(|(name, key, _)| name == branch && key == suffix)
                .and_then(|(_, _, value)| value.clone())
        };
        branch_value("pushremote")
            .or_else(|| self.push_default_remote())
            .or_else(|| branch_value("remote"))
            .or_else(|| Some(OsString::from("origin")))
    }

    /// Apply ordinary `insteadOf` rewriting. This is the rule used for
    /// fetches, `ls-remote`, and explicit push URLs.
    pub fn rewrite_url(&self, input: &OsStr) -> OsString {
        self.rewrite_url_with_push_policy(input, false)
    }

    /// Apply push URL rewriting. Callers must disable `pushInsteadOf` when
    /// the destination came from `remote.<name>.pushurl`.
    pub fn rewrite_push_url(&self, input: &OsStr) -> OsString {
        self.rewrite_url_with_push_policy(input, true)
    }

    pub fn rewrite_push_url_with_policy(
        &self,
        input: &OsStr,
        allow_push_instead_of: bool,
    ) -> OsString {
        self.rewrite_url_with_push_policy(input, allow_push_instead_of)
    }

    fn rewrite_url_with_push_policy(&self, input: &OsStr, allow_push_instead_of: bool) -> OsString {
        let bytes = value_bytes(input);
        let mut push_match: Option<(usize, &OsStr, &OsStr)> = None;
        let mut ordinary_match: Option<(usize, &OsStr, &OsStr)> = None;
        for (base, old_prefix, is_push) in &self.url_rewrites {
            if *is_push && !allow_push_instead_of {
                continue;
            }
            let old_bytes = value_bytes(old_prefix);
            if !bytes.starts_with(old_bytes) {
                continue;
            }
            let candidate = (old_bytes.len(), base.as_os_str(), old_prefix.as_os_str());
            let slot = if *is_push {
                &mut push_match
            } else {
                &mut ordinary_match
            };
            if slot.as_ref().is_none_or(|current| candidate.0 > current.0) {
                *slot = Some(candidate);
            }
        }
        // Git's pushInsteadOf rule takes precedence for push destinations if
        // one matches, even when an ordinary insteadOf prefix is longer.
        let selected = push_match.or(ordinary_match);
        let Some((_, base, old_prefix)) = selected else {
            return input.to_os_string();
        };
        let mut output = value_bytes(base).to_vec();
        output.extend_from_slice(&bytes[value_bytes(old_prefix).len()..]);
        os_string_from_bytes(&output)
    }

    fn latest_value(&self, key: &str) -> Option<Option<&OsStr>> {
        self.entries
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_deref())
    }

    fn has_nonempty_value(&self, key: &str) -> bool {
        self.latest_value(key)
            .flatten()
            .is_some_and(|value| !value.to_string_lossy().trim().is_empty())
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
            config.push_entry(key, value.map(|bytes| os_string_from_bytes(&bytes)));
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
        self.push_entry(key, value);
        Ok(())
    }

    fn push_entry(&mut self, raw_key: &str, value: Option<OsString>) {
        let lower = raw_key.to_ascii_lowercase();
        if lower.starts_with("url.") {
            let rest = &raw_key[4..];
            let lower_rest = rest.to_ascii_lowercase();
            let rewrite_suffix = if lower_rest.ends_with(".pushinsteadof") {
                Some((".pushinsteadof", true))
            } else if lower_rest.ends_with(".insteadof") {
                Some((".insteadof", false))
            } else {
                None
            };
            if let Some((suffix, is_push)) = rewrite_suffix {
                let base_len = rest.len() - suffix.len();
                let base = &rest[..base_len];
                if let Some(value) = value.as_ref() {
                    self.url_rewrites
                        .push((OsString::from(base), value.clone(), is_push));
                }
            }
        }
        if lower.starts_with("remote.") {
            let rest = &raw_key[7..];
            if let Some((remote, suffix)) = rest.rsplit_once('.') {
                let suffix = suffix.to_ascii_lowercase();
                if matches!(suffix.as_str(), "url" | "pushurl") {
                    self.remote_config
                        .push((OsString::from(remote), suffix, value.clone()));
                }
            }
        }
        if lower.starts_with("branch.") {
            let rest = &raw_key[7..];
            if let Some((branch, suffix)) = rest.rsplit_once('.') {
                let suffix = suffix.to_ascii_lowercase();
                if matches!(suffix.as_str(), "remote" | "pushremote") {
                    self.branch_config
                        .push((OsString::from(branch), suffix, value.clone()));
                }
            }
        }
        self.entries.push((lower, value));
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

/// `core.fsmonitor=true` selects Git's built-in daemon. Any non-boolean value
/// is interpreted as a hook command and must not be allowed through an
/// unguarded invocation.
fn is_fsmonitor_boolean(value: Option<&OsStr>) -> bool {
    let Some(value) = value else {
        return true;
    };
    matches!(
        value.to_string_lossy().trim().to_ascii_lowercase().as_str(),
        "" | "true" | "yes" | "on" | "1" | "false" | "no" | "off" | "0"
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::reach::Reach;

    #[test]
    fn push_url_rewrite_preserves_case_sensitive_url_path() {
        let mut config = GitConfig::new();
        config
            .push_key_value(
                OsStr::new("url./tmp/RepoCase.insteadOf"),
                Some(OsString::from("shortcut:")),
            )
            .expect("insert insteadOf");
        assert_eq!(
            config.rewrite_push_url(OsStr::new("shortcut:bare.git")),
            OsString::from("/tmp/RepoCasebare.git")
        );
    }

    #[test]
    fn pushurl_uses_insteadof_but_not_pushinsteadof() {
        let mut config = GitConfig::new();
        config
            .push_key_value(
                OsStr::new("remote.origin.pushurl"),
                Some(OsString::from("route-token")),
            )
            .expect("insert pushurl");
        config
            .push_key_value(
                OsStr::new("url./tmp/ordinary.insteadOf"),
                Some(OsString::from("route-token")),
            )
            .expect("insert ordinary rewrite");
        config
            .push_key_value(
                OsStr::new("url./tmp/push.pushInsteadOf"),
                Some(OsString::from("route-token")),
            )
            .expect("insert push rewrite");
        let (urls, allow_push_rewrite) = config
            .remote_push_urls_with_policy(OsStr::new("origin"))
            .expect("pushurl must be selected");
        assert_eq!(urls, vec![OsString::from("route-token")]);
        assert!(!allow_push_rewrite);
        assert_eq!(
            config.rewrite_push_url_with_policy(&urls[0], allow_push_rewrite),
            OsString::from("/tmp/ordinary")
        );
    }

    #[test]
    fn remote_url_can_use_pushinsteadof() {
        let mut config = GitConfig::new();
        config
            .push_key_value(
                OsStr::new("remote.origin.url"),
                Some(OsString::from("route-token")),
            )
            .expect("insert url");
        config
            .push_key_value(
                OsStr::new("url./tmp/push.pushInsteadOf"),
                Some(OsString::from("route-token")),
            )
            .expect("insert push rewrite");
        let (urls, allow_push_rewrite) = config
            .remote_push_urls_with_policy(OsStr::new("origin"))
            .expect("remote URL must be selected");
        assert!(allow_push_rewrite);
        assert_eq!(
            config.rewrite_push_url_with_policy(&urls[0], allow_push_rewrite),
            OsString::from("/tmp/push")
        );
    }

    #[test]
    fn branch_push_remote_uses_exact_branch_subsection() {
        let mut config = GitConfig::new();
        config.current_branch = Some(OsString::from("Feature"));
        config
            .push_key_value(
                OsStr::new("branch.Feature.pushRemote"),
                Some(OsString::from("local")),
            )
            .expect("insert branch remote");
        config
            .push_key_value(
                OsStr::new("branch.feature.pushRemote"),
                Some(OsString::from("origin")),
            )
            .expect("insert different branch remote");
        assert_eq!(
            config.effective_push_remote(),
            Some(OsString::from("local"))
        );
    }

    #[test]
    fn remote_subsection_names_are_case_sensitive() {
        let mut config = GitConfig::new();
        config
            .push_key_value(
                OsStr::new("remote.Foo.url"),
                Some(OsString::from("/tmp/Foo.git")),
            )
            .expect("insert remote Foo");
        assert_eq!(
            config.remote_push_urls(OsStr::new("Foo")),
            Some(vec![OsString::from("/tmp/Foo.git")])
        );
        assert_eq!(config.remote_push_urls(OsStr::new("foo")), None);
    }

    #[test]
    fn default_signature_programs_are_treated_as_external_execution() {
        for key in [
            "commit.gpgsign",
            "tag.gpgsign",
            "push.gpgsign",
            "merge.gpgsign",
        ] {
            let mut config = GitConfig::new();
            config
                .push_key_value(OsStr::new(key), Some(OsString::from("true")))
                .expect("insert signing configuration");
            assert!(
                config.command_execution_risk(&Reach::all("")).is_some(),
                "{key} must be guarded"
            );
        }
    }

    #[test]
    fn executable_filter_pager_and_remote_configs_are_guarded() {
        for (key, value) in [
            ("filter.evil.clean", "/tmp/clean-filter"),
            ("filter.evil.process", "/tmp/filter-process"),
            ("pager.status", "/tmp/pager"),
            ("remote.origin.uploadpack", "/tmp/upload-pack"),
            ("remote.origin.receivepack", "/tmp/receive-pack"),
            ("uploadpack.packObjectsHook", "/tmp/pack-objects-hook"),
            ("remote.origin.url", "ext::/tmp/remote-helper"),
            (
                "credential.https://example.test.helper",
                "/tmp/credential-helper",
            ),
            ("core.alternateRefsCommand", "/tmp/alternate-refs"),
            ("man.viewer", "custom-viewer"),
            ("man.custom-viewer.cmd", "/tmp/man-viewer"),
        ] {
            let mut config = GitConfig::new();
            config
                .push_key_value(OsStr::new(key), Some(OsString::from(value)))
                .expect("insert execution-risk config");
            assert!(
                config.command_execution_risk(&Reach::all("")).is_some(),
                "{key} must be treated as executable configuration"
            );
        }
    }
}
