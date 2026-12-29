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
                                With protection on, a risky Git command reaching the Flash guard runs only after its guard snapshot is committed. If the guard would block it, a person at a terminal can allow one blocked command to run with no checkpoint.
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Protected State</b></td>
                            <td>
                                on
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
                                                next-blocked-guarded-command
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
                                            <td><b>Expires</b></td>
                                            <td>
                                                true
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Expires In Ms</b></td>
                                            <td>
                                                300000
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
                                        </tbody>
                                    </table>
                            </td>
                        </tr>
                        <tr>
                            <td><b>Outside Scope</b></td>
                            <td>
                                protection-off,
                                git-init-outside-any-repository,
                                git-not-reaching-the-guard
                            </td>
                        </tr>
                        <tr>
                            <td><b>Tests</b></td>
                            <td>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/guard.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                s6_vault_write_failure_blocks_guarded_command
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/guard.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                s6_unstable_file_blocks_guarded_command
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/guard.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                s6_unreadable_file_blocks_guarded_command
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/guard.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                s6_git_lock_blocks_after_timeout
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/allow_once.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                allow_once_is_consumed_by_one_blocked_guarded_command
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/allow_once.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                allow_once_marker_is_one_time_and_expires
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/allow_once.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                allow_once_bypasses_linked_worktree_block
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/status_bypass.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                unguarded_reset_hard_warns_after_the_protected_line
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                            </td>
                        </tr>
                        </tbody>
                    </table>
            </td>
        </tr>
        </tbody>
    </table>
</div>

### Guard Uses Registered Home

FLASH_HOME cannot redirect or disable the guard.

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
            <td><b>Guard Uses Registered Home</b></td>
            <td>
                <table class="nested-table">
                        <tbody>
                        <tr>
                            <td><b>Requirement Url</b></td>
                            <td>
                                calm/controls/guard-uses-registered-home.requirement.json
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Control Id</b></td>
                            <td>
                                guard-uses-registered-home
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Name</b></td>
                            <td>
                                Environment cannot redirect the guard
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Description</b></td>
                            <td>
                                Once setup has registered a Flash home, FLASH_HOME cannot redirect checkpoints or switch protection off.
                                    </td>
                        </tr>
                        <tr>
                            <td><b>After Setup</b></td>
                            <td>
                                registered-home-is-authoritative
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Malformed Registration</b></td>
                            <td>
                                block
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Tests</b></td>
                            <td>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/home_trust.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                fake_home_with_only_real_git_still_checkpoints_into_the_registered_home
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/home_trust.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                disabled_marker_in_a_fake_home_cannot_switch_protection_off
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/home_trust.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                a_malformed_pointer_file_blocks_the_command
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/home_trust.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                the_rm_shim_checkpoints_into_the_registered_home_under_a_fake_home
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/protection_events.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                a_removed_registration_blocks_instead_of_following_flash_home
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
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
