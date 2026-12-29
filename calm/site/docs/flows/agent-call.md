---
architecture: ../../../flash.architecture.json
flow-id: agent-call
id: "agent-call"
title: "Agent hook call"
---

# Agent hook call

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>agent-call</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Agent hook call</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Save before an agent&#x27;s command or edit.</td>
        </tr>
        </tbody>
    </table>
</div>

## Sequence Diagram
```mermaid
sequenceDiagram
    flash hook ->> Agent adapters: Parse payload
    flash hook ->> Git guard: Check Git invocations
    flash hook ->> flash-engine: Save affected projects
    flash-engine ->> Project vaults: Commit guard snapshot
```



## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
