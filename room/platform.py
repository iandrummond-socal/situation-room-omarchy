"""The room's one OS seam: every Windows-vs-POSIX difference is decided here, and nowhere else.

`IS_WINDOWS` is the only platform test the engine reads.
Everything else in this module is a function whose Windows branch keeps upstream's behaviour and whose POSIX branch is the
Linux port's equivalent.

Stdlib only, and nothing from `room`: `room.config` and `room.registry` import Windows-only modules at module level, and
every other CP2 task imports this module first, so it must import cleanly on both systems.
Windows-only (`msvcrt`, `taskkill`) and POSIX-only (`fcntl`, `/proc`, `killpg`) names are imported or touched only inside
their branch.

Paths (one mapping, mirrored by `crates/tsar/src/paths.rs`):

    %LOCALAPPDATA%\\TSaR\\            -> $XDG_DATA_HOME/tsar/        (data_root)
    the product clone               -> $XDG_DATA_HOME/tsar/src     (product_root)
    %LOCALAPPDATA%\\TSaR\\cache\\      -> $XDG_CACHE_HOME/tsar/       (cache_root)
    %LOCALAPPDATA%\\tsar\\            -> $XDG_STATE_HOME/tsar/       (state_root)
    %LOCALAPPDATA%\\tsar\\frame\\      -> $XDG_STATE_HOME/tsar/frame/ (frame_state_root)
    named pipes                     -> $XDG_RUNTIME_DIR/tsar/      (runtime_dir)

An XDG variable that is empty or not absolute is ignored, as the XDG Base Directory spec says.
On POSIX every computed root except `runtime_dir` must sit under $HOME, or the call raises `PathRefused`.
`runtime_dir` is the one exception because $XDG_RUNTIME_DIR lives under /run/user/<uid> by design; it is fenced instead by
ownership (this uid) and mode (no group or other bits), and falls back under $XDG_STATE_HOME when unset.
"""

import errno
import os
import pathlib
import secrets
import signal
import subprocess
import sys
import time

IS_WINDOWS = sys.platform == "win32"

PROC_ROOT = "/proc"                     # module name so a test can point the /proc readers at a fixture
LOCK_POLL_S = 0.05

# Windows process-creation flags (subprocess exposes them only on Windows, so they are spelled here).
CREATE_NEW_PROCESS_GROUP = 0x00000200
DETACHED_PROCESS = 0x00000008
CREATE_NO_WINDOW = 0x08000000


class PlatformError(Exception):
    """Base for every refusal or failure this module names."""


class PathRefused(PlatformError):
    """A root that cannot be computed safely: a required variable unset, or a result outside the fence."""


class LockError(PlatformError, OSError):
    """A file lock not taken. Also an OSError, so upstream code that caught msvcrt's OSError still catches it."""


class LockBusy(LockError):
    """A non-blocking lock attempt found the lock held by someone else."""


class LockTimeout(LockError):
    """A blocking lock attempt still found the lock held when its timeout ran out."""


class ProcessGone(PlatformError):
    """The pid names no running process (or names a zombie)."""


class NotOnThisPlatform(PlatformError):
    """A function asked for on the system where it has no meaning; the message names where to go instead."""


# ---------------------------------------------------------------------------------------------------------------- paths

def _home():
    """-> $HOME as a Path. Refuses an unset, empty or relative HOME by name, because every root is fenced under it."""
    home = os.environ.get("HOME", "")
    if not home or not os.path.isabs(home):
        raise PathRefused(f"HOME is {home!r}: it must be set to an absolute path before the room can place its files")
    return pathlib.Path(home)


def _xdg(name, fallback_parts):
    """-> $<name> when it is set, non-empty and absolute; otherwise $HOME/<fallback_parts>. Empty or relative is ignored."""
    value = os.environ.get(name, "")
    if value and os.path.isabs(value):
        return pathlib.Path(value)
    return _home().joinpath(*fallback_parts)


def _fence(path, what):
    """-> path, unchanged, when its real location sits under the real $HOME. Otherwise raises PathRefused naming `what`."""
    home = os.path.realpath(_home())
    real = os.path.realpath(path)
    if os.path.commonpath([home, real]) != home:
        raise PathRefused(f"{what} resolves to {real}, which is outside HOME ({home}); the room refuses to write there")
    return pathlib.Path(path)


