---
architecture: ../../../flash.architecture.json
node-id: coding-agent
id: "coding-agent"
title: "Coding agent"
---

# Coding agent

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>coding-agent</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Coding agent</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Runs shell commands and edits files; calls hooks or plugins that setup installed.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>actor</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
```mermaid
graph TD;
coding-agent["Coding agent"]:::highlight;
coding-agent["Coding agent"] -- Interacts --> git-guard["Git guard"];
coding-agent["Coding agent"] -- Interacts --> hook-handler["flash hook"];
coding-agent["Coding agent"] -- Interacts --> shims["rm and mv shims"];
coding-agent["Coding agent"] -- Interacts --> project["Project files"];
classDef highlight fill:#f2bbae;
```

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
