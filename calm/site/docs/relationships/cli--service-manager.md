---
architecture: ../../../flash.architecture.json
relationship-id: cli--service-manager
id: "cli--service-manager"
title: "Cli  Service Manager"
---

# Cli  Service Manager

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>cli--service-manager</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Install and restart the service</td>
        </tr>
        </tbody>
    </table>
</div>

## Related Nodes
```mermaid
graph TD;
cli["CLI commands"] -- Connects --> service-manager["systemd or launchd"];
classDef highlight fill:#f2bbae;
```

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
