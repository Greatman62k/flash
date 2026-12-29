---
architecture: ../../../flash.architecture.json
node-id: service-manager
id: "service-manager"
title: "systemd or launchd"
---

# systemd or launchd

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>service-manager</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>systemd or launchd</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Starts and restarts the daemon.</td>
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
service-manager["systemd or launchd"]:::highlight;
cli["CLI commands"] -- Connects --> service-manager["systemd or launchd"];
service-manager["systemd or launchd"] -- Connects --> daemon["Daemon"];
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
            <td>crates/flash-cli/src/service/systemd.rs, crates/flash-cli/src/service/launchd.rs</td>
        </tr>
        </tbody>
    </table>
</div>
