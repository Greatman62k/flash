---
architecture: ../../../flash.architecture.json
relationship-id: flash-parts
id: "flash-parts"
title: "Flash Parts"
---

# Flash Parts

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>flash-parts</td>
        </tr>
        </tbody>
    </table>
</div>

## Related Nodes
```mermaid
graph TD;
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
<p class="empty-message">No metadata defined.</p>
