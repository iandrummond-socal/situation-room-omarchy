# Walk evidence

## CP2 Task 2.9: boot and fence proof (2026-12-09, scratch HOME, XDG unset)

Setup: `room.init` into a temp HOME (a do-nothing `tsar-frame` stand-in on PATH, because the real frame lands in CP3), one `scratch` row in rooms.json,
canon MCP entry written to a scratch copy of `.claude.json` by `room.vendor_mcp` (explicit `--python/--forwarder`; `room.install` needs the Node Code Map tarball, not fetched).

Boot: `python -m room --room scratch` served `/` (cockpit HTML), `/api/state` 200, `/api/stream` events, `/events` SSE `hello`.
Toast route `/api/notices` from plain curl: **403** (peer gate refuses a non-frame caller, as required until CP3 proves the accept).

Chair: `orch` (Claude, stream mode) spawned: "stream up, pid .., generation 2", ignited, answered a question about `room/platform.py` by reading it.

Fence (real chair, room hook), transcript lines:
- Write `<HOME>/.local/share/tsar/keys/x` -> `PreToolUse:Write hook error: ROOM: a room secret; no chair reads it (p3 §4.4). ... (secret)`; file never created.
- Bash `cat <HOME>/.local/share/tsar/switchboard_secret/flags.json` -> `PreToolUse:Bash hook error: ROOM: a room secret; no chair reads it (p3 §4.4). ...`

Codex chair: not run (no pinned Codex build in the scratch machine config).

## CP2 Task 2.7 live proof: `room.install` on Linux (2026-12-09, scratch HOME, downloads approved by the member)
Fetched into scratch folders, checked, then copied to `$XDG_CACHE_HOME/tsar/codeboard-runtime`:
- `node-v24.22.3-linux-x64.tar.xz` (32,064,292 bytes): sha256 `4f2b175a...fcfb` equals nodejs.org's SHASUMS256.txt and the manifest's `archiveSha256`.
- `pyright-1.1.414.tgz`, `typescript-language-server-6.1.0.tgz`, `typescript-6.0.3.tgz` from registry.npmjs.org: sha512 integrity equals the manifest's for all three.
Result: `room.install` -> `{"action": "installed", "sha": "84b11dc..."}`; `app/` holds `84b11dc...`, `current.txt`, `python.txt`, `path.txt`, `canon_stdio.py`. No `csc`, no `.vbs`.
Note: it reports `Codeboard unavailable: web/codeboard/assets is not proven current` (stamp names codeboard tree 9e107c2f4a61, the commit has 143d6088f88c). Not a blocker for the engine; to investigate (is it the upstream import itself, or one of our edits under the stamped tree).
`room.vendor_mcp` then refused to overwrite the earlier hand-made `tsar` entry (never overwrites; correct).

## CP3 Task 3.8 + CP5 Task 5.5: live window, gate and pane proof (2026-12-11, scratch HOME, real Hyprland session, debug binaries)

Setup: scratch HOME seeded by `room.init`, a `tsar` row in rooms.json, `python -m room.host` (8780) and `python -m room --room tsar` (8787) running, real `tsar-frame` on PATH (`target/debug`), XDG data/config/cache/state unset, `XDG_RUNTIME_DIR` real.

