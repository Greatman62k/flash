---
architecture: ../../../flash.architecture.json
relationship-id: coding-agent-uses
id: "coding-agent-uses"
title: "Coding Agent Uses"
---

# Coding Agent Uses

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>coding-agent-uses</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Runs tools and edits files.</td>
        </tr>
        </tbody>
    </table>
</div>

## Related Nodes
```mermaid
graph TD;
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
