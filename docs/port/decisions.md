# Port decisions

Recorded up front (plan: port-situation-room-to-omarchy-rust). Later checkpoints append here.

1. **Product root is a git clone** at `$XDG_DATA_HOME/tsar/src`, made and updated by `tsar setup`. `room.install` keeps staging `app/<sha>`. The package ships binaries only.
2. **`tsar launch <verb>` replaces `tsar_launch.exe`.** The POSIX `room.install` skips `csc` and the `.vbs` files.
3. **systemd user units are rendered by `tsar setup`** into `$XDG_CONFIG_HOME/systemd/user`. This is the only source of units; the package ships none, so nothing shadows anything.
4. **Pane transport is JSON lines over AF_UNIX** (the CP5 contract). Pickle is never used across processes on POSIX.
5. **Upstream's `.codex/` is moved to `docs/upstream-codex/`**, so this workspace does not load upstream's Codex rules into Codex sessions. Revisit if you want it live.
6. **The engine clock is the machine config's `time_zone`**, which `tsar setup` sets from `/etc/localtime`.

## Merge notes

- Upstream imported with full history (`upstream` remote, `--allow-unrelated-histories`).
- `.gitignore` is the union of the scaffold's and upstream's, plus `/target/`.
- The scaffold's `src/.gitkeep` is removed.
- Scaffold `CLAUDE.md`, `AGENTS.md`, the project notes and `.planning/` kept.
- Upstream's `.gitattributes` kept: `room/config.py` is CRLF and `-text`, so its line endings are never renormalised.

## CP2 notes

7. **Task 2.2 · `shim.job_limits` is a recorded no-op on POSIX.** It returns `{"in_job": False, "posix": <why>}`. Windows probes the job this process sits in and tries a breakaway; POSIX has no job objects, and `run_in_job`'s group is made by `setsid()` in the child, which no ancestor can forbid, so there is nothing to probe.
8. **Task 2.2 · a job is a process group on POSIX** (`shim.run_in_job`, `shim.job_members`). The child is started with `platform.detached_kwargs()` (`start_new_session`), so it and everything it starts are in its group from birth; a timeout SIGKILLs the group before draining, and the group is SIGKILLed again on the way out. Three gaps a Windows job does not have: (a) a descendant that calls `setsid()` itself leaves the group; (b) if the daemon itself dies, the group is NOT killed (no `KILL_ON_JOB_CLOSE`), so `test_walk_job`'s "runner killed alone" guarantee does not hold on POSIX; (c) the final group kill runs after the leader is reaped, so in principle a pid wrap could land the id on a new group (negligible with pid_max 4M). Closing (a) and (b) needs a cgroup (a transient `systemd-run --user --scope`) or a subreaper; open for the orchestrator.
9. **Task 2.2 · `shim.created_at(handle)` takes a pid on POSIX** and returns its start tick (`/proc/<pid>/stat` field 22), the identity `alive`/`end_by_identity` compare. Callers that pass `int(proc._handle)` or an `OpenProcess` handle (`codex.py:1586`, `room_stop.py:54`, `chrome_sweep.py:85`) need a POSIX branch passing `proc.pid`; their owners do that. The pane half (`PseudoConsole`, `listen`, `_call` and its verbs, `run`, `run_headless`, `main`, `host_window`) raises `shim.PaneHostElsewhere` (a `ShimError`) naming tsar-pty (CP5); `ping` therefore reads a pane as down and `stop` falls back to ending the shim by identity.

### Task 2.4 · the path fence, POSIX mode
- `spawn.py` `use_disk`: on POSIX `additionalDirectories` is `["/"]`, the filesystem root, the same scope Windows' `"C:/"` grants. It widens only Claude's own launch scope; the room hook still judges every call, and the secret and config fences are unchanged.
- The resolver's mode is chosen by `platform.IS_WINDOWS`, never by `msys`. `rules.judge` passes `msys` only on Windows; on POSIX `resolve()` reads every shell command as bash by itself.
- Deviation (stricter than upstream, POSIX only): `resolve.secret_roots()` also covers `$XDG_DATA_HOME/tsar/machine` and `$XDG_DATA_HOME/tsar/app`, so no chair tool reads or writes them. Upstream judges `machine/rooms.json` as a config surface (a write asks @OC); on POSIX it is denied.
- POSIX only: a `PowerShell` call (Codex `pwsh -c`) is refused by name in `rules.judge`, not read in the wrong dialect.
- POSIX only: an `$XDG_*` variable unset, empty or relative in the room's own environment is unknown (the call is unparsed), never expanded to nothing.
- POSIX only: a relative token is judged against every `cd`/`pushd` target in the command as well as the cwd.
- POSIX only: a token holding `$` or starting with `~` is judged both expanded and as written (bash reads `"~/x"` and `'$HOME/x'` literally), and links are resolved by `realpath` on the un-normalised join, so `link/..` is followed as the kernel follows it.

