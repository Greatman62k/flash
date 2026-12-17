# Decisions

- `clap` (derive): defines the `flash` CLI and renders consistent help, version, and usage errors.
- `blake3`: content-addressed object ids and canonical tree hashing.
- `thiserror`: typed engine errors with actionable messages.
- Tree encoding v1: `FLASHTREE` magic, version byte, big-endian u32 counts and name lengths, entries sorted by raw name bytes, one kind byte, and a 32-byte object id; tree ids hash the canonical encoding with BLAKE3.
- `reflink-copy`: clone workspace files into the vault when supported, with a copy fallback.
- `rustix`: safe macOS `F_FULLFSYNC` without `unsafe` code.
- `tempfile` (dev): isolated per-test vault directories.
- `anyhow` (CLI only): concise user-facing guard and command error context.
- `directories`: platform data directory for `FLASH_HOME`.
- `notify`: cross-platform filesystem events for the timeline watcher.
- `notify` 9 exposes dropped-event rescans via `Event::need_rescan()` on Linux and macOS; the watcher treats them as a full rescan.
- Vault metadata stores `WORKSPACE` (0600) for daemon discovery and `WATCHER` (0600) for cross-process status heartbeats and errors.
- The 2 GiB free-space floor is checked before checkpoints and auto-enrollment; status reports low disk as not protected.
- CI uses `macos-15-intel` because GitHub's macOS arm64 runners were capacity-queued; Linux and Intel macOS still cover both supported platforms.
- `flash allow-once` writes a private per-project `ALLOW_ONCE` marker only from an interactive terminal. The guard consumes the marker only after a guarded command's checkpoint fails, so one approval lets exactly one blocked command run; markers expire after 5 minutes.
- `flash log <path>` lists each distinct file version or deletion with the snapshot that introduced it, newest first; directory paths expand to their files.
- `flash restore --at TIME` accepts Unix seconds, Unix milliseconds (values >= 100000000000), or UTC `YYYY-MM-DD[ T]HH:MM[:SS][Z]`, and picks the newest snapshot at or before that time. Restore paths are workspace-relative; `--exact` removal is limited to the filtered paths, in-place is the default when `--to` is omitted, and filtered restores verify only the blobs they need.
- Timeline snapshots leave out regular files larger than `WatchConfig::max_timeline_bytes` (default 256 MiB); their relative paths are stored in the private `WATCHER` status file (hex-encoded for non-UTF-8 paths) and listed by `flash status`. Manual and guard checkpoints still capture every file.
