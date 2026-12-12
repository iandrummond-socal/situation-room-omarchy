# The Situation Room on Omarchy Linux

A Linux port of **The Situation Room (TSaR)**, the multi-agent coding cockpit by Jake Botticello.
Upstream: <https://github.com/jakebotticello/TheSituationRoom> (MIT, see `NOTICE`).
Upstream's own README is kept at `docs/upstream-README.md`.

**Status:** a community port, v0.1.0. It was built and walked end to end on one real Omarchy machine (see `docs/port/walk.md` for the evidence and what was not proved). The upstream project and its copyright belong to its author (see `NOTICE` and `LICENSE`). `docs/port/` holds the inventory, decisions, baseline and walk.

**Shape of the port**

- The Python engine (`room/`) and the web cockpit (`web/`) are kept, behind a POSIX platform seam (`room/platform.py`).
- The Windows-only shell is replaced by Rust: `crates/tsar-frame` (window), `crates/tsar` (setup, doctor, launch, systemd), `crates/tsar-pty` (panes and owner terminal).
- Target: Omarchy (Arch + Hyprland, Wayland). Windows is served by upstream.

## Install

From a checkout of this repository, on `main` (the package builds the committed tip of `main`, so commit first):

```
makepkg -si --dir packaging/arch
```

This builds and installs `tsar`, `tsar-frame` and `tsar-pty` to `/usr/bin`, plus the launcher entry and icon.
It asks for sudo to install.
The package ships no engine and no systemd units: `tsar setup` makes both.

Then check the machine and set it up:

```
tsar doctor
tsar setup --claude
```

- `tsar doctor` lists each requirement as `ok` or `MISSING`, with the line that fixes it (`--json` for a machine-readable answer).
- `tsar setup` clones the product from `--source` into `$XDG_DATA_HOME/tsar/src`, seeds the machine, stages the app, renders the user units into `$XDG_CONFIG_HOME/systemd/user` and starts the switchboard.
  Without `--source` it uses the checkout the package was built from (the PKGBUILD compiles that path in), so keep that checkout in place; if it has moved, setup says so and `--source <folder>` names another.
- Choose the assistant with `--claude`, `--codex` or `--both`.
- `--dry-run` prints what each stage would do and writes nothing; `--no-start` renders the units without starting the switchboard.
- Setup never downloads anything.
  If the Code Map runtime is not in `$XDG_CACHE_HOME/tsar/codeboard-runtime`, it stops and prints the `room.codeboard_runtime_cache prepare` line for you to run yourself.
- Sign in to Claude (and Codex) yourself, then run `tsar setup --signed-in` to write the canon MCP entry.

What setup does not cover, and what the review modes, the first room's team and the engine's refusals mean: `docs/port/setup-neutral.md`.

## Daily use

- Open **The Situation Room** from the Omarchy launcher (it runs `tsar-frame`).
  The window starts on the switchboard (port 8780) and opens your rooms from there.
- `tsar-frame --raise` brings the running window forward; a second launch does the same.
- Pop-out windows open with the initial title "The Situation Room (pop-out)".
- Do not pass a room as `--home`: the home is the switchboard, and a room as home makes the frame treat the switchboard as an outside site (`docs/port/walk.md`).
- Check the services:

  ```
  systemctl --user status tsar-switchboard tsar-room@tsar
  ```

  Each room runs as its own `tsar-room@<id>` unit.
  `tsar room <status|start|stop|restart> <id>` and `tsar switchboard <status|start|stop|restart>` drive them (`--json` for the engine's answer shape).
- `tsar paths` prints where everything lives.

**Hyprland (opt-in).** `packaging/hypr/tsar.lua` binds a key to `tsar-frame --raise` and floats pop-out windows.
Nothing installs it: add it to your Hyprland config yourself if you want it (the file says how).

## Uninstall

```
tsar uninstall
tsar uninstall --yes
```

The first is a dry run: it lists every unit it would stop and every file it would remove, and changes nothing.
`--yes` does it: it stops and disables tsar's units, removes the rendered units, the staged app and the window's state.
It keeps what is yours: the product clone and your projects, rooms data, keys, the machine config and registry, sign-ins, caches and logs.
Then remove the package with `sudo pacman -R tsar-git`.

## Not ported, and why

- **Push broker** (`pushbroker/`, kept for upstream merges): a Windows service with an elevated admin tool and a named pipe. On Linux, push from your own shell.
- **Window broker** (upstream `frame/broker.py`): it drove other apps' windows through Win32. On Linux the room's broker calls answer by name that it is not available.
- **CDP profiler** (upstream `frame/profile.py`): an opt-in WebView2 CPU profile. WebKitGTK has no such endpoint.
- **Window geometry** (upstream `frame/geometry.py`): saved window positions per monitor. Hyprland places and sizes windows; the frame does not fight it.
- **Vendor auto-install** (upstream `Setup.exe` and `room/preview_setup.py`): pinned downloads of Claude and Codex. Install them yourself; nothing in the port downloads a vendor.

The Windows installer and frame themselves were removed: `docs/port/decisions.md` 18-21.
