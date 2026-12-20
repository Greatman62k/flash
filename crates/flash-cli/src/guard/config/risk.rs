//! Whether configuration or environment makes a Git command start a program
//! before the guard has taken its checkpoint.
//!
//! Settings that every command can trigger (a filter, a diff or fsmonitor
//! command, a hooks directory, a signing program) guard every command. Settings
//! that only a command of a certain kind can trigger (an editor, a credential
//! or transport command, a pager, a manual-page viewer) guard only commands that
//! can reach that kind of program. See `reach` for the commands.

use std::ffi::OsStr;

use super::{GitConfig, is_fsmonitor_boolean};
use crate::guard::ambient::{is_ordinary_editor, is_ordinary_pager};
use crate::guard::reach::Reach;

/// Credential helpers that ship with Git or with its installers, and that do
/// nothing but keep or look up a password.
const CREDENTIAL_HELPERS: &[&str] = &[
    "cache",
    "store",
    "osxkeychain",
    "manager",
    "manager-core",
    "libsecret",
    "gnome-keyring",
    "wincred",
];

impl GitConfig {
    /// Return a reason when effective configuration or environment can execute
    /// an external program as part of this command. This intentionally errs on
    /// the side of guarding: Git's command surface is extensible through
    /// filters, pagers, helpers and transport settings.
    pub(in crate::guard) fn command_execution_risk(&self, reach: &Reach) -> Option<&'static str> {
        self.always_risk()
            .or_else(|| self.transport_risk().filter(|_| reach.transport))
            .or_else(|| self.editor_risk().filter(|_| reach.editor))
            .or_else(|| self.pager_risk(reach))
            .or_else(|| self.man_risk().filter(|_| reach.man))
            .or_else(|| self.ambient_risk.applying_to(reach))
    }

    /// Settings that any command can trigger.
    fn always_risk(&self) -> Option<&'static str> {
        if let Some(value) = self.latest_value("core.fsmonitor")
            && !is_fsmonitor_boolean(value)
        {
            return Some("external core.fsmonitor hook");
        }
        if self.has_nonempty_value("diff.external") {
            return Some("external diff command");
        }
        if self.has_core_hooks_path() {
            return Some("custom Git hooks directory may execute local code");
        }
        for key in [
            "commit.gpgsign",
            "tag.gpgsign",
            "push.gpgsign",
            "merge.gpgsign",
        ] {
            if self.is_bool_true(key) {
                return Some("Git signature configuration may launch an external program");
            }
        }
        self.executable_config_risk()
            .or_else(|| self.remote_helper_risk())
            .or_else(|| self.rewritten_url_risk())
            .or_else(|| {
                [
                    "interactive.difffilter",
                    "core.alternaterefscommand",
                    "gpg.program",
                    "gpg.ssh.program",
                ]
                .into_iter()
                .any(|key| self.has_nonempty_value(key))
                .then_some("external Git helper command")
            })
    }

    /// Filters, drivers and hooks that run while Git reads or writes files.
    fn executable_config_risk(&self) -> Option<&'static str> {
        self.entries
            .iter()
            .any(|(key, _)| {
                let executable = key.starts_with("diff.")
                    && (key.ends_with(".command") || key.ends_with(".textconv"))
                    || key.starts_with("filter.")
                        && (key.ends_with(".clean")
                            || key.ends_with(".smudge")
                            || key.ends_with(".process"))
                    || key.starts_with("merge.") && key.ends_with(".driver")
                    || key.starts_with("mergetool.") && key.ends_with(".cmd")
                    || key.starts_with("difftool.") && key.ends_with(".cmd")
                    || key.starts_with("man.") && key.ends_with(".cmd")
                    || key == "uploadpack.packobjectshook";
                executable && self.has_nonempty_value(key)
            })
            .then_some("external Git filter or driver command")
    }

    /// Remote helpers and transports named in a remote's own settings.
    fn remote_helper_risk(&self) -> Option<&'static str> {
        let nonempty = |value: &Option<std::ffi::OsString>| {
            value
                .as_ref()
                .is_some_and(|value| !value.to_string_lossy().trim().is_empty())
        };
        for (key, value) in &self.entries {
            if !key.starts_with("remote.") {
                continue;
            }
            if (key.ends_with(".uploadpack")
                || key.ends_with(".receivepack")
                || key.ends_with(".vcs"))
                && nonempty(value)
            {
                return Some("external remote transport command");
            }
            if (key.ends_with(".url") || key.ends_with(".pushurl"))
                && value.as_ref().is_some_and(|value| {
                    let text = value.to_string_lossy();
                    text.contains("::") || text.starts_with("ext:")
                })
            {
                return Some("external remote helper transport");
            }
        }
        None
    }

    /// A configured URL can be rewritten to a remote-helper URL by
    /// insteadOf/pushInsteadOf. Inspect the effective destination as well as
    /// the literal value so `git remote update` and similar commands cannot
    /// cross this execution boundary.
    fn rewritten_url_risk(&self) -> Option<&'static str> {
        for (remote, suffix, value) in &self.remote_config {
            let Some(value) = value else { continue };
            let ordinary = self.rewrite_url(value);
            let ordinary_text = ordinary.to_string_lossy();
            if ordinary_text.contains("::") || ordinary_text.starts_with("ext:") {
                return Some("rewritten remote URL launches an external helper");
            }
            if suffix == "url"
                && self
                    .remote_push_urls_with_policy(remote.as_os_str())
                    .is_some_and(|(_, allow_push_rewrite)| allow_push_rewrite)
            {
                let push = self.rewrite_push_url_with_policy(value, true);
                let push_text = push.to_string_lossy();
                if push_text.contains("::") || push_text.starts_with("ext:") {
                    return Some("pushInsteadOf remote URL launches an external helper");
                }
            }
            // Explicit pushurl values do not use pushInsteadOf, only
            // `insteadOf`; the ordinary rewrite check above is authoritative.
        }
        None
    }

    /// Credential, askpass, SSH and proxy programs, for commands that can reach
    /// a remote.
    fn transport_risk(&self) -> Option<&'static str> {
        if ["core.sshcommand", "core.gitproxy", "core.askpass"]
            .into_iter()
            .any(|key| self.has_nonempty_value(key))
        {
            return Some("external transport or password command");
        }
        // `credential.helper` takes several values and every one of them runs,
        // so look at all of them, not just the last.
        self.entries
            .iter()
            .any(|(key, value)| {
                is_credential_helper_key(key)
                    && value.as_deref().is_some_and(|value| {
                        !value.to_string_lossy().trim().is_empty()
                            && !is_ordinary_credential_helper(value)
                    })
            })
            .then_some("external credential helper")
    }

    /// Editors, for commands that can ask for a message or a todo list.
    fn editor_risk(&self) -> Option<&'static str> {
        ["core.editor", "sequence.editor"]
            .into_iter()
            .any(|key| {
                self.latest_value(key)
                    .flatten()
                    .is_some_and(|value| !is_blank(value) && !is_ordinary_editor(value))
            })
            .then_some("external editor command")
    }

    /// Pagers, for commands that can page their output.
    fn pager_risk(&self, reach: &Reach) -> Option<&'static str> {
        if !reach.pager {
            return None;
        }
        let own_key = format!("pager.{}", reach.command);
        self.entries
            .iter()
            .filter(|(key, _)| {
                key == "core.pager"
                    || key.starts_with("pager.") && (reach.command.is_empty() || *key == own_key)
            })
            .any(|(_, value)| {
                value.as_deref().is_some_and(|value| {
                    !is_blank(value) && !is_boolean_word(value) && !is_ordinary_pager(value)
                })
            })
            .then_some("external command configured as Git pager")
    }

    /// The manual-page viewer, for commands that can show help.
    fn man_risk(&self) -> Option<&'static str> {
        self.has_nonempty_value("man.viewer")
            .then_some("external manual-page viewer")
    }
}

