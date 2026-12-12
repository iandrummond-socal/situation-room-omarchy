# Red baseline: the unchanged Python suite on Linux

Task 1.4 of `plans/port-situation-room-to-omarchy-rust.md`.
Recorded 2026-12-08 on Omarchy (Linux x86_64), CPython 3.13.18 in `.venv` (uv).
This is a record, not a fix: nothing in the tree was changed to produce it.

## How it was run

```sh
uv venv --python 3.13 workspaces/situation-room-rs/.venv
uv pip install --python workspaces/situation-room-rs/.venv -r workspaces/situation-room-rs/requirements.txt
env -u XDG_DATA_HOME -u XDG_CONFIG_HOME -u XDG_CACHE_HOME -u XDG_STATE_HOME -u XDG_RUNTIME_DIR HOME=$(mktemp -d) \
  uv run --directory workspaces/situation-room-rs --python .venv python -m unittest discover -s room/tests -t .
```

Installed: `tzdata==2026.6`, `truststore==0.10.5`.
`pywin32` was skipped by its own marker (`sys_platform == "win32"`), not by a failed install.
The run took about 25 s, spawned nothing that hung, and used a scratch HOME so no real `~/.local/share/tsar` was touched.
`.venv/` is not in the repo `.gitignore`, but uv writes `.venv/.gitignore` containing `*`, so git status stays clean.

## Totals

```

----------------------------------------------------------------------
Ran 1094 tests in 24.703s

FAILED (failures=22, errors=478, skipped=20)
```

| | count |
|---|---|
| ran | 1094 |
| failures | 22 |
| errors | 478 |
| skipped | 20 |
| failure/error records (incl. subTests) | 500 |
| distinct failing ids | 465 |
| test modules that fail to import | 375 |

## Failures grouped by cause

Note: the expected mass import failure is real, but on this tree it surfaces as `import msvcrt` in `room/registry.py:12` (reached through `room/config.py` → `room/machine_config.py`) before `room/shim.py`'s `ctypes.WinDLL` is ever reached.
`ctypes.WinDLL` shows up only where a test patches it (cause D).

### A. msvcrt import (Windows-only stdlib): 378 records, 378 ids

Example: `ModuleNotFoundError: No module named 'msvcrt'`

Raised at (top sources): `room/registry.py:12` ×374, `room/canon_decls.py:24` ×4

