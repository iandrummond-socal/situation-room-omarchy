"""Manage one registered room's Windows Scheduled Task and listener.

POSIX (the Linux port, plan Task 4.7): the same functions and the same answers, from `tsar room <op> <id> --json` (the room's
systemd user unit, crates/tsar/src/room.rs; its `status --json` is room_tasks.ps1's RoomState field for field, DECISIONS.md D5) and
from /proc (room_stop.proc_census / proc_snapshot). The timeouts and the restart receipt's states are unchanged. The restart helper
that outlives the room is `tsar launch restart-room` run in its own transient systemd scope (`systemd-run --user --scope`), so a room
restarting itself is not ended with its own unit's cgroup (the Scheduler helper task's part). There are no Scheduled Task actions to
migrate or to compare by form: a room's unit is tsar's template instance, and its one tsar-managed drop-in is rewritten by every
`tsar room start|stop|restart` (DECISIONS.md D4).
"""
import contextlib
import json
import os
import pathlib
import shutil
import socket
import subprocess
import argparse
import re
import tempfile
import threading
import time
import uuid

from . import coderef, platform, registry


SCRIPT = pathlib.Path(__file__).resolve().with_name("room_tasks.ps1")
FLUSH_S = 3          # the helper waits this long before it kills anything: a margin for the 202 to leave, not a handshake
INNER_WAIT_S = 300         # the ps1's StartSelected bind wait ($startWaitS); tsar binds 108-262 s after launch
# Outer bounds sit past the inner wait: start = setup ~40 + 300 + a poll begun at the deadline 20 + readback 30, then 30 slack;
# restart adds StopSelected ~60. The inner always ends first, so python never kills a healthy start.
START_TIMEOUT_S = 420
RESTART_TIMEOUT_S = 480
STATUS_TIMEOUT_S = 90
# an accepted or running receipt this young is in flight whatever the helper's task reads: it covers the helper's
# worst span (flush, restart, then the failure probe), plus a margin
FRESH_S = FLUSH_S + RESTART_TIMEOUT_S + STATUS_TIMEOUT_S + 30
IN_FLIGHT = ("accepted", "running")


class RoomTaskError(RuntimeError):
    pass


def _tail(output):
    if isinstance(output, bytes):
        output = output.decode(errors="replace")
    return "\n".join((output or "").strip().splitlines()[-25:])


def _restart_progress(output):
    if isinstance(output, bytes):
        output = output.decode(errors="replace")
    stages, polls = [], []
    for line in (output or "").strip().splitlines():
        (polls if re.search(r": poll \d+ ", line) else stages).append(line)
    return "\n".join(stages + polls[-25:])


def _invoke(action, parameters=(), stdin=None, label=None):
    if not SCRIPT.is_file():        # the Linux port removed the Scheduler script (CP6 Task 6.3, docs/port/decisions.md 19)
        raise RoomTaskError(f"{action}: room/room_tasks.ps1 was removed in the Linux port; on Windows run upstream TSaR")
    args = ["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
            "-File", str(SCRIPT), "-Action", action, *parameters]
    return _call(args, action, stdin, label)


def _call(args, action, stdin=None, label=None):
    """Run one task command (the ps1, or POSIX `tsar room`), bounded by the action's timeout -> its one JSON answer."""
    label = label or action
    timeout = {"restart": RESTART_TIMEOUT_S, "start": START_TIMEOUT_S}.get(action, STATUS_TIMEOUT_S)
    progress_for = _restart_progress if action == "restart" else _tail
    try:
        proc = subprocess.run(args, input=stdin, capture_output=True, text=True, timeout=timeout, check=False)
    except FileNotFoundError as exc:
        if platform.IS_WINDOWS:
            raise
        raise RoomTaskError(f"{label}: {args[0]} cannot be run ({type(exc).__name__})") from exc
    except subprocess.TimeoutExpired as exc:
        progress = progress_for(exc.stderr)
        raise RoomTaskError(f"{label}: timed out after {timeout}s"
                            + (f"; progress: {progress}" if progress else "")) from exc
    if proc.returncode:
        raise RoomTaskError(progress_for(proc.stderr or proc.stdout) or f"{label} failed")
    try:
        return json.loads(proc.stdout)
    except ValueError as exc:
        raise RoomTaskError(f"{label}: invalid task result: {proc.stdout[:300]!r}") from exc


