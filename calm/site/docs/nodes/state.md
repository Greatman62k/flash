---
architecture: ../../../flash.architecture.json
node-id: state
id: "state"
title: "Flash home state"
---

# Flash home state

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>state</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Flash home state</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>events.log, DISABLED and ALLOW_ONCE markers, real-git path, heartbeat, pair records, rescan and backfill marks. CLI and daemon coordinate through these files.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>data-asset</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
```mermaid
graph TD;
state["Flash home state"]:::highlight;
flash["Flash"] -- Composed Of --> state["Flash home state"];
git-guard["Git guard"] -- Connects --> state["Flash home state"];
hook-handler["flash hook"] -- Connects --> state["Flash home state"];
cli["CLI commands"] -- Connects --> state["Flash home state"];
daemon["Daemon"] -- Connects --> state["Flash home state"];
shims["rm and mv shims"] -- Connects --> state["Flash home state"];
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
            <td>crates/flash-cli/src/events.rs, crates/flash-cli/src/project.rs, crates/flash-cli/src/pair.rs</td>
        </tr>
        </tbody>
    </table>
</div>