Modules: `room.tests.test_activity`, `room.tests.test_adapter`, `room.tests.test_agent_flag`, `room.tests.test_agenthours`, `room.tests.test_aliases`, `room.tests.test_anchor`, `room.tests.test_approval_allows`, `room.tests.test_approval_overrule`, `room.tests.test_approve_answer_source`, `room.tests.test_arc_identity`, `room.tests.test_archive_cold`, `room.tests.test_archive_contract`, `room.tests.test_archive_sweep`, `room.tests.test_asks`, `room.tests.test_assign_bind`, `room.tests.test_attachments`, `room.tests.test_attest`, `room.tests.test_auth_lapse`, `room.tests.test_autocompact`, `room.tests.test_away`, `room.tests.test_batch_transport`, `room.tests.test_batches`, `room.tests.test_baton`, `room.tests.test_board`, `room.tests.test_brake`, `room.tests.test_bridge`, `room.tests.test_bridge_off`, `room.tests.test_bridge_unread_counts`, `room.tests.test_broadcast_twin`, `room.tests.test_browser_rule`, `room.tests.test_bundled_room`, `room.tests.test_canon`, `room.tests.test_canon_anchor`, `room.tests.test_canon_boot`, `room.tests.test_canon_decls`, `room.tests.test_canon_import`, `room.tests.test_canon_pairs`, `room.tests.test_canon_serve`, `room.tests.test_canon_stdio`, `room.tests.test_canon_trust`, `room.tests.test_card_step`, `room.tests.test_carry`, `room.tests.test_cfgesc`, `room.tests.test_chair_prove`, `room.tests.test_chair_rename`, `room.tests.test_chairwork`, `room.tests.test_changelog`, `room.tests.test_checkpoints`, `room.tests.test_chrome_flag`, `room.tests.test_chrome_sweep`, `room.tests.test_cim_rule`, `room.tests.test_cli_path`, `room.tests.test_cmdtab`, `room.tests.test_codeboard_activity`, `room.tests.test_codeboard_assets`, `room.tests.test_codeboard_languages`, `room.tests.test_codeboard_questions`, `room.tests.test_codeboard_remote`, `room.tests.test_codeboard_routes`, `room.tests.test_codeboard_runtime`, `room.tests.test_codeboard_share`, `room.tests.test_codeboard_store`, `room.tests.test_codeboard_store_schema`, `room.tests.test_codeboard_tools`, `room.tests.test_codeboard_transfer`, `room.tests.test_codemap_graph`, `room.tests.test_codemap_scan`, `room.tests.test_codex`, `room.tests.test_codex_inspect`, `room.tests.test_codex_oneshot`, `room.tests.test_codex_pane`, `room.tests.test_codex_receipts`, `room.tests.test_codex_screen`, `room.tests.test_codex_spawn`, `room.tests.test_codex_steer`, `room.tests.test_command_slot`, `room.tests.test_commands`, `room.tests.test_config_reads`, `room.tests.test_context`, `room.tests.test_conversation_api`, `room.tests.test_copy_fence`, `room.tests.test_create_discard`, `room.tests.test_create_flow`, `room.tests.test_create_steps`, `room.tests.test_credential_cli_rule`, `room.tests.test_credential_watch`, `room.tests.test_ctx_compaction`, `room.tests.test_ctx_handoff_order`, `room.tests.test_ctx_hard_stop`, `room.tests.test_ctx_limits`, `room.tests.test_ctx_thread_fact`, `room.tests.test_ctx_watch`, `room.tests.test_ctx_window_age`, `room.tests.test_curl_fence`, `room.tests.test_current_ref`, `room.tests.test_cutover`, `room.tests.test_db`, `room.tests.test_db_l2b`, `room.tests.test_dbmeasure`, `room.tests.test_decls_cutover`, `room.tests.test_deletes`, `room.tests.test_desk`, `room.tests.test_desk_branch_delete`, `room.tests.test_desk_counts_route`, `room.tests.test_desk_curl_rule`, `room.tests.test_desk_repo_git`, `room.tests.test_desk_tags`, `room.tests.test_desk_wt_git`, `room.tests.test_desktop`, `room.tests.test_diff_comment`, `room.tests.test_directives`, `room.tests.test_disk_watch`, `room.tests.test_distro_universal`, `room.tests.test_drift`, `room.tests.test_eng_routine_rule`, `room.tests.test_eng_rule`, `room.tests.test_eng_write_bound`, `room.tests.test_evict_differential`, `room.tests.test_fable`, `room.tests.test_feed`, `room.tests.test_feed_routes`, `room.tests.test_fence_check`, `room.tests.test_files`, `room.tests.test_fixed_read_rule`, `room.tests.test_flags`, `room.tests.test_frame_mcp`, `room.tests.test_frame_token`, `room.tests.test_gap_walk`, `room.tests.test_gh_remote`, `room.tests.test_git_step`, `room.tests.test_git_step_flow`, `room.tests.test_gitdiff_wt`, `room.tests.test_guest_full`, `room.tests.test_guest_step`, `room.tests.test_guests`, `room.tests.test_handoff_dead`, `room.tests.test_handoff_override`, `room.tests.test_hide_project`, `room.tests.test_hook_codex`, `room.tests.test_hook_codex_session`, `room.tests.test_host`, `room.tests.test_host_allowlist`, `room.tests.test_http_server_rule`, `room.tests.test_huddle`, `room.tests.test_huddle_cross`, `room.tests.test_init`, `room.tests.test_install`, `room.tests.test_judge_text`, `room.tests.test_keyroot`, `room.tests.test_keystore`, `room.tests.test_layout`, `room.tests.test_layout_states`, `room.tests.test_lead_role`, `room.tests.test_lead_seating`, `room.tests.test_ledger`, `room.tests.test_ledger_tools`, `room.tests.test_letters_in`, `room.tests.test_letters_out`, `room.tests.test_librarian`, `room.tests.test_lifecycle`, `room.tests.test_listener_rule`, `room.tests.test_lists`, `room.tests.test_local_http`, `room.tests.test_machine_config`, `room.tests.test_mcp`, `room.tests.test_mcp_review`, `room.tests.test_memory`, `room.tests.test_memsize`, `room.tests.test_migrate`, `room.tests.test_mode`, `room.tests.test_models`, `room.tests.test_mods_flag`, `room.tests.test_native`, `room.tests.test_native_batches`, `room.tests.test_native_ctl`, `room.tests.test_native_mail`, `room.tests.test_native_watch`, `room.tests.test_neutral_defaults`, `room.tests.test_new_ids`, `room.tests.test_node_check_rule`, `room.tests.test_nontsar_push`, `room.tests.test_oc280`, `room.tests.test_oc_config_deny`, `room.tests.test_oc_reads_rule`, `room.tests.test_occap`, `room.tests.test_occupancy`, `room.tests.test_ocswap`, `room.tests.test_pager`, `room.tests.test_pagetest_rule`, `room.tests.test_parse_only_rule`, `room.tests.test_payload_canon_neutral`, `room.tests.test_peer`, `room.tests.test_permission_rule`, `room.tests.test_persist_publish`, `room.tests.test_phases`, `room.tests.test_pin_codex`, `room.tests.test_plugin_test_rule`, `room.tests.test_preflight`, `room.tests.test_preview_bootstrap`, `room.tests.test_preview_setup`, `room.tests.test_private_get`, `room.tests.test_progress`, `room.tests.test_project_routes`, `room.tests.test_project_tag`, `room.tests.test_projection_gate`, `room.tests.test_projections`, `room.tests.test_projects_root`, `room.tests.test_prompts`, `room.tests.test_prune_rules`, `room.tests.test_push_approval`, `room.tests.test_push_client`, `room.tests.test_push_service` (2), `room.tests.test_push_step`, `room.tests.test_qc_rule`, `room.tests.test_readonly_git_rule`, `room.tests.test_receipt_check`, `room.tests.test_receipts`, `room.tests.test_recover_dead`, `room.tests.test_registry`, `room.tests.test_registry_import`, `room.tests.test_relay`, `room.tests.test_relay_ownership`, `room.tests.test_remote`, `room.tests.test_remote_control`, `room.tests.test_remote_step`, `room.tests.test_requests`, `room.tests.test_requests_selectors`, `room.tests.test_restart_helper`, `room.tests.test_restart_routes`, `room.tests.test_retire`, `room.tests.test_reviewer_receipts`, `room.tests.test_reviews`, `room.tests.test_revoke_stale`, `room.tests.test_role_authority`, `room.tests.test_role_table`, `room.tests.test_roles`, `room.tests.test_roles_delivery`, `room.tests.test_roles_protected`, `room.tests.test_rollout`, `room.tests.test_room_stop`, `room.tests.test_room_tasks`, `room.tests.test_rooms_routes`, `room.tests.test_root_token`, `room.tests.test_roots_census`, `room.tests.test_roshell_rule`, `room.tests.test_roster`, `room.tests.test_roster_handoff`, `room.tests.test_roster_seed`, `room.tests.test_roster_team`, `room.tests.test_routine`, `room.tests.test_runlocal_rule`, `room.tests.test_runner_mcp`, `room.tests.test_runner_poll`, `room.tests.test_runtime`, `room.tests.test_scaffold`, `room.tests.test_scaffold_step`, `room.tests.test_screen_capture_rule`, `room.tests.test_seam_cutover`, `room.tests.test_seam_gate`, `room.tests.test_seam_localappdata`, `room.tests.test_seam_state`, `room.tests.test_seat_name`, `room.tests.test_seat_rename`, `room.tests.test_seat_trust`, `room.tests.test_seatreg`, `room.tests.test_seats`, `room.tests.test_seats_step`, `room.tests.test_second_read`, `room.tests.test_server_edges`, `room.tests.test_server_stop_rule`, `room.tests.test_shell_write_fence`, `room.tests.test_shim`, `room.tests.test_silence`, `room.tests.test_silence_route`, `room.tests.test_skillcopy`, `room.tests.test_slice3`, `room.tests.test_slice7`, `room.tests.test_slowreq`, `room.tests.test_snapshot`, `room.tests.test_sop`, `room.tests.test_spawn`, `room.tests.test_spawnjobs`, `room.tests.test_spill_copy`, `room.tests.test_spool`, `room.tests.test_sse_overflow`, `room.tests.test_starter_card`, `room.tests.test_status_hidden`, `room.tests.test_stew_role`, `room.tests.test_steward`, `room.tests.test_steward_browser_rule`, `room.tests.test_steward_chrome_rule`, `room.tests.test_steward_emit`, `room.tests.test_steward_export`, `room.tests.test_steward_git`, `room.tests.test_steward_gitops`, `room.tests.test_steward_guest`, `room.tests.test_steward_lifecycle_tool`, `room.tests.test_steward_link`, `room.tests.test_steward_overrule`, `room.tests.test_steward_push`, `room.tests.test_steward_pushpull`, `room.tests.test_steward_recover`, `room.tests.test_steward_rename`, `room.tests.test_steward_room_route`, `room.tests.test_steward_rules`, `room.tests.test_steward_seat`, `room.tests.test_steward_settings`, `room.tests.test_steward_start`, `room.tests.test_steward_timers`, `room.tests.test_steward_topbar`, `room.tests.test_steward_vacancy`, `room.tests.test_steward_watch`, `room.tests.test_steward_wiring`, `room.tests.test_stop`, `room.tests.test_store_arc_state`, `room.tests.test_store_evict`, `room.tests.test_store_index`, `room.tests.test_stream`, `room.tests.test_stream_before`, `room.tests.test_stream_id`, `room.tests.test_switchboard`, `room.tests.test_switchboard_canon`, `room.tests.test_switchboard_creds`, `room.tests.test_switchboard_ctl`, `room.tests.test_switchboard_delivery`, `room.tests.test_switchboard_drain`, `room.tests.test_switchboard_guest`, `room.tests.test_switchboard_letters`, `room.tests.test_switchboard_preview`, `room.tests.test_switchboard_prove`, `room.tests.test_switchboard_restart`, `room.tests.test_switchboard_rooms`, `room.tests.test_switchboard_steward`, `room.tests.test_switchboard_telegram`, `room.tests.test_switchboard_universal`, `room.tests.test_team_record`, `room.tests.test_team_routing`, `room.tests.test_team_seat_op`, `room.tests.test_team_tool`, `room.tests.test_telegram`, `room.tests.test_telegram_route`, `room.tests.test_telegram_shared`, `room.tests.test_telegram_via_switchboard`, `room.tests.test_terminal`, `room.tests.test_testboard`, `room.tests.test_testpublish`, `room.tests.test_testrun`, `room.tests.test_time_zone`, `room.tests.test_titles`, `room.tests.test_toggle_grants`, `room.tests.test_token_rotation`, `room.tests.test_transcript`, `room.tests.test_trash`, `room.tests.test_trust_step`, `room.tests.test_tsar_exe`, `room.tests.test_tsar_launch`, `room.tests.test_universal_cutover`, `room.tests.test_universal_snapshot`, `room.tests.test_unknown_address`, `room.tests.test_usage_push`, `room.tests.test_utilization`, `room.tests.test_val`, `room.tests.test_vendor_mcp`, `room.tests.test_vendor_probe`, `room.tests.test_vendors`, `room.tests.test_voice`, `room.tests.test_voice_route`, `room.tests.test_wake_held`, `room.tests.test_walk`, `room.tests.test_walk_job`, `room.tests.test_wallaby_rule`, `room.tests.test_webver`, `room.tests.test_worktrees`, `room.tests.test_writes`, `room.tests.test_ws_prefix`, `room.tests.test_wt_commit_grant`, `room.tests.test_wt_root`

