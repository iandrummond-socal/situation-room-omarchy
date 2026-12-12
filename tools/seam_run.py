"""Run the room suite from the seam worktree, isolated from the live room (oc `_283`, `_295`).

    SEAM_WT=<repo>/_scratch/wt/<name> SEAM_RUN_ID=<32 lowercase hex, fresh each run> \
        python tools/seam_run.py room.tests.<module> [room.tests.<module> ...]

The room allows that form with no ask (1-10 modules, no pipe, no chaining) and records the result itself. Without
SEAM_RUN_ID the run is asked of @VAL.

1. config.REPO derives from __file__, so the worktree's default state paths are the worktree's own.
2. Every ROOM_* override points at a fresh temp sandbox, and ROOM_PORT is 0. So does LOCALAPPDATA, set before any room
   import and inherited by child Python processes, so registry.machine_path() and canon_serve.CONFIG resolve inside the
   sandbox, never to the live %LOCALAPPDATA%\\TSaR\\machine. A test makes its own minimal config there; no live machine
   config or credential is copied in. POSIX: the machine home hangs off HOME and XDG_DATA_HOME instead, so those move
   into the sandbox (machine_environ) and the live homes and secret roots are read before they do. Bound: this isolates the paths that derive from LOCALAPPDATA, not a hardcoded
   absolute path (the tripwires below cover only the live room's own state).
   The sandbox also holds a synthetic machine registry (seed_registry: one `tsar` row, every path in the sandbox, imported
   through registry_import from a synthetic source), so a room's path judge and `room.__main__` import find the registry
   they refuse to run without. A test of a missing or corrupt registry makes its own; a live ROOM_REGISTRY is refused.
3. Tripwires, armed before any room module is imported: socket.bind refuses port 8787, and open() or
   sqlite3.connect() refuse any path under the live state\\, _scratch\\chairs\\ or claude-relay\\, the registry's room homes, and the
   profile's TSaR\\keys, switchboard_secret and telegram_secret folders.
4. The live room.db's size and mtime and the 8787 listener's pid are printed before and after.
Tracked since oc g184 (it lived in the gitignored _scratch\\ until then). The live repo's copy is the one that runs, never a
worktree's: the code under test must not supply its own tripwires.
"""
import builtins
import hashlib
import importlib.util
import json
import os
import pathlib
import re
import socket
import sqlite3
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

REPO = pathlib.Path(__file__).resolve().parents[1]      # the live checkout this tool lives in: every default below derives from it
WT = pathlib.Path(os.environ.get("SEAM_WT", str(REPO / "_scratch" / "wt" / "seam")))
RECEIPTS = REPO / "_scratch" / "desk" / "seam_receipts"


