---
architecture: ../../../flash.architecture.json
node-id: engine
id: "engine"
title: "flash-engine"
---

# flash-engine

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>engine</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>flash-engine</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Library linked into the binary: scan, checkpoint, restore, watch, garbage collection. Writers take a per-vault lock.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>service</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
```mermaid
graph TD;
engine["flash-engine"]:::highlight;
flash["Flash"] -- Composed Of --> engine["flash-engine"];
git-guard["Git guard"] -- Connects --> engine["flash-engine"];
hook-handler["flash hook"] -- Connects --> engine["flash-engine"];
shims["rm and mv shims"] -- Connects --> engine["flash-engine"];
cli["CLI commands"] -- Connects --> engine["flash-engine"];
daemon["Daemon"] -- Connects --> engine["flash-engine"];
engine["flash-engine"] -- Connects --> project["Project files"];
engine["flash-engine"] -- Connects --> vault["Project vaults"];
engine["flash-engine"] -- Connects --> home-copies["Outside-project copies"];
classDef highlight fill:#f2bbae;
```

## Controls
### Restore Saves State First

In-place restore is recoverable.

<div class="table-container">
    <table>
        <thead>
        <tr>
            <th>Key</th>
            <th>Value</th>
        </tr>
        </thead>
        <tbody>
        <tr>
            <td><b>Restore Saves State First</b></td>
            <td>
                <table class="nested-table">
                        <tbody>
                        <tr>
                            <td><b>Requirement Url</b></td>
                            <td>
                                calm/controls/restore-saves-state-first.requirement.json
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Control Id</b></td>
                            <td>
                                restore-saves-state-first
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Name</b></td>
                            <td>
                                Restore saves the current state first
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Description</b></td>
                            <td>
                                An in-place restore commits a pre-restore snapshot, and verifies the objects it will write before changing anything.
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Pre Restore Snapshot</b></td>
                            <td>
                                committed-before-writing
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Object Verification</b></td>
                            <td>
                                before-writing
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Tests</b></td>
                            <td>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-engine/tests/restore.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                s5_pre_restore_state_can_be_restored
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-engine/tests/restore.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                s4_corrupted_object_stops_restore_before_writing
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-engine/tests/restore.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                restore_verifies_the_blobs_it_will_write_before_changing_anything
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                            </td>
                        </tr>
                        </tbody>
                    </table>
            </td>
        </tr>
        </tbody>
    </table>
</div>


## Metadata
<div class="table-container">
    <table>
        <thead>
        <tr>
            <th>Key</th>
            <th>Value</th>
        </tr>
        </thead>
        <tbody>
        <tr>
            <th>Source</th>
            <td>crates/flash-engine/src/lib.rs, crates/flash-engine/src/checkpoint.rs, crates/flash-engine/src/restore.rs, crates/flash-engine/src/vault/gc.rs</td>
        </tr>
        </tbody>
    </table>
</div>
