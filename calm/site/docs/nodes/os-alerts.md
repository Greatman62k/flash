---
architecture: ../../../flash.architecture.json
node-id: os-alerts
id: "os-alerts"
title: "Notifications and system log"
---

# Notifications and system log

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>os-alerts</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Notifications and system log</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>notify-send or osascript, and logger.</td>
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
os-alerts["Notifications and system log"]:::highlight;
daemon["Daemon"] -- Connects --> os-alerts["Notifications and system log"];
git-guard["Git guard"] -- Connects --> os-alerts["Notifications and system log"];
hook-handler["flash hook"] -- Connects --> os-alerts["Notifications and system log"];
shims["rm and mv shims"] -- Connects --> os-alerts["Notifications and system log"];
cli["CLI commands"] -- Connects --> os-alerts["Notifications and system log"];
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
            <td>crates/flash-cli/src/notify.rs, crates/flash-cli/src/syslog.rs</td>
        </tr>
        </tbody>
    </table>
</div>
