//! The first line of `flash status`, decided in one place.
//!
//! `ProjectStatus` comes from the engine, which knows the vault, the watcher
//! and the disk but nothing about Git. Two facts the engine cannot know change
//! what may be claimed: the person ran `flash off` (their explicit choice), and
//! the guard is blocked in this checkout because its Git metadata lives
//! elsewhere (`external_git`). This function combines all three, so the text,
//! the `protected` JSON field and the exit status cannot disagree.

use flash_engine::ProjectStatus;

use crate::output::Tone;

/// Shown when the person turned protection off. Their choice is reported, never
/// overridden.
pub(crate) const DISABLED_REASON: &str = "protection is off; run `flash on` to re-enable it";

/// Shown when the watcher is healthy but guarded Git commands are blocked.
pub(crate) const TIMELINE_ONLY_REASON: &str =
    "timeline only: guarded Git commands are blocked in this checkout";
pub(crate) const GUARD_ONLY_REASON: &str =
    "guard only: background watcher is not running; guarded Git commands still checkpoint";
pub(crate) const MISSING_GUARD_REASON: &str =
    "timeline only: the Git wrapper is missing; run `flash setup`";

/// What `flash status` may truthfully say first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Headline {
    /// The timeline is saved and guarded commands can be checkpointed.
    Protected,
    /// The timeline is saved, but guarded Git commands here are blocked, so no
    /// guard checkpoint or `flash undo` exists for them.
    TimelineOnly,
    /// The timeline is saved, but no Git wrapper is installed, so guarded Git
    /// commands do not reach Flash.
    MissingGuard,
    /// Guarded Git commands can checkpoint synchronously, but no watcher is
    /// running to capture ordinary filesystem changes.
    GuardOnly,
    /// The watcher is running but has lost coverage or is otherwise degraded.
    Degraded(String),
    /// Something known is wrong, or the person turned protection off.
    NotProtected(String),
}

impl Headline {
    /// True only for [`Headline::Protected`]. This drives the `protected` JSON
    /// field and the exit status.
    pub(crate) fn is_protected(&self) -> bool {
        matches!(self, Headline::Protected)
    }

    /// Stable machine-readable classification.
    pub(crate) fn state(&self) -> &'static str {
        match self {
            Self::Protected => "protected",
            Self::TimelineOnly | Self::MissingGuard => "timeline_only",
            Self::GuardOnly => "guard_only",
            Self::Degraded(_) => "degraded",
            Self::NotProtected(_) => "not_protected",
        }
    }

    /// Exit status: keep 0/1 compatible and avoid 2, which clap uses.
    pub(crate) fn exit_code(&self) -> u8 {
        match self {
            Self::Protected => 0,
            Self::NotProtected(_) => 1,
            Self::Degraded(_) => 3,
            Self::GuardOnly => 4,
            Self::TimelineOnly | Self::MissingGuard => 5,
        }
    }

    /// Why the project is not called protected, for `--json`.
    pub(crate) fn reason(&self) -> Option<String> {
        match self {
            Headline::Protected => None,
            Headline::TimelineOnly => Some(TIMELINE_ONLY_REASON.to_string()),
            Headline::MissingGuard => Some(MISSING_GUARD_REASON.to_string()),
            Headline::GuardOnly => Some(GUARD_ONLY_REASON.to_string()),
            Headline::Degraded(reason) => Some(format!("degraded: {reason}")),
            Headline::NotProtected(reason) => Some(reason.clone()),
        }
    }

    /// The whole first line.
    pub(crate) fn line(&self) -> String {
        match self {
            Headline::Protected => "flash: protected".to_string(),
            Headline::TimelineOnly => format!("flash: {TIMELINE_ONLY_REASON}"),
            Headline::MissingGuard => format!("flash: {MISSING_GUARD_REASON}"),
            Headline::GuardOnly => format!("flash: {GUARD_ONLY_REASON}"),
            Headline::Degraded(reason) => format!("flash: degraded: {reason}"),
            Headline::NotProtected(reason) => format!("flash: not protected: {reason}"),
        }
    }

    pub(crate) fn tone(&self) -> Tone {
        match self {
            Headline::Protected => Tone::Ok,
            Headline::TimelineOnly | Headline::MissingGuard => Tone::Warn,
            Headline::GuardOnly => Tone::Warn,
            Headline::Degraded(_) => Tone::Fail,
            Headline::NotProtected(_) => Tone::Fail,
        }
    }
}

