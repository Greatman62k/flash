---
architecture: ../../../flash.architecture.json
node-id: vault
id: "vault"
title: "Project vaults"
---

# Project vaults

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>vault</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Project vaults</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Content-addressed snapshots, one vault per project. Snapshot kinds include guard, auto and manual.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>database</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
```mermaid
graph TD;
vault["Project vaults"]:::highlight;
flash["Flash"] -- Composed Of --> vault["Project vaults"];
engine["flash-engine"] -- Connects --> vault["Project vaults"];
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
            <td>crates/flash-engine/src/vault/objects.rs</td>
        </tr>
        </tbody>
    </table>
</div>
