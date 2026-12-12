"""P25-1: is a registered room PROVED stopped.

`proved_stopped` answers for the fleet gate and fence_check: a room is STOPPED only when six live checks all hold (task Disabled,
no operation in flight, port refuses with no listener, no daemon or lifecycle process, every Claude pane gone, every recorded Codex
app-server gone). Anything unreadable, ambiguous or incomplete is NOT PROVED, and the room blocks as "not up" always has. Silence
is never proof: the process and listener reads carry positive controls, and a census of every process whose command line names the
room's chairs folder covers a shim or stream chair that has not written a report yet.

POSIX (the Linux port): a process identity is (pid, start time in clock ticks, /proc/<pid>/stat field 22), read through
room.platform; a zombie is gone; a start time that differs is reused, with NO slack (ticks are exact, unlike WMI's microseconds).
The census is `proc_census`: one /proc scan, by identity, of every process whose argv names the room's chairs folder or whose
process group is one of the room's own (each pane leads its own group: platform.detached_kwargs), with the same shapes, the same
own-pid positive control and the same "no command line" refusal list as the Windows ProofBatch. `proved_stopped` is unchanged on
both systems: every check still has to hold, and anything unreadable is NOT PROVED.
"""
import ctypes
import json
import os
import pathlib
import re
import time
from ctypes import wintypes

from . import local_http, platform, room_tasks, shim

PROBE_S = 5                       # a refusal on Windows can take about 2 s (switchboard.STEWARD_PROBE_S)
RECEIPT_STATES = ("accepted", "running", "ok", "failed")
KEY = "inject.key"
WMI_SLACK_TICKS = 20              # WMI's creation time is microseconds; a handle's FILETIME is 100 ns ticks
PAIRS = (("shim_pid", "shim_created"), ("child_pid", "child_created"))
SLACK_TICKS = WMI_SLACK_TICKS if platform.IS_WINDOWS else 0          # POSIX: the snapshot and the identity read the same tick count
CANDIDATES = ("python", "python3", "claude", "node", "codex", "sh", "bash", "tsar", "tsar-pty")   # POSIX comm whose missing argv is a blocker


def _int(value):
    return isinstance(value, int) and not isinstance(value, bool)


UNPAIRED_FIELDS = {"chair", "key", "nonce", "headless", "error", "exit_code", "exited_at"}


def _unpaired_error(report):
    """True for exactly the report shim.py's headless handler writes when run_headless raises: those seven fields and no more,
    headless True, a non-empty string error, exit_code 1, a finite positive exited_at, and no pid or creation field. It fires on
    any exception, before OR after the vendor child exists, so the text proves nothing: the stopped proof rests on its empty
    census and the child's KILL_ON_JOB_CLOSE job."""
    if set(report) != UNPAIRED_FIELDS or report["headless"] is not True or not report["error"]:
        return False
    if not all(isinstance(report[k], str) for k in ("chair", "key", "nonce", "error")):
        return False
    at = report["exited_at"]
    return (_int(report["exit_code"]) and report["exit_code"] == 1 and isinstance(at, (int, float))
            and not isinstance(at, bool) and 0 < at < float("inf"))


