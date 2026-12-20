#![forbid(unsafe_code)]

//! `flash on` in a linked worktree, a submodule or a checkout with a separate
//! Git directory still succeeds, because the vault it creates is useful (the
//! timeline, and `git worktree remove` of a linked worktree checkpoints it).
//! But every guarded Git command there is blocked, so `flash on` must not
//! print "protecting" without saying so. `status` and `doctor` say it too.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{Machine, assert_success, git, machine, stderr, stdout};
use flash_cli::project::{self, vault_path};
use flash_engine::Vault;
use flash_engine::watch::WatcherStatus;

const BLOCKED_WARNING: &str = "Guarded Git commands inside this checkout stay blocked";
const WHAT_IT_CANNOT_DO: &str = "Flash can't checkpoint submodules or separate Git directories yet";
const MAIN_UNPROTECTED: &str = "until the main repository it belongs to is protected by Flash";
const WHAT_IT_COVERS: &str = "This vault covers the timeline";
const WORKTREE_REMOVE: &str = "git worktree remove";

fn base(m: &Machine) -> PathBuf {
    m.workspace
        .parent()
        .expect("workspace parent")
        .to_path_buf()
}

/// A linked worktree whose main repository is switched off, so the guard
/// blocks there. (With the main repository protected the guard accepts the
/// commands `pair::command_is_supported` lists; see `protected_linked_worktree`.)
fn linked_worktree(m: &Machine) -> PathBuf {
    let path = protected_linked_worktree(m);
    project::disable(&m.vault_root()).expect("switch the main repository off");
    path
}

/// A linked worktree whose main repository is enrolled and on.
fn protected_linked_worktree(m: &Machine) -> PathBuf {
    let path = base(m).join("wt");
    git(
        &m.workspace,
        &["worktree", "add", "-b", "wt", path.to_str().expect("utf-8")],
    );
    path
}

fn submodule(m: &Machine) -> PathBuf {
    let source = base(m).join("sub-source");
    common::new_repo(&source);
    git(
        &m.workspace,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            source.to_str().expect("utf-8"),
            "sub",
        ],
    );
    m.workspace.join("sub")
}

fn separate_git_dir_checkout(m: &Machine) -> PathBuf {
    let work = base(m).join("separate");
    let git_dir = base(m).join("separate.git");
    git(
        &base(m),
        &[
            "init",
            "-b",
            "main",
            "--separate-git-dir",
            git_dir.to_str().expect("utf-8"),
            work.to_str().expect("utf-8"),
        ],
    );
    git(&work, &["config", "user.email", "flash@example.com"]);
    git(&work, &["config", "user.name", "Flash Test"]);
    fs::write(work.join("tracked.txt"), b"tracked").expect("write tracked");
    git(&work, &["add", "tracked.txt"]);
    git(&work, &["commit", "-m", "init"]);
    work
}

