# Windows inventory (Task 1.3)

The map CP2 works from: every file outside the tests tree that the plan's Windows search hits, with what each hit does, what happens to it on Linux, and which task owns it.

Search, run from the workspace root:

```
rg -n -i -e 'windll|winreg|msvcrt|wintypes|LOCALAPPDATA|APPDATA|USERPROFILE|schtasks|powershell|pwsh|wscript|\.vbs|\.ps1|\.cmd\b|\.exe\b|wt\.exe|taskkill|tasklist|wmic|WMI|GetExtendedTcpTable|CREATE_NO_WINDOW|DETACHED_PROCESS|creationflags|startfile|C:[\\/]|Scripts[\\/]|pythonw' room tools distro web
```

## Counts

- Hit lines: 3347 in 320 files.
- Per-file rows below: 110.
- `room/tests/`: 205 files, 2399 hits, one summary row.
- Prebuilt bundles (`web/codeboard/assets/`): 5 files, 7 hits, excluded (minified third-party code, false positives; `codeboard-runtime` had no hits).
- Dispositions: POSIX branch: 47; Windows-only and untouched: 6; no change: 27; platform seam: 17; refuse-by-name: 4; removed in CP6: 9.
- After CP6 Task 6.3 (2026-12-11): of the 9 "removed in CP6" rows, 2 were removed (`TsarLaunch.cs`, `room_tasks.ps1`) and 7 kept as Windows-only (not on 6.3's list); of the 4 `distro/preview` rows, 2 were removed (`installer.iss`, `uninstall_tasks.ps1`). Also removed, outside this search: `Setup.exe`, `frame/`, `launcher/`, `TSaR_Agent_Setup/` (decisions.md 18-21).

Dispositions are the plan's five, plus one this inventory needed: **no change (portable; false positive)** for a hit that is a docstring, a comment, an extension table, a CSS class or test data, where nothing runs differently on Linux.

## STOP-RULE verdict

**No new subsystem.** Every row lands in a task the plan already has: the platform seam (2.1/2.2), locks and secrets (2.3), the fence (2.4), peer (2.5), vendors (2.6), install and Code Map (2.7), the rest (2.8), the harness (2.9), the `tsar` CLI and systemd (4.x), the PTY (5.4), and removal (6.3). No re-estimate.

Things CP2 must not miss, found while reading:

1. **`room/chrome_sweep.py:38` is a second import blocker beside `shim.py`**: a module-level `ctypes.WinDLL("shell32")`, and `seatreg.py` and `steward_watch.py` import it at module level. 2.8 must make it lazy, or the engine does not import on Linux.
2. `os.environ["LOCALAPPDATA"]` (a KeyError, not a refusal) in `frame_client.py:14`, `service.py:41`, `switchboard_restart.py:38`, `registry.py:272`: each must go through the platform data dir.
3. `codeboard_languages.py:103` runs language servers suspended inside a Windows job (`shim.new_job`, `NtResumeProcess`), so it needs 2.1's POSIX `run_in_job`. It sits with 2.7 (Code Map), not 2.8.
4. The web linkifier and lists panel only recognise drive paths (`web/links.js:7`, `web/panels/lists.js:15`, and the fixture check `web/fixtures.js:640`). The search does not hit them (their regex is `[A-Za-z]:`). Without a POSIX branch no `/home/...` path is a link on Linux. A small change for 2.8, listed under "Not hit by the search" below.
5. `web/tests/run_page.mjs` (and `web/tools/walk.mjs`) start Chrome from a hardcoded Windows path and kill it with `taskkill`, so no web page test runs on Linux until 2.8 branches them.
6. `distro/preview/*` (Inno Setup `Setup.exe`) is marked Windows-only and untouched with 6.3 as owner: 6.3 decides whether it stays as upstream's or goes. `bootstrap.py` is read by 4.3 as the spec for `tsar setup`.

## Per-file rows

| File | Hit lines | What the hits do | Disposition | Owner |
|---|---|---|---|---|
| `distro/preview/bootstrap.py` | 67, 83, 85, 168, 454, 462 | What Setup seeds: absolute `git.exe` (67, 454), refuses unset LOCALAPPDATA (83-85, 462), `where.exe` probe (168). | Windows-only and untouched (read as the spec for `tsar setup`) | 4.3 |
| `distro/preview/build.py` | 1, 5, 12, 14, 35-36, 41, 43, 174, 177, 185 | Builds root `Setup.exe` with Inno Setup + `csc.exe` (1-43, 174-185). | Windows-only, kept: `check` runs; `lock`/`build` refuse by name without the removed inputs (decisions.md 20) | 6.3 |
| `distro/preview/installer.iss` | 1, 5, 16, 43, 48, 53, 66, 93, 147, 159, 168-172, 193, 198, 272-273, 305, 347, 354, 358, 361, 363-364, 374, 381, 384, 389, 393, 399, 402, 413, 416, 419, 430-431, 439-440, 485, 493-495, 509, 511-512 | Inno Setup script for `Setup.exe` (`{localappdata}`, `.exe`/`.ps1` steps). | **removed in CP6** (decisions.md 20) | 6.3 |
| `distro/preview/release_inputs.ini` | 1, 3, 8-9, 14-15, 20, 26-27 | Pinned Windows downloads (python amd64 exe, PortableGit, WebView2, Inno Setup). | Windows-only and untouched (kept; decisions.md 20) | 6.3 |
| `distro/preview/uninstall_tasks.ps1` | 7, 12-13, 47, 50, 65 | Uninstaller removes the Scheduled Tasks whose action is `tsar_launch.exe`/wscript. | **removed in CP6** (decisions.md 20) | 6.3 |
| `room/attachments.py` | 27 | `.ps1` MIME entry (27). | no change (portable; false positive) (extension table) | 2.8 |
| `room/canon_decls.py` | 24, 42, 105, 115 | Module-level `msvcrt` (24); `LK_NBLCK` byte lock (105-115) under a thread lock (42). | platform seam (platform lock) | 2.3 |
| `room/canon_pairs.py` | 12, 142, 144-145, 150 | `_process_started` via lazy kernel32 FILETIME (12, 135-150); `wintypes` imported at module level (safe on 3.14). | platform seam (platform `created_at`) | 2.8 |
| `room/canon_serve.py` | 6, 31 | Docstring LOCALAPPDATA group-config path (6); `.ps1` in `MANIFEST_EXTS` (31, data). | no change (portable; false positive) (docstring; extension list) | 2.8 |
| `room/canon_trust.py` | 32, 34 | Recomputes `%LOCALAPPDATA%\TSaR\switchboard_secret` as `~/AppData/Local/TSaR/...` with the stdlib (32-34); must match resolve's spelling. | platform seam (same dir as resolve/platform) | 2.8 |
| `room/chrome_sweep.py` | 11, 26, 30, 33, 38-40, 50, 52 | Ends Chrome children of a chair's worktrees: **module-level `ctypes.WinDLL("shell32")` (38)**, imported by `seatreg.py` and `steward_watch.py`, so it breaks engine import on Linux; CIM `Win32_Process` via `powershell.exe` (34, 49-57); `chrome.exe` image (11, 30); `CommandLineToArgvW` (39-40); WMI tick slack (33). | POSIX branch (/proc cmdline scan of chrome/chromium; lazy ctypes) - import blocker | 2.8 |
| `room/claude_knock.py` | 63, 66, 68-69, 74 | `_process_started` reads creation time via lazy `WinDLL("kernel32")` + `wintypes` FILETIME (56-74). | platform seam (platform `created_at`) | 2.8 |
| `room/cli_path.py` | 3, 19 | Task Scheduler PATH note (3); `~/.local/bin/claude.exe` (19). | POSIX branch (`claude` without .exe; mise wrapper) | 2.6 |
| `room/codeboard_language_catalog.py` | 4, 7, 107 | Language servers launch pinned `node.exe` (4, 7, 107). | POSIX branch (`node` per manifest) | 2.7 |
| `room/codeboard_languages.py` | 47, 103 | Windows env allowlist (47); language server started suspended into a job: `shim.new_job`, `AssignProcessToJobObject`, `ntdll.NtResumeProcess`, `shim.CREATE_NO_WINDOW/CREATE_SUSPENDED` (103). | platform seam (platform `run_in_job`; POSIX env allowlist) | 2.7 |
| `room/codeboard_runtime_cache.py` | 21, 102, 104, 155-156, 178 | Zip-only Node runtime, pins `node.exe` + licences (21, 102-104, 155-178). | POSIX branch (Linux Node tarball, `bin/node`) | 2.7 |
| `room/codeboard_semantic.py` | 239 | `CREATE_NO_WINDOW` via getattr (239). | POSIX branch (already 0 off Windows) | 2.7 |
| `room/codemap_scan.py` | 31 | `.exe` in `BINARY_EXT` (31). | no change (portable; false positive) (extension table) | 2.8 |
| `room/codex.py` | 158, 160, 213, 237, 267, 368, 376, 384, 461, 491, 624-626 | Shell `WRAPPERS` pwsh/powershell unwrapping (158-160, 368-384, 461); `CREATE_NO_WINDOW` via getattr (213, 491); `USERPROFILE` before `HOME` for CODEX_HOME (237, 267); `taskkill /T /F` on close (623-626). | POSIX branch (killpg for taskkill; wrapper table gains bash -c) | 2.6 |
| `room/codex_inspect.py` | 66-67, 166 | `child_names` via powershell CIM `ParentProcessId` (66-67); CODEX_HOME via USERPROFILE (166). | POSIX branch (/proc children) | 2.6 |
| `room/codex_pane.py` | 228 | CODEX_HOME falls back `USERPROFILE` -> `HOME` -> `~` (228). | POSIX branch (already works: HOME fallback) | 2.6 |
| `room/decls_cutover.py` | 24, 29, 31-32 | Finds `canon_librarian` python.exe pids with powershell `Get-CimInstance` (24-32), fail-closed. | POSIX branch (/proc cmdline scan) | 2.8 |
| `room/deletes.py` | 92 | Docstring (92): retired homes under `%LOCALAPPDATA%\TSaR\rooms`; code uses `registry.default_home`. | no change (portable; false positive) (docstring; path follows registry) | 2.8 |
| `room/drift.py` | 37, 111, 233, 252, 257 | `CREATE_NO_WINDOW` via getattr (37, 111, 233, 257); message `%USERPROFILE%\.local\bin` (252). | POSIX branch (flag already 0 off Windows; message only) | 2.6 |
| `room/fable.py` | 44, 46 | `ENV_ALLOW` Windows variable set (44-46). | platform seam (platform env allowlist) | 2.8 |
| `room/feed.py` | 132-138, 143, 145 | `_open_shared` (128-151): lazy `msvcrt`+`CreateFileW` open with FILE_SHARE_DELETE so a reader never blocks the shim pruning a segment. | POSIX branch (plain `open()`; POSIX unlink never blocks on an open fd) | 2.8 |
| `room/files.py` | 35, 88, 91, 101 | Open a file: `os.startfile` (35, 88-91), reveal with `explorer.exe /select` (101). | POSIX branch (`xdg-open`, `gio open`/file manager) | 2.8 |
| `room/flags.py` | 4 | Docstring (4): flags at `%LOCALAPPDATA%\TSaR\switchboard_secret\flags.json`; code goes through the resolve dir. | no change (portable; false positive) (docstring; path follows resolve) | 2.8 |
| `room/frame_client.py` | 14 | Frame broker client: state dir `os.environ["LOCALAPPDATA"]` (14; KeyError on Linux). | refuse-by-name (answers 501 by name; state dir via platform) | 2.8 |
| `room/gh_remote.py` | 81, 83, 87, 89-90, 105 | `current_which` reads the machine/user PATH from `winreg` inside a guarded import (81-90; a box without winreg adds nothing); `.\gh.exe` note (105). | POSIX branch (already safe: guarded import, `shutil.which`) | 2.8 |
| `room/guests.py` | 69, 494, 506 | `CREATE_NO_WINDOW` via getattr (69, 494, 506). | POSIX branch (already 0 off Windows) | 2.8 |
| `room/hook_codex.py` | 19, 51 | Docstrings (19, 51): Codex runs hook commands through PowerShell, so the command is written plain `python path Event`. | no change (portable; false positive) (plain form already shell-neutral) | 2.6 |
| `room/init.py` | 25, 52, 54, 92 | Refuses an unset LOCALAPPDATA (25, 52-54); requires `frame/run.cmd`, `frame/setup.cmd` (92). | POSIX branch (platform data dir; frame files = `tsar-frame`) | 2.7 |
| `room/install.py` | 7, 9, 14, 16, 18, 61-63, 65, 85, 87, 255, 280, 296, 327, 329 | Installer: layout under `%LOCALAPPDATA%\TSaR\app` (9, 85-87), compiles `tsar_launch.exe` with in-box `csc.exe` (14-16, 63-65, 255, 296), wscript/exe task-action gate (280). | POSIX branch (stage under XDG data dir; no csc/exe; launch is `tsar launch`) | 2.7 |
| `room/keystore.py` | 1, 26, 39-44, 46, 119, 126 | Deploy-key store `%LOCALAPPDATA%\TSaR\keys`; module-level `msvcrt` lock (26, 119-126); hardcoded `C:\Windows\System32` ssh-keygen/ssh/icacls and `C:\Program Files` git/gh (39-44); Windows `CHILD_ENV` (46). Secret written with no chmod. | platform seam (lock, tool paths via `shutil.which`, `chmod 600` instead of icacls) | 2.3 |
| `room/launcher_src/TsarLaunch.cs` | 2-3, 11, 13, 72 | C# launcher compiled to `tsar_launch.exe`; runs `cmd.exe /c` hidden with log redirect (2, 13, 72). | **removed in CP6** (replaced by `tsar launch`, 4.2; switchboard marker moved, decisions.md 18) | 6.3 |
| `room/layout.py` | 25, 32, 37, 41, 49-50, 54, 58-59, 63-65, 77-78, 81-94, 126, 142, 150, 162, 180, 203, 221 | Saved layouts: lazy `WinDLL("user32"/"shcore")` monitor/window placement for WT and Chrome app windows (25-221); `C:\Program Files\...\chrome.exe` (32); `FRAME_STATE` from LOCALAPPDATA (37). | refuse-by-name (save/restore refuse by name; Hyprland placement not ported) | 2.8 |
| `room/lists.py` | 54, 67, 70 | List targets accept only drive paths `C:\...` / `file:///C:/` (54-70). | POSIX branch (accept absolute POSIX paths) | 2.8 |
| `room/machine_config.py` | 3 | Docstring (3): config at `%LOCALAPPDATA%\TSaR\machine\config.json`; code derives it from `registry.machine_path()`. | platform seam (inherits registry's data dir; docstring only) | 2.3 |
| `room/mcp.py` | 1226, 1598 | Tool description text: drive paths opened in Explorer (1226); move-home target `%LOCALAPPDATA%\TSaR\rooms\<id>` (1598). | POSIX branch (wording only, follows files.py/registry) | 2.8 |
| `room/mods/room-receipts/hooks/native.test.ts` | 5, 7 | TS mod test fixtures `C:/rooms/...`, cwd `C:/w` (5-7). | no change (portable; false positive) (test data) | 2.8 |
| `room/mods/room-receipts/hooks/receipts.test.ts` | 3, 109, 114, 118 | TS mod test fixtures with `C:/rooms/...` chair dirs (3, 109-118). | no change (portable; false positive) (test data; string paths) | 2.8 |
| `room/peer.py` | 5, 9, 20, 26, 36, 40, 46-49, 54-56, 58, 76-77, 95-96, 101, 103, 134, 148-149, 156, 164, 173, 176-177, 196 | Frame/peer gate: `GetExtendedTcpTable` owner-pid of a loopback socket (54-58), Toolhelp parent walk (76), `OpenProcess` image+times (95-103), `frame_image` = `frame/.venv/Scripts/pythonw.exe` (36-40), `msedgewebview2.exe` (26), `_base_pythonw` (148-156), `FRAME_STATE` from LOCALAPPDATA (134), vendor ancestor `claude.exe`/`codex.exe` (196). | POSIX branch (/proc/net/tcp + /proc/<pid> for owner/parents; frame image = `tsar-frame`) | 2.5 |
| `room/pin_codex.py` | 5, 33, 49, 52, 54, 56-57, 59, 61, 67, 80, 144, 148 | Finds `codex.exe` under `npm root -g` (5, 49-61, 144-148); `CREATE_NO_WINDOW` (33, 54, 67, 80). | POSIX branch (mise wrapper: resolve real binary, never pin mise) | 2.6 |
| `room/preview_setup.py` | 50-51, 53, 56-57, 60, 90, 228-230, 232, 235, 237 | Pinned Windows vendor downloads `claude.exe`, `codex.exe` package (50-57); signature check through `powershell.exe` Get-AuthenticodeSignature (60, 228-237, `C:\Windows` 235); `_tsar_dir` from LOCALAPPDATA (90). | refuse-by-name (Windows vendor fetch/sign check refuses by name on Linux; data dir via platform) | 2.8 |
| `room/registry.py` | 12, 27-28, 181, 186, 240, 242, 244, 272 | Machine registry `%LOCALAPPDATA%\TSaR\machine\rooms.json` (27-28, 240-244, 272); module-level `import msvcrt` (12) with `LK_LOCK` file lock (181-186). | platform seam (lock + data dir via platform.py; `fcntl.flock`) | 2.3 |
| `room/resolve.py` | 19, 22, 40, 43-44, 50, 63, 76, 98, 106, 168, 174, 180, 182, 188-191, 201, 217, 226, 239-240, 347, 350, 353, 355-356, 361-362, 392, 413, 653, 731, 735, 806, 810, 836, 876, 899, 911-912, 915, 929, 933-934, 1022, 1042, 1051, 1166-1167, 1226, 1303, 1321, 1323, 1335-1336, 1342 | The path fence: Windows spellings (`\\?\C:\`, `C:\`, `/c/x` MSYS 63-76, 929-934), `HOME_VARS` incl. `userprofile` (98), `%LOCALAPPDATA%\TSaR\<leaf>` protected roots (168-240, `_product_dirs` 188-191), PowerShell quoting/scriptblock parsing (347-413, 653, 1022-1051, 1226, 1303-1342), `.exe` verb normaliser (911-915). | POSIX branch (POSIX mode: `/`-rooted paths, XDG product dirs, bash-only parse) | 2.4 |
| `room/restart_room.ps1` | 4-5 | Command-line restart: reads `%LOCALAPPDATA%\TSaR\app\python.txt` (4-5). | Windows-only, kept (not on 6.3's list; Windows branches name it; POSIX uses `tsar room restart`, 4.5; decisions.md 19) | 6.3 |
| `room/restart_room.vbs` | 2-3, 20, 22-29, 31, 33, 36, 38, 40 | WScript restart helper for a room. | Windows-only, kept (not on 6.3's list; Windows branches name it; POSIX uses `tsar room restart`, 4.5; decisions.md 19) | 6.3 |
| `room/restart_switchboard.vbs` | 2-3, 19, 21-26, 28, 30, 33, 35, 37 | WScript restart helper for the Steward. | Windows-only, kept (not on 6.3's list; Windows branches name it; POSIX uses `tsar switchboard restart`, 4.5; decisions.md 19) | 6.3 |
| `room/room_stop.py` | 13, 20, 59, 77, 138, 166, 270, 272, 406, 417 | Stop proof: `identity_state`/`pid_state` via `shim.k32.OpenProcess` + `wintypes.DWORD` exit codes (13, 45-80); WMI creation-time slack (20, 138-166, 406-417); GLOBAL census of python/pythonw/wt/claude/node/codex from `room_tasks.ps1` ProofBatch (270-272). `proved_stopped` gates the fleet and `tools/fence_check.py`. | POSIX branch (platform alive/created_at from /proc; census from `tsar room status --json`) | 2.8 |
| `room/room_tasks.ps1` | 77, 93-94, 105-106, 109, 114-115, 117, 122-123, 131, 148, 152, 157-158, 162, 217, 238, 348, 422, 429-430, 441, 464-465 | Scheduled Task status/run/stop for rooms, CIM `python.exe/pythonw.exe` ProofBatch census (77), LOCALAPPDATA app root (93-94). | **removed in CP6** (`tsar room ... --json`, 4.5; Windows wrapper refuses by name, decisions.md 19) | 6.3 |
| `room/room_tasks.py` | 17, 52, 85, 88, 98, 110-111, 338 | Runs `room_tasks.ps1` via `powershell.exe -ExecutionPolicy Bypass` (17, 52, 98-111); `schtasks /Query` (85-88); restart receipt (338). | POSIX branch (calls `tsar room ... --json`) | 4.7 |
| `room/roster.py` | 28 | Error text: `claude` not on PATH or in `%USERPROFILE%\.local\bin` (28). | POSIX branch (message names `~/.local/bin`) | 2.6 |
| `room/rules.py` | 44, 101, 264, 367-368, 374, 376-377, 407, 409, 427, 437, 461, 514, 695, 701, 710, 750, 800, 808, 820-822, 1002-1003, 1112, 1217, 1241-1242, 1294, 1401, 1566, 1584, 1602, 1604, 1728, 1799, 1874, 1925, 1994, 1999, 2001, 2039, 2056, 2065, 2069, 2082, 2100, 2110, 2267, 2336 | Rule engine: `SHELLS = (Bash, PowerShell)` (44), `msys=tool == "Bash"` drive rewrite (157/514/695), pwsh under LOCALAPPDATA for the stop rule (367-377, 407-437), `C:\projects` containment (427-461, 1003, 1925), `git(.exe)` matchers (750-1874), PowerShell CIM monitor reads (1999-2110), `.ps1` parse check (2056-2069). | POSIX branch (POSIX mode; PowerShell-only rules dormant) | 2.4 |
| `room/rules.toml` | 9, 19, 70-71, 77, 84, 91-92, 99-100, 107-108, 117, 119, 125-126, 135-136, 144-145, 152-153, 161, 168-169, 176, 188-189, 197-198, 205, 213-214, 221, 234-235, 244, 247, 253-254, 260-261, 271-272, 274, 281, 285, 289-291, 295, 299, 301, 311-312, 319-320, 327-328, 333-334, 338, 340, 342, 350-351, 358-359, 361, 369-370, 376-377, 383, 390-391, 453, 455, 507, 515 | Rule data: `tool = ["Bash", "PowerShell"]` rows, `@ROOT_BS@` backslash forms, `frame\.venv\Scripts\python.exe` unittest rule (169), `claude(.exe)`, `python(.exe) -m http.server`, Git-for-Windows `env.exe` (274), CIM/WMI chrome.exe stop rule (290-301). | POSIX branch (POSIX spellings beside the Windows ones) | 2.4 |
| `room/run_room.vbs` | 2, 22, 24-26, 30, 44, 48 | WScript launcher for a room task (legacy wscript action form). | Windows-only, kept (not on 6.3's list; Windows branches name it; POSIX uses systemd user units, 4.4; decisions.md 19) | 6.3 |
| `room/run_switchboard.vbs` | 3-4, 19, 21-25, 27, 29, 32, 34, 40 | WScript launcher for the Steward task. | Windows-only, kept (not on 6.3's list; Windows branches name it; POSIX uses systemd, 4.4; decisions.md 19) | 6.3 |
| `room/runner.py` | 18, 189, 192 | Runner task at `C:\ProgramData\TSaRRunner` (18) started with `schtasks.exe /run` (189-192). | refuse-by-name | 2.8 |
| `room/runtime.py` | 54, 57, 59, 207, 759 | Code Map runtime `node/node.exe` (207); `row.exe` vendor manifest field (54-59, 759, data name only); `load_or_make_token` writes the token with no chmod (not a hit line). | POSIX branch (`node/bin/node`) | 2.7 (token write: 2.3) |
| `room/scaffold.py` | 33, 174, 179 | Module-level `msvcrt` (33); `LK_LOCK` scaffold lock (174-179). | platform seam (platform lock) | 2.3 |
| `room/service.py` | 26-27, 38-39, 41 | Builtin Steward descriptor: home and workspace under `%LOCALAPPDATA%\TSaR` (26-41, `os.environ["LOCALAPPDATA"]` KeyError on Linux). | platform seam (data dir from `room/platform.py`) | 2.4 |
| `room/shim.py` | 22, 36, 44-48, 50, 77, 81, 85, 90-96, 98-99, 107-108, 111, 117-119, 122-146, 149, 157-159, 190, 209, 238, 252, 285-286, 298, 314-316, 320, 324, 328, 342, 347, 361, 367, 386, 406, 438-439, 530, 537, 553, 1108, 1124, 1131 | Module-level `ctypes.WinDLL` kernel32/user32 (44-45) and ntdll (285): ConPTY pseudoconsole, job objects, process handles/creation times, memory, `CREATE_NO_WINDOW`/`CREATE_SUSPENDED`; pane side reached by `wt.exe` (22). The library every other process site calls (`alive`, `created_at`, `end_by_identity`, `run_in_job`, ...). | platform seam (library behind `room/platform.py`) + POSIX branch for the pane `_call` | 2.1 / 2.2 (pane `_call` POSIX path: 5.4) |
| `room/spawn.py` | 276, 300, 399, 418, 509, 553, 594 | `use_disk` writes `additionalDirectories: ["C:/"]` (276); `wt.exe new-tab` pane launch (399, 553); `DETACHED_PROCESS/CREATE_NEW_PROCESS_GROUP/CREATE_NO_WINDOW` (300, 418); `%USERPROFILE%\.local\bin` claude messages (509, 594). | POSIX branch (`/` for use_disk; pane via `tsar-pty`; `start_new_session`) | 2.4 (use_disk lines) / 5.4 (rest) |
| `room/steward_judge.py` | 124 | Steward commands judged as tool `PowerShell` (124). | POSIX branch (judge as `Bash` on POSIX) | 2.4 |
| `room/steward_link.py` | 46 | Comment only (46): a stop's timeout covers the task stop and PowerShell proof. | no change (portable; false positive) (comment) | 2.8 |
| `room/steward_rules.toml` | 8, 14-15, 21-22, 28-29, 36, 45, 54, 63, 72, 81, 90, 99, 108 | Steward rule data: `git(?:\.exe)?` matchers, `C:\projects` note (8), `tool = ["Bash", "PowerShell"]`. | POSIX branch | 2.4 |
| `room/steward_settings.py` | 3 | Docstring (3); code uses `resolve.steward_dir()`. | no change (portable; false positive) (docstring; path follows resolve) | 2.8 |
| `room/steward_watch.py` | 21, 39 | Memory watch: `MARKERS` use backslash Windows paths incl. WebView2 profile `\tsar\frame\webview` (38-39); census via `chrome_sweep._ps` CIM (not a hit line, 61); `claude.exe` naming (21). | POSIX branch (/proc census; `/` markers) | 2.8 |
| `room/stream.py` | 32, 73, 105 | `CREATE_NEW_PROCESS_GROUP/CREATE_NO_WINDOW` (32, 73); `taskkill /T /F` (105). | POSIX branch (`start_new_session` + `os.killpg`) | 2.6 |
| `room/switchboard.py` | 279 | Docstring only (279): the fleet gate's `prove` is injectable so a test never starts PowerShell; the real proof is `room_stop.proved_stopped`. | POSIX branch (follows room_stop; no code at this line) | 2.5 |
| `room/switchboard_creds.py` | 12 | Docstring (12): credentials under `%LOCALAPPDATA%\TSaR\switchboard_secret` via `resolve.switchboard_secret_dir`; secret written with no chmod. | platform seam (dir via resolve/platform; add `chmod 600`) | 2.3 |
| `room/switchboard_ctl.py` | 8, 28-30, 60, 86, 107 | Runs `switchboard_task.ps1` via powershell (30, 60); task shape `exe/wscript` (8, 86, 107). | POSIX branch (calls `tsar switchboard ...`) | 4.7 |
| `room/switchboard_guest.py` | 135, 142, 146 | Guest identity: `peer.vendor_ancestor(pid, ("claude.exe", "codex.exe"))` (135-146). | POSIX branch (image names without `.exe` via peer) | 2.5 |
| `room/switchboard_hidden.vbs` | 13, 15-21, 23, 28-29, 31 | WScript hidden-window runner with log file argument. | Windows-only, kept (not on 6.3's list; Windows branches name it; POSIX uses systemd, 4.4; decisions.md 19) | 6.3 |
| `room/switchboard_letters.py` | 41 | Docstring (41); code uses `registry.machine_path()`. | no change (portable; false positive) (docstring; path follows registry) | 2.8 |
| `room/switchboard_restart.py` | 6-7, 12, 38 | Restart helper is a Scheduler task `tsar_launch.exe restart-switchboard` (6-7); receipt under `%LOCALAPPDATA%\TSaR\switchboard` (12, 38; `os.environ[...]` KeyError on Linux). | POSIX branch (`tsar switchboard restart` + platform data dir) | 4.7 |
| `room/switchboard_rooms.py` | 35, 577 | `IDLE_TASK_STATES` are Scheduled Task states from `room_tasks.ps1` (35); moving a room home to `%LOCALAPPDATA%\TSaR\rooms\<id>` (577). | POSIX branch (states from `tsar room status`; home via registry) | 2.8 |
| `room/switchboard_task.ps1` | 4, 12-15, 18, 22-23, 28, 33-34, 52, 57, 59, 63-64, 119, 136, 168, 194 | Scheduled Task ensure/stop for the Steward: `tsar_launch.exe` action vs legacy `wscript run_switchboard.vbs` (4-13...). | Windows-only, kept (not on 6.3's list; Windows branches name it; POSIX uses `tsar switchboard ...`, 4.5; decisions.md 19) | 6.3 |
| `room/telegram.py` | 7 | Docstring (7): pairing under `%LOCALAPPDATA%\TSaR\telegram_secret`; code uses `resolve.pairing_dir()`. | no change (portable; false positive) (docstring; path follows resolve) | 2.8 |
| `room/telegram_route.py` | 17, 69, 79, 106, 110 | Module-level `msvcrt` (17); `LK_NBLCK` single-owner lock (69-79) and `LK_LOCK` ~10 s retry (106-110). | platform seam (platform lock: non-blocking + bounded retry) | 2.3 |
| `room/terminal.py` | 1, 3, 35, 120 | Owner's interactive terminal is a ConPTY PowerShell (`SHELLS = pwsh.exe, powershell.exe` 35; 503 by name 120). | POSIX branch (owner shell via `tsar-pty serve`, `$SHELL`) | 5.4 |
| `room/transcript.py` | 6 | Docstring (6): slug example `c:\work\tsar`; `slug()` replaces every non-alphanumeric char, so `/home/x` -> `-home-x` already. | no change (portable; false positive) | 2.8 |
| `room/trust_step.py` | 31 | Docstring (31): a key named from strings in the installed `claude.exe`. | no change (portable; false positive) (docstring) | 2.8 |
| `room/universal_apply.py` | 4, 20, 22 | Default universal folder under `%LOCALAPPDATA%\TSaR\machine\universal`; refuses unset LOCALAPPDATA (4, 20-22). | platform seam (platform data dir) | 2.8 |
| `room/vendor_mcp.py` | 6-7 | Docstring (6-7): `--python` from `%LOCALAPPDATA%\TSaR\app\python.txt`, forwarder `canon_stdio.py` there; missing file refuses by name. | platform seam (install root from platform data dir) | 2.8 |
| `room/vendors.py` | 7, 31, 68, 80, 96, 140, 144 | `codex-win32-x64/.../codex.exe` (96); `npm.cmd` (140); `CREATE_NO_WINDOW` (31, 68, 80, 144); `Chair.exe` field name (7). | POSIX branch (linux-x64 codex path; `npm`) | 2.6 |
| `room/walk.py` | 45-46 | `ENV_ALLOW` is the Windows variable set (COMSPEC, LOCALAPPDATA, PATHEXT, SYSTEMROOT, USERPROFILE...) (45-46). | platform seam (platform env allowlist: HOME, PATH, LANG, XDG_*) | 2.8 |
| `room/worktrees.py` | 43 | `DISTRO_REPO = "C:/projects/distro/TSaR"` hardcoded (43). | POSIX branch (config/platform path) | 2.8 |
| `tools/push_broker_admin.py` | 25, 303, 432, 616 | Push broker admin: refuses unless `os.name == "nt"` and elevated (`windll.shell32.IsUserAnAdmin`, 25); `ssh-keygen.exe` (303); `CREATE_NO_WINDOW` (432); `C:\ProgramData\TSaRPush` (616). | Windows-only and untouched (refuses by name off Windows already) | 2.8 |
| `tools/push_bundle.py` | 1 | Docstring (1): `--git <git.exe>`. | no change (portable; false positive) (docstring) | 2.8 |
| `tools/seam_run.py` | 10, 12-13, 44, 57, 59, 67, 136, 141 | Seam test harness: sandboxes LOCALAPPDATA (10-13, 44, 136-141), secret roots in `~/AppData/Local/TSaR` spelling (57-59), port listener via powershell `Get-NetTCPConnection` (67). | POSIX branch (sandbox the platform data dir; `ss`/proc listener) | 2.9 |
| `web/fixtures.js` | 11-17, 26, 37, 70-72, 74, 77, 80, 128, 131-132, 146, 158, 165-167, 170-172, 364-365, 367, 438, 497, 499, 545, 588 | Page fixtures use `C:/projects/sample/...` and `C:\Users\you\AppData\Local\TSaR` paths; fake create refuses a non-drive path (640, not a hit line). | POSIX branch (fixture create accepts POSIX paths; data may stay) | 2.8 |
| `web/fixtures_codex.js` | 427, 451, 476, 574, 623 | Codex transcript fixtures with `C:\projects\...` and PowerShell `Set-Content` bodies (427-623). | no change (portable; false positive) (fixture text) | 2.8 |
| `web/room.css` | 931-937 | `.cmd-batch`, `.cmd-row`... class names (931-937) match `\.cmd\b`. | no change (portable; false positive) | 2.8 |
| `web/tests/run_page.mjs` | 22, 39 | The web page-test runner: hardcoded `C:\Program Files\...\chrome.exe` (22) and `taskkill /T /F` tree kill (39). Without a branch no web page test runs on Linux. | POSIX branch (chromium from PATH; `process.kill(-pid)`) | 2.8 |
| `web/tests/test_activity_cap.mjs` | 32 | Fixture tool_use text with `C:/x/f<n>.py` (32). | no change (portable; false positive) (test data) | 2.8 |
| `web/tests/test_cmds.mjs` | 43, 82 | `.cmd-text`/`.cmd-batch` selectors (43, 82) match `\.cmd\b`. | no change (portable; false positive) | 2.8 |
| `web/tests/test_conversation_cap.mjs` | 70 | Fixture tool_use text with `C:/x/f<n>.py` (70). | no change (portable; false positive) (test data) | 2.8 |
| `web/tests/test_copy_selection.mjs` | 48 | Fixture item text naming PowerShell and `C:/projects/...` (48). | no change (portable; false positive) (test data) | 2.8 |
| `web/tests/test_file_links.mjs` | 33, 53, 55, 57, 59-60, 68, 77 | Asserts drive paths (`C:\projects\...`, `C:\Windows\notepad.exe`) linkify and open via files API (33-57). | POSIX branch (add POSIX-path cases beside `web/links.js`) | 2.8 |
| `web/tests/test_huddle_activity.mjs` | 32 | Fixture tool_use text with `C:/x/alpha.py` (32). | no change (portable; false positive) (test data) | 2.8 |
| `web/tests/test_lists.mjs` | 173-175, 191-192, 194-195, 199, 204 | List panel tests: drive-path link targets open via the files API (173-195); a `.ps1` is "shown in Explorer, not opened" (199-204). | POSIX branch (add POSIX cases beside `web/panels/lists.js`) | 2.8 |
| `web/tests/test_md_links.mjs` | 16, 19-20, 23, 28, 31, 35-36, 38, 47, 51 | Asserts the linkifier recognises `C:\...` and `C:/...` (16-20...). | POSIX branch (add POSIX cases beside `web/links.js`) | 2.8 |
| `web/tests/test_reviews_card.mjs` | 27-29 | Fixture review paths `C:/work/...` (27-29). | no change (portable; false positive) (test data) | 2.8 |
| `web/tests/test_steward_masthead_tabs.mjs` | 100, 105 | `.cmd-text` selectors (100, 105) match `\.cmd\b`. | no change (portable; false positive) | 2.8 |
| `web/tests/test_steward_page.mjs` | 43 | Fixture flags source `C:/x/flags.json` (43). | no change (portable; false positive) (test data) | 2.8 |
| `web/tests/test_steward_tabs.mjs` | 100 | `.cmd-text` selector (100) matches `\.cmd\b`. | no change (portable; false positive) | 2.8 |
| `web/tests/test_switchboard_page.mjs` | 116, 118, 133-134, 159-160, 164, 169, 173-174, 256, 265, 323, 336, 361, 420-421, 427 | Create/configure form tests with `project_dir: "C:/p/beta"` etc. (116-265). | no change (portable; false positive) (test data; POSIX case optional) | 2.8 |
| `web/tools/walk.mjs` | 16, 264 | Dev walk tool: `C:\Program Files\...\chrome.exe` (16), `taskkill /T /F` (264). | POSIX branch (chromium on PATH; `process.kill(-pid)`) | 2.8 |

## Tests tree (one summary row)

| Tree | Files | Hits | What the hits do | Disposition | Owner |
|---|---|---|---|---|---|
| `room/tests/` | 205 | 2399 | Windows paths in fixtures, ctypes/msvcrt/`powershell` fakes and patches, `.exe` names and `LOCALAPPDATA` sandboxing in the unittest suite. | Each test follows its module: a POSIX branch gets POSIX cases; a Windows-only path is skipped by name off Windows, never deleted. | the task that owns the module under test (1.4 records the red baseline) |

## Not hit by the search, found while reading

| File | Line | What | Disposition | Owner |
|---|---|---|---|---|
| `web/links.js` | 7 | `LINK` regex recognises `https?://` and `[A-Za-z]:[\\/]` paths only | POSIX branch (absolute `/` paths) | 2.8 |
| `web/panels/lists.js` | 15 | `LOCAL_PATH = /^[A-Za-z]:[\\/]/` | POSIX branch | 2.8 |
| `room/seatreg.py` | 32 | imports `chrome_sweep` at module level (the import blocker above) | fixed by the chrome_sweep row | 2.8 |

