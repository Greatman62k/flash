---
architecture: ../../../flash.architecture.json
node-id: home-copies
id: "home-copies"
title: "Outside-project copies"
---

# Outside-project copies

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>home-copies</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Outside-project copies</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Separate stores for files under the home folder and elsewhere; flash restore does not read them.</td>
        </tr>
        <tr>
            <th>Node Type</th>
            <td>database</td>
        </tr>
        </tbody>
    </table>
</div>

## Interfaces
<p class="empty-message">No interfaces defined.</p>

## Related Nodes
```mermaid
graph TD;
home-copies["Outside-project copies"]:::highlight;
flash["Flash"] -- Composed Of --> home-copies["Outside-project copies"];
engine["flash-engine"] -- Connects --> home-copies["Outside-project copies"];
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
            <td>crates/flash-cli/src/home_files.rs, crates/flash-engine/src/kept.rs</td>
        </tr>
        </tbody>
    </table>
</div>
