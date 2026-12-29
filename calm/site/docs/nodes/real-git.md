---
architecture: ../../../flash.architecture.json
node-id: real-git
id: "real-git"
title: "Real Git"
---

# Real Git

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>real-git</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Real Git</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>The system Git binary.</td>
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
real-git["Real Git"]:::highlight;
git-guard["Git guard"] -- Connects --> real-git["Real Git"];
daemon["Daemon"] -- Connects --> real-git["Real Git"];
real-git["Real Git"] -- Connects --> project["Project files"];
cli["CLI commands"] -- Connects --> real-git["Real Git"];
hook-handler["flash hook"] -- Connects --> real-git["Real Git"];
classDef highlight fill:#f2bbae;
```

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