def _run(action, room_id, extra=()):
    entry = registry.get(room_id)
    if not platform.IS_WINDOWS:
        result = _posix_run(action, entry, extra)
        if not isinstance(result, dict) or result.get("id") != entry["id"]:
            raise RoomTaskError(f"{action} {room_id}: task result named a different room")
        return result
    parameters = ["-Id", entry["id"], "-Port", str(entry["port"]), "-RoomHome", entry["room_home"],
                  "-ProjectDir", entry["project_dir"], *extra]
    result = _invoke(action, parameters, label=f"{action} {room_id}")
    if not isinstance(result, dict) or result.get("id") != entry["id"]:
        raise RoomTaskError(f"{action} {room_id}: task result named a different room")
    return result


def status(room_id):
    return _run("status", room_id)


def task_exists(name):
    """Whether a Scheduled Task named `name` exists, by a read-only `schtasks /Query`, needing no registry row. -> True,
    False, or None when the query fails any other way: a caller that needs "absent" treats None as "can't tell".
    POSIX: whether tsar's user-unit folder holds a unit file of that name (`<name>.service`, or `name` as given when it already
    has a unit suffix). None when the folder cannot be placed or read."""
    if not platform.IS_WINDOWS:
        return _posix_unit_exists(name)
    try:
        proc = subprocess.run(["schtasks.exe", "/Query", "/TN", name], capture_output=True, text=True,
                              timeout=STATUS_TIMEOUT_S, check=False)
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode == 0:
        return True
    return False if "cannot find the file specified" in (proc.stderr or "") else None


def status_many(entries):
    """Read peer statuses with one PowerShell startup. POSIX: one `tsar room status` per row; a row whose read fails is
    {id, up: False, error}, as the ps1's batch answers it."""
    if not entries:
        return {}
    if not platform.IS_WINDOWS:
        return {entry["id"]: _posix_status_row(entry) for entry in entries}
    rows = [{"id": entry["id"], "port": entry["port"], "room_home": entry["room_home"]}
            for entry in entries]
    result = _invoke("status_batch", stdin=json.dumps(rows))
    if not isinstance(result, list) or {row.get("id") for row in result if isinstance(row, dict)} != {row["id"] for row in rows}:
        raise RoomTaskError("status_batch: task results named different rooms")
    return {row["id"]: row for row in result}


def action_forms(entries):
    """P49-24: each entry's run task and restart helper by the form of its one action, one PowerShell startup, read-only:
    {room id: {"run": form, "helper": form}}, each 'exe' | 'wscript' | 'other' | 'missing'. install's rollback gate reads it."""
    if not entries:
        return {}
    if not platform.IS_WINDOWS:
        return {entry["id"]: _posix_forms(entry) for entry in entries}
    rows = [{"id": entry["id"], "port": entry["port"], "room_home": entry["room_home"]} for entry in entries]
    result = _invoke("action_forms", stdin=json.dumps(rows), label="action_forms")
    if not isinstance(result, dict) or set(result) != {row["id"] for row in rows} \
            or not all(isinstance(row, dict) and {"run", "helper"} <= set(row) for row in result.values()):
        raise RoomTaskError("action_forms: task results named different rooms or lack a form")
    return result


def proof_many(entries):
    """The stopped-room proof's one read for every entry: a complete process and listener read, each with a positive control, and
    per room its task state, helper, listener, daemon count, lifecycle processes and chairs-folder census (room_stop). Raises
    RoomTaskError on any failure: a failed read is never an empty one.
    POSIX: task states from `tsar room status`, the census from room_stop.proc_census, listeners from /proc/net/tcp{,6}; the
    listener read's positive control is a socket this call listens on itself (answered under proof_batch's key `port_135`)."""
    if not platform.IS_WINDOWS:
        return _posix_proof(entries)
    rows = [{"id": entry["id"], "port": entry["port"], "room_home": entry["room_home"]} for entry in entries]
    result = _invoke("proof_batch", stdin=json.dumps(rows), label="proof_batch")
    if not isinstance(result, dict) or not isinstance(result.get("rooms"), dict) or not isinstance(result.get("controls"), dict) \
            or set(result["rooms"]) != {row["id"] for row in rows}:
        raise RoomTaskError("proof_batch: task results named different rooms")
    return result