### B. pywin32 modules absent (Windows-only requirement): 6 records, 3 ids

Example: `ModuleNotFoundError: No module named 'win32con'`

Raised at (top sources): `room/tests/test_pywin32_names.py:77` ×6

Modules: `room.tests.test_pywin32_names` (3)

### C. _winapi import (Windows-only stdlib): 2 records, 2 ids

Example: `ModuleNotFoundError: No module named '_winapi'`

Raised at (top sources): `room/tests/test_codeboard_source.py:2` ×1, `room/tests/test_codeboard_targets.py:2` ×1

Modules: `room.tests.test_codeboard_source`, `room.tests.test_codeboard_targets`

### D. ctypes.WinDLL absent (patched in test): 3 records, 3 ids

Example: `AttributeError: <module 'ctypes' from '~/.local/share/uv/python/cpython-3.13.18-linux-x86_64-gnu/lib/python3.13/ctypes/__init__.py'> does not have the a`

Raised at (top sources): `room/tests/test_push_ipc.py:293` ×3

Modules: `room.tests.test_push_ipc` (3)

### E. os.stat_result.st_file_attributes (Windows-only): 20 records, 19 ids

Example: `AttributeError: 'os.stat_result' object has no attribute 'st_file_attributes'`

Raised at (top sources): `tools/push_broker_admin.py:497` ×20

Modules: `room.tests.test_push_admin` (19)

### F. subprocess.CREATE_NO_WINDOW (Windows-only): 1 records, 1 ids

Example: `AttributeError: module 'subprocess' has no attribute 'CREATE_NO_WINDOW'`

Raised at (top sources): `tools/push_broker_admin.py:432` ×1

Modules: `room.tests.test_push_admin`

### G. Windows path layout (%LOCALAPPDATA%/AppData registry): 6 records, 6 ids

Example: `RuntimeError: registry unreadable, the live homes are unknown: /tmp/tmp.vApPJEjR1F/AppData/Local/TSaR/machine/rooms.json: FileNotFoundError(2, 'No such file or `

Raised at (top sources): `tools/seam_run.py:51` ×6

Modules: `room.tests.test_seam_state` (6)

### H. pushbroker.policy Refused on POSIX paths (absolute/canonical/installed-exe rules are Windows-shaped): 79 records, 49 ids

Example: `pushbroker.policy.Refused: pairing file unusable`

Raised at (top sources): `pushbroker/git.py:107` ×41, `tools/push_broker_admin.py:164` ×10, `tools/push_broker_admin.py:949` ×3, `tools/push_broker_admin.py:859` ×3, `room/tests/test_push_admin.py:1988` ×3

Modules: `room.tests.test_push_admin` (20), `room.tests.test_push_git` (18), `room.tests.test_push_grants`, `room.tests.test_push_ipc` (3), `room.tests.test_push_service` (7)

