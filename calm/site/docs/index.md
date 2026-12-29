---
architecture: ../../flash.architecture.json
id: index
title: Welcome to CALM Documentation
sidebar_position: 1
slug: /
---

# Welcome to CALM Documentation

This documentation is generated from the **CALM Architecture-as-Code** model.

## High Level Architecture
```mermaid
---
config:
  theme: base
  themeVariables:
    fontFamily: -apple-system, BlinkMacSystemFont, 'Segoe WPC', 'Segoe UI', system-ui, 'Ubuntu', sans-serif
    darkMode: false
    fontSize: 14px
    edgeLabelBackground: '#d5d7e1'
    lineColor: '#000000'
---
%%{init: {"layout": "elk", "flowchart": {"htmlLabels": false}}}%%
flowchart TB
classDef boundary fill:#e1e4f0,stroke:#204485,stroke-dasharray: 5 4,stroke-width:1px,color:#000000;
classDef node fill:#eef1ff,stroke:#007dff,stroke-width:1px,color:#000000;
classDef iface fill:#f0f0f0,stroke:#b6b6b6,stroke-width:1px,font-size:10px,color:#000000;
classDef highlight fill:#fdf7ec,stroke:#f0c060,stroke-width:1px,color:#000000;

        subgraph flash["Flash"]
        direction TB
            agent-adapters["Agent adapters"]:::node
            cli["CLI commands"]:::node
            daemon["Daemon"]:::node
            state["Flash home state"]:::node
            hook-handler["flash hook"]:::node
            engine["flash-engine"]:::node
            git-guard["Git guard"]:::node
            home-copies["Outside-project copies"]:::node
            vault["Project vaults"]:::node
            shims["rm and mv shims"]:::node
        end
        class flash boundary

    coding-agent["Coding agent"]:::node
    developer["Developer"]:::node
    registry["Home registration"]:::node
    os-alerts["Notifications and system log"]:::node
    project["Project files"]:::node
    real-git["Real Git"]:::node
    service-manager["systemd or launchd"]:::node

    developer -->|"Works in the project."| git-guard
    developer -->|"Works in the project."| cli
    developer -->|"Works in the project."| shims
    developer -->|"Works in the project."| project
    coding-agent -->|"Runs tools and edits files."| git-guard
    coding-agent -->|"Runs tools and edits files."| hook-handler
    coding-agent -->|"Runs tools and edits files."| shims
    coding-agent -->|"Runs tools and edits files."| project
    git-guard -->|"Checkpoint; two vaults for a linked worktree"| engine
    git-guard -->|"Probe config and run the command"| real-git
    git-guard -->|"Find the trusted home"| registry
    git-guard -->|"Read real Git path, markers and heartbeat; record events"| state
    hook-handler -->|"Parse payload, format allow or deny"| agent-adapters
    hook-handler -->|"Apply Git rules to commands in a shell line"| git-guard
    hook-handler -->|"Save before non-read-only calls; copy outside files"| engine
    hook-handler -->|"Find the trusted home"| registry
    hook-handler -->|"Read markers; record events"| state
    shims -->|"Checkpoint before rm or mv"| engine
    shims -->|"Find the home"| registry
    cli -->|"Checkpoint, history, preview, restore"| engine
    cli -->|"Install and check hooks"| agent-adapters
    cli -->|"Register the home during setup"| registry
    cli -->|"Write markers and events"| state
    cli -->|"Install and restart the service"| service-manager
    service-manager -->|"Run flash daemon"| daemon
    daemon -->|"Watch, save, collect garbage"| engine
    daemon -->|"Read projects, markers, events; write heartbeat"| state
    daemon -->|"List tracked files"| real-git
    daemon -->|"Raise alerts"| os-alerts
    engine -->|"Read for snapshots; write on restore"| project
    engine -->|"Store and verify snapshots"| vault
    engine -->|"Store copies"| home-copies
    real-git -->|"Change files and refs"| project
    git-guard -->|"Copy recorded events to the system log"| os-alerts
    hook-handler -->|"Copy recorded events to the system log"| os-alerts
    shims -->|"Copy recorded events to the system log"| os-alerts
    cli -->|"Copy recorded events to the system log"| os-alerts
    shims -->|"Record unprotected runs"| state
    cli -->|"Diagnose Git setup; put branches back on a linked-worktree undo"| real-git
    hook-handler -->|"Resolve config and aliases, find the project"| real-git
    daemon -->|"Find the trusted home"| registry



```

