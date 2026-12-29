---
architecture: ../../../flash.architecture.json
node-id: agent-adapters
id: "agent-adapters"
title: "Agent adapters"
---

# Agent adapters

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>agent-adapters</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Agent adapters</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Per-agent config install and payload parsing for hooks and plugins.</td>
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
agent-adapters["Agent adapters"]:::highlight;
flash["Flash"] -- Composed Of --> agent-adapters["Agent adapters"];
hook-handler["flash hook"] -- Connects --> agent-adapters["Agent adapters"];
cli["CLI commands"] -- Connects --> agent-adapters["Agent adapters"];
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
            <td>crates/flash-cli/src/agent_hooks.rs, crates/flash-cli/src/agent_hooks/adapters.rs, crates/flash-cli/src/agent_hooks/plugins.rs</td>
        </tr>
        </tbody>
    </table>
</div>