def _load_platform():
    """The LIVE checkout's room/platform.py (stdlib only), loaded under a private name. Never `import room.platform`: that
    would cache the `room` package from the live checkout before main() puts the worktree first on sys.path, and the
    worktree's code would then never be the code under test."""
    spec = importlib.util.spec_from_file_location("_seam_room_platform", REPO / "room" / "platform.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


_platform = _load_platform()


def live_data_root():
    """The live machine's TSaR home, read from the environment as it stands (call it before isolate()).
    Windows: %LOCALAPPDATA%\\TSaR (the profile's AppData\\Local when LOCALAPPDATA is unset, upstream's fallback).
    POSIX: room.platform.data_root(), $XDG_DATA_HOME/tsar (default ~/.local/share/tsar)."""
    if _platform.IS_WINDOWS:
        base = os.environ.get("LOCALAPPDATA") or os.path.join(os.path.expanduser("~"), "AppData", "Local")
        return pathlib.Path(base) / "TSaR"
    return _platform.data_root()


def registry_homes():
    """The machine registry's room homes, tsar's first, then the retired ones (their files still hold secrets). A home is where
    the registry says (P36-17), so a move of it never leaves this tool guarding the old path. Raises when the registry will not
    read, missing included: a run that cannot see the homes would run unfenced."""
    try:
        path = live_data_root() / "machine" / "rooms.json"
    except _platform.PathRefused as err:
        raise RuntimeError(f"the machine home is unknown, so the live homes are unknown: {err}") from err
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        rows = data["rooms"]
        return [rows[room]["room_home"] for room in sorted(rows, key=lambda room: room != "tsar")] + list(data.get("retired_homes", []))
    except (OSError, ValueError, KeyError, TypeError) as err:
        raise RuntimeError(f"registry unreadable, the live homes are unknown: {path}: {err!r}") from err


# The room's live home lives outside the repo; the registry's homes, current and retired, say where. The repo's own old in-repo
# state paths stay guarded too: a stale copy there is still a live room's.
HOMES = registry_homes()
# The product's machine-level secret folders, in the PROFILE spelling room/resolve._product_dirs always lists first, so a LOCALAPPDATA
# pointed at the sandbox does not move them: keystore, switchboard_creds and the Telegram pairing default to these (P37-6A R20).
# POSIX: the live data root's folders, computed here at import, before isolate() moves HOME and XDG_* into the sandbox.
_SECRET_BASE = (pathlib.Path(os.path.expanduser("~")) / "AppData" / "Local" / "TSaR") if _platform.IS_WINDOWS else live_data_root()
SECRET_ROOTS = [_SECRET_BASE / leaf for leaf in ("keys", "switchboard_secret", "telegram_secret")]
LIVE = [pathlib.Path(p).resolve() for p in (REPO / "state", REPO / "_scratch" / "chairs", *HOMES, *SECRET_ROOTS)]
LIVE_DB = next((p for p in (*(pathlib.Path(h) / "state" / "room.db" for h in HOMES[:1]), REPO / "state" / "room.db") if p.exists()),
               pathlib.Path(HOMES[0]) / "state" / "room.db" if HOMES else REPO / "state" / "room.db")


def listener():
    if not _platform.IS_WINDOWS:
        try:
            out = subprocess.run(["ss", "-Hltnp", "sport = :8787"], capture_output=True, text=True).stdout
        except OSError:
            return "unknown (ss not found)"
        pids = sorted(set(re.findall(r"pid=(\d+)", out)))
        return ",".join(pids) if pids else ("none" if not out.strip() else "another user's")
    out = subprocess.run(["powershell", "-NoProfile", "-Command",
                          "(Get-NetTCPConnection -LocalPort 8787 -State Listen -ErrorAction SilentlyContinue).OwningProcess"],
                         capture_output=True, text=True).stdout.strip()
    return out or "none"


def live_mark():
    if not LIVE_DB.exists():                     # a machine that never ran a room has no live db; the tripwires do not need the file
        return f"room.db absent listener={listener()}"
    st = LIVE_DB.stat()
    return f"room.db size={st.st_size} mtime={st.st_mtime:.3f} listener={listener()}"


def git_state(wt):
    """-> (HEAD sha, {path: sha256}) for the worktree as the run starts: every path `git status` lists (modified, added,
    renamed, untracked), "absent" for a deleted one. A green run is tied to these bytes, not to a clean tree (VAL, note 166964).
    Raises when git cannot say: a run whose bytes are unknown is not recorded as if they were known."""
    def git(*args):
        return subprocess.run(["git", "-C", str(wt), *args], capture_output=True, check=True).stdout
    head = git("rev-parse", "HEAD").decode().strip()
    entries = git("status", "--porcelain", "-z", "--untracked-files=all").decode("utf-8", "replace").split("\0")
    files, i = {}, 0
    while i < len(entries):
        entry, i = entries[i], i + 1
        if not entry:
            continue
        if "R" in entry[:2] or "C" in entry[:2]:
            i += 1                                      # the next entry is the rename's origin, not a path of its own
        path = pathlib.Path(wt) / entry[3:]
        files[entry[3:]] = hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else "absent"
    return head, files


class Tripwire(RuntimeError):
    pass


def _live(path):
    try:
        p = pathlib.Path(os.fspath(path)).resolve()
    except (TypeError, ValueError, OSError):
        return False
    return any(p == root or root in p.parents for root in LIVE)


def arm():
    real_open, real_connect, real_bind = builtins.open, sqlite3.connect, socket.socket.bind

    def guarded_open(file, *a, **kw):
        if not isinstance(file, int) and _live(file):
            raise Tripwire(f"TRIPWIRE: open({file!r}) is live state")
        return real_open(file, *a, **kw)

    def guarded_connect(db, *a, **kw):
        if _live(db):
            raise Tripwire(f"TRIPWIRE: sqlite3.connect({db!r}) is live state")
        return real_connect(db, *a, **kw)

    def guarded_bind(self, addr):
        if isinstance(addr, tuple) and len(addr) >= 2 and addr[1] == 8787:
            raise Tripwire(f"TRIPWIRE: bind {addr!r} is the live room's port")
        return real_bind(self, addr)

    builtins.open, sqlite3.connect, socket.socket.bind = guarded_open, guarded_connect, guarded_bind
    import io
    io.open = guarded_open


def machine_environ(sandbox):
    """-> (variables to set, variables to remove) that put the machine home inside `sandbox`.
    Windows: LOCALAPPDATA -> <sandbox>\\localappdata (upstream's isolation).
    POSIX: room.platform.data_root() hangs off HOME and XDG_DATA_HOME, so LOCALAPPDATA moves nothing there. HOME ->
    <sandbox>/machine_home with every XDG_* base under it and XDG_RUNTIME_DIR removed: the layout of
    room/tests/machine_home.environ (spelled out here, because importing it would import the `room` package early).
    `<sandbox>/home` is ROOM_HOME, the room's own home, so the machine home is a different folder."""
    sandbox = pathlib.Path(sandbox)
    if _platform.IS_WINDOWS:
        return {"LOCALAPPDATA": str(sandbox / "localappdata")}, ()
    home = sandbox / "machine_home"
    return {"HOME": str(home), "XDG_DATA_HOME": str(home / ".local" / "share"), "XDG_CONFIG_HOME": str(home / ".config"),
            "XDG_CACHE_HOME": str(home / ".cache"), "XDG_STATE_HOME": str(home / ".local" / "state")}, ("XDG_RUNTIME_DIR",)


def isolate(sandbox):
    """Point every ROOM_* override and the machine home (LOCALAPPDATA on Windows; HOME and XDG_* on POSIX, see
    machine_environ) at `sandbox`, before any room import. The environment is inherited by child processes."""
    for key, rel in (("ROOM_RELAY_ROOT", "relay"), ("ROOM_BOARDS_DIR", "boards"), ("ROOM_DECLS", "decls.json"),
                     ("ROOM_PROJECTS_DIR", "projects"), ("ROOM_DB", "room.db"), ("ROOM_SEATING", "seating.json"),
                     ("ROOM_CHAIR_TOKENS", "chair_tokens.json"), ("ROOM_TESTS_BOARD", "tests"),
                     ("ROOM_HOME", "home"), ("ROOM_STATE", "home/state"), ("ROOM_CHAIRS_ROOT", "home/chairs")):
        os.environ[key] = str(sandbox / rel)
    values, drop = machine_environ(sandbox)
    os.environ.update(values)
    for name in drop:
        os.environ.pop(name, None)
    if "HOME" in values:
        pathlib.Path(values["HOME"]).mkdir(parents=True, exist_ok=True)   # platform._fence resolves HOME, so it must exist
    (sandbox / "home").mkdir(exist_ok=True)         # the live room's home always exists; worktrees.root refuses an absent one (P46-7 F1)
    os.environ["ROOM_PORT"] = "0"


def seed_registry(sandbox):
    """Give the run the machine registry a room cannot start without (orch#156): one synthetic `tsar` row, every path under
    `sandbox`, imported through the registry's own import from an explicit synthetic source to registry.machine_path(), which
    isolate() pointed into the sandbox. Run once, after the tripwires and the worktree's sys.path, before any test. A live
    ROOM_REGISTRY override is refused, never followed. The port is schema-valid metadata only: ROOM_PORT stays 0 and the 8787
    bind tripwire stays armed. A test of a missing or corrupt registry keeps its own fixture. -> the destination."""
    if os.environ.get("ROOM_REGISTRY"):
        raise SystemExit("seam_run: ROOM_REGISTRY is set; the sandbox registry is the only one a run may read")
    from room import registry, registry_import
    from room.tests.registry_fixture import HISTORIC_TSAR
    sandbox = pathlib.Path(sandbox).resolve()
    dest = pathlib.Path(registry.machine_path()).resolve()
    if not dest.is_relative_to(sandbox):
        raise SystemExit(f"seam_run: the registry destination {dest} is outside the sandbox {sandbox}")
    project = sandbox / "project"
    row = dict(HISTORIC_TSAR, project_dir=str(project), room_home=str(sandbox / "home"),
               canon_foundation=str(project / "canon" / "foundation"))
    source = sandbox / "registry_source" / "rooms.json"
    source.parent.mkdir(parents=True)
    source.write_text(json.dumps({"version": 1, "rooms": {"tsar": row}}), encoding="utf-8")
    registry_import.import_registry(source, dest)
    print(f"registry: seeded {dest} (tsar)", flush=True)
    return dest


def main():
    before = live_mark()
    print("before:", before, flush=True)
    state = git_state(WT)                                # captured before any test can touch the tree
    print(f"worktree HEAD {state[0][:12]}, {len(state[1])} changed or untracked paths hashed", flush=True)
    sandbox = pathlib.Path(tempfile.mkdtemp(prefix="seam_sandbox_"))
    isolate(sandbox)
    arm()
    # Positive control (Canon §0.2): each tripwire must fire on a live target before its silence means anything.
    for what, act in (("open", lambda: open(LIVE_DB, "rb")), ("sqlite", lambda: sqlite3.connect(str(LIVE_DB))),
                      ("pathlib", lambda: (LIVE[1] / "x1" / "shim.json").read_text()),
                      *((f"secret {root.name}", lambda root=root: open(root / "x1" / "probe.key", "rb")) for root in SECRET_ROOTS),
                      ("bind", lambda: socket.socket().bind(("127.0.0.1", 8787)))):
        try:
            act()
            print(f"control {what}: DID NOT TRIP", flush=True)
            sys.exit(2)
        except Tripwire:
            print(f"control {what}: trips", flush=True)
    os.chdir(WT)
    sys.path.insert(0, str(WT))
    seed_registry(sandbox)                               # after the guards and the worktree's path, once, before any test
    import unittest
    args = sys.argv[1:] or ["discover", "-s", "room/tests", "-t", "."]
    prog = unittest.main(module=None, argv=["seam_run", *args], exit=False)
    after = live_mark()
    print("after: ", after, flush=True)
    # room.db's size and mtime move with the LIVE daemon's own writes during the walk; the tripwire is what
    # proves this process never opened it. The listener pid must not change.
    same = before.split("listener=")[1] == after.split("listener=")[1]
    print("8787 listener unchanged:", same, flush=True)
    import room.config as cfg
    print("worktree config.REPO:", cfg.REPO, flush=True)
    if WT.resolve() == REPO.resolve():
        result = prog.result
        bad = len(result.failures) + len(result.errors) + len(result.unexpectedSuccesses)
        row = {"checkout": str(WT.resolve()), "ran_at": datetime.now(timezone.utc).isoformat(),
               "passed": result.testsRun - bad - len(result.skipped), "total": result.testsRun,
               "ok": result.wasSuccessful() and same}
        receipt = REPO / "_scratch" / "desk" / "landing_test_result.json"
        receipt.parent.mkdir(parents=True, exist_ok=True)
        tmp = receipt.with_suffix(".json.tmp")
        tmp.write_text(json.dumps(row), encoding="utf-8")
        os.replace(tmp, receipt)
    write_receipt(prog.result, same, state)
    failed = failing_ids(prog.result)
    if failed:                       # oc#276: the very last lines, so a tool that cuts a long output's middle keeps the names
        print(f"FAILED IDS ({len(failed)}):", *failed, sep="\n", flush=True)
    sys.exit(0 if prog.result.wasSuccessful() and same else 1)


def failing_ids(result):
    """oc#276: every failed, errored or unexpectedly passing test, by its own id (a subtest's carries its params), sorted
    and de-duplicated. Read from the result's records, never parsed out of the output a tool may have cut."""
    return sorted({test.id() for test, _ in (*result.failures, *result.errors)}
                  | {test.id() for test in result.unexpectedSuccesses})


def write_receipt(result, same, state):
    """For a run the room recorded (a SEAM_RUN_ID in the environment): one atomic receipt, <nonce>.json, for ANY worktree.
    The room matches it to its ledger row by nonce, worktree, module list and time, and posts the result itself."""
    nonce = os.environ.get("SEAM_RUN_ID", "")
    if not (len(nonce) == 32 and all(c in "0123456789abcdef" for c in nonce)):
        return
    row = {"nonce": nonce, "wt": WT.name.lower(), "modules": sys.argv[1:], "ran": result.testsRun,
           "failures": len(result.failures), "errors": len(result.errors), "skipped": len(result.skipped),
           "ok": bool(result.wasSuccessful() and same), "ran_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
           "failed": failing_ids(result), "head": state[0], "files": state[1]}
    out = RECEIPTS / f"{nonce}.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    tmp = out.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(row), encoding="utf-8")
    os.replace(tmp, out)


if __name__ == "__main__":
    main()
