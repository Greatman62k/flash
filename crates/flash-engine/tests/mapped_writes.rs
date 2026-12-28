#![forbid(unsafe_code)]
#![cfg(unix)]

//! A store through a memory mapping to a page that is already dirty leaves the
//! file's timestamps alone, so a checkpoint must not trust them on their own.
//! Mapping needs unsafe code in Rust, so a Python process does the writing.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use flash_engine::SnapshotKind;
use flash_engine::checkpoint::checkpoint;
use flash_engine::restore::restore_to_new_dir;
use flash_engine::vault::Vault;
use tempfile::tempdir_in;

const WRITER: &str = r#"
import mmap, sys, time
file = open(sys.argv[1], "r+b")
view = mmap.mmap(file.fileno(), 4096)
view[0:5] = b"FIRST"
time.sleep(1.2)
print("ready", flush=True)
sys.stdin.readline()
view[0:5] = b"LATER"
print("ready", flush=True)
sys.stdin.readline()
"#;

fn a_second_mapped_store_is_captured(base: &Path) {
    let temp = tempdir_in(base).expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    let file = workspace.join("data.db");
    fs::write(&file, [b'A'; 4096]).expect("write");
    let vault = Vault::create(&temp.path().join("vault")).expect("vault");

    let mut writer = Command::new("python3")
        .args(["-c", WRITER])
        .arg(&file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("python3");
    let mut input = writer.stdin.take().expect("stdin");
    let mut output = BufReader::new(writer.stdout.take().expect("stdout"));
    let mut wait = || {
        let mut line = String::new();
        output.read_line(&mut line).expect("read");
        assert_eq!(line.trim(), "ready");
    };

    wait();
    checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("first");
    input.write_all(b"\n").expect("go");
    wait();
    let second = checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("second");
    input.write_all(b"\n").expect("finish");
    assert!(writer.wait().expect("writer").success());

    let out = temp.path().join("restored");
    restore_to_new_dir(&vault, second, &out).expect("restore");
    let restored = fs::read(out.join("data.db")).expect("read restored");
    assert_eq!(&restored[..5], b"LATER", "the snapshot holds stale bytes");
}

#[test]
fn on_the_build_disk() {
    a_second_mapped_store_is_captured(Path::new(env!("CARGO_TARGET_TMPDIR")));
}

#[test]
fn on_tmpfs() {
    let shm = Path::new("/dev/shm");
    if shm.is_dir() {
        a_second_mapped_store_is_captured(shm);
    }
}
