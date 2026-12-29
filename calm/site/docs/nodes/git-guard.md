---
architecture: ../../../flash.architecture.json
node-id: git-guard
id: "git-guard"
title: "Git guard"
---

# Git guard

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>git-guard</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>Git guard</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>Resolves aliases, classifies the command and checks for Git hooks. Safe commands pass through. Risky ones are checkpointed; on failure the command is blocked unless a one-time allow is set. With protection off, it records the run and proceeds. May auto-enroll a project.</td>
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
git-guard["Git guard"]:::highlight;
flash["Flash"] -- Composed Of --> git-guard["Git guard"];
developer["Developer"] -- Interacts --> git-guard["Git guard"];
coding-agent["Coding agent"] -- Interacts --> git-guard["Git guard"];
git-guard["Git guard"] -- Connects --> engine["flash-engine"];
git-guard["Git guard"] -- Connects --> real-git["Real Git"];
git-guard["Git guard"] -- Connects --> registry["Home registration"];
git-guard["Git guard"] -- Connects --> state["Flash home state"];
hook-handler["flash hook"] -- Connects --> git-guard["Git guard"];
git-guard["Git guard"] -- Connects --> os-alerts["Notifications and system log"];
classDef highlight fill:#f2bbae;
```

## Controls
### Checkpoint Before Risky Git

A risky Git command that reaches the guard with protection on runs only after a guard snapshot is committed. If checkpointing fails, the command is blocked unless a person approved flash allow-once; that approval lets the next Git command whose checkpoint fails run without a checkpoint, once.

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
            <td><b>Checkpoint Before Risky Git</b></td>
            <td>
                <table class="nested-table">
                        <tbody>
                        <tr>
                            <td><b>Requirement Url</b></td>
                            <td>
                                calm/controls/checkpoint-before-risky-git.requirement.json
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Control Id</b></td>
                            <td>
                                checkpoint-before-risky-git
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Name</b></td>
                            <td>
                                Checkpoint before risky Git commands
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Description</b></td>
                            <td>
                                Protected Git commands are checkpointed before Flash invokes the system Git binary. If checkpointing fails, the command is blocked unless a person explicitly approved flash allow-once.
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Protected State</b></td>
                            <td>
                                on
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Precondition</b></td>
                            <td>
                                A risky Git command reaches the Flash guard while protection is on.
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Requirement</b></td>
                            <td>
                                A guard snapshot is committed before the real Git command starts.
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Failure Behavior</b></td>
                            <td>
                                block-unless-one-time-allow
                                    </td>
                        </tr>
                        <tr>
                            <td><b>One Time Allow</b></td>
                            <td>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>Requires Person At Terminal</b></td>
                                            <td>
                                                true
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Applies To</b></td>
                                            <td>
                                                next-git-command-whose-checkpoint-fails
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Checkpoint</b></td>
                                            <td>
                                                none
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Consumed On Use</b></td>
                                            <td>
                                                true
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Approval Logged Before Effect</b></td>
                                            <td>
                                                true
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Use Event</b></td>
                                            <td>
                                                best-effort
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Only After Checkpoint Failure</b></td>
                                            <td>
                                                true
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                            </td>
                        </tr>
                        <tr>
                            <td><b>Evidence</b></td>
                            <td>
                                crates/flash-cli/src/guard/run.rs,
                                crates/flash-cli/src/commands/allow_once.rs,
                                crates/flash-engine/src/checkpoint.rs,
                                crates/flash-cli/tests/guard.rs
                            </td>
                        </tr>
                        </tbody>
                    </table>
            </td>
        </tr>
        </tbody>
    </table>
</div>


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
            <td>crates/flash-cli/src/guard/run.rs, crates/flash-cli/src/guard/rules.rs, crates/flash-cli/src/guard/aliases.rs</td>
        </tr>
        </tbody>
    </table>
</div>