### I. push_admin Inventory: registry state reads "invalid" (Windows path semantics in config readback): 2 records, 2 ids

Example: `AssertionError: 'registry state: ok' not found in 'Services:\n  TSaRPushBroker: RUNNING, start DEMAND, runs as NT SERVICE\\TSaRPushBroker\n    binary C:\\x\\pyt`

Raised at (top sources): `room/tests/test_push_admin.py:1616` ×1, `room/tests/test_push_admin.py:1662` ×1

Modules: `room.tests.test_push_admin` (2)

### J. export_neutral: owner name in docs/upstream-README.md line 23 (not platform): 1 records, 1 ids

Example: `-  'docs/upstream-README.md: {n}botticello found 1, table 0, lines [23]']`

Raised at (top sources): `room/tests/test_export_neutral.py:428` ×1

Modules: `room.tests.test_export_neutral`

### K. pywin32_names: tools/runner/runner.py missing from the tree (not platform): 2 records, 2 ids

Example: `FileNotFoundError: [Errno 2] No such file or directory: '<checkout>/tools/runner/runner.py'`

Raised at (top sources): `room/tests/test_pywin32_names.py:103` ×1, `room/tests/test_pywin32_names.py:96` ×1

Modules: `room.tests.test_pywin32_names` (2)

## Failing test ids (machine-readable)

One per line, `KIND id`, deduplicated, sorted. A module-level id (no class) means the whole module failed to import.

