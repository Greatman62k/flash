---
architecture: ../../../flash.architecture.json
relationship-id: hook-handler--os-alerts
id: "hook-handler--os-alerts"
title: "Hook Handler  Os Alerts"
---

# Hook Handler  Os Alerts

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>hook-handler--os-alerts</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Copy recorded events to the system log</td>
        </tr>
        </tbody>
    </table>
</div>

## Related Nodes
```mermaid
graph TD;
hook-handler["flash hook"] -- Connects --> os-alerts["Notifications and system log"];
classDef highlight fill:#f2bbae;
```

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