def created_snapshot():
    """One process-table read: {"control": own pid seen, "rows": {pid: creation FILETIME or null}}. Raises RoomTaskError on failure.
    POSIX: room_stop.proc_snapshot, start ticks in place of FILETIMEs (the identity shim.created_at reads there)."""
    if not platform.IS_WINDOWS:
        from . import room_stop
        try:
            return room_stop.proc_snapshot()
        except (OSError, platform.PlatformError) as exc:
            raise RoomTaskError(f"created_snapshot: the /proc read failed ({type(exc).__name__})") from exc
    result = _invoke("created_snapshot", label="created_snapshot")
    if not isinstance(result, dict) or not isinstance(result.get("rows"), dict):
        raise RoomTaskError("created_snapshot: the task result has no rows")
    return result


def ensure_task(room_id):
    return _run("ensure", room_id)


def start(room_id):
    return _run("start", room_id)


LAUNCH_WORDS = ("launch requested", "already running", "in progress")


def launch(room_id):
    """Ask the Scheduler to start the room's task and return at once (start waits up to 300 s for the bind). -> {"id", "launch": word};
    the word says what the Scheduler was asked or found, never that the daemon is up: a caller's own readback proves that."""
    result = _run("launch", room_id)
    if result.get("launch") not in LAUNCH_WORDS:
        raise RoomTaskError(f"launch {room_id}: the result has no known launch word: {result}")
    return result


def stop(room_id):
    return _run("stop", room_id)


def migrate_tasks(room_id, from_home):
    """P36-17: re-point the room's run task and restart helper from `from_home` to the room's registered home (the row must already
    say it). Each task must be in its exact expected form for one home or the other, else nothing is written."""
    result = _run("migrate_tasks", room_id, extra=("-FromHome", from_home))
    if not isinstance(result, dict) or result.get("id") != room_id or result.get("run") not in ("migrated", "already new"):
        raise RoomTaskError(f"migrate_tasks {room_id}: the result does not show the run task in the new form: {result}")
    return result


def remove_tasks(row):
    """P36-35: remove an unregistered room's own run task and restart helper. `row` is the REMOVED registry row (the registry no
    longer has it). -> {"id", "run", "helper"}, each "removed" | "absent" | "kept: ..." | "NOT removed: ..."; raises RoomTaskError
    when either task is Running (nothing removed) or the answer is malformed.
    POSIX: the room's own unit state is its tsar-managed drop-in (`tsar-room@<id>.service.d/tsar.conf`); there is no helper unit."""
    if not platform.IS_WINDOWS:
        return _posix_remove(row)
    parameters = ["-Id", row["id"], "-Port", str(row["port"]), "-RoomHome", row["room_home"], "-ProjectDir", row["project_dir"]]
    result = _invoke("remove_tasks", parameters, label=f"remove_tasks {row['id']}")
    if not isinstance(result, dict) or result.get("id") != row["id"] or not {"run", "helper"} <= set(result):
        raise RoomTaskError(f"remove_tasks {row['id']}: the result does not name the run task and the helper: {result}")
    return result


def receipt_path(room_id):
    return pathlib.Path(registry.get(room_id)["room_home"]) / "restart.json"