```text
ERROR room.tests.test_activity
ERROR room.tests.test_adapter
ERROR room.tests.test_agent_flag
ERROR room.tests.test_agenthours
ERROR room.tests.test_aliases
ERROR room.tests.test_anchor
ERROR room.tests.test_approval_allows
ERROR room.tests.test_approval_overrule
ERROR room.tests.test_approve_answer_source
ERROR room.tests.test_arc_identity
ERROR room.tests.test_archive_cold
ERROR room.tests.test_archive_contract
ERROR room.tests.test_archive_sweep
ERROR room.tests.test_asks
ERROR room.tests.test_assign_bind
ERROR room.tests.test_attachments
ERROR room.tests.test_attest
ERROR room.tests.test_auth_lapse
ERROR room.tests.test_autocompact
ERROR room.tests.test_away
ERROR room.tests.test_batch_transport
ERROR room.tests.test_batches
ERROR room.tests.test_baton
ERROR room.tests.test_board
ERROR room.tests.test_brake
ERROR room.tests.test_bridge
ERROR room.tests.test_bridge_off
ERROR room.tests.test_bridge_unread_counts
ERROR room.tests.test_broadcast_twin
ERROR room.tests.test_browser_rule
ERROR room.tests.test_bundled_room
ERROR room.tests.test_canon
ERROR room.tests.test_canon_anchor
ERROR room.tests.test_canon_boot
ERROR room.tests.test_canon_decls
ERROR room.tests.test_canon_import
ERROR room.tests.test_canon_pairs
ERROR room.tests.test_canon_serve
ERROR room.tests.test_canon_stdio
ERROR room.tests.test_canon_trust.Forwarder.test_directory_equals_the_resolve_spelling_it_replaced
ERROR room.tests.test_card_step
ERROR room.tests.test_carry
ERROR room.tests.test_cfgesc
ERROR room.tests.test_chair_prove
ERROR room.tests.test_chair_rename
ERROR room.tests.test_chairwork
ERROR room.tests.test_changelog
ERROR room.tests.test_checkpoints
ERROR room.tests.test_chrome_flag
ERROR room.tests.test_chrome_sweep
ERROR room.tests.test_cim_rule
ERROR room.tests.test_cli_path
ERROR room.tests.test_cmdtab
ERROR room.tests.test_codeboard_activity
ERROR room.tests.test_codeboard_assets
ERROR room.tests.test_codeboard_languages
ERROR room.tests.test_codeboard_questions
ERROR room.tests.test_codeboard_remote
ERROR room.tests.test_codeboard_routes
ERROR room.tests.test_codeboard_runtime
ERROR room.tests.test_codeboard_share
ERROR room.tests.test_codeboard_source
ERROR room.tests.test_codeboard_store
ERROR room.tests.test_codeboard_store_schema
ERROR room.tests.test_codeboard_targets
ERROR room.tests.test_codeboard_tools
ERROR room.tests.test_codeboard_transfer
ERROR room.tests.test_codemap_graph
ERROR room.tests.test_codemap_scan
ERROR room.tests.test_codex
ERROR room.tests.test_codex_inspect
ERROR room.tests.test_codex_oneshot
ERROR room.tests.test_codex_pane
ERROR room.tests.test_codex_receipts
ERROR room.tests.test_codex_screen
ERROR room.tests.test_codex_spawn
ERROR room.tests.test_codex_steer
ERROR room.tests.test_command_slot
ERROR room.tests.test_commands
ERROR room.tests.test_config_reads
ERROR room.tests.test_context
ERROR room.tests.test_conversation_api
ERROR room.tests.test_copy_fence
ERROR room.tests.test_create_discard
ERROR room.tests.test_create_flow
ERROR room.tests.test_create_steps
ERROR room.tests.test_credential_cli_rule
ERROR room.tests.test_credential_watch
ERROR room.tests.test_ctx_compaction
ERROR room.tests.test_ctx_handoff_order
ERROR room.tests.test_ctx_hard_stop
ERROR room.tests.test_ctx_limits
ERROR room.tests.test_ctx_thread_fact
ERROR room.tests.test_ctx_watch
ERROR room.tests.test_ctx_window_age
ERROR room.tests.test_curl_fence
ERROR room.tests.test_current_ref
ERROR room.tests.test_cutover
ERROR room.tests.test_db
ERROR room.tests.test_db_l2b
ERROR room.tests.test_dbmeasure
ERROR room.tests.test_decls_cutover
ERROR room.tests.test_deletes
ERROR room.tests.test_desk
ERROR room.tests.test_desk_branch_delete
ERROR room.tests.test_desk_counts_route
ERROR room.tests.test_desk_curl_rule
ERROR room.tests.test_desk_repo_git
ERROR room.tests.test_desk_tags
ERROR room.tests.test_desk_wt_git
ERROR room.tests.test_desktop
ERROR room.tests.test_diff_comment
ERROR room.tests.test_directives
ERROR room.tests.test_disk_watch
ERROR room.tests.test_distro_universal
ERROR room.tests.test_drift
ERROR room.tests.test_eng_routine_rule
ERROR room.tests.test_eng_rule
ERROR room.tests.test_eng_write_bound
ERROR room.tests.test_evict_differential
FAIL room.tests.test_export_neutral.ReleaseSet.test_the_owners_name_appears_only_where_the_table_lists_it_at_its_count
ERROR room.tests.test_fable
ERROR room.tests.test_feed
ERROR room.tests.test_feed_routes
ERROR room.tests.test_fence_check
ERROR room.tests.test_files
ERROR room.tests.test_fixed_read_rule
ERROR room.tests.test_flags
ERROR room.tests.test_frame_mcp
ERROR room.tests.test_frame_token
ERROR room.tests.test_gap_walk
ERROR room.tests.test_gh_remote
ERROR room.tests.test_git_step
ERROR room.tests.test_git_step_flow
ERROR room.tests.test_gitdiff_wt
ERROR room.tests.test_guest_full
ERROR room.tests.test_guest_step
ERROR room.tests.test_guests
ERROR room.tests.test_handoff_dead
ERROR room.tests.test_handoff_override
ERROR room.tests.test_hide_project
ERROR room.tests.test_hook_codex
ERROR room.tests.test_hook_codex_session
ERROR room.tests.test_host
ERROR room.tests.test_host_allowlist
ERROR room.tests.test_http_server_rule
ERROR room.tests.test_huddle
ERROR room.tests.test_huddle_cross
ERROR room.tests.test_init
ERROR room.tests.test_install
ERROR room.tests.test_judge_text
ERROR room.tests.test_keyroot
ERROR room.tests.test_keystore
ERROR room.tests.test_layout
ERROR room.tests.test_layout_states
ERROR room.tests.test_lead_role
ERROR room.tests.test_lead_seating
ERROR room.tests.test_ledger
ERROR room.tests.test_ledger_tools
ERROR room.tests.test_letters_in
ERROR room.tests.test_letters_out
ERROR room.tests.test_librarian.Stub.test_a_missing_binary_and_a_bad_entry_are_named
ERROR room.tests.test_lifecycle
ERROR room.tests.test_listener_rule
ERROR room.tests.test_lists
ERROR room.tests.test_local_http
ERROR room.tests.test_machine_config
ERROR room.tests.test_mcp
ERROR room.tests.test_mcp_review
ERROR room.tests.test_memory
ERROR room.tests.test_memsize
ERROR room.tests.test_migrate
ERROR room.tests.test_mode
ERROR room.tests.test_models
ERROR room.tests.test_mods_flag
ERROR room.tests.test_native
ERROR room.tests.test_native_batches
ERROR room.tests.test_native_ctl
ERROR room.tests.test_native_mail
ERROR room.tests.test_native_watch
ERROR room.tests.test_neutral_defaults
ERROR room.tests.test_new_ids
ERROR room.tests.test_node_check_rule
ERROR room.tests.test_nontsar_push
ERROR room.tests.test_oc280
ERROR room.tests.test_oc_config_deny
ERROR room.tests.test_oc_reads_rule
ERROR room.tests.test_occap
ERROR room.tests.test_occupancy
ERROR room.tests.test_ocswap
ERROR room.tests.test_pager
ERROR room.tests.test_pagetest_rule
ERROR room.tests.test_parse_only_rule
ERROR room.tests.test_payload_canon_neutral
ERROR room.tests.test_peer
ERROR room.tests.test_permission_rule
ERROR room.tests.test_persist_publish
ERROR room.tests.test_phases
ERROR room.tests.test_pin_codex
ERROR room.tests.test_plugin_test_rule
ERROR room.tests.test_preflight
ERROR room.tests.test_preview_bootstrap
ERROR room.tests.test_preview_setup
ERROR room.tests.test_private_get
ERROR room.tests.test_progress
ERROR room.tests.test_project_routes
ERROR room.tests.test_project_tag
ERROR room.tests.test_projection_gate
ERROR room.tests.test_projections
ERROR room.tests.test_projects_root
ERROR room.tests.test_prompts
ERROR room.tests.test_prune_rules
ERROR room.tests.test_push_admin.BotInputFiles.test_pairing_file_supplies_both_ids_and_nothing_about_them_is_printed
ERROR room.tests.test_push_admin.BotInputFiles.test_the_forms_one_env_file_line_may_take_are_all_accepted
ERROR room.tests.test_push_admin.BotInputFiles.test_the_protected_target_guard_runs_before_the_write_on_both_paths
ERROR room.tests.test_push_admin.BotInputFiles.test_token_file_replaces_the_prompt_and_the_token_goes_only_to_getme_and_the_store
FAIL room.tests.test_push_admin.Inventory.test_it_reports_services_registrations_shape_and_asks_update_report_only_for_the_commit
FAIL room.tests.test_push_admin.Inventory.test_the_registry_state_is_a_named_line_and_a_missing_one_is_not_a_refusal
ERROR room.tests.test_push_admin.MoveRegistry.test_a_changed_room_home_moves_and_is_noted_in_the_receipt_while_port_and_dir_still_refuse
FAIL room.tests.test_push_admin.MoveRegistry.test_a_config_that_changed_during_the_stop_refuses_naming_the_stopped_services
FAIL room.tests.test_push_admin.MoveRegistry.test_a_config_that_does_not_name_from_refuses_before_any_stop
FAIL room.tests.test_push_admin.MoveRegistry.test_a_dropped_room_or_drifted_port_or_dir_refuses_and_prints_every_difference
FAIL room.tests.test_push_admin.MoveRegistry.test_a_failed_readback_starts_nothing
FAIL room.tests.test_push_admin.MoveRegistry.test_a_failed_stop_writes_nothing_and_starts_nothing
FAIL room.tests.test_push_admin.MoveRegistry.test_a_failure_on_the_second_file_names_the_completed_side_and_starts_nothing
ERROR room.tests.test_push_admin.MoveRegistry.test_a_room_only_the_new_registry_has_and_a_case_only_path_difference_are_carried
FAIL room.tests.test_push_admin.MoveRegistry.test_a_service_that_does_not_reach_running_is_named
FAIL room.tests.test_push_admin.MoveRegistry.test_a_service_that_is_not_running_or_unreadable_refuses_before_any_stop
FAIL room.tests.test_push_admin.MoveRegistry.test_an_exception_out_of_the_readback_gives_the_recovery_receipt_not_a_generic_or_false_one
FAIL room.tests.test_push_admin.MoveRegistry.test_continuity_is_read_again_after_the_stop_and_before_the_writes
ERROR room.tests.test_push_admin.MoveRegistry.test_it_moves_both_configs_after_a_proved_stop_and_starts_both_running
ERROR room.tests.test_push_admin.SetRegistry.test_a_failure_on_the_second_file_names_the_completed_side_and_the_rerun_finishes
ERROR room.tests.test_push_admin.SetRegistry.test_a_rerun_is_unchanged_and_a_half_done_install_is_finished
ERROR room.tests.test_push_admin.SetRegistry.test_it_writes_the_registry_into_both_configs_and_changes_nothing_else
ERROR room.tests.test_push_admin.UpdateFlow.test_a_failed_rotation_refuses_with_nothing_else_changed
ERROR room.tests.test_push_admin.UpdateFlow.test_a_leftover_app_new_refuses_in_the_report_and_the_apply_before_any_stop_or_effect
ERROR room.tests.test_push_admin.UpdateFlow.test_a_registration_change_after_the_swap_refuses_and_keeps_both_trees
ERROR room.tests.test_push_admin.UpdateFlow.test_a_store_change_before_the_swap_refuses_with_no_rename
ERROR room.tests.test_push_admin.UpdateFlow.test_an_occupied_rotation_name_refuses_before_any_stop
ERROR room.tests.test_push_admin.UpdateFlow.test_apply_needs_both_services_stopped_before_anything_exists_or_is_held
ERROR room.tests.test_push_admin.UpdateFlow.test_apply_publishes_the_source_bytes_keeps_the_prior_tree_and_never_touches_a_store
ERROR room.tests.test_push_admin.UpdateFlow.test_apply_rotates_a_prior_app_old_to_a_dated_name_keeps_it_and_still_publishes
ERROR room.tests.test_push_admin.UpdateFlow.test_failed_restore_says_app_is_missing_and_never_retries
ERROR room.tests.test_push_admin.UpdateFlow.test_first_rename_failure_changes_nothing_and_second_failure_restores_once
ERROR room.tests.test_push_admin.UpdateFlow.test_git_and_its_folder_are_vetted_before_git_runs_and_hashes_print_before_any_stop_check
ERROR room.tests.test_push_admin.UpdateFlow.test_matching_installed_tree_writes_nothing_and_validates_paths_and_registrations
ERROR room.tests.test_push_admin.UpdateFlow.test_post_swap_validation_failure_keeps_both_trees_and_names_the_state
ERROR room.tests.test_push_admin.UpdateFlow.test_pre_swap_validation_failure_leaves_app_untouched_and_app_new_for_recovery
ERROR room.tests.test_push_admin.UpdateFlow.test_read_access_is_granted_on_app_new_and_pushbroker_before_any_file_exists
ERROR room.tests.test_push_admin.UpdateFlow.test_report_only_differs_prints_the_table_and_changes_nothing
ERROR room.tests.test_push_admin.UpdateFlow.test_second_rename_failure_makes_exactly_one_restore_to_the_prior_tree
ERROR room.tests.test_push_admin.UpdateFlow.test_the_report_names_the_app_old_rotation_it_would_do_and_writes_nothing
ERROR room.tests.test_push_admin.UpdateFlow.test_unexpected_failure_names_class_and_site_never_the_message
ERROR room.tests.test_push_admin.UpdateSource.test_blob_read_is_bounded_byte_exact_and_refuses_a_failed_git
ERROR room.tests.test_push_approval
ERROR room.tests.test_push_client
ERROR room.tests.test_push_git.Bundle.test_concurrent_remote_rejection_keeps_sanitized_porcelain_and_observations
ERROR room.tests.test_push_git.Bundle.test_expiry_is_rechecked_before_push_and_no_force_option_exists
ERROR room.tests.test_push_git.Bundle.test_missing_receipt_and_transport_failure_stay_unknown_with_no_retry
ERROR room.tests.test_push_git.Bundle.test_predispatch_non_fast_forward_is_named_without_pushing
ERROR room.tests.test_push_git.Bundle.test_stage_missing_or_corrupt_graph_refuses_before_any_network_command
ERROR room.tests.test_push_git.Leased.test_a_failed_head_read_is_never_absence
ERROR room.tests.test_push_git.Leased.test_a_non_ancestor_or_unknown_expected_head_is_a_definite_non_fast_forward
ERROR room.tests.test_push_git.Leased.test_a_nonzero_push_with_a_success_flag_and_a_transport_failure_stay_unknown_with_one_push
ERROR room.tests.test_push_git.Leased.test_a_remote_that_differs_from_the_expectation_is_rejected_before_dispatch
ERROR room.tests.test_push_git.Leased.test_an_absent_expectation_is_an_empty_lease_and_a_new_branch_is_its_own_class
ERROR room.tests.test_push_git.Leased.test_an_ancestry_error_is_a_refusal_never_an_ancestor
ERROR room.tests.test_push_git.Leased.test_no_lease_without_a_validated_expectation_and_no_unleased_branch_push
ERROR room.tests.test_push_git.Leased.test_receipts_that_do_not_match_the_expectation_are_never_success
ERROR room.tests.test_push_git.Leased.test_the_lease_names_the_exact_ref_and_expected_head_and_nothing_forces
ERROR room.tests.test_push_git.Leased.test_the_readback_is_bound_to_the_ref_and_absence_is_not_unavailable
ERROR room.tests.test_push_git.MainOnEmptyRemote.test_a_head_read_that_fails_is_a_refusal_never_absence
ERROR room.tests.test_push_git.MainOnEmptyRemote.test_a_main_that_exists_keeps_the_original_refusal_and_nothing_is_sent
ERROR room.tests.test_push_git.MainOnEmptyRemote.test_an_authoritatively_absent_main_is_created_under_the_empty_lease
FAIL room.tests.test_push_grants.Registry.test_parse_rejects_bad_snapshots
ERROR room.tests.test_push_ipc.AdoptRoot.test_children_can_then_be_created_under_the_adopted_root_only
ERROR room.tests.test_push_ipc.AdoptRoot.test_root_with_admin_full_control_and_the_two_service_read_grants_is_held_without_any_write
FAIL room.tests.test_push_ipc.AdoptRoot.test_unprotected_root_dacl_refuses
ERROR room.tests.test_push_ipc.CancelIo.test_failure_maps_to_the_handled_error_type
ERROR room.tests.test_push_ipc.CancelIo.test_nothing_pending_is_success
ERROR room.tests.test_push_ipc.CancelIo.test_success_calls_cancelioex_with_the_handle_and_null_overlapped
ERROR room.tests.test_push_service.ClientRuntimeTests.test_the_steward_enrols_without_a_registry_row_and_reads_accounts_but_no_other_id_does
ERROR room.tests.test_push_service.Dispatch.test_recovery_maps_actual_native_spawn_failure_without_push_or_grant_reconstruction
ERROR room.tests.test_push_service.Dispatch.test_restart_recovery_delivers_outbox_and_retry_deduplicates_room_receipt
ERROR room.tests.test_push_service.StagePrune.test_a_failed_removal_or_warning_keeps_the_recorded_push_result
ERROR room.tests.test_push_service.StagePrune.test_a_result_that_cannot_be_committed_keeps_its_stage
ERROR room.tests.test_push_service.StagePrune.test_every_recorded_outcome_removes_its_stage_only_after_result_and_outbox
ERROR room.tests.test_push_service.StagePrune.test_neither_a_stuck_stage_a_failed_listing_nor_a_failed_warning_stops_recovery
ERROR room.tests.test_push_service.StagePrune.test_recovery_reads_back_from_the_stage_before_pruning_only_known_finished_ones
ERROR room.tests.test_push_service.StagePrune.test_the_default_warning_is_a_windows_application_log_line
ERROR room.tests.test_push_step
ERROR room.tests.test_pywin32_names.Pywin32Names.test_control_real_names_pass_and_are_found
ERROR room.tests.test_pywin32_names.Pywin32Names.test_control_wrong_module_is_caught
ERROR room.tests.test_pywin32_names.Pywin32Names.test_every_name_exists_in_installed_pywin32
ERROR room.tests.test_pywin32_names.Pywin32Names.test_sources_are_nonempty_and_scanned
ERROR room.tests.test_qc_rule
ERROR room.tests.test_readonly_git_rule
ERROR room.tests.test_receipt_check
ERROR room.tests.test_receipts
ERROR room.tests.test_recover_dead
ERROR room.tests.test_registry
ERROR room.tests.test_registry_import
ERROR room.tests.test_relay
ERROR room.tests.test_relay_ownership
ERROR room.tests.test_remote
ERROR room.tests.test_remote_control
ERROR room.tests.test_remote_step
ERROR room.tests.test_requests
ERROR room.tests.test_requests_selectors
ERROR room.tests.test_restart_helper
ERROR room.tests.test_restart_routes
ERROR room.tests.test_retire
ERROR room.tests.test_reviewer_receipts
ERROR room.tests.test_reviews
ERROR room.tests.test_revoke_stale
ERROR room.tests.test_role_authority
ERROR room.tests.test_role_table
ERROR room.tests.test_roles
ERROR room.tests.test_roles_delivery
ERROR room.tests.test_roles_protected
ERROR room.tests.test_rollout
ERROR room.tests.test_room_stop
ERROR room.tests.test_room_tasks
ERROR room.tests.test_rooms_routes
ERROR room.tests.test_root_token
ERROR room.tests.test_roots_census
ERROR room.tests.test_roshell_rule
ERROR room.tests.test_roster
ERROR room.tests.test_roster_handoff
ERROR room.tests.test_roster_seed
ERROR room.tests.test_roster_team
ERROR room.tests.test_routine
ERROR room.tests.test_runlocal_rule
ERROR room.tests.test_runner_mcp
ERROR room.tests.test_runner_poll
ERROR room.tests.test_runtime
ERROR room.tests.test_scaffold
ERROR room.tests.test_scaffold_step
ERROR room.tests.test_screen_capture_rule
ERROR room.tests.test_seam_cutover
ERROR room.tests.test_seam_gate
ERROR room.tests.test_seam_localappdata
ERROR room.tests.test_seam_state.FailingIds.test_a_duplicate_record_is_named_once_and_a_green_run_names_nothing
ERROR room.tests.test_seam_state.FailingIds.test_a_fail_an_error_distinct_subtests_and_an_unexpected_pass_are_named_sorted_and_without_the_passes
ERROR room.tests.test_seam_state.FailingIds.test_every_name_of_a_long_run_is_listed_and_rides_in_the_receipt
ERROR room.tests.test_seam_state.GitState.test_a_clean_tree_is_head_and_no_files
ERROR room.tests.test_seam_state.GitState.test_git_that_cannot_say_raises_instead_of_recording_unknown_bytes
ERROR room.tests.test_seam_state.GitState.test_modified_untracked_deleted_and_renamed_paths_are_each_hashed
ERROR room.tests.test_seam_state.Roots.test_the_tools_dirs_derive_from_its_own_checkout_and_match_the_one_the_room_reads
ERROR room.tests.test_seat_name
ERROR room.tests.test_seat_rename
ERROR room.tests.test_seat_trust
ERROR room.tests.test_seatreg
ERROR room.tests.test_seats
ERROR room.tests.test_seats_step
ERROR room.tests.test_second_read
ERROR room.tests.test_server_edges
ERROR room.tests.test_server_stop_rule
ERROR room.tests.test_shell_write_fence
ERROR room.tests.test_shim
ERROR room.tests.test_silence
ERROR room.tests.test_silence_route
ERROR room.tests.test_skillcopy
ERROR room.tests.test_slice3
ERROR room.tests.test_slice7
ERROR room.tests.test_slowreq
ERROR room.tests.test_snapshot
ERROR room.tests.test_sop
ERROR room.tests.test_spawn
ERROR room.tests.test_spawnjobs
ERROR room.tests.test_spill_copy
ERROR room.tests.test_spool
ERROR room.tests.test_sse_overflow
ERROR room.tests.test_starter_card
ERROR room.tests.test_status_hidden
ERROR room.tests.test_stew_role
ERROR room.tests.test_steward
ERROR room.tests.test_steward_browser_rule
ERROR room.tests.test_steward_chrome_rule
ERROR room.tests.test_steward_emit
ERROR room.tests.test_steward_export
ERROR room.tests.test_steward_git
ERROR room.tests.test_steward_gitops
ERROR room.tests.test_steward_guest
ERROR room.tests.test_steward_lifecycle_tool
ERROR room.tests.test_steward_link
ERROR room.tests.test_steward_overrule
ERROR room.tests.test_steward_push
ERROR room.tests.test_steward_pushpull
ERROR room.tests.test_steward_recover
ERROR room.tests.test_steward_rename
ERROR room.tests.test_steward_room_route
ERROR room.tests.test_steward_rules
ERROR room.tests.test_steward_seat
ERROR room.tests.test_steward_settings
ERROR room.tests.test_steward_start
ERROR room.tests.test_steward_timers
ERROR room.tests.test_steward_topbar
ERROR room.tests.test_steward_vacancy
ERROR room.tests.test_steward_watch
ERROR room.tests.test_steward_wiring
ERROR room.tests.test_stop
ERROR room.tests.test_store_arc_state
ERROR room.tests.test_store_evict
ERROR room.tests.test_store_index
ERROR room.tests.test_stream
ERROR room.tests.test_stream_before
ERROR room.tests.test_stream_id
ERROR room.tests.test_switchboard
ERROR room.tests.test_switchboard_canon
ERROR room.tests.test_switchboard_creds
ERROR room.tests.test_switchboard_ctl
ERROR room.tests.test_switchboard_delivery
ERROR room.tests.test_switchboard_drain
ERROR room.tests.test_switchboard_guest
ERROR room.tests.test_switchboard_letters
ERROR room.tests.test_switchboard_preview
ERROR room.tests.test_switchboard_prove
ERROR room.tests.test_switchboard_restart
ERROR room.tests.test_switchboard_rooms
ERROR room.tests.test_switchboard_steward
ERROR room.tests.test_switchboard_telegram
ERROR room.tests.test_switchboard_universal
ERROR room.tests.test_team_record
ERROR room.tests.test_team_routing
ERROR room.tests.test_team_seat_op
ERROR room.tests.test_team_tool
ERROR room.tests.test_telegram
ERROR room.tests.test_telegram_route
ERROR room.tests.test_telegram_shared
ERROR room.tests.test_telegram_via_switchboard
ERROR room.tests.test_terminal
ERROR room.tests.test_testboard
ERROR room.tests.test_testpublish
ERROR room.tests.test_testrun
ERROR room.tests.test_time_zone
ERROR room.tests.test_titles
ERROR room.tests.test_toggle_grants
ERROR room.tests.test_token_rotation
ERROR room.tests.test_transcript
ERROR room.tests.test_trash
ERROR room.tests.test_trust_step
ERROR room.tests.test_tsar_exe
ERROR room.tests.test_tsar_launch
ERROR room.tests.test_universal_cutover
ERROR room.tests.test_universal_snapshot
ERROR room.tests.test_unknown_address
ERROR room.tests.test_usage_push
ERROR room.tests.test_utilization
ERROR room.tests.test_val
ERROR room.tests.test_vendor_mcp
ERROR room.tests.test_vendor_probe
ERROR room.tests.test_vendors
ERROR room.tests.test_voice
ERROR room.tests.test_voice_route
ERROR room.tests.test_wake_held
ERROR room.tests.test_walk
ERROR room.tests.test_walk_job
ERROR room.tests.test_wallaby_rule
ERROR room.tests.test_webver
ERROR room.tests.test_worktrees
ERROR room.tests.test_writes
ERROR room.tests.test_ws_prefix
ERROR room.tests.test_wt_commit_grant
ERROR room.tests.test_wt_root
```

