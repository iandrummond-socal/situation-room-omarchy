# `tsar` decisions (CP4)

Decisions made while building the `tsar` CLI (plan: port-situation-room-to-omarchy-rust, CP4 Tasks 4.1-4.6).
Workspace-wide decisions stay in `docs/port/decisions.md`.

## D1 · Which chair processes outlive a room restart (Task 4.4)

**Read:** `room/codex.py` `Ledger` (around 1608) and `room/shim.py` `live_reports` (991), with their callers.

- **Codex app-servers are NOT meant to outlive their daemon.**
  The Ledger exists because a killed daemon's app-server *accidentally* lingers holding its thread; the next boot ends every row an earlier boot left open, by identity (`Ledger.sweep` -> `end_by_identity`), before it resumes anyone.
  `codex.py:2028` says it outright: an app-server does not outlive the daemon that owned it.
  So app-servers stay in the room unit's cgroup and end with it (`KillMode=mixed`: SIGTERM to the main process, then SIGKILL to the rest); the sweep then finds them gone.
- **Pane hosts (the shim per chair generation) ARE meant to outlive it.**
  Upstream starts them through `wt.exe` (`spawn.py:401`), outside the daemon's process tree and job.
  A later daemon finds them by their own `shim.json` report (`shim.live_reports`) and either keeps them (current, held, retired generations) or stops them through their own pipe by recorded identity (`occupancy._reap_orphans` -> `_stop_kept`), never by killing a tree.
  Under systemd a pane host started as a plain child of the room daemon would sit in `tsar-room@<id>.service`'s cgroup and be SIGKILLed by every room restart, which upstream never does.

**Decision:** a pane host is started through `tsar chair-scope <room> <seat> <generation> -- <argv…>`, which execs
`systemd-run --user --scope --collect --quiet --unit=tsar-chair-<room>-<seat>-g<generation>.scope -- <argv…>`
(`units::chair_scope_argv`), so it lives in its own transient scope outside the room's cgroup.
`tsar chair-scope … --print` prints that line as JSON instead of running it.
Wiring it into `room/spawn.py`'s POSIX branch belongs to CP5 Task 5.4 (that file is not this crate's).

**Deviation from the plan's name** (`tsar-chair-<room>-<seat>`): the scope name also carries the generation.
A held or retired generation and its successor live at the same time, and a transient unit name must be unique, so a name per seat would refuse the successor.
The seat is escaped as `systemd-escape` does (`units::escape_part`).

**Tests:** `units::tests::units_chair_scope_is_outside_the_room_unit` (the argv, the name, refusals).
**Live proof (2026-12-09, throwaway transient units only):** a transient service with `KillMode=mixed` started one `sleep` through `tsar chair-scope probe orch 1` and one as a plain child, then was restarted: the plain child was gone and the scoped one still alive (`plain alive? no; scoped alive? yes`). Both probe units were stopped afterwards.

**Open (orchestrator):** decisions.md 8(b) notes a POSIX job (process group) is not killed when the daemon dies. The room unit's cgroup now closes that for everything that is not a pane host: `KillMode=mixed` ends the whole cgroup on stop.

## D2 · `tsar launch` passes stop signals on (Task 4.2)

`KillMode=mixed` sends SIGTERM to the main process only, which is `tsar launch`, not Python.
Upstream's `cmd.exe /c` wrapper had no such step because Windows ended the task's tree.
`tsar launch` therefore forwards SIGTERM, SIGINT and SIGHUP to its child and keeps waiting, so the daemon gets its graceful stop before the final SIGKILL, and the EXIT line is still written.
A child ended by a signal reports `128 + signal` (Windows had no signals).

## D3 · How the launcher differs from `TsarLaunch.cs` (Task 4.2)

- No `cmd.exe /c "… >> log 2>&1"`: the child is started directly with stdout and stderr appended to the log.
  When the log will not open, the child inherits the unit's stdio (the journal) instead of failing, which is what `cmd`'s redirect did.
- Log lines end in `\n`, not `\r\n`. Nothing in `room/` parses them.
- The root is `app_root` (`$XDG_DATA_HOME/tsar/app`), not the exe's folder. A root that cannot be computed (HOME unset) is exit 3, the same as a missing `current.txt`, with the reason on stderr.
- `python.txt` is one absolute POSIX path with no quote that is a file (`install.read_python`'s POSIX shape).
- `path.txt` folders are joined into the child's PATH with `:`. A folder holding `:` is refused (exit 6) as well as upstream's `"%<>{}|*?`, because it cannot be carried in PATH.
- `--selftest` is not ported: it hashed the compiled exe for `room.install`, which skips the launcher on POSIX.

## D4 · A room's log needs a per-room drop-in (Task 4.4)

Upstream takes each room's log from rooms.json (`room_tasks.ps1` RoomLog: `<project_dir>/_scratch/room.log` for tsar, `<room_home>/room.log` otherwise), and a room's home can move (`registry.migrate_home`).
A template unit cannot know that, so `tsar room start|stop|restart <id>` writes `tsar-room@<id>.service.d/tsar.conf` replacing ExecStart with the room's own log, then `daemon-reload`s when it changed.
This is the counterpart of upstream's EnsureTask; the template's own ExecStart (`<data_root>/rooms/%i/room.log`) is only a fallback for an instance started some other way.

## D5 · `task_state` keeps the Scheduler's words (Task 4.5)

`status --json` is `room_tasks.ps1`'s RoomState and `switchboard_task.ps1`'s SwitchboardState field for field, so the engine's checks read unchanged values:

| systemd | task_state |
|---|---|
| unit not found, or (room) no `tsar room` drop-in yet | `Missing` |
| ActiveState active, activating, deactivating, reloading | `Running` |
| otherwise, enabled | `Ready` |
| otherwise | `Disabled` |

`stop` disables the unit as StopSelected disabled the task, so a stopped room reads `Disabled` (`room_stop.py` S1) and does not come back at the next login; `start` and `restart` enable it.
`failed` reads `Ready` when enabled, as a Windows task whose last run failed.
Switchboard-only fields on Linux: `task_name` is `tsar-switchboard.service`; `action_shape` is `stable` when the manager loads tsar's own file and it equals what setup renders now, `other` for anything else, `missing` when there is no unit; `task_form` is `exe` (tsar's unit) / `other` / `missing`; `helper_form` is always `missing`, because there is no restart-helper unit (D7).

