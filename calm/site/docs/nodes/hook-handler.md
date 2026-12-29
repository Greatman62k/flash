---
architecture: ../../../flash.architecture.json
node-id: hook-handler
id: "hook-handler"
title: "flash hook"
---

# flash hook

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>hook-handler</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>flash hook</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Runs in a worker process so a crash becomes a refusal. Reads the agent payload, refuses plain attempts to disable Flash, and saves affected projects before non-read-only commands and edits, Git or not. Also copies at-risk files outside projects.</td>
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
hook-handler["flash hook"]:::highlight;
flash["Flash"] -- Composed Of --> hook-handler["flash hook"];
coding-agent["Coding agent"] -- Interacts --> hook-handler["flash hook"];
hook-handler["flash hook"] -- Connects --> agent-adapters["Agent adapters"];
hook-handler["flash hook"] -- Connects --> git-guard["Git guard"];
hook-handler["flash hook"] -- Connects --> engine["flash-engine"];
hook-handler["flash hook"] -- Connects --> registry["Home registration"];
hook-handler["flash hook"] -- Connects --> state["Flash home state"];
hook-handler["flash hook"] -- Connects --> os-alerts["Notifications and system log"];
hook-handler["flash hook"] -- Connects --> real-git["Real Git"];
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
            <td>crates/flash-cli/src/commands/hook.rs, crates/flash-cli/src/commands/hook_worker.rs, crates/flash-cli/src/guard/hook/save.rs, crates/flash-cli/src/guard/hook/switch_off.rs, crates/flash-cli/src/commands/hook_home.rs</td>
        </tr>
        </tbody>
    </table>
</div>