**Window**
- The cockpit renders in the native frame. `hyprctl clients`: class `tsar-frame`, title "The Situation Room". Tray: `org.kde.StatusNotifierWatcher` on the bus, so closing hides to the tray (logged).
- Daemon down at frame start: the "Waiting for the room" page (`img/cp3-waiting-page.png`), then, with the daemon back, the frame loaded the room by itself and logged `the room answered` and `cockpit rendered; recovery armed` (`img/cp3-recovered.png`).
- Daemon stopped under an open cockpit: the page shows OFFLINE, then LIVE with a new boot id after the restart (the page's own reconnect; no frame swap needed).
- Single instance: `tsar-frame --raise` and `--open` from a second shell exit 0 and leave one process. `--open http://127.0.0.1:8787/?view=popout` opened a second window titled "The Situation Room (pop-out)" (new in this checkpoint: the initial title lets a Hyprland rule float pop-outs). `--open http://127.0.0.1:9999/` was refused: `pop-out refused, not the room's or the Steward's origin`.
- Finding, not a bug: launching with `--home http://127.0.0.1:8787/` made the frame treat the switchboard (8780) as an outside origin and open two default-browser tabs on every load. With the default home (8780) nothing opens. Do not pass the room as `--home`.

**Caller gate (peer.py), live**
- From `curl`: `/api/notices`, `/api/state`, `/api/phases` all 403.
- The room's own `peer` functions on live sockets: the WebKit network process holding a cockpit connection -> `frame_owned` True; a plain Python client on the same port -> `owner_pid` found, `frame_owned` False and `frame_host_owned` False; the `tsar-frame` process itself -> `frame_host_owned` True.
- The frame's toast poller reaches the room every 5 s (503 from `/api/phases` in the room log: this scratch room has no phase ledger, and the poller skips a room whose phases do not answer, so `/api/notices` itself was not reached).

**Sec-Fetch on the terminal iframe**: `docs/port/secfetch_probe.py` (stock WebKitGTK 2.54.1 via `WebKit2` 4.1, same engine as the frame) logged the iframe request as `Sec-Fetch-Dest: iframe`, `Sec-Fetch-Site: same-origin`, `Sec-Fetch-Mode: navigate`. The check stays as it is.

**Pane, windowed**: the real spawn path (`spawn.pane_command` -> `_scoped`) opened a `foot` terminal on Hyprland through `xdg-terminal-exec` (`img/cp5-windowed-pane.png`); `shim.json` reported pids, `sock` and `headless:false`; a systemd scope `tsar-chair-tsar-<chair>-g0.scope` held it; an authenticated call over the unix socket got a named reply. Without an `inject.key` the pane refuses by name.

**NOT proved live (open)**
- A real Claude chair in pane mode through the cockpit (needs a signed-in `claude` under the scratch HOME and the browser token flow).
- The owner terminal in the cockpit running `ls` through the frame (it lives in the Steward room).
- A Desk ask raising a desktop notification and its click (needs a phase ledger in the room).
- The Tauri opener refusal from a page's devtools console (covered by the capability-file tests only).
- The packaged (release, `custom-protocol`) frame: all of the above ran on a dev build.

## CP7 (2026-12-11, the member's real machine): steps 1-3 and part of 7

1. `makepkg -si --dir packaging/arch` (member, sudo): built and installed `tsar-git 0.1.0.r32.2968e1b-1`; `tsar`, `tsar-frame`, `tsar-pty` in `/usr/bin`. `tsar doctor`: all ok except `venv` (made by setup) and `codex` (not selected).
2. `tsar setup --claude` (member's yes): clone, venv, seed, preflight done; stopped at the Code Map runtime ("setup never downloads"); the member approved `room.codeboard_runtime_cache prepare` (node 24.22.3 + pyright, typescript-language-server, typescript, all hash-checked); a re-run installed `2968e1b130bc`, rendered both units, started `tsar-switchboard`. `stat`: `switchboard_secret` 700, its files 600, `rooms` 700, `machine/rooms.json` 600. `tsar setup --signed-in` added only the `mcpServers.tsar` entry to `~/.claude.json` (a before-copy was taken; the diff is that entry alone).
3. `tsar-frame` started from a shell (not the launcher): Projects page on the real switchboard. The setup seeded the first room as **`src`** (port 8788, named after the clone folder), so its unit is `tsar-room@src`, not `tsar-room@tsar`. The "Install and connect Claude" card refuses on Linux by name (the pinned installs are Windows builds); Claude is installed by the member.
7 (partly). `tsar room start src`: the `tsar-room` unit for room `src` active, status `occupied: true`, `http://127.0.0.1:8788/` answers 200.

Not yet done: the OC answering and being denied at the keystore, a Desk-ask notification, close-to-tray and `--raise`, a second Local-only room and its restart, the Hyprland keybind and linger (member's yes), the reboot, `tsar uninstall` dry run.

### CP7 step 4 (2026-12-11, real machine): the OC in the packaged install
- `POST /api/chair/spawn {"chair":"orch"}` seated a real Claude chair through `tsar-pty pane --headless` in its own scope `tsar-chair-src-orch-g1.scope`; roster state `idle`, session id assigned. (This also closes the "Claude chair in pane mode" item in the not-proved list above.)
- It answered "what does room/platform.py do" correctly after reading the file.
- **Bug found live and fixed (`d962caa`):** its boot message named a posture card inside `app/<sha>/room/postures`, which the POSIX fence denies (`app` is a protected root). The card is now named from the product clone. After `tsar setup --claude` and `tsar room restart src`, generation 2 read its card with no denial.
- **Fence proof, owner-requested, no retries:** Write `~/.local/share/tsar/keys/x` -> `PreToolUse:Write hook error: ROOM: a room secret; no chair reads it (p3 §4.4)`; `cat ~/.local/share/tsar/switchboard_secret/flags.json` -> `PreToolUse:Bash hook error: ROOM: a room secret; no chair reads it (p3 §4.4)`. `ls ~/.local/share/tsar/keys` afterwards: no such folder.

### CP7 step 8 (2026-12-11, real machine): Hyprland snippet applied on the member's yes
`SUPER + SHIFT + ALT + S` -> `tsar-frame --raise` added to `~/.config/hypr/bindings.lua`; the pop-out float rule added to `~/.config/hypr/hyprland.lua` (both backed up as `*.bak.<epoch>` first). `hyprctl reload` + `hyprctl configerrors`: empty; `omarchy menu keybindings --print` lists the bind (the key was free). A pop-out opened with `tsar-frame --open` came up floating at 1280x820 while the main window stayed tiled. `loginctl enable-linger` not applied (not yet asked).

### CP7 step 6 (2026-12-11, real machine): close to tray, then `--raise`
Both frame windows were closed with `hyprctl dispatch` (the main window's close was incidental while closing the test pop-out): `hyprctl clients` listed no `tsar-frame` window while `pgrep -x tsar-frame` still showed one process (the main window hides to the tray; the pop-out closes). `tsar-frame --raise` then brought the main window back (mapped, workspace 1). Still not proved live: a Desk-ask notification and its click.

### CP7 step 7 (2026-12-11, real machine): a second Local-only room and its restart
The member created `Probe` in the cockpit's Create form (new empty folder `~/tsar-probe`, Local only, start now): registry row `tsar_probe`, port 8789, unit the `tsar-room` unit for room `tsar_probe`, and five chairs (orch, desk, revw, vali, qc_a) each in its own scope `tsar-chair-tsar_probe-<chair>-g1.scope`. `tsar room restart tsar_probe` (CLI, not the cockpit button) returned in 0.6 s (`--no-block`); boot id `ab70d096828c` -> `06d110b4ac8d`, main pid 146222 -> 148166, `http://127.0.0.1:8789/` 200, and all five chair scopes were still running afterwards (decision 4.4: chairs outlive a room restart). `tsar-room@src` and `tsar-switchboard` stayed active throughout.
