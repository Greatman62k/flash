---
architecture: ../../../flash.architecture.json
node-id: cli
id: "cli"
title: "CLI commands"
---

# CLI commands

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>cli</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>CLI commands</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>setup, on, off, checkpoint, log, restore, undo, status, doctor, uninstall.</td>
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
cli["CLI commands"]:::highlight;
flash["Flash"] -- Composed Of --> cli["CLI commands"];
developer["Developer"] -- Interacts --> cli["CLI commands"];
cli["CLI commands"] -- Connects --> engine["flash-engine"];
cli["CLI commands"] -- Connects --> agent-adapters["Agent adapters"];
cli["CLI commands"] -- Connects --> registry["Home registration"];
cli["CLI commands"] -- Connects --> state["Flash home state"];
cli["CLI commands"] -- Connects --> service-manager["systemd or launchd"];
cli["CLI commands"] -- Connects --> os-alerts["Notifications and system log"];
cli["CLI commands"] -- Connects --> real-git["Real Git"];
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
            <td>crates/flash-cli/src/commands/mod.rs, crates/flash-cli/src/setup.rs</td>
        </tr>
        </tbody>
    </table>
</div>
