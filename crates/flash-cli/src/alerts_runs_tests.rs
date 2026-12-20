//! Unprotected-run notices, and what the daemon announces after a restart.

use super::*;

const RUN_TITLE: &str = "Flash: a command ran with protection off";
const MORE_TITLE: &str = "Flash: more commands ran with protection off";
const LOST_TITLE: &str = "Flash lost its place in the event log";

#[test]
fn a_command_that_ran_with_protection_off_is_announced_with_the_marker_already_gone() {
    // `touch DISABLED`, the command, `rm DISABLED`, all between two passes: the
    // marker is never there for a pass to see, so only the event can say so.
    let mut f = fixture();
    f.tick();
    fs::write(f.vault.join("DISABLED"), b"").expect("marker");
    f.unprotected_run("git clean -fd");
    fs::remove_file(f.vault.join("DISABLED")).expect("remove marker");
    f.tick();
    assert_eq!(f.titles(), [RUN_TITLE]);
    let body = f.seen.borrow()[0].1.clone();
    assert!(body.contains(&f.workspace.display().to_string()), "{body}");
    assert!(body.contains("git clean -fd"), "{body}");
}

#[test]
fn a_burst_of_unprotected_runs_is_one_notice_and_then_a_count() {
    let mut f = fixture();
    let start = Instant::now();
    f.tick_at(start);
    f.unprotected_run("git clean -fd");
    f.unprotected_run("git reset --hard");
    f.unprotected_run("rm -rf build");
    f.tick_at(start + Duration::from_secs(1));
    assert_eq!(
        f.titles(),
        [RUN_TITLE],
        "the first run is announced at once"
    );
    assert!(f.seen.borrow()[0].1.contains("git clean -fd"));
    // Still inside the window: nothing more is shown.
    f.tick_at(start + Duration::from_secs(30));
    assert_eq!(f.titles().len(), 1);
    // After it, the runs that were held back are counted, not dropped.
    f.tick_at(start + RUN_NOTICE_WINDOW + Duration::from_secs(2));
    assert_eq!(f.titles(), [RUN_TITLE, MORE_TITLE]);
    assert!(
        f.seen.borrow()[1].1.contains("2 more"),
        "{:?}",
        f.seen.borrow()
    );
    // The count is reported once.
    f.tick_at(start + RUN_NOTICE_WINDOW * 3);
    assert_eq!(f.titles().len(), 2);
}

#[test]
fn a_run_after_a_quiet_window_is_announced_again() {
    let mut f = fixture();
    let start = Instant::now();
    f.tick_at(start);
    f.unprotected_run("git clean -fd");
    f.tick_at(start + Duration::from_secs(1));
    f.unprotected_run("git checkout -- .");
    f.tick_at(start + RUN_NOTICE_WINDOW * 2);
    assert_eq!(f.titles(), [RUN_TITLE, RUN_TITLE]);
    assert!(f.seen.borrow()[1].1.contains("git checkout -- ."));
}

#[test]
fn unprotected_runs_in_different_projects_are_announced_separately() {
    let mut f = fixture();
    f.tick();
    f.unprotected_run("git clean -fd");
    events::record(
        &f.home,
        UNPROTECTED_RUN,
        Some(Path::new("/other/project")),
        "git clean -fd",
    )
    .expect("other project");
    f.tick();
    assert_eq!(f.titles(), [RUN_TITLE, RUN_TITLE]);
}

