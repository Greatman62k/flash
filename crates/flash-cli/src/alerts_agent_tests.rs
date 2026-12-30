//! An agent's hook disappearing, by whatever route.

use super::*;
use crate::agent_hooks::{Agent, install};

const GONE: &str = "Flash agent hook was removed or turned off";

impl Fixture {
    fn user(&self) -> PathBuf {
        self._temp.path().join("user")
    }

    /// Claude Code's hook as `flash setup` writes it, watched.
    fn hooked(&mut self) -> PathBuf {
        let user = self.user();
        fs::create_dir_all(user.join(".claude")).expect("claude");
        install(&user, &running_binary(), Agent::Claude).expect("install");
        self.alerts
            .watch_agent_hooks(user.clone(), running_binary());
        user.join(".claude/settings.json")
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.tick();
        }
    }
}

/// Every way the settings can stop running the hook.
#[test]
fn a_hook_that_stops_running_is_announced_once() {
    let changes: [fn(String) -> String; 5] = [
        |_| "{}".to_string(),
        |text| text.replacen('{', "{\"disableAllHooks\": true,", 1),
        |text| text.replace("Bash|Edit", "Edit"),
        |text| text.replace("\"command\": \"", "\"command\": \"true # "),
        |_| "not json".to_string(),
    ];
    for (at, change) in changes.into_iter().enumerate() {
        let mut f = fixture();
        let settings = f.hooked();
        f.settle();
        assert!(f.titles().is_empty(), "{at}: {:?}", f.seen.borrow());
        let text = fs::read_to_string(&settings).expect("read");
        fs::write(&settings, change(text)).expect("write");
        f.settle();
        assert_eq!(f.titles(), [GONE], "{at}: {:?}", f.seen.borrow());
    }
}

#[test]
fn a_deleted_settings_file_or_a_fifo_in_its_place_is_announced() {
    for fifo in [false, true] {
        let mut f = fixture();
        let settings = f.hooked();
        f.settle();
        fs::remove_file(&settings).expect("remove");
        if fifo {
            let made = std::process::Command::new("mkfifo")
                .arg(&settings)
                .status()
                .expect("mkfifo");
            assert!(made.success());
        }
        f.settle();
        assert_eq!(f.titles(), [GONE], "fifo: {fifo}");
    }
}

#[test]
fn a_hook_missing_for_one_pass_only_is_not_announced() {
    let mut f = fixture();
    let settings = f.hooked();
    f.tick();
    let text = fs::read(&settings).expect("read");
    fs::remove_file(&settings).expect("an editor replaces the file");
    f.tick();
    fs::write(&settings, text).expect("write");
    f.settle();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

#[test]
fn a_hook_removed_while_the_service_was_stopped_is_announced() {
    let mut f = fixture();
    let settings = f.hooked();
    f.settle();
    f.restart();
    fs::write(&settings, "{}").expect("remove hook");
    f.alerts.watch_agent_hooks(f.user(), running_binary());
    f.settle();
    assert_eq!(f.titles(), [GONE]);
}

#[test]
fn an_agent_that_never_had_the_hook_is_left_alone() {
    let mut f = fixture();
    fs::create_dir_all(f.user().join(".claude")).expect("claude");
    f.alerts.watch_agent_hooks(f.user(), running_binary());
    f.settle();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

/// A replaced binary says nothing about the hooks.
#[test]
fn nothing_is_said_when_the_running_binary_is_gone() {
    let mut f = fixture();
    let settings = f.hooked();
    f.settle();
    f.alerts
        .watch_agent_hooks(f.user(), f.user().join("replaced"));
    fs::write(&settings, "{}").expect("remove hook");
    f.settle();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

#[test]
fn a_project_that_turns_claude_hooks_off_is_announced() {
    let mut f = fixture();
    f.hooked();
    f.settle();
    let dir = f.workspace.join(".claude");
    fs::create_dir_all(&dir).expect("dir");
    fs::write(
        dir.join("settings.local.json"),
        r#"{"disableAllHooks":true}"#,
    )
    .expect("write");
    f.settle();
    assert_eq!(f.titles(), [GONE]);
}
