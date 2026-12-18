use std::fs;
use std::time::{Duration, Instant};

use flash_engine::SnapshotKind;
use flash_engine::checkpoint::checkpoint;
use flash_engine::restore::{preview_restore, restore_in_place};
use flash_engine::vault::Vault;
use tempfile::tempdir;

fn content(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

#[test]
#[ignore]
fn bench_restore() {
    let iterations: usize = std::env::var("BENCH_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);
    let modified: u64 = std::env::var("BENCH_MODIFIED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    let mut previews: Vec<Duration> = Vec::new();
    let mut restores: Vec<Duration> = Vec::new();
    for iter in 0..iterations {
        let temp = tempdir().expect("temp");
        let workspace = temp.path().join("ws");
        for d in 0..20 {
            fs::create_dir_all(workspace.join(format!("d{d}"))).expect("dir");
        }
        for i in 0..2000u64 {
            let path = workspace.join(format!("d{}/f{}.bin", i % 20, i));
            fs::write(path, content(i + iter as u64 * 100_000, 64 * 1024)).expect("write");
        }
        let vault = Vault::create(&temp.path().join("vault")).expect("vault");
        // Let mtimes age past the racy window, as they would for a real watcher.
        std::thread::sleep(Duration::from_millis(1300));
        let snap = checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint");
        for i in 0..modified {
            let path = workspace.join(format!("d{}/f{}.bin", i % 20, i));
            fs::write(path, content(999_999 + i, 64 * 1024)).expect("modify");
        }
        std::thread::sleep(Duration::from_millis(1300));

        let t = Instant::now();
        let preview = preview_restore(&vault, snap, &workspace, false).expect("preview");
        let p = t.elapsed();
        assert_eq!(preview.changes.len() as u64, modified);

        let t = Instant::now();
        let report = restore_in_place(&vault, snap, &workspace, false).expect("restore");
        let r = t.elapsed();
        assert!(report.restored.len() as u64 >= modified);
        println!("iter {iter}: preview {:?}  restore {:?}", p, r);
        previews.push(p);
        restores.push(r);
    }
    previews.sort();
    restores.sort();
    println!(
        "MEDIAN preview {:?}  restore {:?}",
        previews[previews.len() / 2],
        restores[restores.len() / 2]
    );
}