## Raw output tail

The full output was written to `/tmp/tsar-baseline.txt` (10,605 lines, not kept in the repo). Its last 40 lines:

```text

======================================================================
FAIL: test_continuity_is_read_again_after_the_stop_and_before_the_writes (room.tests.test_push_admin.MoveRegistry.test_continuity_is_read_again_after_the_stop_and_before_the_writes)
----------------------------------------------------------------------
pushbroker.policy.Refused: --from must be the absolute path a config names

During handling of the above exception, another exception occurred:

Traceback (most recent call last):
  File "<checkout>/room/tests/test_push_admin.py", line 2063, in test_continuity_is_read_again_after_the_stop_and_before_the_writes
    with self.assertRaisesRegex(policy.Refused, "services stay stopped"), patch.object(admin, "write") as write:
         ~~~~~~~~~~~~~~~~~~~~~~^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
AssertionError: "services stay stopped" does not match "--from must be the absolute path a config names"

======================================================================
FAIL: test_parse_rejects_bad_snapshots (room.tests.test_push_grants.Registry.test_parse_rejects_bad_snapshots) (case={'version': 1, 'rooms': {'r1': {'id': 'r1', 'project_dir': 'C:\\work\\..\\x'}}})
----------------------------------------------------------------------
Traceback (most recent call last):
  File "<checkout>/room/tests/test_push_grants.py", line 603, in test_parse_rejects_bad_snapshots
    with self.subTest(case=case), self.assertRaisesRegex(policy.Refused, "invalid"):
                                  ~~~~~~~~~~~~~~~~~~~~~~^^^^^^^^^^^^^^^^^^^^^^^^^^^
AssertionError: Refused not raised

======================================================================
FAIL: test_unprotected_root_dacl_refuses (room.tests.test_push_ipc.AdoptRoot.test_unprotected_root_dacl_refuses)
----------------------------------------------------------------------
pushbroker.policy.Refused: installation root must be absolute and canonical

During handling of the above exception, another exception occurred:

Traceback (most recent call last):
  File "<checkout>/room/tests/test_push_ipc.py", line 266, in test_unprotected_root_dacl_refuses
    with self.assertRaisesRegex(policy.Refused, "not protected"):
         ~~~~~~~~~~~~~~~~~~~~~~^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
AssertionError: "not protected" does not match "installation root must be absolute and canonical"

----------------------------------------------------------------------
Ran 1094 tests in 24.703s

FAILED (failures=22, errors=478, skipped=20)
```
