---
architecture: ../../../flash.architecture.json
node-id: developer
id: "developer"
title: "Developer"
---

# Developer

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>developer</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Developer</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Runs Git, Flash commands and recovers work.</td>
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
developer["Developer"]:::highlight;
developer["Developer"] -- Interacts --> git-guard["Git guard"];
developer["Developer"] -- Interacts --> cli["CLI commands"];
developer["Developer"] -- Interacts --> shims["rm and mv shims"];
developer["Developer"] -- Interacts --> project["Project files"];
classDef highlight fill:#f2bbae;
```

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