/// A watcher that looks ready, so `flash on` reaches "protecting".
fn ready_watcher(m: &Machine, workspace: &Path) {
    let vault_root = vault_path(&m.home, workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    project::write_workspace(&vault_root, workspace).expect("write workspace");
    project::write_daemon_heartbeat(&m.home).expect("write heartbeat");
    let status = WatcherStatus {
        pid: 999_999,
        updated_ms: u64::MAX,
        last_check_ms: u64::MAX,
        last_reconcile_ms: Some(u64::MAX),
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write watcher status");
}

fn assert_warns(out: &str) {
    assert!(out.contains(BLOCKED_WARNING), "{out}");
    assert!(
        out.contains(WHAT_IT_CANNOT_DO) || out.contains(MAIN_UNPROTECTED),
        "{out}"
    );
    assert!(out.contains(WHAT_IT_COVERS), "{out}");
    assert!(out.contains(WORKTREE_REMOVE), "{out}");
}

fn assert_guard_blocks(m: &Machine, checkout: &Path) {
    let output = m.guard_in(checkout, &["reset", "--hard"]);
    assert!(!output.status.success());
    let err = stderr(&output);
    assert!(err.contains("BLOCKED"), "the warning must be true: {err}");
}

#[test]
fn on_in_a_linked_worktree_succeeds_and_reports_timeline_only_before_warning() {
    let m = machine();
    let wt = linked_worktree(&m);
    ready_watcher(&m, &wt);

    let on = m.flash_in(&wt, "none", &["on"]);
    assert_success(&on);
    let out = stdout(&on);
    let timeline_only = out.find("flash: timeline only").expect(&out);
    let warning = out.find(BLOCKED_WARNING).expect(&out);
    assert!(
        timeline_only < warning,
        "warning follows the line it qualifies: {out}"
    );
    assert!(!out.contains("flash: protecting"), "{out}");
    assert_warns(&out);

    let vault = Vault::open(&vault_path(&m.home, &wt).expect("vault path")).expect("open vault");
    assert!(vault.read_head().expect("read head").is_some());
    assert_guard_blocks(&m, &wt);
}

#[test]
fn on_in_a_linked_worktree_warns_even_when_the_watcher_is_not_active() {
    let m = machine();
    let wt = linked_worktree(&m);

    let on = m.flash_in(&wt, "none", &["on"]);
    let out = stdout(&on);
    assert!(
        !on.status.success(),
        "no daemon: exit status is unchanged: {out}"
    );
    assert!(out.contains("watcher not active"), "{out}");
    assert_warns(&out);
}

#[test]
fn on_in_a_submodule_warns() {
    let m = machine();
    let sub = submodule(&m);
    ready_watcher(&m, &sub);

    let on = m.flash_in(&sub, "none", &["on"]);
    assert_success(&on);
    assert_warns(&stdout(&on));
    assert_guard_blocks(&m, &sub);
}

#[test]
fn on_in_a_checkout_with_a_separate_git_dir_warns() {
    let m = machine();
    let work = separate_git_dir_checkout(&m);
    ready_watcher(&m, &work);

    let on = m.flash_in(&work, "none", &["on"]);
    assert_success(&on);
    assert_warns(&stdout(&on));
    assert_guard_blocks(&m, &work);
}

#[test]
fn on_in_an_ordinary_repository_prints_no_warning() {
    let m = machine();
    ready_watcher(&m, &m.workspace);

    let on = m.flash_in(&m.workspace, "none", &["on"]);
    assert_success(&on);
    let out = stdout(&on);
    assert!(out.contains("flash: protecting"), "{out}");
    assert!(!out.contains("stay blocked"), "{out}");
    assert!(!out.contains(WORKTREE_REMOVE), "{out}");
}

fn status(m: &Machine, dir: &Path, json: bool) -> Output {
    let mut args = vec!["status"];
    if json {
        args.push("--json");
    }
    m.flash_in(dir, "none", &args)
}

#[test]
fn status_in_a_linked_worktree_carries_the_warning_in_text_and_json() {
    let m = machine();
    let wt = linked_worktree(&m);
    ready_watcher(&m, &wt);
    assert_success(&m.flash_in(&wt, "none", &["on"]));

    let text = stdout(&status(&m, &wt, false));
    assert_warns(&text);

    let json: serde_json::Value =
        serde_json::from_str(&stdout(&status(&m, &wt, true))).expect("status json");
    assert_eq!(json["version"], 1);
    let warnings = json["warnings"].as_array().expect("warnings array");
    assert_eq!(warnings.len(), 1, "{json}");
    assert_warns(warnings[0].as_str().expect("warning text"));
}

#[test]
fn status_in_an_ordinary_repository_has_no_warning() {
    let m = machine();
    ready_watcher(&m, &m.workspace);
    assert_success(&m.flash_in(&m.workspace, "none", &["on"]));

    assert!(!stdout(&status(&m, &m.workspace, false)).contains("stay blocked"));
    let json: serde_json::Value =
        serde_json::from_str(&stdout(&status(&m, &m.workspace, true))).expect("status json");
    assert_eq!(json["warnings"], serde_json::json!([]), "{json}");
}

fn doctor(m: &Machine, dir: &Path, json: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .current_dir(dir)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", &m.home)
        .env("FLASH_TRUST_DIR", &m.home)
        .arg("doctor");
    if json {
        command.arg("--json");
    }
    command.output().expect("run doctor")
}

fn our_warnings(report: &serde_json::Value, key: &str) -> Vec<String> {
    report[key]
        .as_array()
        .expect("array")
        .iter()
        .filter_map(|text| text.as_str())
        .filter(|text| text.contains("Guarded Git commands"))
        .map(str::to_string)
        .collect()
}

#[test]
fn doctor_in_a_linked_worktree_warns_without_adding_a_problem() {
    let m = machine();
    let wt = linked_worktree(&m);
    let plain: serde_json::Value =
        serde_json::from_str(&stdout(&doctor(&m, &m.workspace, true))).expect("doctor json");
    let json: serde_json::Value =
        serde_json::from_str(&stdout(&doctor(&m, &wt, true))).expect("doctor json");

    let warnings = our_warnings(&json, "warnings");
    assert_eq!(warnings.len(), 1, "{json}");
    assert_warns(&warnings[0]);
    // A warning is not a problem, and an ordinary repository gets none.
    assert!(our_warnings(&json, "problems").is_empty(), "{json}");
    assert!(our_warnings(&plain, "warnings").is_empty(), "{plain}");

    let text = doctor(&m, &wt, false);
    assert!(
        stderr(&text).contains("warning: Guarded Git commands inside this checkout"),
        "{}",
        stderr(&text)
    );
}

// ---------------------------------------------------------------------------
// `status` must not say "protected" for a checkout whose guard is blocked.
//
// The standard: fail closed, never claim more than is true, never override a
// person's explicit choice. The timeline is saved there, so the headline says
// "timeline only"; `protected` is false and the exit status is 5, because a
// guarded Git command cannot be checkpointed or undone.
// ---------------------------------------------------------------------------

/// A watcher that is healthy in every way `project_status` checks.
fn healthy_watcher(m: &Machine, workspace: &Path) {
    fs::create_dir_all(m.home.join("bin")).expect("create wrapper directory");
    let wrapper = m.home.join("bin/git");
    let _ = fs::remove_file(&wrapper);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), wrapper).expect("install wrapper");
    ready_watcher(m, workspace);
    let vault_root = vault_path(&m.home, workspace).expect("vault path");
    let status = WatcherStatus {
        pid: 999_999,
        updated_ms: u64::MAX,
        last_check_ms: u64::MAX,
        last_capture_ms: Some(u64::MAX),
        last_reconcile_ms: Some(u64::MAX),
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write watcher status");
}

fn first_line(out: &str) -> &str {
    out.lines().next().unwrap_or("")
}

fn status_json(m: &Machine, dir: &Path) -> (serde_json::Value, bool) {
    let output = status(m, dir, true);
    let value = serde_json::from_str(&stdout(&output)).expect("status json");
    (value, output.status.success())
}

fn assert_timeline_only(m: &Machine, checkout: &Path) {
    healthy_watcher(m, checkout);
    assert_success(&m.flash_in(checkout, "none", &["on"]));

    let text = status(m, checkout, false);
    let out = stdout(&text);
    assert!(
        !first_line(&out).starts_with("flash: protected"),
        "a blocked guard must not be called protected: {out}"
    );
    assert!(first_line(&out).contains("timeline only"), "{out}");
    assert!(first_line(&out).contains("blocked"), "{out}");
    assert!(!text.status.success(), "exit status must not say protected");
    assert_eq!(text.status.code(), Some(5));
    assert_warns(&out);

    let (json, ok) = status_json(m, checkout);
    assert_eq!(json["protected"], false, "{json}");
    assert_eq!(json["state"], "timeline_only", "{json}");
    assert_eq!(json["exit_code"], 5, "{json}");
    assert_eq!(json["guard_blocked"], true, "{json}");
    let reason = json["reason"].as_str().expect("reason text");
    assert!(reason.contains("timeline only"), "{json}");
    assert!(reason.contains("blocked"), "{json}");
    assert!(!ok, "exit status must not say protected");
    assert_eq!(json["version"], 1);
    assert_eq!(json["warnings"].as_array().expect("warnings").len(), 1);
    // The claim is checked, not assumed: the guard really does block here.
    assert_guard_blocks(m, checkout);
}

#[test]
fn status_in_a_linked_worktree_says_timeline_only_not_protected() {
    let m = machine();
    let wt = linked_worktree(&m);
    assert_timeline_only(&m, &wt);
}

#[test]
fn status_in_a_submodule_says_timeline_only_not_protected() {
    let m = machine();
    let sub = submodule(&m);
    assert_timeline_only(&m, &sub);
}

#[test]
fn status_in_a_separate_git_dir_checkout_says_timeline_only_not_protected() {
    let m = machine();
    let work = separate_git_dir_checkout(&m);
    assert_timeline_only(&m, &work);
}

#[test]
fn status_in_an_ordinary_repository_still_says_protected() {
    let m = machine();
    healthy_watcher(&m, &m.workspace);
    assert_success(&m.flash_in(&m.workspace, "none", &["on"]));

    let text = status(&m, &m.workspace, false);
    assert!(text.status.success(), "{}", stdout(&text));
    assert_eq!(first_line(&stdout(&text)), "flash: protected");

    let (json, ok) = status_json(&m, &m.workspace);
    assert!(ok);
    assert_eq!(json["protected"], true, "{json}");
    assert_eq!(json["guard_blocked"], false, "{json}");
    assert_eq!(json["reason"], serde_json::Value::Null, "{json}");
}

/// Exit 4 says "guarded commands still checkpoint". In a checkout where the
/// guard is blocked that would be false, so `flash on` keeps the generic 1 even
/// with the wrapper installed.
#[test]
fn on_without_a_daemon_in_a_blocked_checkout_exits_1_even_with_the_wrapper_installed() {
    let m = machine();
    std::fs::create_dir_all(m.home.join("bin")).expect("bin dir");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), m.home.join("bin/git"))
        .expect("install wrapper");
    let wt = linked_worktree(&m);
    let on = m.flash_in(&wt, "none", &["on"]);
    assert_eq!(on.status.code(), Some(1), "{}", stdout(&on));
    assert!(
        stdout(&on).contains("watcher not active"),
        "{}",
        stdout(&on)
    );
}

