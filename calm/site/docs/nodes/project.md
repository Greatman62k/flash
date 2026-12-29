---
architecture: ../../../flash.architecture.json
node-id: project
id: "project"
title: "Project files"
---

# Project files

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>project</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Project files</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Working tree and .git, including uncommitted and ignored files.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>data-asset</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
```mermaid
graph TD;
project["Project files"]:::highlight;
developer["Developer"] -- Interacts --> project["Project files"];
coding-agent["Coding agent"] -- Interacts --> project["Project files"];
engine["flash-engine"] -- Connects --> project["Project files"];
real-git["Real Git"] -- Connects --> project["Project files"];
classDef highlight fill:#f2bbae;
```

## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
