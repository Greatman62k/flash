---
architecture: ../../../flash.architecture.json
flow-id: shim
id: "shim"
title: "rm or mv under flash run"
---

# rm or mv under flash run

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>shim</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>rm or mv under flash run</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Checkpoint before deleting or moving.</td>
        </tr>
        </tbody>
    </table>
</div>

## Sequence Diagram
```mermaid
sequenceDiagram
    rm and mv shims ->> Home registration: Find home
    rm and mv shims ->> flash-engine: Request checkpoint
    flash-engine ->> Project vaults: Commit guard snapshot
```



## Controls
_No controls defined._

## Metadata
<p class="empty-message">No metadata defined.</p>
