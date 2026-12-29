---
architecture: ../../../flash.architecture.json
node-id: cli
id: "cli"
title: "CLI commands"
---

# CLI commands

## Details
<div class="table-container">
    <table>
        <tbody>
        <tr>
            <th>Unique Id</th>
            <td>cli</td>
        </tr>
        <tr>
            <th>Name</th>
            <td>CLI commands</td>
        </tr>
        <tr>
            <th>Description</th>
            <td>setup, on, off, checkpoint, log, restore, undo, status, doctor, uninstall.</td>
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
cli["CLI commands"]:::highlight;
flash["Flash"] -- Composed Of --> cli["CLI commands"];
developer["Developer"] -- Interacts --> cli["CLI commands"];
cli["CLI commands"] -- Connects --> engine["flash-engine"];
cli["CLI commands"] -- Connects --> agent-adapters["Agent adapters"];
cli["CLI commands"] -- Connects --> registry["Home registration"];
cli["CLI commands"] -- Connects --> state["Flash home state"];
cli["CLI commands"] -- Connects --> service-manager["systemd or launchd"];
cli["CLI commands"] -- Connects --> os-alerts["Notifications and system log"];
cli["CLI commands"] -- Connects --> real-git["Real Git"];
classDef highlight fill:#f2bbae;
```

## Controls
### Weakening Protection Needs A Person

Off and allow-once need a person.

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
            <td><b>Weakening Protection Needs A Person</b></td>
            <td>
                <table class="nested-table">
                        <tbody>
                        <tr>
                            <td><b>Requirement Url</b></td>
                            <td>
                                calm/controls/weakening-protection-needs-a-person.requirement.json
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Control Id</b></td>
                            <td>
                                weakening-protection-needs-a-person
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Name</b></td>
                            <td>
                                Turning protection off needs a person
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Description</b></td>
                            <td>
                                flash off and flash allow-once ask a person at a terminal, are refused inside a detected agent session, and record the approval first. This is not a boundary against a process running as the same user.
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Commands</b></td>
                            <td>
                                off,
                                allow-once
                            </td>
                        </tr>
                        <tr>
                            <td><b>Requires Person At Terminal</b></td>
                            <td>
                                true
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Refused In Detected Agent Session</b></td>
                            <td>
                                true
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Logged Before Effect</b></td>
                            <td>
                                true
                                    </td>
                        </tr>
                        <tr>
                            <td><b>Same User Security Boundary</b></td>
                            <td>
                                false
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
                                                crates/flash-cli/tests/protection_events.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                off_without_a_terminal_is_refused_and_changes_nothing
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
                                                off_refuses_when_the_event_cannot_be_recorded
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
                                                allow_once_needs_a_person_and_its_use_is_logged
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/agent_terminal.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                off_is_refused_inside_an_agent_session_even_with_a_terminal
                                                    </td>
                                        </tr>
                                        </tbody>
                                    </table>
                                <table class="nested-table">
                                        <tbody>
                                        <tr>
                                            <td><b>File</b></td>
                                            <td>
                                                crates/flash-cli/tests/agent_terminal.rs
                                                    </td>
                                        </tr>
                                        <tr>
                                            <td><b>Name</b></td>
                                            <td>
                                                allow_once_is_refused_inside_an_agent_session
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
            <td>crates/flash-cli/src/commands/mod.rs, crates/flash-cli/src/setup.rs</td>
        </tr>
        </tbody>
    </table>
</div>