#[test]
fn unprotected_runs_from_before_the_daemon_started_are_not_replayed() {
    let mut f = fixture();
    f.unprotected_run("git clean -fd");
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

#[test]
fn runs_held_back_are_still_counted_when_a_new_run_arrives_as_the_window_ends() {
    let mut f = fixture();
    let start = Instant::now();
    f.tick_at(start);
    f.unprotected_run("git clean -fd");
    f.unprotected_run("git reset --hard");
    f.unprotected_run("rm -rf build");
    f.tick_at(start + Duration::from_secs(1));
    // The daemon was not running a pass for a long while; the next one finds a
    // new run with the old count still waiting.
    f.unprotected_run("git checkout -- .");
    f.tick_at(start + RUN_NOTICE_WINDOW * 3);
    assert_eq!(f.titles(), [RUN_TITLE, MORE_TITLE, RUN_TITLE]);
    assert!(
        f.seen.borrow()[1].1.contains("2 more"),
        "{:?}",
        f.seen.borrow()
    );
    assert!(f.seen.borrow()[2].1.contains("git checkout -- ."));
}

#[test]
fn events_recorded_while_the_daemon_was_down_are_announced_when_it_starts() {
    let mut f = fixture();
    f.tick();
    f.restart();
    f.unprotected_run("git clean -fd");
    events::record(&f.home, "allow-once", Some(&f.workspace), "").expect("event");
    f.tick();
    assert_eq!(
        f.titles(),
        [
            RUN_TITLE,
            "Flash: one Git command approved to run unprotected"
        ]
    );
    for (_, body) in f.seen.borrow().iter() {
        assert!(
            body.contains("while the Flash service was not running"),
            "{body}"
        );
    }
    assert!(f.seen.borrow()[0].1.contains("git clean -fd"));
}

#[test]
fn events_the_last_run_already_announced_are_not_repeated_after_a_restart() {
    let mut f = fixture();
    f.tick();
    f.unprotected_run("git clean -fd");
    f.tick();
    assert_eq!(f.titles(), [RUN_TITLE]);
    f.restart();
    f.tick();
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
    // And what comes after the restart is live, not marked as missed.
    f.unprotected_run("git reset --hard");
    f.tick();
    assert_eq!(f.titles(), [RUN_TITLE]);
    assert!(!f.seen.borrow()[0].1.contains("not running"));
}

#[test]
fn a_saved_position_that_cannot_be_read_is_a_first_start_when_the_daemon_never_ran() {
    let mut f = fixture();
    f.tick();
    f.restart();
    fs::write(f.home.join(events::SEEN_FILE), b"garbage").expect("corrupt");
    f.unprotected_run("git clean -fd");
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
    assert_eq!(
        events::saved_offset(&f.home),
        Some(events::len(&f.home)),
        "a good position is saved again"
    );
}

#[test]
fn a_deleted_position_is_not_a_first_start_once_the_daemon_has_run() {
    let mut f = fixture();
    f.tick();
    f.restart();
    f.alerts.set_ran_before(true);
    fs::remove_file(f.home.join(events::SEEN_FILE)).expect("delete the position");
    f.unprotected_run("git clean -fd");
    f.tick();
    assert_eq!(f.titles(), [LOST_TITLE, RUN_TITLE], "{:?}", f.titles());
    assert!(f.seen.borrow()[1].1.contains("git clean -fd"));
    assert!(
        f.seen.borrow()[1]
            .1
            .contains("while the Flash service was not running")
    );
    assert_eq!(events::saved_offset(&f.home), Some(events::len(&f.home)));
    // Said once: the next start has a good position again.
    f.restart();
    f.alerts.set_ran_before(true);
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

#[test]
fn a_corrupted_position_is_not_a_first_start_once_the_daemon_has_run() {
    let mut f = fixture();
    f.tick();
    f.restart();
    f.alerts.set_ran_before(true);
    fs::write(f.home.join(events::SEEN_FILE), b"garbage").expect("corrupt");
    f.unprotected_run("git clean -fd");
    f.tick();
    assert_eq!(f.titles(), [LOST_TITLE, RUN_TITLE], "{:?}", f.titles());
}

#[test]
fn a_lost_position_with_nothing_to_replay_still_says_so() {
    let mut f = fixture();
    f.tick();
    f.restart();
    f.alerts.set_ran_before(true);
    fs::remove_file(f.home.join(events::SEEN_FILE)).expect("delete the position");
    f.tick();
    assert_eq!(f.titles(), [LOST_TITLE], "{:?}", f.titles());
}

#[test]
fn a_lost_position_replays_the_whole_log_and_counts_past_the_limit() {
    let mut f = fixture();
    f.tick();
    for n in 0..8 {
        let detail = format!("git clean -fd {n}");
        events::record(&f.home, "allow-once-used", Some(&f.workspace), &detail).expect("event");
    }
    f.tick();
    f.restart();
    f.alerts.set_ran_before(true);
    fs::remove_file(f.home.join(events::SEEN_FILE)).expect("delete the position");
    f.tick();
    let titles = f.titles();
    assert_eq!(titles.len(), 1 + MISSED_LIMIT + 1, "{titles:?}");
    assert_eq!(titles[0], LOST_TITLE);
    assert!(f.seen.borrow()[MISSED_LIMIT + 1].1.contains("3 more"));
}

#[test]
fn a_position_seeded_by_setup_replays_what_came_after_it_and_not_what_came_before() {
    let mut f = fixture();
    events::record(
        &f.home,
        "allow-once-used",
        Some(&f.workspace),
        "before setup",
    )
    .expect("old");
    events::seed_position(&f.home).expect("seed");
    assert_eq!(events::saved_offset(&f.home), Some(events::len(&f.home)));
    events::record(
        &f.home,
        "allow-once-used",
        Some(&f.workspace),
        "after setup",
    )
    .expect("new");
    f.restart();
    f.tick();
    assert_eq!(f.titles().len(), 1, "{:?}", f.titles());
    let body = f.seen.borrow()[0].1.clone();
    assert!(body.contains("after setup"), "{body}");
    assert!(
        body.contains("while the Flash service was not running"),
        "{body}"
    );
}
#[test]
fn a_long_outage_is_a_few_notices_and_a_count_not_a_flood() {
    let mut f = fixture();
    f.tick();
    f.restart();
    for n in 0..8 {
        let detail = format!("git clean -fd {n}");
        events::record(&f.home, "allow-once-used", Some(&f.workspace), &detail).expect("event");
    }
    f.tick();
    let titles = f.titles();
    assert_eq!(titles.len(), MISSED_LIMIT + 1, "{titles:?}");
    assert!(
        titles[..MISSED_LIMIT]
            .iter()
            .all(|t| t.contains("without a checkpoint"))
    );
    let (title, body) = f.seen.borrow()[MISSED_LIMIT].clone();
    assert_eq!(
        title,
        "Flash: more events were recorded while the service was not running"
    );
    assert!(
        body.contains("3 more") && body.contains(events::FILE),
        "{body}"
    );
}