## CP2 Task 2.9 additions (2026-12-09)

7. **Branch is `main`.** The scaffold made `master`; `room.install` accepts only a commit on `main` (upstream's own branch name), so the workspace branch was renamed `master` -> `main` (local only, no remote; undo with `git branch -m main master`).
8. **`machine_config` path checks follow the platform:** `check_path`/`check_pin` use `PurePosixPath` on POSIX, `PureWindowsPath` on Windows (it rejected every POSIX path, blocking pins and the roots).
9. **`rules._spell` spells a POSIX checkout root** (`["", *names]`, rendered with a leading separator). Before this the rows keyed to `@ROOT@` matched nothing on Linux and the poller logged a RulesError.
10. **`room.init` creates `switchboard_secret/` 0700** on POSIX (it was 0755 under a normal umask).
11. **Open, for CP4's `tsar setup`:** `room.install` refuses without the Code Map Node tarball in `$XDG_CACHE_HOME/tsar/codeboard-runtime` (a download, never done silently); `room.vendor_mcp` registers the canon MCP `tsar` entry in `~/.claude.json` and a chair refuses to seat without it; `room.init` requires `tsar-frame` on PATH. Setup must cover all three, with the download only on the member's yes.

## 12. Chair namespaces are case-exact on Linux (decided 2026-12-09)
`requests._owned` does not fold case on POSIX: an `X1_...` handoff is not chair `x1`'s. Stricter than Windows, kept on purpose; the Windows test has a POSIX twin.

## 13. Tests are isolated from the real machine home (2026-12-09)
`room/tests/machine_home.py` redirects HOME and XDG_* to a temp dir; test_init and test_bundled_room used to write into the real `$XDG_DATA_HOME/tsar/machine`. The full suite still needs a seeded scratch HOME with a `tsar` registry row, because `room.config` reads the registry at import.

## 14. Absolute paths inside code text are fenced on POSIX (2026-12-09)
On POSIX an absolute path embedded in code text (`open('<keys>/*')` in a heredoc or `python -c`) was judged as a relative name, so a wildcard over the key store was allowed. `resolve.EMBEDDED_RUN` now adds those paths on POSIX only. Sweep shapes added to `test_posix_fence_shell.py`.

## 15. `$(...)` stays stricter on POSIX (2026-12-09)
A command substitution or a bare `"\r$"` anchor is read as an unknown variable and asks @OC. Kept on purpose; loosening it would loosen the fence.

## 16. Config-name globs fold case on POSIX (2026-12-09)
Linux paths keep their case, so the lower-case `*/claude.md` globs never matched `CLAUDE.md`: a chair could write it with no ask. `rules._fold` lower-cases on POSIX only (secret, config, git-config and draft globs). It can only match more.

## 17. Room and switchboard lifecycle on POSIX (2026-12-09)
`room_tasks` and `switchboard_ctl` call `tsar room|switchboard <op> --json` with the Windows timeouts and receipt states. Restart helpers run as transient `systemd-run --user --scope` units named `tsar-restart-<id>-<op>`, outside the room cgroup. The switchboard start timeout is 150 s (tsar waits 120 s). `proof_batch` key `port_135` keeps its name on POSIX but its positive control is a loopback listener the read opens itself. `migrate_tasks` answers "already new".
**Open for CP6 Task 6.3:** `switchboard_ctl` recognises a version folder by `switchboard_task.ps1` and `launcher_src/TsarLaunch.cs`; move that marker before deleting those files. **Resolved in 18** (POSIX marker is `room/platform.py`).
**Open for CP5 Task 5.4:** `codex_spawn.py` also writes `inject.key` with `write_text` (world-readable); use `platform.secure_write`.

## CP6 Task 6.3: the Windows leftovers removed (2026-12-11)

Every removed file stays readable read-only at the imported upstream commit (`git show 376a3990ecf52efe6d78314909cbb4a657a953b1:<path>`, NOTICE).
`pushbroker/` and every Windows branch in `room/` are kept; a Windows branch that needed a removed file now refuses by name.

## 18. `Setup.exe`, `frame/`, `launcher/` and `room/launcher_src/` removed
- `Setup.exe` (upstream's Inno Setup build), `launcher/` (`TSaR.cs`, `build.ps1`: the app launcher) and `frame/` (the pywebview window and its tests) are replaced by the package and `tsar-frame` (CP3, CP6 6.1).
- `room/launcher_src/TsarLaunch.cs` is replaced by `tsar launch` (decision 2).
- **The switchboard marker moved** (the open item from 17): on POSIX `switchboard_ctl` recognises a version by `room/platform.py` (`POSIX_MARKER`, the platform seam every Linux-capable version ships), for a target and for the running host's own version; it no longer needs `TsarLaunch.cs` or `switchboard_task.ps1`. Windows keeps its two-file marker unchanged, so a Windows Steward move onto a port version refuses by name (`predates the exe launcher`). Tests: `test_switchboard_ctl` (POSIX target with neither file is accepted; one without the seam is refused).
- `room.install` on Windows refuses a Linux-port version (one tracking `room/platform.py` without the C# source) by name, instead of falling back to the legacy wscript launchers; upstream versions are unaffected. Test: `test_install` `test_a_linux_port_version_is_refused_by_name_on_windows_and_nothing_is_installed`.
- `room.init` on Windows still needs `frame\run.cmd`/`setup.cmd`; the refusal now says the port removed the Windows frame.
- `peer.frame_image` on Windows names `<product_root>\frame\.venv\Scripts\pythonw.exe`, which a port checkout no longer has: the gate refuses every caller (fail closed). Recorded in its docstring; nothing loosened.
- `room/tests/test_pick_home_drift.py` reads `frame/host.py` from the imported commit with `git show` (it already fell back to that); it now also checks that NOTICE names the same commit.
- Tests that read a removed file are skipped with a reason naming this decision, never deleted: `test_tsar_launch` (both classes), `test_install.ExeLauncher`, `test_tsar_exe.AppLauncher`, `test_init.test_the_frame_launcher_files_are_the_ones_the_launcher_names`.
- `.gitignore` lost its two `launcher/` lines; the export-neutral name table lost its `frame/tests/test_toasts.py` row (a stale row fails that test).

## 19. `room/room_tasks.ps1` removed
Replaced by `tsar room ... --json` (4.5). `room_tasks._invoke` (Windows only) refuses by name when the script is absent, before any `powershell.exe` runs.
`test_room_tasks`: the ps1-under-powershell classes skip with this reason on Windows too; `RoomTaskStatus` runs the wrapper's timeout tests against a stand-in path (subprocess is mocked); the one test that reads the script's text is skipped; `RemovedScript` proves the refusal.
Kept on purpose: `room/switchboard_task.ps1`, `room/restart_room.ps1` and the `.vbs` launchers. They were not on 6.3's list, the Windows branches in `room/` name them, and nothing on POSIX reads them.

## 20. `distro/preview/installer.iss` and `distro/preview/uninstall_tasks.ps1` removed
They were `Setup.exe`'s script and its uninstall step. `distro/preview/build.py` is kept: `check` still validates `release_inputs.ini`, while `lock` and `build` refuse by name, before running pip or a compiler, when the installer's inputs are gone (test in `test_preview_build`).
`bootstrap.py` (the spec for `tsar setup`), `release_inputs.ini`, `tsar.ico`, `starter_docs/` and `wheels/` are kept. The export-neutral email table lost its `installer.iss` row.

## 21. `TSaR_Agent_Setup/` removed
Its two parts were a PowerShell walk for Windows. The platform-neutral parts (FULL and LIMITED review, the universal canon, the first room's team, the anchor check, the engine refusals) are condensed into `docs/port/setup-neutral.md`.
`TSaR_Agent_Setup.md` (the index) is kept as a short pointer to `README.md` and that file. `SUMMARY_AND_START_HERE.md` (upstream's Windows guide) gains a one-line Linux note at the top.

## 22. References left on purpose
Comments that name a removed upstream file as the source of a port or a contract are left as they are: they point at the imported commit, which `git show` reads (`crates/tsar*/src/*.rs`, `crates/tsar/DECISIONS.md`, `room/layout.py`, `room/desktop.py`, `room/steward_watch.py`, `room/room_tasks.py`, `room/room_stop.py`, `room/install.py`, `web/index.html`, `web/switchboard/*.mjs`, `docs/upstream-README.md`).
`room/rules.toml` keeps its Windows row for `frame\.venv\Scripts\python.exe -m unittest frame.tests...` (a gate row; a command it matches now just fails to run), and `room/codemap_parts.py` keeps its `frame/*` glob (it matches nothing on this tree). Both are upstream rows kept for merges.
Also found: `packaging/arch/PKGBUILD` (6.1) carries the upstream URL, which the export-neutral name test did not list; a reviewed row was added beside the crates units' identical rows.
