---
architecture: ../../../flash.architecture.json
flow-id: restore
id: "restore"
title: "In-place restore or undo"
---

# In-place restore or undo

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>restore</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>In-place restore or undo</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>The current state is saved first, so a restore can be undone.</td>
        </tr>
        </tbody>
    </table>
</div>

## Sequence Diagram
```mermaid
sequenceDiagram
    CLI commands ->> flash-engine: Choose and preview snapshot
    Project files -->> flash-engine: Save the current state
    flash-engine ->> Project vaults: Commit and pin pre-restore snapshot
    flash-engine ->> Project files: Write restored files
```



## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