## D6 · Every systemd act is fenced to tsar's own unit files (Tasks 4.5, 4.6)

`start`, `stop`, `restart` and `uninstall` act only when `systemctl --user show` reports the unit's FragmentPath as tsar's own file in `$XDG_CONFIG_HOME/systemd/user`.
A unit of the same name installed some other way is named and left alone.
This is also what keeps a test in a temp HOME from ever driving a real unit: the real manager does not load from the temp dir.

## D7 · Restart is `systemctl --user restart --no-block`; no helper unit (Task 4.5)

Upstream needed a separate Scheduler helper task so a room could restart itself from inside its own Job Object.
systemd's own job queue plays that part: `--no-block` hands the restart to the manager and returns.
When the caller runs inside the unit's own cgroup (`/proc/self/cgroup`) or passes `--no-wait`, `restart` returns at once with the status from before, `old_boot_id` set, and the note "restart accepted"; the caller proves the new boot by reading status later.
Otherwise it waits up to 300 s for a NEW boot id, as `room_tasks.ps1`'s restart did.

Waits: a room start 300 s (`$startWaitS`), the switchboard 120 s (my choice; I did not find `switchboard_task.ps1`'s own start wait), a stop's port-free check 10 s (40 x 250 ms).
`start` also stops early, by name, when the unit goes `failed` before the daemon answers.
`launch` is LaunchSelected: one of `launch requested`, `in progress`, `already running`, never waiting.

## D8 · Setup never downloads (Task 4.3)

- The clone source must be a local git repository (default: the workspace the binary was built from); a URL is refused by name.
- uv runs with `--offline`, `UV_OFFLINE=1` and Python downloads off. A cache miss is refused with the member's own command to fetch it.
- The Code Map runtime is only verified (`room.codeboard_runtime_cache verify`). A missing download is refused with the exact `prepare` line, which the member runs on their own yes.
- `room.vendor_mcp` runs only with `--signed-in`, the member's word, as upstream's flag. Without it the stage says what to run after signing in.

## D9 · Setup's re-run semantics (Task 4.3)

- The machine's zone goes to `room.init` on a fresh machine only. Later, a difference is reported with the `room.set_zone` line, never applied: the zone in the config may be the member's own choice.
- `room.install` runs only when `main`'s sha is not already selected, and refuses when the selected version is not an ancestor of it (bootstrap.check_probe).
- The switchboard is started; it is RESTARTED (and a running bundled room too) only when this run changed something it reads. The bootstrap instead always moved a running host (`--force-host`); here a no-change re-run changes nothing, as the plan's re-run test requires.
- A secret folder or file with group or other bits is narrowed (0700 folders, 0600 files); nothing is ever widened.
  Finding: `room.init` writes `switchboard_secret/flags.json` 0644 (its folder is 0700), so the first run narrows it. The engine's own writer could use `platform.secure_write`.

## D10 · path.txt is merged after `room.install` (Task 4.3) — OPEN

`room.install` rewrites `app/path.txt` on every install with only its Python's and git's folders.
Setup then merges in the vendor command-wrapper folders (where `claude`/`codex` are found on PATH, not their targets), `~/.local/bin` and tsar's own folder, keeping install's first.
**Open:** an install not run by setup (an engine self-update) drops those extras until the next `tsar setup`. A fix belongs to the engine (`install.tool_path` keeping extra folders, or reading them from a second file); that is not this crate's.

## D11 · Uninstall keeps the product clone (Task 4.6)

`src/` is removed by nobody: the bundled TSaR room's project folder is that clone, so it is the member's project, not program files.
Removed: running units stopped and disabled, the rendered units and `tsar room` drop-ins (only files carrying `# tsar-managed`), `app/`, and `$XDG_STATE_HOME/tsar/frame`.
Kept: `src/`, `machine/`, `rooms/`, `keys/`, `switchboard_secret/`, the Steward's home, sign-ins, caches, logs.

## D12 · `tsar paths --json` has three extra keys

`app_root`, `config_root` and `units_dir` are beside `room.platform`'s six roots (`data_root`, `product_root`, `cache_root`, `state_root`, `frame_state_root`, `runtime_dir`).
The drift test (Task 4.7) should compare the six shared keys. All six matched `room.platform` in a safe temp HOME on 2026-12-09.