#[test]
fn a_dead_watcher_in_a_blocked_checkout_does_not_claim_the_timeline() {
    let m = machine();
    let wt = linked_worktree(&m);
    // No watcher status at all: `flash on` itself reports "watcher not active".
    let on = m.flash_in(&wt, "none", &["on"]);
    assert!(
        stdout(&on).contains("watcher not active"),
        "{}",
        stdout(&on)
    );

    let out = stdout(&status(&m, &wt, false));
    assert!(
        first_line(&out).starts_with("flash: not protected:"),
        "{out}"
    );
    assert!(!out.contains("timeline only"), "{out}");
    assert_warns(&out);
    let (json, _) = status_json(&m, &wt);
    assert_eq!(json["protected"], false);
    assert_eq!(
        json["guard_blocked"], true,
        "the blocked guard is still said"
    );
}

#[test]
fn a_persons_off_switch_is_what_status_reports_in_a_blocked_checkout() {
    let m = machine();
    let wt = linked_worktree(&m);
    healthy_watcher(&m, &wt);
    assert_success(&m.flash_in(&wt, "none", &["on"]));
    let vault_root = vault_path(&m.home, &wt).expect("vault path");
    fs::write(vault_root.join("DISABLED"), b"0\n").expect("disable");

    let out = stdout(&status(&m, &wt, false));
    assert!(first_line(&out).contains("protection is off"), "{out}");
    assert!(!out.contains("timeline only"), "{out}");
    let (json, ok) = status_json(&m, &wt);
    assert!(!ok);
    assert_eq!(json["protected"], false);
    assert!(
        json["reason"]
            .as_str()
            .expect("reason")
            .contains("protection is off")
    );
    assert_eq!(json["guard_blocked"], true);
    assert!(
        vault_root.join("DISABLED").exists(),
        "status never re-enables"
    );
}

