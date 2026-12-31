# Repository tree

Generated with `python3 scripts/build-repo-tree.py` from Git-tracked files.
Generated CALM site files and build output are omitted.

```text
flash/
├── .github/
│   └── workflows/
│       ├── ci.yml
│       └── release.yml
├── calm/
│   ├── controls/
│   │   ├── checkpoint-before-risky-git.config.json
│   │   ├── checkpoint-before-risky-git.requirement.json
│   │   ├── guard-uses-registered-home.config.json
│   │   ├── guard-uses-registered-home.requirement.json
│   │   ├── restore-saves-state-first.config.json
│   │   ├── restore-saves-state-first.requirement.json
│   │   ├── weakening-protection-needs-a-person.config.json
│   │   └── weakening-protection-needs-a-person.requirement.json
│   ├── check_control_tests.py
│   ├── flash.architecture.json
│   ├── README.md
│   └── url-to-local-file-mapping.json
├── crates/
│   ├── flash-cli/
│   │   ├── src/
│   │   │   ├── agent_hooks/
│   │   │   │   ├── adapters.rs
│   │   │   │   ├── agents.rs
│   │   │   │   ├── amp_payload.rs
│   │   │   │   ├── amp_plugin.ts
│   │   │   │   ├── antigravity.rs
│   │   │   │   ├── antigravity_payload.rs
│   │   │   │   ├── claude_settings.rs
│   │   │   │   ├── claude_settings_tests.rs
│   │   │   │   ├── codex_config.rs
│   │   │   │   ├── config.rs
│   │   │   │   ├── copilot.rs
│   │   │   │   ├── copilot_payload.rs
│   │   │   │   ├── crush.rs
│   │   │   │   ├── factory.rs
│   │   │   │   ├── files.rs
│   │   │   │   ├── grok.rs
│   │   │   │   ├── grok_payload.rs
│   │   │   │   ├── guarded.rs
│   │   │   │   ├── hermes.rs
│   │   │   │   ├── hermes_config.rs
│   │   │   │   ├── hermes_payload.rs
│   │   │   │   ├── hermes_plugin.py
│   │   │   │   ├── kiro_agents.rs
│   │   │   │   ├── kiro_default.rs
│   │   │   │   ├── kiro_own.rs
│   │   │   │   ├── kiro_payload.rs
│   │   │   │   ├── opencode_plugin.js
│   │   │   │   ├── payload.rs
│   │   │   │   ├── plugins.rs
│   │   │   │   ├── vscode.rs
│   │   │   │   ├── vscode_payload.rs
│   │   │   │   └── watched.rs
│   │   │   ├── alerts/
│   │   │   │   ├── agents.rs
│   │   │   │   ├── hooks.rs
│   │   │   │   ├── runs.rs
│   │   │   │   └── wrapper.rs
│   │   │   ├── bypass/
│   │   │   │   └── reflog.rs
│   │   │   ├── commands/
│   │   │   │   ├── agent_instructions.rs
│   │   │   │   ├── allow_once.rs
│   │   │   │   ├── changes.rs
│   │   │   │   ├── checkpoint.rs
│   │   │   │   ├── daemon.rs
│   │   │   │   ├── doctor.rs
│   │   │   │   ├── home.rs
│   │   │   │   ├── hook.rs
│   │   │   │   ├── hook_answer.rs
│   │   │   │   ├── hook_deadline.rs
│   │   │   │   ├── hook_home.rs
│   │   │   │   ├── hook_reach.rs
│   │   │   │   ├── hook_warnings.rs
│   │   │   │   ├── hook_worker.rs
│   │   │   │   ├── keeper.rs
│   │   │   │   ├── limit.rs
│   │   │   │   ├── log.rs
│   │   │   │   ├── lost_repository.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── not_protected.rs
│   │   │   │   ├── off.rs
│   │   │   │   ├── on.rs
│   │   │   │   ├── prompt.rs
│   │   │   │   ├── restore.rs
│   │   │   │   ├── restore_note.rs
│   │   │   │   ├── run.rs
│   │   │   │   ├── setup.rs
│   │   │   │   ├── snapshot_id.rs
│   │   │   │   ├── status.rs
│   │   │   │   ├── status_headline.rs
│   │   │   │   ├── undo.rs
│   │   │   │   ├── undo_pair.rs
│   │   │   │   ├── undo_removals.rs
│   │   │   │   ├── undo_skip.rs
│   │   │   │   ├── undo_snapshot.rs
│   │   │   │   ├── undo_warn.rs
│   │   │   │   └── uninstall.rs
│   │   │   ├── guard/
│   │   │   │   ├── config/
│   │   │   │   │   └── risk.rs
│   │   │   │   ├── hook/
│   │   │   │   │   ├── copy.rs
│   │   │   │   │   ├── decoded.rs
│   │   │   │   │   ├── elsewhere.rs
│   │   │   │   │   ├── fed.rs
│   │   │   │   │   ├── flash_call.rs
│   │   │   │   │   ├── folders.rs
│   │   │   │   │   ├── fresh_script.rs
│   │   │   │   │   ├── gather.rs
│   │   │   │   │   ├── jumps.rs
│   │   │   │   │   ├── jumps_tests.rs
│   │   │   │   │   ├── live_shells.rs
│   │   │   │   │   ├── live_shells_tests.rs
│   │   │   │   │   ├── make.rs
│   │   │   │   │   ├── makefile.rs
│   │   │   │   │   ├── named.rs
│   │   │   │   │   ├── package_scripts.rs
│   │   │   │   │   ├── parse.rs
│   │   │   │   │   ├── patch.rs
│   │   │   │   │   ├── programs.rs
│   │   │   │   │   ├── programs_tests.rs
│   │   │   │   │   ├── read_only.rs
│   │   │   │   │   ├── read_only_tests.rs
│   │   │   │   │   ├── redirect.rs
│   │   │   │   │   ├── remote.rs
│   │   │   │   │   ├── remote_tests.rs
│   │   │   │   │   ├── save.rs
│   │   │   │   │   ├── scripts.rs
│   │   │   │   │   ├── settings.rs
│   │   │   │   │   ├── special.rs
│   │   │   │   │   ├── stuck.rs
│   │   │   │   │   ├── switch_off.rs
│   │   │   │   │   ├── terminal.rs
│   │   │   │   │   ├── tokenize.rs
│   │   │   │   │   ├── uncovered.rs
│   │   │   │   │   ├── wrappers.rs
│   │   │   │   │   └── written.rs
│   │   │   │   ├── aliases.rs
│   │   │   │   ├── ambient.rs
│   │   │   │   ├── ambient_tests.rs
│   │   │   │   ├── branch.rs
│   │   │   │   ├── classify.rs
│   │   │   │   ├── config.rs
│   │   │   │   ├── hint.rs
│   │   │   │   ├── hook.rs
│   │   │   │   ├── hook_tests.rs
│   │   │   │   ├── linked_worktree.rs
│   │   │   │   ├── linked_worktree_tests.rs
│   │   │   │   ├── locks.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── options.rs
│   │   │   │   ├── outside.rs
│   │   │   │   ├── reach.rs
│   │   │   │   ├── rules.rs
│   │   │   │   ├── run.rs
│   │   │   │   └── worktree_add.rs
│   │   │   ├── keeper_sync/
│   │   │   │   ├── metadata.rs
│   │   │   │   ├── mod.rs
│   │   │   │   └── worker.rs
│   │   │   ├── pair/
│   │   │   │   ├── check.rs
│   │   │   │   └── scan.rs
│   │   │   ├── service/
│   │   │   │   ├── launchd.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── stall.rs
│   │   │   │   └── systemd.rs
│   │   │   ├── setup/
│   │   │   │   ├── fish.rs
│   │   │   │   └── links.rs
│   │   │   ├── shim/
│   │   │   │   ├── mv_args.rs
│   │   │   │   ├── mv_args_tests.rs
│   │   │   │   ├── option_order.rs
│   │   │   │   ├── outside.rs
│   │   │   │   ├── targets.rs
│   │   │   │   ├── targets_posix_tests.rs
│   │   │   │   └── targets_tests.rs
│   │   │   ├── uninstall/
│   │   │   │   ├── binary.rs
│   │   │   │   ├── mod.rs
│   │   │   │   └── purge.rs
│   │   │   ├── agent_hooks.rs
│   │   │   ├── agent_mark.rs
│   │   │   ├── agent_process.rs
│   │   │   ├── alerts.rs
│   │   │   ├── alerts_agent_tests.rs
│   │   │   ├── alerts_hooks_tests.rs
│   │   │   ├── alerts_runs_tests.rs
│   │   │   ├── alerts_tests.rs
│   │   │   ├── backfill.rs
│   │   │   ├── bypass.rs
│   │   │   ├── confirm.rs
│   │   │   ├── enrolled.rs
│   │   │   ├── enrolled_marks.rs
│   │   │   ├── events.rs
│   │   │   ├── external_git.rs
│   │   │   ├── home_files.rs
│   │   │   ├── identity.rs
│   │   │   ├── json.rs
│   │   │   ├── lib.rs
│   │   │   ├── main.rs
│   │   │   ├── notify.rs
│   │   │   ├── output.rs
│   │   │   ├── pair.rs
│   │   │   ├── pair_tests.rs
│   │   │   ├── progress_line.rs
│   │   │   ├── project.rs
│   │   │   ├── setup.rs
│   │   │   ├── shell_probe.rs
│   │   │   ├── shim.rs
│   │   │   ├── syslog.rs
│   │   │   ├── time.rs
│   │   │   ├── trust.rs
│   │   │   ├── trust_tests.rs
│   │   │   └── user_file.rs
│   │   ├── tests/
│   │   │   ├── agent_hook_machine/
│   │   │   │   └── mod.rs
│   │   │   ├── agent_hook_util/
│   │   │   │   └── mod.rs
│   │   │   ├── common/
│   │   │   │   ├── linked.rs
│   │   │   │   └── mod.rs
│   │   │   ├── home_copies/
│   │   │   │   └── mod.rs
│   │   │   ├── linked_worktree_pair/
│   │   │   │   ├── apply.rs
│   │   │   │   └── no_room.rs
│   │   │   ├── agent_ancestry.rs
│   │   │   ├── agent_hook_amp.rs
│   │   │   ├── agent_hook_antigravity.rs
│   │   │   ├── agent_hook_antigravity_tools.rs
│   │   │   ├── agent_hook_build_scripts.rs
│   │   │   ├── agent_hook_cd_variables.rs
│   │   │   ├── agent_hook_codex_typing.rs
│   │   │   ├── agent_hook_copilot.rs
│   │   │   ├── agent_hook_crash.rs
│   │   │   ├── agent_hook_crush.rs
│   │   │   ├── agent_hook_crush_edit.rs
│   │   │   ├── agent_hook_cursor.rs
│   │   │   ├── agent_hook_deadline.rs
│   │   │   ├── agent_hook_decoded.rs
│   │   │   ├── agent_hook_delivery.rs
│   │   │   ├── agent_hook_disabled.rs
│   │   │   ├── agent_hook_disguised.rs
│   │   │   ├── agent_hook_edit.rs
│   │   │   ├── agent_hook_edit_plugins.rs
│   │   │   ├── agent_hook_factory.rs
│   │   │   ├── agent_hook_factory_edit.rs
│   │   │   ├── agent_hook_fed_shells.rs
│   │   │   ├── agent_hook_gaps.rs
│   │   │   ├── agent_hook_gemini.rs
│   │   │   ├── agent_hook_grok.rs
│   │   │   ├── agent_hook_grok_tools.rs
│   │   │   ├── agent_hook_hermes.rs
│   │   │   ├── agent_hook_hermes_plugin.rs
│   │   │   ├── agent_hook_hermes_setup.rs
│   │   │   ├── agent_hook_hermes_tools.rs
│   │   │   ├── agent_hook_hidden_shells.rs
│   │   │   ├── agent_hook_home.rs
│   │   │   ├── agent_hook_keep.rs
│   │   │   ├── agent_hook_kiro.rs
│   │   │   ├── agent_hook_kiro_agents.rs
│   │   │   ├── agent_hook_kiro_default.rs
│   │   │   ├── agent_hook_kiro_tools.rs
│   │   │   ├── agent_hook_outside.rs
│   │   │   ├── agent_hook_pending.rs
│   │   │   ├── agent_hook_plugin_stuck.rs
│   │   │   ├── agent_hook_qwen.rs
│   │   │   ├── agent_hook_reach.rs
│   │   │   ├── agent_hook_setup.rs
│   │   │   ├── agent_hook_shell.rs
│   │   │   ├── agent_hook_shell_folder.rs
│   │   │   ├── agent_hook_special_files.rs
│   │   │   ├── agent_hook_stuck_files.rs
│   │   │   ├── agent_hook_switch_off.rs
│   │   │   ├── agent_hook_terminal.rs
│   │   │   ├── agent_hook_uncovered.rs
│   │   │   ├── agent_hook_variables.rs
│   │   │   ├── agent_hook_vscode.rs
│   │   │   ├── agent_hook_vscode_shell.rs
│   │   │   ├── agent_hook_written_scripts.rs
│   │   │   ├── agent_hooks.rs
│   │   │   ├── agent_terminal.rs
│   │   │   ├── aliases.rs
│   │   │   ├── allow_once.rs
│   │   │   ├── audit_e2e.rs
│   │   │   ├── audit_git_state_e2e.rs
│   │   │   ├── audit_linked_e2e.rs
│   │   │   ├── bench_doctor_pairs.rs
│   │   │   ├── bench_paired.rs
│   │   │   ├── block_message.rs
│   │   │   ├── broken_pipe.rs
│   │   │   ├── changes_cli.rs
│   │   │   ├── classify.rs
│   │   │   ├── cli.rs
│   │   │   ├── doctor_cli.rs
│   │   │   ├── doctor_pairs.rs
│   │   │   ├── external_git_warning.rs
│   │   │   ├── file_modes.rs
│   │   │   ├── fish.rs
│   │   │   ├── fish_doctor.rs
│   │   │   ├── guard.rs
│   │   │   ├── home_trust.rs
│   │   │   ├── hook_missing_env.rs
│   │   │   ├── json_cli.rs
│   │   │   ├── limit_cli.rs
│   │   │   ├── limit_crossing.rs
│   │   │   ├── linked_worktree.rs
│   │   │   ├── linked_worktree_edges.rs
│   │   │   ├── linked_worktree_pair.rs
│   │   │   ├── lost_repository.rs
│   │   │   ├── off_detached.rs
│   │   │   ├── on_backfill.rs
│   │   │   ├── on_baseline.rs
│   │   │   ├── on_setup_prompt.rs
│   │   │   ├── outside_git.rs
│   │   │   ├── protection_events.rs
│   │   │   ├── rename.rs
│   │   │   ├── restore_cli.rs
│   │   │   ├── restore_paired.rs
│   │   │   ├── role.rs
│   │   │   ├── run_cli.rs
│   │   │   ├── run_enrol.rs
│   │   │   ├── run_shim_outside.rs
│   │   │   ├── run_shim_paths.rs
│   │   │   ├── service.rs
│   │   │   ├── setup.rs
│   │   │   ├── setup_no_service.rs
│   │   │   ├── setup_old_links.rs
│   │   │   ├── setup_ui.rs
│   │   │   ├── setup_user_bin.rs
│   │   │   ├── shim_option_order_real_tools.rs
│   │   │   ├── status_bypass.rs
│   │   │   ├── status_cli.rs
│   │   │   ├── system_log.rs
│   │   │   ├── time.rs
│   │   │   ├── timeline_keep.rs
│   │   │   ├── typical_environment.rs
│   │   │   ├── ui_coverage.rs
│   │   │   ├── undo.rs
│   │   │   ├── undo_confirm.rs
│   │   │   ├── undo_safety.rs
│   │   │   ├── undo_warning.rs
│   │   │   ├── uninstall.rs
│   │   │   ├── uninstall_binary.rs
│   │   │   ├── unprotected_run.rs
│   │   │   ├── unwatched_warning.rs
│   │   │   ├── vault_limits.rs
│   │   │   ├── vault_lookup.rs
│   │   │   ├── vault_missing.rs
│   │   │   ├── vault_missing_said.rs
│   │   │   ├── worktree.rs
│   │   │   └── worktree_add_outside.rs
│   │   └── Cargo.toml
│   ├── flash-engine/
│   │   ├── src/
│   │   │   ├── checkpoint/
│   │   │   │   ├── consistency_tests.rs
│   │   │   │   ├── disk.rs
│   │   │   │   ├── gate.rs
│   │   │   │   └── prefetch_tests.rs
│   │   │   ├── kept/
│   │   │   │   └── put_back.rs
│   │   │   ├── restore/
│   │   │   │   ├── changes.rs
│   │   │   │   ├── fs.rs
│   │   │   │   ├── plan_tests.rs
│   │   │   │   └── timeline.rs
│   │   │   ├── vault/
│   │   │   │   ├── objects/
│   │   │   │   │   └── sparse_stored.rs
│   │   │   │   ├── cache.rs
│   │   │   │   ├── cache_tests.rs
│   │   │   │   ├── fs.rs
│   │   │   │   ├── gc.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── objects.rs
│   │   │   │   ├── quota.rs
│   │   │   │   ├── shared_cache.rs
│   │   │   │   ├── shared_cache_tests.rs
│   │   │   │   ├── snapshot.rs
│   │   │   │   ├── sparse.rs
│   │   │   │   ├── sparse_tests.rs
│   │   │   │   ├── tree.rs
│   │   │   │   ├── verified.rs
│   │   │   │   └── verified_tests.rs
│   │   │   ├── watch/
│   │   │   │   ├── burst_tests.rs
│   │   │   │   ├── config.rs
│   │   │   │   ├── events.rs
│   │   │   │   ├── git_state.rs
│   │   │   │   ├── git_state_tests.rs
│   │   │   │   ├── incremental.rs
│   │   │   │   ├── incremental_tests.rs
│   │   │   │   ├── node.rs
│   │   │   │   ├── reconcile_tests.rs
│   │   │   │   ├── set.rs
│   │   │   │   ├── status.rs
│   │   │   │   ├── targets.rs
│   │   │   │   └── tree_save_tests.rs
│   │   │   ├── workspace/
│   │   │   │   ├── capture.rs
│   │   │   │   ├── filter.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── order.rs
│   │   │   │   ├── scan.rs
│   │   │   │   └── tracked.rs
│   │   │   ├── backfill.rs
│   │   │   ├── checkpoint.rs
│   │   │   ├── error.rs
│   │   │   ├── history.rs
│   │   │   ├── kept.rs
│   │   │   ├── kept_tests.rs
│   │   │   ├── lib.rs
│   │   │   ├── perf.rs
│   │   │   ├── platform.rs
│   │   │   ├── progress.rs
│   │   │   ├── restore.rs
│   │   │   ├── status.rs
│   │   │   ├── types.rs
│   │   │   └── watch.rs
│   │   ├── tests/
│   │   │   ├── bench_suite/
│   │   │   │   ├── checkout_burst.rs
│   │   │   │   ├── cold_scan.rs
│   │   │   │   ├── edit_latency.rs
│   │   │   │   ├── fixture.rs
│   │   │   │   ├── idle.rs
│   │   │   │   ├── large_file.rs
│   │   │   │   ├── main.rs
│   │   │   │   ├── measure.rs
│   │   │   │   └── watching.rs
│   │   │   ├── backfill.rs
│   │   │   ├── bench_restore.rs
│   │   │   ├── changes.rs
│   │   │   ├── checkpoint.rs
│   │   │   ├── gc.rs
│   │   │   ├── history.rs
│   │   │   ├── mapped_writes.rs
│   │   │   ├── restore.rs
│   │   │   ├── status.rs
│   │   │   ├── tree.rs
│   │   │   ├── undo.rs
│   │   │   ├── vault.rs
│   │   │   ├── vault_limits.rs
│   │   │   ├── watch.rs
│   │   │   ├── watch_burst.rs
│   │   │   ├── watch_git.rs
│   │   │   ├── watch_idle.rs
│   │   │   └── workspace.rs
│   │   └── Cargo.toml
│   └── flash-keeper/
│       ├── src/
│       │   ├── client.rs
│       │   ├── lib.rs
│       │   ├── peer.rs
│       │   ├── server.rs
│       │   ├── store.rs
│       │   ├── store_tests.rs
│       │   └── wire.rs
│       ├── tests/
│       │   └── keeper.rs
│       └── Cargo.toml
├── docs/
│   ├── media/
│   │   ├── blocked.gif
│   │   ├── README.md
│   │   ├── restore.gif
│   │   ├── session.out
│   │   └── undo.gif
│   ├── AGENT-COMPATIBILITY.md
│   ├── AGENTS.md
│   ├── ATTACKS.md
│   ├── BENCH.md
│   ├── BUILD-LOG.md
│   ├── CONTAINERS.md
│   ├── DECISIONS.md
│   ├── DEMO.md
│   ├── HOOKS-TESTS.md
│   ├── HOW-IT-WORKS.md
│   ├── INSTALL.md
│   ├── KEEPER.md
│   ├── LIMITS.md
│   ├── REAL-TESTS.md
│   ├── RECOVERY.md
│   ├── REFERENCE.md
│   ├── REPO-TREE.md
│   └── TESTING.md
├── scripts/
│   ├── agent-live-test.py
│   ├── attack.sh
│   ├── bench.sh
│   ├── build-repo-tree.py
│   ├── claude-live-test.py
│   ├── demo-check.sh
│   ├── demo.sh
│   ├── standin_model.py
│   ├── test-install.sh
│   └── wreck.sh
├── .gitignore
├── AGENTS.md
├── Cargo.lock
├── Cargo.toml
├── CLAUDE.md
├── flash-keeper.plist
├── flash-keeper.service
├── install.sh
├── LICENSE
├── Makefile
└── README.md
```
