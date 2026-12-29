---
architecture: ../../../flash.architecture.json
relationship-id: daemon--state
id: "daemon--state"
title: "Daemon  State"
---

# Daemon  State

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>daemon--state</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Read projects, markers, events; write heartbeat</td>
        </tr>
        </tbody>
    </table>
</div>

## Related Nodes
```mermaid
graph TD;
daemon["Daemon"] -- Connects --> state["Flash home state"];
classDef highlight fill:#f2bbae;
```

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