#[test]
fn status_in_a_blocked_checkout_changes_nothing() {
    let m = machine();
    let wt = linked_worktree(&m);
    healthy_watcher(&m, &wt);
    assert_success(&m.flash_in(&wt, "none", &["on"]));
    let vault_root = vault_path(&m.home, &wt).expect("vault path");
    let head = |root: &Path| Vault::open(root).expect("open").read_head().expect("head");
    let before = head(&vault_root);

    let _ = status(&m, &wt, false);
    let _ = status(&m, &wt, true);

    assert_eq!(head(&vault_root), before, "status must not take a snapshot");
    assert!(!vault_root.join("DISABLED").exists());
    assert!(!vault_root.join("ALLOW_ONCE").exists());
}

#[test]
fn a_linked_worktree_of_a_protected_main_repository_is_not_warned_about() {
    let m = machine();
    let wt = protected_linked_worktree(&m);
    healthy_watcher(&m, &wt);

    let on = m.flash_in(&wt, "none", &["on"]);
    assert_success(&on);
    let out = stdout(&on);
    assert!(out.contains("flash: protecting"), "{out}");
    assert!(!out.contains(BLOCKED_WARNING), "{out}");
    assert!(!out.contains("timeline only"), "{out}");

    let text = status(&m, &wt, false);
    assert!(text.status.success(), "{}", stdout(&text));
    assert_eq!(first_line(&stdout(&text)), "flash: protected");
    assert!(!stdout(&text).contains("warning:"), "{}", stdout(&text));
}

#[test]
fn a_linked_worktree_whose_main_repository_is_off_says_what_to_do() {
    let m = machine();
    let wt = linked_worktree(&m);
    healthy_watcher(&m, &wt);
    assert_success(&m.flash_in(&wt, "none", &["on"]));

    let text = stdout(&status(&m, &wt, false));
    assert_eq!(
        first_line(&text),
        "flash: timeline only: guarded Git commands are blocked in this checkout"
    );
    assert!(text.contains("flash on"), "{text}");
    assert_guard_blocks(&m, &wt);
}
