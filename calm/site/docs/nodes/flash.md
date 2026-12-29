---
architecture: ../../../flash.architecture.json
node-id: flash
id: "flash"
title: "Flash"
---

# Flash

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>flash</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Flash</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>One binary. argv[0] picks the role: git &#x3D; guard, rm or mv &#x3D; shim, otherwise CLI (which includes hook and daemon).</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>system</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
```mermaid
graph TD;
flash["Flash"]:::highlight;
flash["Flash"] -- Composed Of --> git-guard["Git guard"];
flash["Flash"] -- Composed Of --> hook-handler["flash hook"];
flash["Flash"] -- Composed Of --> agent-adapters["Agent adapters"];
flash["Flash"] -- Composed Of --> shims["rm and mv shims"];
flash["Flash"] -- Composed Of --> cli["CLI commands"];
flash["Flash"] -- Composed Of --> daemon["Daemon"];
flash["Flash"] -- Composed Of --> engine["flash-engine"];
flash["Flash"] -- Composed Of --> vault["Project vaults"];
flash["Flash"] -- Composed Of --> home-copies["Outside-project copies"];
flash["Flash"] -- Composed Of --> state["Flash home state"];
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
            <td>crates/flash-cli/src/lib.rs</td>
        </tr>
        </tbody>
    </table>
</div>