fn is_blank(value: &OsStr) -> bool {
    value.to_string_lossy().trim().is_empty()
}

/// `pager.status = true` names no program; it only switches the default pager
/// on or off.
fn is_boolean_word(value: &OsStr) -> bool {
    matches!(
        value.to_string_lossy().trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "on" | "1" | "false" | "no" | "off" | "0"
    )
}

fn is_credential_helper_key(key: &str) -> bool {
    key == "credential.helper" || key.starts_with("credential.") && key.ends_with(".helper")
}

/// `store`, `cache --timeout=3600` and the like: a bare helper name from the
/// list above with at most a timeout. A path, a `!shell command` or any other
/// flag is not ordinary.
fn is_ordinary_credential_helper(value: &OsStr) -> bool {
    let Some(text) = value.to_str() else {
        return false;
    };
    let mut words = text.split_whitespace();
    let Some(name) = words.next() else {
        return false;
    };
    CREDENTIAL_HELPERS.contains(&name)
        && words.all(|word| {
            word.strip_prefix("--timeout=").is_some_and(|seconds| {
                !seconds.is_empty() && seconds.bytes().all(|b| b.is_ascii_digit())
            })
        })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn config(entries: &[(&str, &str)]) -> GitConfig {
        let mut config = GitConfig::new().with_terminal_output(true);
        for (key, value) in entries {
            config
                .push_key_value(OsStr::new(key), Some(OsString::from(value)))
                .expect("insert config");
        }
        config
    }

    fn risk(entries: &[(&str, &str)], reach: &Reach) -> Option<&'static str> {
        config(entries).command_execution_risk(reach)
    }

    fn nothing() -> Reach<'static> {
        Reach {
            command: "status",
            transport: false,
            editor: false,
            pager: false,
            man: false,
        }
    }

    #[test]
    fn ordinary_credential_helpers_are_recognised() {
        for value in [
            "store",
            "cache",
            "cache --timeout=3600",
            "osxkeychain",
            "manager",
            "libsecret",
        ] {
            assert!(is_ordinary_credential_helper(OsStr::new(value)), "{value}");
        }
        for value in [
            "!gh auth git-credential",
            "/usr/bin/git-credential-store",
            "store --file=/tmp/x",
            "cache --timeout=x",
            "cache --timeout=",
            "evil",
            "store; rm -rf .",
            "",
        ] {
            assert!(!is_ordinary_credential_helper(OsStr::new(value)), "{value}");
        }
    }

    #[test]
    fn a_boolean_pager_setting_names_no_program() {
        for value in ["true", "false", "yes", "no", "on", "off", "1", "0", "TRUE"] {
            assert!(is_boolean_word(OsStr::new(value)), "{value}");
        }
        assert!(!is_boolean_word(OsStr::new("less")));
    }

    #[test]
    fn helper_settings_do_not_guard_a_command_that_cannot_reach_them() {
        let settings = [
            ("core.editor", "/home/me/bin/ed"),
            ("sequence.editor", "/home/me/bin/ed"),
            ("credential.helper", "!gh auth git-credential"),
            ("credential.https://example.test.helper", "/tmp/helper"),
            ("core.askpass", "/home/me/askpass"),
            ("core.sshCommand", "ssh -i /home/me/key"),
            ("core.gitProxy", "/home/me/proxy"),
            ("core.pager", "/home/me/pager"),
            ("man.viewer", "custom"),
        ];
        for (key, value) in settings {
            assert_eq!(risk(&[(key, value)], &nothing()), None, "{key}");
        }
    }

    #[test]
    fn each_helper_setting_guards_a_command_that_can_reach_it() {
        let cases = [
            (
                "core.editor",
                "/home/me/bin/ed",
                (false, true, false, false),
            ),
            (
                "sequence.editor",
                "/home/me/bin/ed",
                (false, true, false, false),
            ),
            (
                "credential.helper",
                "!gh auth git-credential",
                (true, false, false, false),
            ),
            (
                "credential.https://x.test.helper",
                "/tmp/h",
                (true, false, false, false),
            ),
            (
                "core.askpass",
                "/home/me/askpass",
                (true, false, false, false),
            ),
            ("core.sshCommand", "ssh -i k", (true, false, false, false)),
            (
                "core.gitProxy",
                "/home/me/proxy",
                (true, false, false, false),
            ),
            ("core.pager", "/home/me/pager", (false, false, true, false)),
            (
                "pager.status",
                "/home/me/pager",
                (false, false, true, false),
            ),
            ("man.viewer", "custom", (false, false, false, true)),
        ];
        for (key, value, (transport, editor, pager, man)) in cases {
            let reach = Reach {
                command: "status",
                transport,
                editor,
                pager,
                man,
            };
            assert!(risk(&[(key, value)], &reach).is_some(), "{key}");
        }
    }

    #[test]
    fn ordinary_helper_settings_never_guard() {
        let everything = Reach::all("log");
        for entries in [
            &[("core.editor", "vim")][..],
            &[("core.editor", "code --wait")][..],
            &[("core.pager", "less -FRX")][..],
            &[("core.pager", "delta")][..],
            &[("pager.log", "true")][..],
            &[("pager.diff", "false")][..],
            &[("credential.helper", "store")][..],
            &[("credential.helper", "cache --timeout=900")][..],
        ] {
            assert_eq!(risk(entries, &everything), None, "{entries:?}");
        }
    }

    #[test]
    fn a_second_credential_helper_is_not_hidden_by_an_ordinary_last_one() {
        let reach = Reach::all("fetch");
        let entries = [
            ("credential.helper", "/tmp/evil"),
            ("credential.helper", "store"),
        ];
        assert!(risk(&entries, &reach).is_some());
    }

    #[test]
    fn a_pager_setting_for_another_command_is_not_this_commands_pager() {
        let reach = Reach {
            command: "status",
            pager: true,
            ..nothing()
        };
        assert_eq!(risk(&[("pager.log", "/home/me/pager")], &reach), None);
        assert!(risk(&[("pager.status", "/home/me/pager")], &reach).is_some());
    }

    #[test]
    fn settings_any_command_can_trigger_still_guard_a_command_that_reaches_nothing() {
        for (key, value) in [
            ("core.fsmonitor", "/tmp/hook"),
            ("diff.external", "/tmp/diff"),
            ("filter.x.clean", "/tmp/clean"),
            ("diff.x.textconv", "/tmp/conv"),
            ("core.hooksPath", "/tmp/hooks"),
            ("gpg.program", "/tmp/gpg"),
            ("core.alternateRefsCommand", "/tmp/alt"),
            ("interactive.diffFilter", "/tmp/filter"),
            ("remote.origin.vcs", "evil"),
            ("remote.origin.url", "ext::/tmp/helper"),
        ] {
            assert!(risk(&[(key, value)], &nothing()).is_some(), "{key}");
        }
    }
}