def _localappdata():
    """-> %LOCALAPPDATA% as a Path. Refuses unset, empty or relative by name: upstream's whole layout hangs off it."""
    value = os.environ.get("LOCALAPPDATA", "")
    if not value or not os.path.isabs(value):
        raise PathRefused(f"LOCALAPPDATA is {value!r}: it must be set to an absolute path")
    return pathlib.Path(value)


def data_root():
    """The machine's TSaR home (machine, rooms, keys, app, switchboard_secret, steward).
    Windows: %LOCALAPPDATA%\\TSaR. POSIX: $XDG_DATA_HOME/tsar (default ~/.local/share/tsar), fenced under $HOME."""
    if IS_WINDOWS:
        return _localappdata() / "TSaR"
    return _fence(_xdg("XDG_DATA_HOME", (".local", "share")) / "tsar", "data_root")


def cache_root():
    """Disposable caches. Windows: %LOCALAPPDATA%\\TSaR\\cache. POSIX: $XDG_CACHE_HOME/tsar (default ~/.cache/tsar)."""
    if IS_WINDOWS:
        return data_root() / "cache"
    return _fence(_xdg("XDG_CACHE_HOME", (".cache",)) / "tsar", "cache_root")


def state_root():
    """Per-machine state that is not data (logs, the frame). Windows: %LOCALAPPDATA%\\tsar (upstream's lower-case spelling;
    the same folder on a case-insensitive disk). POSIX: $XDG_STATE_HOME/tsar (default ~/.local/state/tsar)."""
    if IS_WINDOWS:
        return _localappdata() / "tsar"
    return _fence(_xdg("XDG_STATE_HOME", (".local", "state")) / "tsar", "state_root")


def frame_state_root():
    """The desktop frame's state. Windows: %LOCALAPPDATA%\\tsar\\frame. POSIX: $XDG_STATE_HOME/tsar/frame."""
    return state_root() / "frame"


def runtime_dir():
    """Where pane sockets live (`<room>-<key>.sock`). POSIX only: Windows uses named pipes and has no such folder.

    $XDG_RUNTIME_DIR/tsar when XDG_RUNTIME_DIR is set and absolute; that base must be owned by this uid with no group or
    other permission bits, or PathRefused (a socket there would be reachable by someone else).
    Unset, empty or relative: $XDG_STATE_HOME/tsar/run, fenced under $HOME like every other root.
    The caller creates the folder with `secure_mkdir` (0700)."""
    if IS_WINDOWS:
        raise NotOnThisPlatform("runtime_dir is POSIX only: on Windows panes talk over named pipes (room.shim.pipe_name)")
    base = os.environ.get("XDG_RUNTIME_DIR", "")
    if not base or not os.path.isabs(base):
        return state_root() / "run"
    try:
        st = os.stat(base)
    except FileNotFoundError:
        raise PathRefused(f"XDG_RUNTIME_DIR is {base}, which does not exist") from None
    if st.st_uid != os.getuid() or st.st_mode & 0o077:
        raise PathRefused(f"XDG_RUNTIME_DIR {base} is not private to this user (owner uid {st.st_uid}, mode "
                          f"{oct(st.st_mode & 0o777)}); the room will not put its sockets there")
    return pathlib.Path(base) / "tsar"


def product_root():
    """The product clone the room runs from. Windows: the clone Setup ran in (this file's grandparent, as upstream's
    `config.REPO`). POSIX: $XDG_DATA_HOME/tsar/src, a git clone of this workspace's repo."""
    if IS_WINDOWS:
        return pathlib.Path(__file__).resolve().parent.parent
    return data_root() / "src"


# ---------------------------------------------------------------------------------------------------------------- files

def secure_mkdir(path):
    """Create `path` and any missing parents as 0700, and set `path` itself to 0700 even if it existed.
    Existing parents are left as they are (they may be $HOME). -> the Path. On Windows the mode is advisory."""
    path = pathlib.Path(path)
    missing = []
    p = path
    while not p.exists():
        missing.append(p)
        if p.parent == p:
            break
        p = p.parent
    for d in reversed(missing):
        try:
            os.mkdir(d, 0o700)
        except FileExistsError:
            pass                          # another writer made it between the check and here; the chmod below still runs
        if not IS_WINDOWS:
            os.chmod(d, 0o700)
    if not IS_WINDOWS:
        os.chmod(path, 0o700)
    return path