def read_receipt(room_id):
    """The room's restart receipt, or None when there is none or it will not read (it outlives any one daemon)."""
    try:
        data = json.loads(receipt_path(room_id).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    return data if isinstance(data, dict) else None


def _write_receipt(room_id, data):
    path = receipt_path(room_id)
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temp = tempfile.mkstemp(prefix="restart-", suffix=".tmp", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as stream:
            json.dump(data, stream)
        for attempt in range(5):                   # a poller may hold the file open for a moment
            try:
                os.replace(temp, path)
                return
            except PermissionError:
                if attempt == 4:
                    raise
                time.sleep(0.05)
    finally:
        if os.path.exists(temp):
            os.unlink(temp)


def _step(room_id, op_id, expect=None, **fields):
    """Update the receipt only while it is still this operation's, and in a state of `expect` when given.

    False means a newer operation owns it, or a verdict was already written before this read (the slow-Scheduler
    case). It is a read then a replace, not a compare-and-update: a launcher and helper write landing inside one
    step is a known residual."""
    current = read_receipt(room_id)
    if not current or current.get("op_id") != op_id or (expect and current.get("state") not in expect):
        return False
    _write_receipt(room_id, dict(current, **fields, ts=time.time()))
    return True


def assert_idle(room_id):
    receipt = read_receipt(room_id)
    if (receipt and receipt.get("state") in IN_FLIGHT
            and time.time() - float(receipt.get("ts") or 0) < FRESH_S):
        raise RoomTaskError(f"room {room_id} is restarting (op {receipt.get('op_id')}); wait for it to finish")


_LOCKS, _LOCKS_GUARD = {}, threading.Lock()


@contextlib.contextmanager
def exclusive(room_id):
    """One lifecycle operation per room at a time in this daemon; refused by name, never queued."""
    with _LOCKS_GUARD:
        lock = _LOCKS.setdefault(room_id, threading.Lock())
    if not lock.acquire(blocking=False):
        raise RoomTaskError(f"room {room_id} has a lifecycle operation in flight")
    try:
        assert_idle(room_id)
        yield
    finally:
        lock.release()


def activation_preflight(room_id):
    """Read-only: require an idle registered room with its installed task action before selecting software."""
    with exclusive(room_id):
        result = _run("activation_preflight", room_id)
        if result.get("runtime") != "installed":
            raise RoomTaskError(f"activation {room_id}: task is not the installed action")
        return result


def launch_restart(room_id, expected_sha=None):
    """Hand the restart to the Scheduler helper, which outlives this daemon; return once the Scheduler started it."""
    if expected_sha is not None and (not isinstance(expected_sha, str) or not coderef.SHA.fullmatch(expected_sha)):
        raise RoomTaskError("activation expected SHA must be one full commit SHA")
    with exclusive(room_id):
        if _run("helper_state", room_id).get("running"):         # before the receipt: a refused restart changes nothing
            raise RoomTaskError(f"restart helper for room {room_id} is already running")
        op_id, now = uuid.uuid4().hex, time.time()
        _write_receipt(room_id, {"op_id": op_id, "room_id": room_id, "state": "accepted", "accepted_at": now, "ts": now,
                                **({"expected_sha": expected_sha} if expected_sha is not None else {})})
        try:
            _run("launch_restart", room_id)
        except Exception as exc:
            _step(room_id, op_id, expect=("accepted",), state="failed", phase="not_started", error=str(exc))
            if expected_sha is not None:
                raise RoomTaskError(f"activation op {op_id}, selected {expected_sha}: {exc}") from exc
            raise
    return {"op_id": op_id, "room_id": room_id}


def _failure_phase(room_id, message):
    """up: it answers. stopped: the stop was confirmed and nothing answers. unknown: neither is proved."""
    try:
        up = bool(status(room_id).get("up"))
    except Exception:                # whatever the probe dies of, the original restart error is the one reported
        return "unknown"
    return "up" if up else "stopped" if "zero room daemons confirmed" in message else "unknown"


def run_restart(room_id, sleep=time.sleep):
    """The helper's job: the restart, with every step on the receipt for the operation that launched it."""
    receipt = read_receipt(room_id)
    if not receipt or receipt.get("state") != "accepted":
        raise RoomTaskError(f"room {room_id} has no accepted restart to run")
    if receipt.get("room_id") != room_id:
        raise RoomTaskError(f"restart receipt names room {receipt.get('room_id')!r}, expected {room_id}")
    op_id = receipt["op_id"]
    sleep(FLUSH_S)
    if time.time() - float(receipt.get("ts") or 0) > FRESH_S:        # checked at the attempt, after the flush
        raise RoomTaskError(f"restart {op_id} is stale (its receipt is older than {FRESH_S}s); not run")
    if not _step(room_id, op_id, expect=("accepted",), state="running"):
        raise RoomTaskError(f"restart {op_id} was superseded before it started")
    try:
        result = _run("restart", room_id)
        boot, old = result.get("boot_id"), result.get("old_boot_id")
        if result.get("id") != room_id or not result.get("up") or not boot or (old and boot == old):
            raise RoomTaskError(f"restart {room_id}: the result does not show a new boot: {result}")
        expected_sha = receipt.get("expected_sha")
        if expected_sha is not None and result.get("code_ref") != expected_sha:
            raise RoomTaskError(f"activation {room_id} selected {expected_sha}, but running code_ref is {result.get('code_ref')!r}")
    except Exception as exc:
        message = str(exc)
        _step(room_id, op_id, expect=("running",), state="failed", phase=_failure_phase(room_id, message),
              error=message[-4000:])
        raise
    _step(room_id, op_id, expect=("running",), state="ok", boot_id=boot, old_boot_id=old, pid=result.get("pid"),
          **({"code_ref": result["code_ref"]} if expected_sha is not None else {}))
    return result


def clear_r3_marker(room_id):
    """P36-14: remove the room's `room.token.r3` marker so its next boot rotates the browser token (runtime.load_or_make_token).
    The running daemon holds its token in memory, so this changes nothing until a boot. -> True if a marker was removed. Never reads
    or prints the marker or the token."""
    marker = pathlib.Path(registry.get(room_id)["room_home"]) / "state" / "room.token.r3"
    try:
        marker.unlink()
    except FileNotFoundError:
        return False
    return True


def cli_restart(room_id, rotate_token=False):
    """A restart typed at the command line (restart_room.ps1) runs under the same receipt a page restart writes, so a room with no
    chairs is never read as stopped while it passes through Disabled. In this process, no helper task: the existing run_restart
    steps the receipt through running and ok or failed. The lock is this process's only; across processes it is the helper-running
    refusal, the superseded refusal and the lifecycle census that protect, and a stale receipt alone proves nothing.
    `rotate_token` clears the R3 marker after the refusals and before the receipt, so a refused restart changes nothing."""
    with exclusive(room_id):
        if _run("helper_state", room_id).get("running"):
            raise RoomTaskError(f"restart helper for room {room_id} is already running")
        cleared = clear_r3_marker(room_id) if rotate_token else None
        now = time.time()
        _write_receipt(room_id, {"op_id": uuid.uuid4().hex, "room_id": room_id, "state": "accepted", "accepted_at": now, "ts": now,
                                 "source": "cli"})
        result = run_restart(room_id, sleep=lambda _: None)      # no 202 leaves this process, so there is nothing to flush
        return result if cleared is None else {**result, "marker_cleared": cleared}


# ------------------------------------------------------------------------------------------------ POSIX: `tsar room` and /proc

TSAR = "tsar"
SYSTEMD_RUN = "systemd-run"
TSAR_ACTIONS = ("status", "start", "stop", "restart", "launch")       # `tsar room <op>` answers these itself
HELPER_START_S = 5.0          # LaunchRestart's own wait for the helper to be Running (20 x 250 ms)
HELPER_PACE_S = 0.25
LIFECYCLE_WORDS = ("restart", "start", "stop", "ensure", "launch", "rotate-token")


def _which(name):
    found = shutil.which(name)
    if not found:
        raise RoomTaskError(f"{name} is not on this daemon's PATH; `tsar setup` puts it there (app/path.txt)")
    return found


def _tsar_room(action, room_id, extra=(), label=None):
    """`tsar room <action> <id> --json` -> its one JSON answer, under the same timeouts and error text as the ps1's."""
    return _call([_which(TSAR), "room", action, room_id, "--json", *extra], action, stdin=None,
                 label=label or f"{action} {room_id}")


def _python_name(arg):
    return re.fullmatch(r"python[0-9.]*", os.path.basename(arg or "")) is not None


def is_room_daemon(argv, room_id):
    """room_tasks.ps1 DaemonPattern on an argv (tsar room.rs is_room_daemon): python running `-u -m room --room <id>` at the end,
    and for tsar also the bare `-u -m room`."""
    if not argv or not _python_name(argv[0]):
        return False
    return argv[-5:] == ["-u", "-m", "room", "--room", room_id] or (room_id == "tsar" and argv[-3:] == ["-u", "-m", "room"])


def is_lifecycle(argv, room_id):
    """room_tasks.ps1 LifecyclePattern on an argv: a lifecycle verb then this room's id as ARGUMENTS (a path that merely holds the id
    never matches): `python -m room.room_tasks <verb> <id>`, `tsar room <verb> <id>`, or the helper `tsar launch restart-room <id>`."""
    for i in range(len(argv) - 1):
        a, b = argv[i], argv[i + 1]
        if a == "room.room_tasks" and i + 2 < len(argv) and b in LIFECYCLE_WORDS and argv[i + 2] == room_id:
            return True
        if os.path.basename(a) == TSAR and i + 3 < len(argv):
            if b == "room" and argv[i + 2] in LIFECYCLE_WORDS and argv[i + 3] == room_id:
                return True
            if b == "launch" and argv[i + 2] == "restart-room" and argv[i + 3] == room_id:
                return True
    return False


def is_restart_helper(argv, room_id):
    """The room's restart helper: `tsar launch restart-room <id> ...`, or the Python it runs, `-m room.room_tasks restart <id>
    --status-file ...`."""
    for i in range(len(argv) - 3):
        if os.path.basename(argv[i]) == TSAR and argv[i + 1:i + 4] == ["launch", "restart-room", room_id]:
            return True
        if argv[i:i + 3] == ["room.room_tasks", "restart", room_id] and "--status-file" in argv[i + 3:]:
            return True
    return False


def _processes():
    """-> [(pid, argv)] for every live process of this user, from one /proc listing, and whether this very process was seen
    (the positive control). A process that ends mid-read is passed over; /proc that will not list raises RoomTaskError."""
    from . import room_stop
    out, me, seen = [], os.getpid(), False
    try:
        names = os.listdir(platform.PROC_ROOT)
    except OSError as exc:
        raise RoomTaskError(f"{platform.PROC_ROOT} will not list ({type(exc).__name__})") from exc
    for name in names:
        if not name.isdigit():
            continue
        try:
            argv = room_stop._argv(int(name))
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue
        seen = seen or int(name) == me
        out.append((int(name), argv))
    return out, seen


def _helper_pids(room_id, procs=None):
    procs = procs if procs is not None else _processes()[0]
    return sorted(pid for pid, argv in procs if pid != os.getpid() and is_restart_helper(argv, room_id))


def _listeners():
    """-> {port: [inode, ...]} of every TCP socket in LISTEN, from /proc/net/tcp and tcp6 (any address). A missing tcp6 (IPv6 off)
    holds no rows; any other failure, or one row that will not parse, raises RoomTaskError: a table not read whole is not trusted."""
    found = {}
    for name in ("tcp", "tcp6"):
        path = os.path.join(platform.PROC_ROOT, "net", name)
        try:
            with open(path, "rb") as fh:
                lines = fh.read().decode("ascii").splitlines()
        except FileNotFoundError:
            if name == "tcp6":
                continue
            raise RoomTaskError(f"{path} is missing") from None
        except (OSError, UnicodeDecodeError) as exc:
            raise RoomTaskError(f"{path} will not read ({type(exc).__name__})") from exc
        for line in lines[1:]:
            fields = line.split()
            try:
                port, state, inode = int(fields[1].rsplit(":", 1)[1], 16), fields[3], int(fields[9])
            except (IndexError, ValueError):
                raise RoomTaskError(f"{path} has a row that will not parse") from None
            if state == "0A":                                          # TCP_LISTEN
                found.setdefault(port, []).append(inode)
    return found


def _listener_pids(inodes):
    from . import peer
    pids = set()
    for inode in inodes:
        try:
            pids |= peer._socket_holders(inode)
        except peer.PeerReadError as exc:
            raise RoomTaskError(f"the listener's owner will not read ({exc})") from exc
    return sorted(pids)


def _listen_read():
    """-> ({port: [inode]}, control): the listener table read while this call holds a loopback listener of its own; control is True
    only when that listener is in the table (Windows' control is port 135, which a POSIX machine need not have)."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as own:
        own.bind(("127.0.0.1", 0))
        own.listen(1)
        table = _listeners()
        return table, own.getsockname()[1] in table


def _posix_status_row(entry):
    try:
        row = _tsar_room("status", entry["id"])
    except RoomTaskError as exc:
        return {"id": entry["id"], "up": False, "error": str(exc)}
    if not isinstance(row, dict) or row.get("id") != entry["id"]:
        raise RoomTaskError("status_batch: task results named different rooms")
    return row


def _posix_forms(entry):
    """POSIX action_forms row: the run unit is tsar's own (`exe`, the stable form) unless `tsar room status` reads it Missing; there is
    never a helper unit (DECISIONS.md D7), so the helper reads `missing`, the form the rollback gate already accepts for an absent one."""
    state = _tsar_room("status", entry["id"], label=f"action_forms {entry['id']}")
    if not isinstance(state, dict) or state.get("id") != entry["id"]:
        raise RoomTaskError("action_forms: task results named different rooms or lack a form")
    return {"run": "missing" if state.get("task_state") == "Missing" else "exe", "helper": "missing"}


def _units_dir():
    return platform._fence(platform._xdg("XDG_CONFIG_HOME", (".config",)) / "systemd" / "user", "the user unit folder")


def _posix_unit_exists(name):
    try:
        folder = _units_dir()
    except (platform.PlatformError, OSError):
        return None
    unit = name if re.search(r"\.(service|scope|timer|target)$", name) else f"{name}.service"
    if "/" in unit or unit in (".", ".."):
        return None
    try:
        return (folder / unit).exists()
    except OSError:
        return None


def start_scope(unit, argv, running, what, log):
    """POSIX: start `argv` in a transient systemd user scope named `unit` (outside the caller's own unit, so a restart of that unit
    does not end it) and return once `running()` sees it, or it already finished cleanly. A start that fails, exits non-zero at once,
    or is not seen within HELPER_START_S raises RoomTaskError naming `what` (and `log`, where the helper writes). -> None."""
    scope = [_which(SYSTEMD_RUN), "--user", "--scope", "--collect", "--quiet", f"--unit={unit}", "--", *argv]
    try:
        proc = subprocess.Popen(scope, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, close_fds=True,
                                **platform.detached_kwargs())
    except OSError as exc:
        raise RoomTaskError(f"{what} did not start ({type(exc).__name__})") from exc
    deadline = time.monotonic() + HELPER_START_S
    while True:
        code = proc.poll()
        if code is not None and code != 0:
            raise RoomTaskError(f"{what} exited at once (exit {code}); see {log}")
        if running() or code == 0:                    # running, or already done (a fast restart that ended cleanly)
            return
        if time.monotonic() >= deadline:
            raise RoomTaskError(f"systemd did not start {what} within {HELPER_START_S:g} s")
        time.sleep(HELPER_PACE_S)


def _posix_launch_helper(entry):
    """Start the room's restart helper outside the room's own cgroup and return once it runs. Refuses, by name, a helper already running.
    The argv is fixed (tsar's own verb, the row's id and its home's receipt and log); no caller value reaches it."""
    room_id, home = entry["id"], pathlib.Path(entry["room_home"])
    if _helper_pids(room_id):
        raise RoomTaskError(f"restart helper for room {room_id} is already running")
    home.mkdir(parents=True, exist_ok=True)
    log = home / "restart.log"
    start_scope(f"tsar-restart-{room_id}-{uuid.uuid4().hex[:8]}",
                [_which(TSAR), "launch", "restart-room", room_id, str(home / "restart.json"), str(log)],
                lambda: bool(_helper_pids(room_id)), f"the restart helper for room {room_id}", log)
    return {"id": room_id, "launched": True}


def _posix_run(action, entry, extra=()):
    """POSIX _run: one action for a registered row, answered as room_tasks.ps1 answers it."""
    room_id = entry["id"]
    if action in TSAR_ACTIONS:
        return _tsar_room(action, room_id)
    if action == "ensure":                 # the unit is tsar setup's template; its drop-in is written at the room's first start
        pathlib.Path(entry["room_home"]).mkdir(parents=True, exist_ok=True)
        return _tsar_room("status", room_id, label=f"ensure {room_id}")
    if action == "helper_state":
        return {"id": room_id, "running": bool(_helper_pids(room_id))}
    if action == "launch_restart":
        return _posix_launch_helper(entry)
    if action == "activation_preflight":
        state = _tsar_room("status", room_id, label=f"activation {room_id}")
        if state.get("task_state") == "Missing":
            raise RoomTaskError(f"activation {room_id}: the room's unit tsar-room@{room_id} has no tsar drop-in yet; no task created")
        if _helper_pids(room_id):
            raise RoomTaskError(f"restart helper for room {room_id} is already running")
        return {"id": room_id, "runtime": "installed"}
    if action == "migrate_tasks":
        state = _tsar_room("status", room_id, label=f"migrate_tasks {room_id}")
        if state.get("task_state") == "Running" or _helper_pids(room_id):
            raise RoomTaskError(f"room {room_id} has a task Running; not migrated")
        return {"id": room_id, "run": "already new", "helper": "absent",
                "note": "the room's drop-in names its home's log and is rewritten at its next `tsar room start` (DECISIONS.md D4)"}
    raise RoomTaskError(f"{action} {room_id}: not an action on this system")


def _posix_remove(row):
    """POSIX remove_tasks: the removed row's tsar-managed drop-in, after the refusals; the helper is always absent (no helper unit)."""
    room_id = row["id"]
    procs, _ = _processes()
    if any(is_room_daemon(argv, room_id) for _, argv in procs) or _helper_pids(room_id, procs):
        raise RoomTaskError(f"room {room_id} has a task Running; nothing removed")
    try:
        folder = _units_dir() / f"tsar-room@{room_id}.service.d"
    except (platform.PlatformError, OSError) as exc:
        return {"id": room_id, "run": f"NOT removed: the unit folder cannot be placed ({exc})", "helper": "absent"}
    dropin = folder / "tsar.conf"
    try:
        if dropin.is_symlink() or (dropin.exists() and not dropin.is_file()):
            verdict = f"kept: {dropin} is not a plain file"
        elif not dropin.exists():
            verdict = "absent"
        elif not dropin.read_text(encoding="utf-8").startswith("# tsar-managed"):
            verdict = f"kept: {dropin} is not tsar-managed"
        else:
            dropin.unlink()
            verdict = "NOT removed: it still reads back after the removal" if dropin.exists() else "removed"
            with contextlib.suppress(OSError):
                folder.rmdir()                       # only when empty: anything else there is someone else's
    except OSError as exc:
        verdict = f"NOT removed: {type(exc).__name__}"
    return {"id": room_id, "run": verdict, "helper": "absent"}


def _posix_proof(entries):
    """POSIX proof_many: one /proc read and one listener read for every row, each with its positive control, in proof_batch's shape."""
    from . import room_stop
    rows = list(entries)
    table, listen_control = _listen_read()
    procs, pid_seen = _processes()
    # `port_135` keeps proof_batch's key for the listener read's positive control (room_stop reads it): on POSIX it is this call's own
    # loopback listener seen in the table, since a POSIX machine need not listen on 135.
    rooms, controls = {}, {"pid_seen": pid_seen, "port_135": listen_control, "null_lines": [], "null_gone": 0,
                           "null_resolved": 0, "null_kept": 0}
    for entry in rows:
        room_id = entry["id"]
        state = _tsar_room("status", room_id, label=f"proof_batch {room_id}")
        try:
            census = room_stop.proc_census(entry["room_home"])
        except (OSError, platform.PlatformError) as exc:
            raise RoomTaskError(f"proof_batch {room_id}: the /proc census failed ({type(exc).__name__})") from exc
        controls["pid_seen"] = controls["pid_seen"] and census["pid_seen"]
        known = {row["pid"] for row in controls["null_lines"]}       # the candidates are global: each scan sees the same ones
        controls["null_lines"] += [row for row in census["null_lines"] if row["pid"] not in known]
        controls["null_gone"] = max(controls["null_gone"], census["null_gone"])
        controls["null_resolved"] = max(controls["null_resolved"], census["null_resolved"])
        port = int(entry["port"])
        rooms[room_id] = {"task_state": state.get("task_state") or "Missing",
                          "helper_running": bool(_helper_pids(room_id, procs)),
                          "listener": port in table, "listener_pid": _listener_pids(table.get(port, ())),
                          "daemons": sum(1 for _, argv in procs if is_room_daemon(argv, room_id)),
                          "lifecycle": sorted(pid for pid, argv in procs if pid != os.getpid() and is_lifecycle(argv, room_id)),
                          "census": census["census"], "null_lines": census["null_lines"]}
    controls["null_kept"] = len(controls["null_lines"])
    return {"controls": controls, "rooms": rooms}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("status", "ensure", "start", "stop", "restart", "rotate-token"))
    parser.add_argument("room_id")
    parser.add_argument("--status-file", help="restart only: run as the helper for the launched operation")
    args = parser.parse_args(argv)
    if args.status_file and args.action != "restart":
        parser.error("--status-file is for restart")
    try:
        if args.status_file:
            if pathlib.Path(args.status_file) != receipt_path(args.room_id):
                parser.error("--status-file is not this room's restart.json")
            result = run_restart(args.room_id)
        elif args.action == "restart":
            result = cli_restart(args.room_id)
        elif args.action == "rotate-token":
            result = cli_restart(args.room_id, rotate_token=True)
        else:
            result = _run(args.action, args.room_id)
    except (RoomTaskError, registry.RegistryError) as exc:
        parser.exit(1, f"room task: {exc}\n")
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
