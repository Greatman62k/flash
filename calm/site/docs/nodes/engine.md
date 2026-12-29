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
_No controls defined._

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
