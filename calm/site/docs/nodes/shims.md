---
architecture: ../../../flash.architecture.json
node-id: shims
id: "shims"
title: "rm and mv shims"
---

# rm and mv shims

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>shims</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>rm and mv shims</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Under flash run only. Checkpoint, then run the real tool; block if the save fails. With protection off, record the run and proceed. rm also copies files that are in no project.</td>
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
shims["rm and mv shims"]:::highlight;
flash["Flash"] -- Composed Of --> shims["rm and mv shims"];
developer["Developer"] -- Interacts --> shims["rm and mv shims"];
coding-agent["Coding agent"] -- Interacts --> shims["rm and mv shims"];
shims["rm and mv shims"] -- Connects --> engine["flash-engine"];
shims["rm and mv shims"] -- Connects --> registry["Home registration"];
shims["rm and mv shims"] -- Connects --> os-alerts["Notifications and system log"];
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
            <td>crates/flash-cli/src/shim.rs, crates/flash-cli/src/commands/run.rs, crates/flash-cli/src/shim/outside.rs</td>
        </tr>
        </tbody>
    </table>
</div>
