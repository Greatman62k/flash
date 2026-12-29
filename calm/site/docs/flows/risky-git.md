---
architecture: ../../../flash.architecture.json
flow-id: risky-git
id: "risky-git"
title: "Risky Git command"
---

# Risky Git command

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>risky-git</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Risky Git command</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Normal protected path through the wrapper. No daemon needed.</td>
        </tr>
        </tbody>
    </table>
</div>

## Sequence Diagram
```mermaid
sequenceDiagram
    Git guard ->> Home registration: Find home
    Git guard ->> Flash home state: Read the real Git path
    Git guard ->> Real Git: Resolve config and aliases
    Git guard ->> flash-engine: Request checkpoint
    Project files -->> flash-engine: Read files
    flash-engine ->> Project vaults: Save under the vault lock
    Git guard ->> Real Git: Run the command
```



## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
