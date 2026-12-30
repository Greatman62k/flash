//! The keeper's promises.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use flash_engine::{ObjectId, ObjectKind, SnapshotKind, Vault, checkpoint, restore_to_new_dir};
use flash_keeper::{Client, Store, serve};

type Outcome = Result<(), Box<dyn std::error::Error>>;

struct Setup {
    temp: tempfile::TempDir,
    socket: PathBuf,
    work: PathBuf,
    vault: Vault,
}

fn me() -> u32 {
    nix::unistd::geteuid().as_raw()
}

fn start(quota: u64, allowed_uid: u32) -> Result<Setup, Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let socket = temp.path().join("keeper.sock");
    let listener = UnixListener::bind(&socket)?;
    let store = Store::open(&temp.path().join("store"), quota)?;
    thread::spawn(move || serve(&listener, store, allowed_uid));
    let work = temp.path().join("work");
    fs::create_dir_all(work.join("src"))?;
    fs::write(work.join("src/main.rs"), "fn main() {}\n")?;
    let vault = Vault::create(&temp.path().join("vault"))?;
    Ok(Setup {
        temp,
        socket,
        work,
        vault,
    })
}

fn save(setup: &Setup) -> Result<ObjectId, Box<dyn std::error::Error>> {
    Ok(checkpoint(
        &setup.vault,
        &setup.work,
        SnapshotKind::Manual,
        None,
    )?)
}

fn push(setup: &Setup, id: ObjectId) -> anyhow::Result<()> {
    Client::connect(&setup.socket, me(), true)?.push(&setup.vault, id, &setup.work)
}

#[test]
fn a_pushed_snapshot_survives_losing_the_project_and_the_vault() -> Outcome {
    let setup = start(1 << 20, me())?;
    let id = save(&setup)?;
    push(&setup, id)?;
    fs::remove_dir_all(&setup.work)?;
    fs::remove_dir_all(setup.vault.root())?;

    let mut client = Client::connect(&setup.socket, me(), true)?;
    assert!(client.list()?.contains(&id.to_hex()));
    let scratch = Vault::create(&setup.temp.path().join("scratch"))?;
    client.fetch(id, &scratch)?;
    let out = setup.temp.path().join("out");
    restore_to_new_dir(&scratch, id, &out)?;
    assert_eq!(
        fs::read_to_string(out.join("src/main.rs"))?,
        "fn main() {}\n"
    );
    Ok(())
}

#[test]
fn content_that_does_not_match_its_name_is_refused() -> Outcome {
    let setup = start(1 << 20, me())?;
    let claimed = ObjectId::from_content(b"the real thing");
    let mut client = Client::connect(&setup.socket, me(), true)?;
    let mut fake: &[u8] = b"something else";
    let len = fake.len() as u64;
    assert!(
        client
            .put(ObjectKind::Blob, claimed, len, &mut fake)
            .is_err()
    );
    assert!(!client.has(ObjectKind::Blob, claimed)?);
    Ok(())
}

#[test]
fn a_full_keeper_refuses_new_data_and_keeps_the_old() -> Outcome {
    let setup = start(4096, me())?;
    let first = save(&setup)?;
    push(&setup, first)?;
    fs::write(setup.work.join("big.txt"), vec![b'x'; 8192])?;
    let second = save(&setup)?;
    let error = push(&setup, second).err().ok_or("push should fail")?;
    assert!(
        error.to_string().contains("upload was refused"),
        "{error:#}"
    );
    let list = Client::connect(&setup.socket, me(), true)?.list()?;
    assert!(list.contains(&first.to_hex()));
    assert!(!list.contains(&second.to_hex()));
    Ok(())
}

#[test]
fn another_user_is_turned_away() -> Outcome {
    let setup = start(1 << 20, me() + 1)?;
    let mut client = Client::connect(&setup.socket, me(), true)?;
    let error = client.list().err().ok_or("should be refused")?;
    assert!(error.to_string().contains("does not serve"), "{error:#}");
    Ok(())
}

#[test]
fn a_keeper_run_by_the_same_user_is_not_trusted() -> Outcome {
    let setup = start(1 << 20, me())?;
    assert!(Client::connect(&setup.socket, me(), false).is_err());
    Ok(())
}

#[test]
fn a_client_refuses_a_keeper_with_the_wrong_uid() -> Outcome {
    let setup = start(1 << 20, me())?;
    let error = Client::connect(&setup.socket, me() + 1, true)
        .err()
        .ok_or("a keeper with the wrong uid must be refused")?;
    assert!(
        error.to_string().contains("expected keeper uid"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn the_log_cannot_outgrow_the_quota_with_long_or_repeated_names() -> Outcome {
    let setup = start(1 << 20, me())?;
    let id = save(&setup)?;
    push(&setup, id)?;
    let once = Client::connect(&setup.socket, me(), true)?.list()?;
    push(&setup, id)?;
    assert_eq!(Client::connect(&setup.socket, me(), true)?.list()?, once);
    let long = PathBuf::from("x".repeat(5000));
    let mut client = Client::connect(&setup.socket, me(), true)?;
    assert!(client.push(&setup.vault, id, &long).is_err());
    Ok(())
}

#[test]
fn stalled_uploads_do_not_block_listing() -> Outcome {
    let setup = start(1 << 20, me())?;
    let mut stalled = Vec::new();
    for _ in 0..3 {
        let mut stream = UnixStream::connect(&setup.socket)?;
        stream.write_all(&[2, 0])?;
        stream.write_all(&[0x5a; 32])?;
        stream.write_all(&1024u64.to_be_bytes())?;
        stream.write_all(b"x")?;
        stalled.push(stream);
    }

    let socket = setup.socket.clone();
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let result = Client::connect(&socket, me(), true).and_then(|mut client| client.list());
        let _ = send.send(result);
    });

    let early = receive.recv_timeout(Duration::from_millis(300));
    let completed_while_stalled = early.is_ok();
    drop(stalled);
    let listing = match early {
        Ok(listing) => listing?,
        Err(_) => receive.recv_timeout(Duration::from_secs(2))??,
    };
    assert!(
        completed_while_stalled,
        "a list request waited for stalled uploads to disconnect"
    );
    assert!(listing.is_empty());
    Ok(())
}

#[test]
fn a_trickling_upload_expires_at_its_size_based_deadline() -> Outcome {
    let setup = start(4 << 20, me())?;
    let mut stream = UnixStream::connect(&setup.socket)?;
    stream.write_all(&[2, 0])?;
    stream.write_all(&[0x6b; 32])?;
    stream.write_all(&(1u64 << 20).to_be_bytes())?;

    let mut trickler = stream.try_clone()?;
    thread::spawn(move || {
        loop {
            if trickler.write_all(b"x").is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
    stream.set_read_timeout(Some(Duration::from_secs(6)))?;
    let mut response = [0];
    let closed = stream.read(&mut response)? == 0;
    assert!(
        closed,
        "the upload deadline did not close a trickling client"
    );
    Ok(())
}
