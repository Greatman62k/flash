---
architecture: ../../../flash.architecture.json
flow-id: timeline
id: "timeline"
title: "Background save"
---

# Background save

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>timeline</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Background save</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Runs after files change, so it cannot stop a change.</td>
        </tr>
        </tbody>
    </table>
</div>

## Sequence Diagram
```mermaid
sequenceDiagram
    Daemon ->> flash-engine: Watcher event
    Project files -->> flash-engine: Read changed files
    flash-engine ->> Project vaults: Commit auto snapshot if the tree differs
```



## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