def secure_write(path, data):
    """Atomically replace `path` with `data` (bytes, or str written as UTF-8), readable only by this user.

    A temp file in the same folder is opened 0600 with O_EXCL, written, fsynced and `os.replace`d over `path`, so a
    reader sees the old file or the new one, never a half, and the secret is never on disk with wider permissions.
    A missing parent folder is created with `secure_mkdir` (0700). On any failure the temp file is removed and the
    error is raised."""
    path = pathlib.Path(path)
    if isinstance(data, str):
        data = data.encode("utf-8")
    if not path.parent.exists():
        secure_mkdir(path.parent)
    tmp = path.parent / f".{path.name}.{os.getpid()}.{secrets.token_hex(4)}.tmp"
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
    fd = os.open(tmp, flags, 0o600)
    try:
        if not IS_WINDOWS:
            os.fchmod(fd, 0o600)          # umask can only narrow 0600, but say it outright
        view = memoryview(data)
        while view:
            view = view[os.write(fd, view):]
        os.fsync(fd)
        os.close(fd)
        fd = None
        os.replace(tmp, path)
    except BaseException:
        if fd is not None:
            os.close(fd)
        try:
            os.unlink(tmp)
        except FileNotFoundError:
            pass
        raise
    return path


def lock(fh, blocking=True, timeout_s=10):
    """Take an exclusive lock on the open file `fh` (held until `unlock` or process death).

    Windows: msvcrt on the file's first byte; LK_NBLCK once when not blocking, LK_LOCK retried until `timeout_s` when
    blocking. POSIX: fcntl.flock LOCK_EX|LOCK_NB, retried every LOCK_POLL_S until `timeout_s` when blocking.
    Raises LockBusy (not blocking, held elsewhere) or LockTimeout (blocking, still held at the deadline)."""
    deadline = time.monotonic() + timeout_s
    if IS_WINDOWS:
        import msvcrt
        fh.seek(0)
        mode = msvcrt.LK_LOCK if blocking else msvcrt.LK_NBLCK
        while True:
            try:
                msvcrt.locking(fh.fileno(), mode, 1)
                return
            except OSError as e:
                if not blocking:
                    raise LockBusy(f"{getattr(fh, 'name', fh)} is locked by another process") from e
                if time.monotonic() >= deadline:
                    raise LockTimeout(f"{getattr(fh, 'name', fh)} still locked after {timeout_s}s") from e
                fh.seek(0)
    import fcntl
    while True:
        try:
            fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            return
        except BlockingIOError as e:
            if not blocking:
                raise LockBusy(f"{getattr(fh, 'name', fh)} is locked by another process") from e
            if time.monotonic() >= deadline:
                raise LockTimeout(f"{getattr(fh, 'name', fh)} still locked after {timeout_s}s") from e
            time.sleep(LOCK_POLL_S)


def unlock(fh):
    """Release the lock `lock` took on `fh`."""
    if IS_WINDOWS:
        import msvcrt
        fh.seek(0)
        msvcrt.locking(fh.fileno(), msvcrt.LK_UNLCK, 1)
        return
    import fcntl
    fcntl.flock(fh.fileno(), fcntl.LOCK_UN)


# ------------------------------------------------------------------------------------------------------------ processes

def detached_kwargs():
    """Popen keyword arguments that start a child in its own group, detached from the daemon's console and signals.
    Windows: CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW (upstream's stream.CREATION). POSIX: start_new_session=True,
    which also makes the child a process-group leader so `kill_tree` can end its whole tree."""
    if IS_WINDOWS:
        return {"creationflags": CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW}
    return {"start_new_session": True}


def kill_tree(proc, timeout):
    """End `proc` (a Popen) and every descendant still in its group; -> its return code.

    Windows: `taskkill /T /F /PID`, then wait. POSIX: `proc` must have been started with `detached_kwargs()`, so its
    pid is its group id: SIGTERM to the group, wait up to `timeout` for the leader and the group to empty, then SIGKILL
    the group. A group that is already gone is the goal reached, not an error. Raises subprocess.TimeoutExpired if the
    leader survives SIGKILL for 5 more seconds."""
    if IS_WINDOWS:
        if proc.poll() is None:
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(proc.pid)], capture_output=True, timeout=timeout,
                           creationflags=CREATE_NO_WINDOW, check=False)
        return proc.wait(timeout=timeout)
    pgid = proc.pid
    if pgid == os.getpgrp():
        raise PlatformError(f"pid {pgid} leads this process's own group; start it with detached_kwargs() first")
    _killpg(pgid, signal.SIGTERM)
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if proc.poll() is not None and not group_members(pgid):
            return proc.returncode
        time.sleep(0.05)
    _killpg(pgid, signal.SIGKILL)
    return proc.wait(timeout=5)