def identity_state(pid, created):
    """-> "gone" | "reused" | "live" | "unreadable" for the process (pid, created). Only gone and reused count as absent. Read
    through one handle, the classification shim.end_by_identity uses, without PROCESS_TERMINATE."""
    if not _int(pid) or not _int(created) or pid <= 0 or created <= 0:
        return "unreadable"
    if not platform.IS_WINDOWS:
        state = _proc_state(pid)
        if state in ("gone", "unreadable"):
            return state
        return "reused" if state[1] != created else "live" if state[0] == "running" else "gone"
    handle = shim.k32.OpenProcess(shim.PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not handle:
        return "gone" if ctypes.get_last_error() == shim.ERROR_INVALID_PARAMETER else "unreadable"
    try:
        got = shim.created_at(handle)
        if got is None:
            return "unreadable"
        if got != created:
            return "reused"
        code = wintypes.DWORD()
        if not shim.k32.GetExitCodeProcess(handle, ctypes.byref(code)):
            return "unreadable"
        return "gone" if code.value != shim.STILL_ACTIVE else "live"
    finally:
        shim.k32.CloseHandle(handle)


def pid_state(pid):
    """-> "gone" | "running" | "unreadable" for a process known only by its pid (a stream chair's row records no creation time). Only
    "gone" proves anything: a live process, one whose handle will not open for any reason but "no such pid", an unreadable exit
    code, and a pid some other process now holds all read as not gone, so none of them can release a seat."""
    if not _int(pid) or pid <= 0:
        return "unreadable"
    if not platform.IS_WINDOWS:
        state = _proc_state(pid)
        return state if state in ("gone", "unreadable") else "running" if state[0] == "running" else "gone"
    handle = shim.k32.OpenProcess(shim.PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not handle:
        return "gone" if ctypes.get_last_error() == shim.ERROR_INVALID_PARAMETER else "unreadable"
    try:
        code = wintypes.DWORD()
        if not shim.k32.GetExitCodeProcess(handle, ctypes.byref(code)):
            return "unreadable"
        return "gone" if code.value != shim.STILL_ACTIVE else "running"
    finally:
        shim.k32.CloseHandle(handle)


def _proc_state(pid):
    """POSIX: -> "gone" | "unreadable" | ("running" | "zombie", start ticks) for `pid`, from one read of /proc/<pid>/stat.
    Only a missing entry is gone; any other failed read is unreadable, never absence."""
    try:
        fields = platform._stat_fields(pid)
    except platform.ProcessGone:
        return "gone"
    except (platform.PlatformError, OSError):
        return "unreadable"
    try:
        start = int(fields[22 - 3])
    except (IndexError, ValueError):
        return "unreadable"
    return ("zombie" if fields[0] in ("Z", "X") else "running", start)


def _receipt_blocker(room_id, home, mine):
    """Why a restart or stop may be in flight, or None. A missing receipt is the normal "no operation" case, but only while the
    helper task is not running; a receipt that will not read, or says something unsupported, is never "no operation"."""
    if mine.get("helper_running") is not False:
        return "its restart helper task is running or unreadable"
    try:
        text = (home / "restart.json").read_text(encoding="utf-8")
    except FileNotFoundError:
        return None
    except OSError as exc:
        return f"its restart receipt will not read ({type(exc).__name__})"
    try:
        data = json.loads(text)
    except ValueError:
        return "its restart receipt is not JSON"
    if not isinstance(data, dict) or data.get("state") not in RECEIPT_STATES:
        return f"its restart receipt has an unsupported state {data.get('state') if isinstance(data, dict) else None!r}"
    ts = data.get("ts")
    if isinstance(ts, bool) or not isinstance(ts, (int, float)):
        return "its restart receipt has no timestamp"
    if "room_id" in data and data["room_id"] != room_id:
        return f"its restart receipt names room {data['room_id']!r}"
    if data["state"] in room_tasks.IN_FLIGHT and time.time() - ts < room_tasks.FRESH_S:
        return f"a restart is in flight (op {data.get('op_id')})"
    return None


def _units(home):
    """-> ([generation folders], problem or None). The chair folder itself counts (a legacy launch has no g<N>)."""
    chairs = home / "chairs"
    try:
        chair_dirs = sorted(p for p in chairs.iterdir() if p.is_dir())
    except FileNotFoundError:
        return [], None
    except OSError as exc:
        return [], f"its chairs folder will not read ({type(exc).__name__})"
    units = []
    for chair in chair_dirs:
        units.append(chair)
        try:
            units.extend(sorted(p for p in chair.iterdir() if p.is_dir() and p.name.startswith("g")))
        except OSError as exc:
            return [], f"chair folder {chair.name} will not read ({type(exc).__name__})"
    return units, None


def _label(unit):
    return unit.name if unit.parent.name == "chairs" else f"{unit.parent.name} {unit.name}"


class Snapshot:
    """The creation-time table for the pids a report pair names whose handle will not open, read ONCE on first need (a CIM table
    read needs no process handle, so it can date a pid whose handle is refused). A pid absent from a complete read is "gone"; a pid
    dated beyond WMI_SLACK_TICKS from the report is "reused"; same creation time, no creation time, or a read that fails or lacks its
    own-pid control is "unresolved: <why>", never absence. Evidence of absence only, taken at one instant: it terminates nothing."""
    def __init__(self, read=None):
        self.read, self.table, self.problem = read, None, None      # None: room_tasks.created_snapshot, looked up at the read

    def _load(self):
        try:
            data = (self.read or room_tasks.created_snapshot)()      # POSIX: room_tasks answers it with proc_snapshot (plan 4.7)
        except Exception as exc:                          # noqa: BLE001 - a failed read is a named non-answer, never absence
            self.table, self.problem = {}, f"snapshot read failed ({type(exc).__name__}: {exc})"
            return
        if not isinstance(data, dict) or data.get("control") is not True or not isinstance(data.get("rows"), dict):
            self.table, self.problem = {}, "snapshot incomplete (its own-pid control was not seen)"
        else:
            self.table = data["rows"]

    def verdict(self, pid, created):
        if self.table is None:
            self._load()
        if self.problem:
            return f"unresolved: {self.problem}"
        if not _int(pid) or not _int(created) or pid <= 0 or created <= 0:      # the same bar identity_state sets
            return "unresolved: no usable identity"
        if str(pid) not in self.table:
            return "gone"
        now = self.table[str(pid)]
        if not _int(now) or now <= 0:
            return "unresolved: the snapshot has no creation time for it"
        return "reused" if abs(now - created) > SLACK_TICKS else "unresolved: same creation time, handle still refused"

    def absent(self, pid, created):
        """-> "gone" | "reused" | None."""
        found = self.verdict(pid, created)
        return found if found in ("gone", "reused") else None

    def missing_pids(self, pids):
        """Undated legacy pids: None only when NEITHER pid exists. A reused pid is still present, never a kill target."""
        if self.table is None:
            self._load()
        if self.problem:
            return self.problem
        present = [str(pid) for pid in pids if str(pid) in self.table]
        return f"pid(s) {', '.join(present)} still present in the snapshot" if present else None


def _legacy_exited(report):
    """The old shim's exited report: both pids but neither creation time. Exit metadata identifies the shape, not absence."""
    return (all(k not in report for _, k in PAIRS)
            and all(_int(report.get(k)) and report[k] > 0 for k, _ in PAIRS)
            and _int(report.get("exit_code"))
            and all(isinstance(report.get(k), (int, float)) and not isinstance(report[k], bool)
                    and 0 < report[k] < float("inf") for k in ("started_at", "exited_at"))
            and report["started_at"] <= report["exited_at"])


def generation_state(unit, snapshot=None, *, legacy_snapshot=None):
    """One generation folder -> (state, detail, report). `snapshot` (a Snapshot) re-classifies a pair whose handle is "unreadable";
    both pairs go through it before the verdict:
    "accounted"   a readable report with both pairs gone or reused, or an exited legacy report with BOTH pids absent;
    "live"        a pair is live or unreadable;
    "unreadable"  shim.json exists and will not parse;
    "unpaired_error"  inject.key is present and the report is exactly the headless exception report (_unpaired_error): no pid pairs.
                  Never "closed"; only proved_stopped accepts it, after its empty census (every other caller blocks on it);
    "attempted"   inject.key is present and there is no complete report: a launch nothing has accounted for, at ANY age;
    "closed"      no key (never attempted, or revoked) and no report, or only the shim's documented early-failure report (a string
                  `error`, spawn.py): a late shim fails at read_key before any vendor starts. A parseable report that is neither
                  complete nor that failure report is "unreadable": it fails closed with or without a key.
    `legacy_snapshot` is the undated-pid read; a stopped proof passes one Snapshot as both, so a single read serves every unit."""
    report = None
    try:
        text = (unit / "shim.json").read_text(encoding="utf-8")
    except FileNotFoundError:
        pass
    except OSError as exc:
        return "unreadable", f"{_label(unit)}: shim.json will not read ({type(exc).__name__})", None
    else:
        try:
            report = json.loads(text)
        except ValueError:
            return "unreadable", f"{_label(unit)}: shim.json is not JSON", None
        if not isinstance(report, dict):
            return "unreadable", f"{_label(unit)}: shim.json is not an object", None
    if report is not None and all(_int(report.get(k)) for pair in PAIRS for k in pair):
        states = []
        for pid_key, created_key in PAIRS:                    # both pairs are classified before the verdict
            state, cause = identity_state(report[pid_key], report[created_key]), ""
            if state == "unreadable" and snapshot:
                found = snapshot.verdict(report[pid_key], report[created_key])
                if found in ("gone", "reused"):
                    state = found
                else:
                    cause = f" ({found})"                   # the snapshot's own reason: same creation time and a failed read are different evidence
            states.append((pid_key, state, cause))
        for pid_key, state, cause in states:
            if state in ("live", "unreadable"):
                return "live", f"{_label(unit)}: {pid_key.split('_')[0]} {report[pid_key]} is {state}{cause}", report
        return "accounted", "", report
    if report is not None and _legacy_exited(report):
        why = (legacy_snapshot or snapshot or Snapshot()).missing_pids([report[k] for k, _ in PAIRS])
        if why:
            return "unreadable", f"{_label(unit)}: missing shim_created, child_created; {why}", report
        return "accounted", "", report
    if report is not None and not isinstance(report.get("error"), str):
        missing = [k for pair in PAIRS for k in pair if k not in report]
        return "unreadable", (f"{_label(unit)}: shim.json is not a complete report"
                              + (f"; missing {', '.join(missing)}" if missing else "")), report
    try:
        (unit / KEY).stat()
    except FileNotFoundError:
        return "closed", "", report
    except OSError as exc:
        return "unreadable", f"{_label(unit)}: {KEY} will not stat ({type(exc).__name__})", report
    if report is not None and _unpaired_error(report):
        return "unpaired_error", f"{_label(unit)}: a headless error report with no pid pairs and a key", report
    return "attempted", f"{_label(unit)}: a launch is unaccounted for (a key and no complete report)", report


def _ledger(home):
    """-> ([(key, pid, created)], problem or None): the recorded Codex app-servers. A missing file means none."""
    try:
        data = json.loads((home / "state" / "codex_appservers.json").read_text(encoding="utf-8"))
    except FileNotFoundError:
        return [], None
    except (OSError, ValueError) as exc:
        return [], f"its Codex ledger will not read ({type(exc).__name__})"
    if not isinstance(data, dict) or not all(isinstance(r, dict) for r in data.values()):
        return [], "its Codex ledger is not an object of rows"
    return [(k, r.get("pid"), r.get("created")) for k, r in data.items()], None


def null_line_text(controls, mine):
    """-> None when the process read has no unreadable candidate, else the refusal text naming each one. The candidate set is
    GLOBAL (every python, pythonw, wt, claude, node and codex on the box): a row whose pid owns this room's port is labelled
    "room-associated" and listed first, the rest "global fallback". A label describes; it never identifies a process to end.
    Each candidate was re-read once against its own pid and creation time (room_tasks.ps1 ProofBatch); a process that starts after
    the final snapshot is not guaranteed caught."""
    rows = controls.get("null_lines")
    if not isinstance(rows, list):
        return "the no-command-line control is missing or malformed"
    if not rows:
        return None
    owners = {p for p in (mine.get("listener_pid") if isinstance(mine.get("listener_pid"), list) else []) if _int(p)}
    tagged = []
    for r in rows:
        legacy = not isinstance(r, dict)                           # an older batch carried bare names
        r = {"name": r} if legacy else r
        created = "created unavailable (legacy row)" if legacy else f"created {r['created']}" if _int(r.get("created")) else "created unavailable"
        tagged.append((0 if r.get("pid") in owners else 1, f"{r.get('name')} {r.get('pid')} {created}"
                       + (" room-associated" if r.get("pid") in owners else " global fallback")))
    counts = f"; rechecked once: {controls['null_gone']} gone, {controls['null_resolved']} resolved" \
        if _int(controls.get("null_gone")) and _int(controls.get("null_resolved")) else ""
    return "no command line: " + ", ".join(text for _, text in sorted(tagged, key=lambda t: t[0])) + counts


def batch_parts(batch, room_id):
    """-> (this room's row, controls), or ValueError naming which input is missing: the batch, the controls, the rooms map or the row."""
    if not isinstance(batch, dict):
        raise ValueError("the process and listener read returned no batch")
    controls, rooms = batch.get("controls"), batch.get("rooms")
    if not isinstance(controls, dict):
        raise ValueError("the process and listener read has no controls object")
    if not isinstance(rooms, dict):
        raise ValueError("the process and listener read has no rooms map")
    mine = rooms.get(room_id)
    if not isinstance(mine, dict):
        raise ValueError(f"the process and listener read has no row for room {room_id}")
    return mine, controls


def proved_stopped(entry, row, batch, probe=local_http.identity):
    """-> (True, evidence) | (False, why). `entry` is the registry row, `row` its switchboard probe row, `batch` the
    room_tasks.proof_many result. The first failing check is the reason."""
    room_id, home = entry["id"], pathlib.Path(entry["room_home"])
    if row.get("up") or (row.get("error") and not row.get("unanswered")):
        return False, "it is up or its port gave an error that is not a missing answer"
    try:
        mine, controls = batch_parts(batch, room_id)
    except ValueError as exc:
        return False, str(exc)
    if mine.get("task_state") != "Disabled":          # S1
        return False, f"its task is {mine.get('task_state')!r}, not Disabled"
    why = _receipt_blocker(room_id, home, mine)         # S2
    if why:
        return False, why
    if controls.get("port_135") is not True:            # S3: a listener read that cannot see port 135 is incomplete, not empty
        return False, "the listener read is incomplete (port 135 was not in it)"
    if mine.get("listener") is not False:
        return False, f"something listens on port {entry['port']}"
    try:
        answered = probe(entry["port"], PROBE_S)
    except (OSError, ValueError) as exc:
        return False, f"its port gave no clean refusal ({type(exc).__name__})"
    if answered is not None:
        return False, f"port {entry['port']} answers"
    if controls.get("pid_seen") is not True:            # S4: a process read that cannot see this very script is incomplete
        return False, "the process read is incomplete (this script was not in it)"
    if not _int(mine.get("daemons")) or mine["daemons"] != 0:
        return False, f"{mine.get('daemons')!r} daemon process(es) match it"
    if mine.get("lifecycle") != []:
        return False, f"a lifecycle operation is running (pid {mine.get('lifecycle')})"
    unreadable = null_line_text(controls, mine)
    if unreadable:
        return False, f"the census is unreadable ({unreadable})"
    census = mine.get("census")
    if not isinstance(census, list):
        return False, "the census returned nothing for it"
    if census:
        return False, "a process names its chairs folder (" + ", ".join(f"{c.get('name')} {c.get('pid')}" for c in census[:4]) + ")"
    if not home.is_dir():                                # S5
        return False, "its room home is missing"
    units, problem = _units(home)
    if problem:
        return False, problem
    accounted, unpaired, snapshot = 0, [], Snapshot()
    for unit in units:
        state, detail, _ = generation_state(unit, snapshot, legacy_snapshot=snapshot)
        if state == "accounted":
            accounted += 1
        elif state == "unpaired_error":              # reached only past the empty census above
            unpaired.append(_label(unit))
        elif state != "closed":
            return False, detail
    rows, problem = _ledger(home)                        # S6
    if problem:
        return False, problem
    for _, pid, created in rows:
        if identity_state(pid, created) not in ("gone", "reused"):
            return False, f"a recorded Codex app-server {pid} is not proved gone"
    note = (f"; {len(unpaired)} headless error report(s) with no pid pairs ({', '.join(unpaired)}), accepted on this call's empty "
            "chairs-folder census, which covers a live shim (its --dir) and a Claude child never put in the job (its --settings and "
            "--mcp-config); a child that was assigned ended with the shim by KILL_ON_JOB_CLOSE; the report does not say the "
            "launch never happened") if unpaired else ""
    return True, (f"task Disabled; port {entry['port']} refuses; no daemon; {accounted} pane report(s) gone{note}; "
                  f"{len(rows)} recorded app-server(s) gone (recorded only: an unrecorded one is not ruled out)")


ENDED_SHAPES = ("shim", "claude")         # shims first: the child a shim holds ends with it. Any other shape is named and left (P46-21)


def _seat_read(entry, batch):
    """-> (this room's row, census rows, ledger rows) from one proof batch, or a ValueError naming the first thing missing or unreadable:
    either positive control, the census, or the Codex ledger. Fail closed: Stop's reap and unregister's check both stand on this read."""
    mine, controls = batch_parts(batch, entry["id"])
    if controls.get("pid_seen") is not True or controls.get("port_135") is not True:
        raise ValueError("the process and listener read is incomplete (a positive control is missing)")
    unreadable = null_line_text(controls, mine)
    if unreadable:
        raise ValueError(f"the census is unreadable ({unreadable})")
    census = mine.get("census")
    if not isinstance(census, list) or not all(isinstance(row, dict) for row in census):
        raise ValueError("the census returned nothing usable for it")
    ledger, problem = _ledger(pathlib.Path(entry["room_home"]))
    if problem:
        raise ValueError(problem)
    return mine, census, ledger


def seats_left(entry, batch):
    """-> the seat processes still running for one room, as labels ([] when none): every census row, and every recorded Codex app-server that is
    live or unreadable. ValueError when the read is incomplete. A claim of absence only, taken at one instant; it ends nothing."""
    _, census, ledger = _seat_read(entry, batch)
    return ([f"{row.get('name')} {row.get('pid')}" for row in census]
            + [f"Codex app-server {pid}" for _, pid, created in ledger if identity_state(pid, created) in ("live", "unreadable")])


def reap_seats(entry, batch, end=None):
    """P46-21: end a stopped room's surviving seats. -> (outcomes, skipped): one line per process it looked at, and the reason nothing ran
    (a listener, a daemon or a lifecycle operation is still there). Ends only a census row of an ENDED_SHAPES shape, by the pair (pid, created)
    on one handle (WMI's creation time carries WMI_SLACK_TICKS of slack), and a recorded Codex app-server by its exact ledger pair. Anything
    it cannot identify stays alive and is named. It proves nothing: the caller reads the stopped proof fresh afterwards."""
    end = end or (shim.end_by_identity if platform.IS_WINDOWS else platform.end_by_identity)
    mine, census, ledger = _seat_read(entry, batch)
    if mine.get("listener") is not False or not _int(mine.get("daemons")) or mine["daemons"] != 0 or mine.get("lifecycle") != []:
        return [], "a listener, a daemon or a lifecycle operation is still there"
    out = []
    for shape in ENDED_SHAPES:
        for row in census:
            if row.get("shape") == shape:
                pid, created = row.get("pid"), row.get("created")
                got = end(pid, created, slack=SLACK_TICKS) if _int(pid) and _int(created) and pid > 0 and created > 0 \
                    else "NOT stopped: no usable identity"
                out.append(f"{row.get('name')} {pid} ({shape}): {got}")
    out += [f"{row.get('name')} {row.get('pid')}: left alone (shape {row.get('shape')!r})" for row in census if row.get("shape") not in ENDED_SHAPES]
    for _, pid, created in ledger:
        state = identity_state(pid, created)
        if state == "live":
            out.append(f"Codex app-server {pid}: {end(pid, created)}")
        elif state == "unreadable":
            out.append(f"Codex app-server {pid}: left alone (its identity does not read)")
    return out, None



# ---------------------------------------------------------------------------------------------------- POSIX: the /proc reads

def proc_snapshot():
    """POSIX Snapshot read: {"control": this process was seen with its own start time, "rows": {pid: start ticks or None}} from
    one /proc listing. A pid whose stat will not read is kept with None (unresolved, never absence)."""
    platform._posix_only("proc_snapshot")
    rows, me = {}, os.getpid()
    for name in os.listdir(platform.PROC_ROOT):
        if not name.isdigit():
            continue
        state = _proc_state(int(name))
        if state == "gone":
            continue
        rows[name] = None if state == "unreadable" else state[1]
    return {"control": rows.get(str(me)) == platform.proc_start_time(me), "rows": rows}


def _argv(pid):
    """-> the argv of `pid` from /proc/<pid>/cmdline, [] when it is empty (a kernel thread, a zombie, an exiting process)."""
    with open(os.path.join(platform.PROC_ROOT, str(pid), "cmdline"), "rb") as f:
        raw = f.read()
    return raw.decode("utf-8", "replace").rstrip("\0").split("\0") if raw else []


def _comm(pid):
    with open(os.path.join(platform.PROC_ROOT, str(pid), "comm"), "rb") as f:
        return f.read().decode("utf-8", "replace").strip()


def _under(argv, flag, needle):
    """Whether `flag` is followed, in the next argv element or after `=`, by a path under `needle`."""
    for i, arg in enumerate(argv):
        if arg == flag and i + 1 < len(argv) and argv[i + 1].startswith(needle):
            return True
        if arg.startswith(flag + "=") and arg[len(flag) + 1:].startswith(needle):
            return True
    return False


def posix_shape(name, argv, needle):
    """The POSIX twin of room_tasks.ps1 SeatShape: a shim is python running shim.py as its script (the first argument) with --dir
    under the chairs folder; a Claude pane is claude with --settings and --mcp-config under it; anything else is `other`."""
    if re.fullmatch(r"python[0-9.]*", name) and len(argv) > 1 and os.path.basename(argv[1]) == "shim.py" and _under(argv, "--dir", needle):
        return "shim"
    if name == "claude" and _under(argv, "--settings", needle) and _under(argv, "--mcp-config", needle):
        return "claude"
    return "other"


def proc_census(room_home, pgids=()):
    """POSIX census for one room, by identity: -> {"census": [{pid, name, created, pgid, shape}], "null_lines": [{name, pid,
    created}], "pid_seen": bool, "null_gone": int, "null_resolved": int}.

    A row is every live process whose argv names `<room_home>/chairs/` or whose process group is one of `pgids` (the room's pane
    groups). Its identity is the start time read before AND after its argv; a pid that changed identity mid-read is read once more,
    and if it still will not settle it is a null line (a blocker), never dropped. A CANDIDATES process of this user whose argv is
    empty is re-read once: gone or a new start time counts as gone, a readable argv replaces it, anything else is a null line.
    `pid_seen` is the positive control: this very process was in the scan with its own start time."""
    platform._posix_only("proc_census")
    needle = os.path.join(os.path.realpath(str(room_home)), "chairs") + os.sep
    groups, me, uid = set(pgids), os.getpid(), os.getuid()
    out = {"census": [], "null_lines": [], "pid_seen": False, "null_gone": 0, "null_resolved": 0}
    for entry in os.listdir(platform.PROC_ROOT):
        if not entry.isdigit():
            continue
        pid = int(entry)
        row = _read_row(pid)
        if row is None:
            continue                                               # gone between the listing and the read: absence
        if row == "unsettled":
            row = _read_row(pid)                                   # once more, no loop
            if row is None:
                continue
            if row == "unsettled":
                out["null_lines"].append({"name": "?", "pid": pid, "created": None})
                continue
        name, argv, created, pgid, state, owner = row
        if pid == me and created == platform.proc_start_time(me):
            out["pid_seen"] = True
        if state in ("Z", "X"):
            continue                                               # a zombie holds nothing and cannot be signalled
        if not argv:
            if owner != uid or name not in CANDIDATES:
                continue                                           # a kernel thread or another user's process
            again = _read_row(pid)
            if again is None or again == "unsettled" or again[2] != created:
                out["null_gone"] += 1
                continue
            if not again[1]:
                out["null_lines"].append({"name": name, "pid": pid, "created": created})
                continue
            out["null_resolved"] += 1
            name, argv, created, pgid, state, owner = again
        if pgid in groups or any(needle in arg for arg in argv):
            out["census"].append({"pid": pid, "name": name, "created": created, "pgid": pgid,
                                  "shape": posix_shape(name, argv, needle)})
    return out


def _read_row(pid):
    """-> None (gone), "unsettled" (its identity changed or would not read mid-read), or (comm, argv, start, pgid, state, uid)."""
    try:
        before = platform._stat_fields(pid)
        owner = os.stat(os.path.join(platform.PROC_ROOT, str(pid))).st_uid
        name = _comm(pid)
        argv = _argv(pid)
        after = platform._stat_fields(pid)
    except (platform.ProcessGone, FileNotFoundError, ProcessLookupError):
        return None
    except (platform.PlatformError, OSError):
        return "unsettled"
    try:
        start, start2, pgid = int(before[22 - 3]), int(after[22 - 3]), int(before[5 - 3])
    except (IndexError, ValueError):
        return "unsettled"
    if start != start2:
        return "unsettled"
    return name, argv, start, pgid, after[0], owner
