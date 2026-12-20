#![forbid(unsafe_code)]
#![cfg(unix)]

//! A vault over its size limit, and a sparse file that would be stored as
//! gigabytes of zeros, block a guarded command: Git does not run, nothing is
//! deleted, and the message says why. A caller with no terminal (an agent) is
//! told to ask the user, not offered `flash allow-once`.

mod common;

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use common::{assert_success, machine, stderr, stdout};

fn sparse_file(path: &Path, len: u64) {
    fs::File::create(path)
        .expect("create")
        .set_len(len)
        .expect("set_len");
    let allocated = fs::metadata(path).expect("stat").blocks() * 512;
    assert!(
        allocated < len / 2,
        "this filesystem does not make set_len files sparse; run the test on ext4, tmpfs or APFS"
    );
}

#[test]
fn a_vault_over_its_limit_blocks_a_guarded_command() {
    let m = machine();
    fs::write(m.vault_root().join("MAX_BYTES"), "1").expect("set limit");
    let scratch = m.write("scratch.txt", "scratch");

    let output = m.guard(&["clean", "-fd"]);

    assert!(!output.status.success(), "{}", stderr(&output));
    assert!(scratch.exists(), "Git must not have run");
    let text = stderr(&output);
    assert!(text.contains("BLOCKED"), "{text}");
    assert!(text.contains("MAX_BYTES"), "{text}");
    assert!(
        !text.contains("allow-once"),
        "a caller with no terminal is not steered towards bypassing Flash: {text}"
    );
}

#[test]
fn raising_the_limit_lets_the_command_run_again() {
    let m = machine();
    let limit = m.vault_root().join("MAX_BYTES");
    fs::write(&limit, "1").expect("set limit");
    let scratch = m.write("scratch.txt", "scratch");
    assert!(!m.guard(&["clean", "-fd"]).status.success());

    fs::write(&limit, "1099511627776").expect("raise limit");

    assert_success(&m.guard(&["clean", "-fd"]));
    assert!(
        !scratch.exists(),
        "the command ran once the limit allowed it"
    );
}

#[test]
fn status_does_not_say_protected_over_the_limit() {
    let m = machine();
    fs::write(m.vault_root().join("MAX_BYTES"), "1").expect("set limit");

    let output = m.flash("none", &["status"]);

    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert!(text.contains("size limit"), "{text}");
}

#[test]
fn a_sparse_file_blocks_a_guarded_command_and_is_named() {
    let m = machine();
    let image = m.path("disk.img");
    sparse_file(&image, 2 * 1024 * 1024 * 1024);
    let scratch = m.write("scratch.txt", "scratch");

    let output = m.guard(&["clean", "-fd"]);

    assert!(!output.status.success(), "{}", stderr(&output));
    assert!(scratch.exists(), "Git must not have run");
    assert!(image.exists(), "nothing is deleted");
    let text = stderr(&output);
    assert!(text.contains("BLOCKED"), "{text}");
    assert!(text.contains("sparse"), "{text}");
    assert!(text.contains(&image.display().to_string()), "{text}");
    assert!(
        !text.contains("allow-once"),
        "a caller with no terminal is not steered towards bypassing Flash: {text}"
    );
}
