---
architecture: ../../../flash.architecture.json
node-id: daemon
id: "daemon"
title: "Daemon"
---

# Daemon

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>daemon</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Daemon</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>One instance per Flash home. Watches enrolled projects, refreshes tracked files, runs hourly-scheduled cleanup, finishes first backups, writes a heartbeat and raises alerts.</td>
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
daemon["Daemon"]:::highlight;
flash["Flash"] -- Composed Of --> daemon["Daemon"];
service-manager["systemd or launchd"] -- Connects --> daemon["Daemon"];
daemon["Daemon"] -- Connects --> engine["flash-engine"];
daemon["Daemon"] -- Connects --> state["Flash home state"];
daemon["Daemon"] -- Connects --> real-git["Real Git"];
daemon["Daemon"] -- Connects --> os-alerts["Notifications and system log"];
daemon["Daemon"] -- Connects --> registry["Home registration"];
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
            <td>crates/flash-cli/src/commands/daemon.rs, crates/flash-cli/src/alerts.rs, crates/flash-cli/src/backfill.rs, crates/flash-engine/src/watch.rs</td>
        </tr>
        </tbody>
    </table>
</div>
