---
architecture: ../../../flash.architecture.json
relationship-id: developer-uses
id: "developer-uses"
title: "Developer Uses"
---

# Developer Uses

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>developer-uses</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Works in the project.</td>
        </tr>
        </tbody>
    </table>
</div>

## Related Nodes
```mermaid
graph TD;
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
