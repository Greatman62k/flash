---
architecture: ../../../flash.architecture.json
relationship-id: service-manager--daemon
id: "service-manager--daemon"
title: "Service Manager  Daemon"
---

# Service Manager  Daemon

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>service-manager--daemon</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Run flash daemon</td>
        </tr>
        </tbody>
    </table>
</div>

## Related Nodes
```mermaid
graph TD;
service-manager["systemd or launchd"] -- Connects --> daemon["Daemon"];
classDef highlight fill:#f2bbae;
```

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
