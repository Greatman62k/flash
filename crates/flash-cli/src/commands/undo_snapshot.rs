//! What `flash undo` tells the person about the snapshot it is about to
//! restore, and the check that the snapshot is not older than a period when
//! protection was switched off.
//!
//! Guarded commands run while protection is off take no snapshot, so the newest
//! guard snapshot can predate work that nothing saved. `flash on` marks the end
//! of such a period with a Baseline snapshot labelled [`AFTER_OFF_LABEL`]; a
//! guard snapshot with one of those newer than it is stale.

use anyhow::Result;
use flash_engine::{HistoryEntry, ObjectId, SnapshotKind, Vault, history};
use serde_json::{Map, Value, json};

use super::on::AFTER_OFF_LABEL;
use crate::time::{format_age_ms, format_utc_ms};

/// The snapshot `undo` would restore.
pub(super) struct GuardInfo {
    pub(super) id: ObjectId,
    pub(super) label: Option<String>,
    pub(super) time_ms: u64,
    pub(super) age_ms: u64,
}

impl GuardInfo {
    pub(super) fn read(vault: &Vault, id: ObjectId, now_ms: u64) -> Result<Self> {
        let snapshot = vault.read_snapshot(id)?;
        Ok(Self {
            id,
            label: snapshot.label,
            time_ms: snapshot.time_ms,
            age_ms: now_ms.saturating_sub(snapshot.time_ms),
        })
    }

    pub(super) fn label_text(&self) -> &str {
        self.label.as_deref().unwrap_or("guard")
    }

    /// `guard: git branch x (2026-12-19T10:00:00Z, 3m ago)`
    pub(super) fn summary(&self) -> String {
        format!(
            "{} ({}, {} ago)",
            self.label_text(),
            format_utc_ms(self.time_ms),
            format_age_ms(self.age_ms)
        )
    }

    /// Add the snapshot fields to a `--json` result object (additive).
    pub(super) fn add_to_json(&self, object: &mut Value) {
        let fields: Map<String, Value> = [
            ("snapshot_label".to_string(), json!(self.label)),
            ("snapshot_time_ms".to_string(), json!(self.time_ms)),
            (
                "snapshot_time".to_string(),
                json!(format_utc_ms(self.time_ms)),
            ),
            ("snapshot_age_ms".to_string(), json!(self.age_ms)),
        ]
        .into_iter()
        .collect();
        if let Value::Object(map) = object {
            map.extend(fields);
        }
    }
}

/// The newest "protection came back on" boundary saved after `guard`, if any.
/// Order in the history chain decides, not clocks. A snapshot that is not in
/// the chain has no boundary.
pub(super) fn unprotected_boundary(vault: &Vault, guard: ObjectId) -> Result<Option<HistoryEntry>> {
    Ok(history(vault)?
        .into_iter()
        .take_while(|entry| entry.id != guard)
        .find(|entry| {
            entry.snapshot.kind == SnapshotKind::Baseline
                && entry.snapshot.label.as_deref() == Some(AFTER_OFF_LABEL)
        }))
}

/// The refusal printed when `guard` predates `boundary` and `--force` is absent.
pub(super) fn stale_message(
    info: &GuardInfo,
    boundary: &HistoryEntry,
    now_ms: u64,
    interactive: bool,
) -> String {
    let next = if interactive {
        format!(
            "Run `flash undo --force` to restore it anyway, or `flash restore {}` for the same snapshot (see `flash log`)",
            info.id
        )
    } else {
        format!(
            "ask the user whether to discard that unsnapshotted work; do not force this undo unattended. The same snapshot can be restored explicitly with `flash restore {}` after they decide (see `flash log`)",
            info.id
        )
    };
    format!(
        "protection was switched off after {} and back on at {} ({} ago); guarded commands run in between took no snapshot, so undoing this would also throw away that work. {next}",
        info.summary(),
        format_utc_ms(boundary.snapshot.time_ms),
        format_age_ms(now_ms.saturating_sub(boundary.snapshot.time_ms)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stale_case() -> (GuardInfo, HistoryEntry) {
        let snapshot_id = ObjectId::from_bytes([2; 32]);
        let info = GuardInfo {
            id: ObjectId::from_bytes([1; 32]),
            label: Some("guard: git reset --hard".to_string()),
            time_ms: 1_000,
            age_ms: 2_000,
        };
        let boundary = HistoryEntry {
            id: snapshot_id,
            snapshot: flash_engine::Snapshot {
                root: ObjectId::from_bytes([3; 32]),
                parent: Some(info.id),
                time_ms: 2_000,
                kind: SnapshotKind::Baseline,
                label: Some(AFTER_OFF_LABEL.to_string()),
            },
        };
        (info, boundary)
    }

    #[test]
    fn stale_undo_offers_force_to_a_person_but_not_to_an_agent() {
        let (info, boundary) = stale_case();
        let person = stale_message(&info, &boundary, 3_000, true);
        assert!(person.contains("flash undo --force"), "{person}");

        let agent = stale_message(&info, &boundary, 3_000, false);
        assert!(agent.contains("ask the user"), "{agent}");
        assert!(!agent.contains("flash undo --force"), "{agent}");
        assert!(
            agent.contains(&format!("flash restore {}", info.id)),
            "{agent}"
        );
    }
}