/// Decide the headline. Order matters: the person's `off` is reported first, a
/// known engine problem second, and only a healthy engine can be qualified by a
/// blocked guard.
pub(crate) fn headline(
    status: &ProjectStatus,
    disabled: bool,
    guard_blocked: bool,
    guard_installed: bool,
    daemon_running: bool,
) -> Headline {
    if disabled {
        return Headline::NotProtected(DISABLED_REASON.to_string());
    }
    if !status.protected {
        let reason = status.reason.clone().unwrap_or_else(|| "unknown".into());
        if status.low_disk {
            return Headline::NotProtected(reason);
        }
        if status.degraded {
            return Headline::Degraded(reason);
        }
        let watcher_unavailable = reason == "watcher is not running"
            || (reason == "watcher is stopped or behind" && !daemon_running);
        if !guard_blocked && guard_installed && watcher_unavailable {
            return Headline::GuardOnly;
        }
        return Headline::NotProtected(reason);
    }
    if guard_blocked {
        return Headline::TimelineOnly;
    }
    if !guard_installed {
        return Headline::MissingGuard;
    }
    Headline::Protected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy() -> ProjectStatus {
        ProjectStatus {
            protected: true,
            reason: None,
            last_snapshot_ms: Some(1),
            last_check_age_ms: 0,
            capture_lag_ms: None,
            pending: false,
            last_capture_ms: Some(1),
            last_reconcile_ms: Some(1),
            degraded: false,
            event_error: None,
            save_error: None,
            watch_error: None,
            tracked_files_error: None,
            status_error: None,
            disk_bytes: 0,
            free_bytes: u64::MAX,
            low_disk: false,
            skipped_files: Vec::new(),
        }
    }

    fn unhealthy(reason: &str) -> ProjectStatus {
        ProjectStatus {
            protected: false,
            reason: Some(reason.to_string()),
            ..healthy()
        }
    }

    #[test]
    fn a_healthy_project_with_a_working_guard_is_protected() {
        let result = headline(&healthy(), false, false, true, false);
        assert_eq!(result, Headline::Protected);
        assert!(result.is_protected());
        assert_eq!(result.line(), "flash: protected");
        assert_eq!(result.reason(), None);
        assert_eq!(result.tone(), Tone::Ok);
    }

    #[test]
    fn a_healthy_project_without_a_guard_is_timeline_only() {
        let result = headline(&healthy(), false, false, false, false);
        assert_eq!(result, Headline::MissingGuard);
        assert!(!result.is_protected());
        assert_eq!(result.state(), "timeline_only");
        assert_eq!(result.exit_code(), 5);
        assert!(result.line().contains("timeline only"), "{}", result.line());
        assert!(
            result.line().contains("Git wrapper is missing"),
            "{}",
            result.line()
        );
    }

    #[test]
    fn a_blocked_guard_is_never_called_protected() {
        let result = headline(&healthy(), false, true, false, false);
        assert_eq!(result, Headline::TimelineOnly);
        assert!(!result.is_protected(), "protected must be false");
        assert!(!result.line().starts_with("flash: protected"));
        assert!(result.line().contains("timeline only"), "{}", result.line());
        assert!(result.line().contains("blocked"), "{}", result.line());
        assert_eq!(result.tone(), Tone::Warn);
    }

    #[test]
    fn the_json_reason_for_a_blocked_guard_says_the_same_thing() {
        let result = headline(&healthy(), false, true, false, false);
        let reason = result.reason().expect("a reason");
        assert!(reason.contains("timeline only"), "{reason}");
        assert!(reason.contains("blocked"), "{reason}");
    }

    #[test]
    fn an_unhealthy_watcher_keeps_its_own_reason_and_does_not_claim_the_timeline() {
        let result = headline(
            &unhealthy("watcher is not running"),
            false,
            true,
            true,
            false,
        );
        assert_eq!(
            result,
            Headline::NotProtected("watcher is not running".to_string())
        );
        assert_eq!(
            result.line(),
            "flash: not protected: watcher is not running"
        );
        assert!(!result.line().contains("timeline only"));
    }

    #[test]
    fn low_disk_is_reported_even_when_the_guard_is_blocked() {
        let result = headline(
            &unhealthy("low disk space: 10 MiB free"),
            false,
            true,
            true,
            false,
        );
        assert!(
            result.line().contains("low disk space"),
            "{}",
            result.line()
        );
        assert!(!result.is_protected());
    }

    #[test]
    fn a_persons_off_switch_is_reported_first_and_never_replaced() {
        for guard_blocked in [false, true] {
            let result = headline(&healthy(), true, guard_blocked, true, false);
            assert_eq!(result, Headline::NotProtected(DISABLED_REASON.to_string()));
            assert!(result.line().contains("protection is off"));
        }
        let broken = headline(
            &unhealthy("watcher is not running"),
            true,
            true,
            true,
            false,
        );
        assert!(
            broken.line().contains("protection is off"),
            "{}",
            broken.line()
        );
    }

    #[test]
    fn an_unhealthy_status_with_no_reason_still_says_not_protected() {
        let status = ProjectStatus {
            protected: false,
            reason: None,
            ..healthy()
        };
        let result = headline(&status, false, false, false, false);
        assert_eq!(result.line(), "flash: not protected: unknown");
    }

    #[test]
    fn the_json_reason_of_an_ordinary_problem_is_the_engine_reason_unchanged() {
        let result = headline(
            &unhealthy("watcher is not running"),
            false,
            false,
            false,
            false,
        );
        assert_eq!(result.reason().as_deref(), Some("watcher is not running"));
        let off = headline(&healthy(), true, false, false, false);
        assert_eq!(off.reason().as_deref(), Some(DISABLED_REASON));
    }

    #[test]
    fn only_the_protected_headline_counts_as_protected() {
        assert!(Headline::Protected.is_protected());
        assert!(!Headline::TimelineOnly.is_protected());
        assert!(!Headline::MissingGuard.is_protected());
        assert!(!Headline::GuardOnly.is_protected());
        assert!(!Headline::Degraded("x".to_string()).is_protected());
        assert!(!Headline::NotProtected("x".to_string()).is_protected());
    }

    #[test]
    fn a_missing_watcher_with_an_installed_guard_is_guard_only() {
        let result = headline(
            &unhealthy("watcher is not running"),
            false,
            false,
            true,
            false,
        );
        assert_eq!(result, Headline::GuardOnly);
        assert_eq!(result.state(), "guard_only");
        assert_eq!(result.exit_code(), 4);
        assert!(!result.is_protected());
    }

    #[test]
    fn a_stale_watcher_without_a_live_daemon_is_guard_only() {
        let result = headline(
            &unhealthy("watcher is stopped or behind"),
            false,
            false,
            true,
            false,
        );
        assert_eq!(result, Headline::GuardOnly);
        assert_eq!(result.exit_code(), 4);
    }

    #[test]
    fn a_stale_watcher_with_a_live_daemon_is_not_misreported_as_guard_only() {
        let result = headline(
            &unhealthy("watcher is stopped or behind"),
            false,
            false,
            true,
            true,
        );
        assert_eq!(
            result,
            Headline::NotProtected("watcher is stopped or behind".into())
        );
    }

    #[test]
    fn a_missing_watcher_without_a_guard_is_not_protected() {
        let result = headline(
            &unhealthy("watcher is not running"),
            false,
            false,
            false,
            false,
        );
        assert_eq!(
            result,
            Headline::NotProtected("watcher is not running".into())
        );
        assert_eq!(result.exit_code(), 1);
    }

    #[test]
    fn a_degraded_watcher_has_its_own_exit_code() {
        let status = ProjectStatus {
            degraded: true,
            ..unhealthy("watcher degraded: event delivery interrupted")
        };
        let result = headline(&status, false, false, true, true);
        assert_eq!(result.state(), "degraded");
        assert_eq!(result.exit_code(), 3);
        assert!(result.line().contains("flash: degraded"));
    }

    #[test]
    fn status_exit_codes_preserve_zero_and_one_and_skip_claps_two() {
        assert_eq!(Headline::Protected.exit_code(), 0);
        assert_eq!(Headline::NotProtected("off".into()).exit_code(), 1);
        assert_eq!(Headline::Degraded("bad".into()).exit_code(), 3);
        assert_eq!(Headline::GuardOnly.exit_code(), 4);
        assert_eq!(Headline::TimelineOnly.exit_code(), 5);
        assert_eq!(Headline::MissingGuard.exit_code(), 5);
    }
}