def _killpg(pgid, sig):
    """killpg, where a group with no members left (ESRCH) is already the wanted outcome."""
    try:
        os.killpg(pgid, sig)
    except ProcessLookupError:
        pass


def default_shell():
    """-> the shell argv[0] for a terminal pane. Windows: %COMSPEC% or cmd.exe. POSIX: $SHELL when it is an absolute,
    executable path, else /bin/sh."""
    if IS_WINDOWS:
        return os.environ.get("COMSPEC") or "cmd.exe"
    shell = os.environ.get("SHELL", "")
    if shell and os.path.isabs(shell) and os.access(shell, os.X_OK):
        return shell
    return "/bin/sh"


# What a child may inherit, by name. No secrets and no tokens: a caller that needs one (keystore's GH_TOKEN) adds it itself.
_WINDOWS_CHILD_ENV = (
    "PATH", "PATHEXT",                               # finding programs
    "SystemRoot", "SYSTEMDRIVE", "COMSPEC",          # Windows itself; many programs fail without SystemRoot
    "USERPROFILE", "HOMEDRIVE", "HOMEPATH",          # the user's home
    "APPDATA", "LOCALAPPDATA", "PROGRAMDATA",        # per-user and machine config folders
    "PROGRAMFILES", "PROGRAMFILES(X86)",             # where installed tools live
    "TEMP", "TMP",                                   # scratch
)
_POSIX_CHILD_ENV = (
    "PATH",                                          # finding programs
    "HOME", "USER", "LOGNAME", "SHELL",              # who the user is and their login shell
    "LANG", "LANGUAGE", "LC_ALL", "LC_CTYPE", "LC_COLLATE", "LC_MESSAGES", "LC_MONETARY", "LC_NUMERIC",
    "LC_TIME",                                       # locale, so tools print UTF-8 and local formats
    "TERM", "COLORTERM",                             # what the pane can render
    "TZ",                                            # local time
    "TMPDIR",                                        # scratch
    "XDG_RUNTIME_DIR", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
                                                     # where the child's own tools keep data, so they agree with the room
    "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY",      # opening a browser or window from a pane
    "DBUS_SESSION_BUS_ADDRESS",                      # desktop notifications and the secret service
)


def child_env_keys():
    """-> the tuple of environment variable names a child process may inherit on this system (see the lists above)."""
    return _WINDOWS_CHILD_ENV if IS_WINDOWS else _POSIX_CHILD_ENV


def _posix_only(what):
    if IS_WINDOWS:
        raise NotOnThisPlatform(f"{what} reads /proc and is POSIX only; on Windows use room.shim")


def _stat_fields(pid):
    """-> the fields of /proc/<pid>/stat from field 3 (state) on, split after the LAST ')' because the command name
    (field 2) may itself hold spaces and parentheses. Raises ProcessGone when the pid has no entry."""
    try:
        with open(os.path.join(PROC_ROOT, str(int(pid)), "stat"), "rb") as f:
            raw = f.read().decode("utf-8", "replace")
    except (FileNotFoundError, ProcessLookupError):
        raise ProcessGone(f"no process {pid}") from None
    _, sep, rest = raw.rpartition(")")
    if not sep:
        raise PlatformError(f"/proc/{pid}/stat has no ')': {raw[:80]!r}")
    return rest.split()


def proc_start_time(pid):
    """-> the process's start time, in clock ticks since boot (/proc/<pid>/stat field 22). With the pid it names one
    process for the life of the boot: a reused pid has a different start time. Raises ProcessGone."""
    _posix_only("proc_start_time")
    return int(_stat_fields(pid)[22 - 3])


def _state(pid):
    return _stat_fields(pid)[0]