## Nodes
- [Developer](nodes/developer.md)
- [Coding agent](nodes/coding-agent.md)
- [Flash](nodes/flash.md)
- [Git guard](nodes/git-guard.md)
- [flash hook](nodes/hook-handler.md)
- [Agent adapters](nodes/agent-adapters.md)
- [rm and mv shims](nodes/shims.md)
- [CLI commands](nodes/cli.md)
- [Daemon](nodes/daemon.md)
- [flash-engine](nodes/engine.md)
- [Project vaults](nodes/vault.md)
- [Outside-project copies](nodes/home-copies.md)
- [Flash home state](nodes/state.md)
- [Home registration](nodes/registry.md)
- [Project files](nodes/project.md)
- [Real Git](nodes/real-git.md)
- [systemd or launchd](nodes/service-manager.md)
- [Notifications and system log](nodes/os-alerts.md)

## Relationships
- [Flash Parts](relationships/flash-parts.md)
- [Developer Uses](relationships/developer-uses.md)
- [Coding Agent Uses](relationships/coding-agent-uses.md)
- [Git Guard  Engine](relationships/git-guard--engine.md)
- [Git Guard  Real Git](relationships/git-guard--real-git.md)
- [Git Guard  Registry](relationships/git-guard--registry.md)
- [Git Guard  State](relationships/git-guard--state.md)
- [Hook Handler  Agent Adapters](relationships/hook-handler--agent-adapters.md)
- [Hook Handler  Git Guard](relationships/hook-handler--git-guard.md)
- [Hook Handler  Engine](relationships/hook-handler--engine.md)
- [Hook Handler  Registry](relationships/hook-handler--registry.md)
- [Hook Handler  State](relationships/hook-handler--state.md)
- [Shims  Engine](relationships/shims--engine.md)
- [Shims  Registry](relationships/shims--registry.md)
- [Cli  Engine](relationships/cli--engine.md)
- [Cli  Agent Adapters](relationships/cli--agent-adapters.md)
- [Cli  Registry](relationships/cli--registry.md)
- [Cli  State](relationships/cli--state.md)
- [Cli  Service Manager](relationships/cli--service-manager.md)
- [Service Manager  Daemon](relationships/service-manager--daemon.md)
- [Daemon  Engine](relationships/daemon--engine.md)
- [Daemon  State](relationships/daemon--state.md)
- [Daemon  Real Git](relationships/daemon--real-git.md)
- [Daemon  Os Alerts](relationships/daemon--os-alerts.md)
- [Engine  Project](relationships/engine--project.md)
- [Engine  Vault](relationships/engine--vault.md)
- [Engine  Home Copies](relationships/engine--home-copies.md)
- [Real Git  Project](relationships/real-git--project.md)
- [Git Guard  Os Alerts](relationships/git-guard--os-alerts.md)
- [Hook Handler  Os Alerts](relationships/hook-handler--os-alerts.md)
- [Shims  Os Alerts](relationships/shims--os-alerts.md)
- [Cli  Os Alerts](relationships/cli--os-alerts.md)
- [Shims  State](relationships/shims--state.md)
- [Cli  Real Git](relationships/cli--real-git.md)
- [Hook Handler  Real Git](relationships/hook-handler--real-git.md)
- [Daemon  Registry](relationships/daemon--registry.md)

## Flows
- [Risky Git command](flows/risky-git.md)
- [Agent hook call](flows/agent-call.md)
- [rm or mv under flash run](flows/shim.md)
- [Background save](flows/timeline.md)
- [In-place restore or undo](flows/restore.md)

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
            <th>Traced At Commit</th>
            <td>9eadaef</td>
        </tr>
        </tbody>
    </table>
</div>

## ADRs
_No ADRs defined._