def alive(pid, created=None):
    """True while `pid` is running (not a zombie) and, when `created` is given, is still the process that started at
    that tick. Never signals anything."""
    _posix_only("alive")
    if not isinstance(pid, int) or pid <= 0:
        return False
    try:
        fields = _stat_fields(pid)
    except ProcessGone:
        return False
    if fields[0] in ("Z", "X"):
        return False
    return created is None or int(fields[22 - 3]) == created


def end_by_identity(pid, created, wait_s=5.0, slack=0):
    """End the process (pid, created) and prove it, mirroring room.shim.end_by_identity's contract.

    The pid is pinned once with pidfd_open; the start time is checked while pinned and the signals go through that
    pidfd, so a pid reused between the check and the kill can never be hit. A start time more than `slack` ticks from
    `created` is refused untouched. SIGTERM, then SIGKILL after half of `wait_s`.
    -> "stopped" | "gone" (not running) | "reused" (that pid is another process now; nothing sent) | "NOT stopped: <why>"."""
    _posix_only("end_by_identity")
    import select
    try:
        pidfd = os.pidfd_open(pid)
    except ProcessLookupError:
        return "gone"
    try:
        try:
            fields = _stat_fields(pid)
        except ProcessGone:
            return "gone"
        if abs(int(fields[22 - 3]) - created) > slack:
            return "reused"
        if fields[0] in ("Z", "X"):
            return "gone"
        poller = select.poll()
        poller.register(pidfd, select.POLLIN)
        for sig, share in ((signal.SIGTERM, 0.5), (signal.SIGKILL, 0.5)):
            try:
                signal.pidfd_send_signal(pidfd, sig)
            except ProcessLookupError:
                return "stopped" if sig == signal.SIGKILL else "gone"
            except PermissionError as e:
                return f"NOT stopped: {sig.name} refused, errno {e.errno}"
            if poller.poll(int(wait_s * share * 1000)):
                return "stopped"
        return f"NOT stopped: still running {wait_s}s after SIGTERM and SIGKILL"
    finally:
        os.close(pidfd)


def _meminfo_kb(path, key):
    with open(path, "rb") as f:
        for line in f:
            name, _, value = line.decode("ascii", "replace").partition(":")
            if name == key:
                return int(value.split()[0])
    return None


def free_ram():
    """Memory available to start new work right now, in bytes (/proc/meminfo MemAvailable)."""
    _posix_only("free_ram")
    kb = _meminfo_kb(os.path.join(PROC_ROOT, "meminfo"), "MemAvailable")
    if kb is None:
        raise PlatformError("/proc/meminfo has no MemAvailable line (kernel older than 3.14)")
    return kb * 1024


def process_memory(pid=None):
    """A process's memory right now, in bytes, with room.shim.process_memory's keys (default: this process).
    working_set = VmRSS, peak_working_set = VmHWM, private = RssAnon, pagefile = VmSwap, peak_pagefile = VmSwap
    (Linux keeps no swap peak). A kernel thread or zombie has no such lines and reads as 0. Raises ProcessGone."""
    _posix_only("process_memory")
    path = os.path.join(PROC_ROOT, str(os.getpid() if pid is None else int(pid)), "status")
    try:
        read = {k: (_meminfo_kb(path, k) or 0) * 1024 for k in ("VmRSS", "VmHWM", "RssAnon", "VmSwap")}
    except (FileNotFoundError, ProcessLookupError):
        raise ProcessGone(f"no process {pid}") from None
    return {"private": read["RssAnon"], "working_set": read["VmRSS"], "peak_working_set": read["VmHWM"],
            "pagefile": read["VmSwap"], "peak_pagefile": read["VmSwap"]}


def group_members(pgid):
    """-> sorted pids of every live (non-zombie) process whose process group is `pgid`. Zombies are left out: they hold
    no resources and cannot be signalled, and their parent reaps them. Processes that vanish mid-scan are skipped."""
    _posix_only("group_members")
    out = []
    for name in os.listdir(PROC_ROOT):
        if not name.isdigit():
            continue
        try:
            fields = _stat_fields(int(name))
        except ProcessGone:
            continue
        except OSError as e:
            if e.errno in (errno.ESRCH, errno.ENOENT):
                continue
            raise
        if fields[0] not in ("Z", "X") and int(fields[5 - 3]) == pgid:
            out.append(int(name))
    return sorted(out)
