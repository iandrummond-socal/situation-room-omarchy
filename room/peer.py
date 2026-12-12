"""Who is on the other end of a loopback connection (P21-60/62, REV 502999): the owning pid, read live from the OS, and whether that
pid is a WebView2 process of the cockpit frame.

    owner_pid(client_port, server_port) -> the one pid owning the established 127.0.0.1 client socket, else None
    frame_owned(pid)                    -> (True, "") or (False, why): `pid` is msedgewebview2.exe and an ancestor is the frame host
    vendor_ancestor(pid, images)        -> (pid, creation time, image) of the nearest process at or above `pid` running any of `images`, else the why

Both read the Windows TCP table and process list per call; nothing is cached, so a recycled pid is never trusted. The frame host is
`<product_root>\\frame\\.venv\\Scripts\\pythonw.exe`, the exact path the launcher builds (frame_image); a lookalike
frame tree elsewhere does not match. Every parent must have started no later than its child, so a pid the OS
reused for an unrelated process breaks the chain. This proves a frame-owned process, not which page in it made the request: the
caller adds the exact Origin (switchboard.py).

POSIX (Linux port, Task 2.5). The same three answers, read from /proc (`platform.PROC_ROOT`, one module-level name a test points
at a fixture tree); nothing is cached and every read error refuses:

    owner_pid      /proc/net/tcp and tcp6: the ESTABLISHED row whose local side is 127.0.0.1 (or ::ffff:127.0.0.1) on
                   `client_port` and whose remote port is `server_port`, owned by this uid; its socket inode is then found among
                   /proc/<pid>/fd links (`socket:[inode]`). Exactly one pid, or None. A process whose fd folder cannot be
                   listed (another user's, or a non-dumpable one of ours) cannot be shown to hold the socket and is passed over;
                   the one readable holder must still pass frame_owned, so this never admits anything by itself.
    _process       (readlink of /proc/<pid>/exe, start time in clock ticks from /proc/<pid>/stat field 22), with the start time
                   read before and after the link and required equal, so a pid recycled mid-read is never described.
    _parents       a live mapping: .get(pid) reads /proc/<pid>/stat field 4 at the moment of asking.
    frame_owned    the caller is WebKitGTK's WebKitNetworkProcess or WebKitWebProcess (the exe's file name), and its parent
                   chain, each parent started no later than its child, reaches the frame image within MAX_HOPS.
    frame_image    the realpath of the `exe` in the frame's instance.json, and only while the instance it names is running that
                   exe with that start time; None otherwise, so the gate fails closed.
    frame_host_owned  the caller IS the frame instance: pid, start time and exe all equal instance.json's.
    vendor_ancestor   an image "claude.exe" matches an exe whose file name is "claude" (".exe" dropped); the image returned
                   is the name the caller asked for, so callers stay unchanged.

The frame's instance.json on POSIX (written by the Rust tsar-frame, CP3, to platform.frame_state_root()/instance.json):

    {"pid": <int > 0, the frame's own pid>,
     "start_time": <int > 0, /proc/self/stat field 22 of that process, clock ticks since boot>,
     "exe": <str, the absolute path of the installed tsar-frame binary; its file name must be "tsar-frame">}

Other keys are ignored. A missing file, bad JSON, a missing or wrongly typed field, an exe that is relative, not named tsar-frame or
does not exist all read as "no frame", and every gate refuses. Same-user tampering with this file is the accepted limit, as on
Windows (layout.frame_tray).
"""
import ctypes
import json
import os
import pathlib
import socket
import struct
from ctypes import wintypes

from . import machine_config, platform

ESTABLISHED, TCP_TABLE_OWNER_PID_ALL, AF_INET = 5, 5, 2
PROCESS_QUERY_LIMITED_INFORMATION, TH32CS_SNAPPROCESS = 0x1000, 2
WEBVIEW_IMAGE = "msedgewebview2.exe"
MAX_HOPS = 8
INVALID_HANDLE = ctypes.c_void_p(-1).value      # CreateToolhelp32Snapshot's failure value

# POSIX: the frame is the Rust tsar-frame (wry on WebKitGTK); its pages' requests come from WebKitGTK's helper processes.
FRAME_EXE_NAME = "tsar-frame"
WEBKIT_IMAGES = ("WebKitNetworkProcess", "WebKitWebProcess")
WEBVIEW_IMAGES = (WEBVIEW_IMAGE,) if platform.IS_WINDOWS else WEBKIT_IMAGES
WEBVIEW_WHAT = "a WebView2 process" if platform.IS_WINDOWS else "a WebKitGTK network or web process"
FRAME_UNRESOLVED = ("the cockpit frame's executable cannot be resolved from the machine config" if platform.IS_WINDOWS else
                    "the cockpit frame's executable cannot be resolved: its instance.json is absent, malformed, or names no "
                    "running tsar-frame")
TCP_ESTABLISHED_HEX = "01"                       # /proc/net/tcp `st` column for ESTABLISHED
LOOPBACK_V4 = "127.0.0.1"


def _normal(path):
    return os.path.normcase(os.path.normpath(str(path)))


def _is_image(path, names):
    """Whether the image path's file is one of `names`. Windows: upstream's case-folded `\\name` suffix test. POSIX: the
    path's last component equals a name exactly (case matters on Linux)."""
    if platform.IS_WINDOWS:
        return any(path.endswith("\\" + name) for name in names)
    return os.path.basename(path) in names


def frame_image(load=machine_config.load):
    """The one frame executable: `<product_root>\\frame\\.venv\\Scripts\\pythonw.exe`, the same path the launcher builds from its clone
    (TSaR.cs:26-27), normalized and case-folded. product_root is the machine config's (room.init wrote it). None when the config cannot
    say, so the gate fails closed; a launch refuses earlier, by name, through machine_config.require().
    POSIX: the live tsar-frame's exe from instance.json (_posix_frame_image); `load` is not read.
    The Linux port removed frame/ (docs/port/decisions.md 18): on Windows a checkout of this port has no such exe, so no process
    matches it and the gate refuses every caller (fail closed, never open)."""
    if not platform.IS_WINDOWS:
        return _posix_frame_image()
    try:
        return _normal(pathlib.Path(load()["product_root"]) / "frame" / ".venv" / "Scripts" / "pythonw.exe")
    except (machine_config.MachineConfigError, KeyError, TypeError, OSError):
        return None


class _ProcessEntry(ctypes.Structure):
    _fields_ = [("dwSize", wintypes.DWORD), ("cntUsage", wintypes.DWORD), ("th32ProcessID", wintypes.DWORD),
                ("th32DefaultHeapID", ctypes.c_size_t), ("th32ModuleID", wintypes.DWORD), ("cntThreads", wintypes.DWORD),
                ("th32ParentProcessID", wintypes.DWORD), ("pcPriClassBase", wintypes.LONG), ("dwFlags", wintypes.DWORD),
                ("szExeFile", wintypes.WCHAR * 260)]


def _tcp_rows():
    """-> [(state, local port, remote port, pid)] for every IPv4 TCP row on 127.0.0.1."""
    iphlpapi = ctypes.WinDLL("iphlpapi")
    size = wintypes.DWORD(0)
    iphlpapi.GetExtendedTcpTable(None, ctypes.byref(size), False, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0)
    buf = ctypes.create_string_buffer(size.value)
    if iphlpapi.GetExtendedTcpTable(buf, ctypes.byref(size), False, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0) != 0:
        return []
    rows = []
    for i in range(struct.unpack_from("<I", buf, 0)[0]):
        state, local, lport, remote, rport, pid = struct.unpack_from("<6I", buf, 4 + i * 24)
        if socket.inet_ntoa(struct.pack("<I", local)) == "127.0.0.1":
            rows.append((state, socket.ntohs(lport & 0xFFFF), socket.ntohs(rport & 0xFFFF), pid))
    return rows


def owner_pid(client_port, server_port):
    """The pid owning the established client socket `client_port` -> `server_port`; None when there is not exactly one."""
    if not platform.IS_WINDOWS:
        return _posix_owner_pid(client_port, server_port)
    pids = {pid for state, lport, rport, pid in _tcp_rows() if state == ESTABLISHED and lport == client_port and rport == server_port}
    return pids.pop() if len(pids) == 1 else None


def _parents():
    """-> {pid: parent pid} from one process snapshot. POSIX: a mapping read live from /proc on each .get (_ProcParents)."""
    if not platform.IS_WINDOWS:
        return _ProcParents()
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    snap = k32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    if not snap or snap == INVALID_HANDLE:                  # no snapshot: an empty table, so frame_owned and an ancestor walk refuse by name and nothing raises
        return {}
    out, entry = {}, _ProcessEntry()
    entry.dwSize = ctypes.sizeof(entry)
    try:
        ok = k32.Process32FirstW(snap, ctypes.byref(entry))
        while ok:
            out[entry.th32ProcessID] = entry.th32ParentProcessID
            ok = k32.Process32NextW(snap, ctypes.byref(entry))
    finally:
        k32.CloseHandle(snap)
    return out


def _process(pid):
    """-> (lower-cased image path, creation time as a FILETIME int), or None when the process cannot be opened.
    POSIX: (exe path, start time in clock ticks), or None on any read error (_posix_process)."""
    if not platform.IS_WINDOWS:
        return _posix_process(pid)
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.OpenProcess.restype = wintypes.HANDLE
    handle = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not handle:
        return None
    try:
        size = wintypes.DWORD(1024)
        path = ctypes.create_unicode_buffer(size.value)
        times = [wintypes.FILETIME() for _ in range(4)]
        if not k32.QueryFullProcessImageNameW(handle, 0, path, ctypes.byref(size)):
            return None
        if not k32.GetProcessTimes(handle, *(ctypes.byref(t) for t in times)):
            return None
        return path.value.lower(), (times[0].dwHighDateTime << 32) | times[0].dwLowDateTime
    finally:
        k32.CloseHandle(handle)


def frame_owned(pid, parents=_parents, process=_process, image=frame_image):
    """-> (True, "") when `pid` is a WebView2 process whose ancestry reaches the frame host, else (False, the reason).
    POSIX: a WebKitGTK network or web process whose ancestry reaches the live tsar-frame (see the module docstring)."""
    info, table, frame = process(pid), parents(), image()
    if info is None or not _is_image(info[0], WEBVIEW_IMAGES):
        return False, f"the calling process is not {WEBVIEW_WHAT}"
    if frame is None:
        return False, FRAME_UNRESOLVED
    child = info[1]
    for _ in range(MAX_HOPS):
        pid = table.get(pid)
        info = process(pid) if pid else None
        if info is None:
            return False, "the calling process is not under the cockpit frame"
        if info[1] > child:
            return False, "the calling process's parent chain is not trustworthy (a parent started after its child)"
        if _normal(info[0]) == frame:
            return True, ""
        child = info[1]
    return False, "the calling process is not under the cockpit frame"


FRAME_STATE = (pathlib.Path(os.environ.get("LOCALAPPDATA", "")) / "tsar" / "frame"      # the frame's default --state-dir (room/layout.py)
               if platform.IS_WINDOWS else None)   # POSIX: platform.frame_state_root(), resolved per call (it fences under HOME)


def _marker(state):
    """-> (pid, created) from the frame's instance.json, or None. Only those two fields are read, each a strict nonzero int."""
    try:
        inst = json.loads((pathlib.Path(state or FRAME_STATE) / "instance.json").read_text(encoding="utf-8"))
        pid, created = inst["pid"], inst["created"]
    except (OSError, ValueError, KeyError, TypeError):
        return None
    ok = all(type(v) is int and v > 0 for v in (pid, created))
    return (pid, created) if ok else None


def _base_pythonw(frame):
    """The interpreter the frame's venv redirector starts: the pythonw.exe in the pyvenv.cfg `home` folder, normalized, read from the pyvenv.cfg beside the
    registered frame executable. None when it is missing, unreadable or not an absolute home, so the caller refuses."""
    try:
        for line in (pathlib.Path(frame).parent.parent / "pyvenv.cfg").read_text(encoding="utf-8").splitlines():
            key, _, value = line.partition("=")
            if key.strip().lower() == "home":
                home = pathlib.Path(value.strip())
                return _normal(home / "pythonw.exe") if home.is_absolute() else None
    except (OSError, ValueError):
        pass
    return None


def _started_by_redirector(pid, info, frame, parents, process, base):
    """Whether `pid` (already known to be the marker's process) is the interpreter the venv redirector started: its image is the venv's
    base pythonw.exe, its parent runs the registered frame executable, and that parent started no later than it."""
    base_image = base(frame)
    if base_image is None or _normal(info[0]) != base_image:
        return False
    parent = parents().get(pid)
    parent_info = process(parent) if parent else None
    return parent_info is not None and _normal(parent_info[0]) == frame and parent_info[1] <= info[1]


def frame_host_owned(pid, state=None, process=_process, image=frame_image, parents=_parents, base=_base_pythonw):
    """-> (True, "") when `pid` is the LIVE frame host itself, else (False, the reason). The frame writes its pid and creation time to
    instance.json; the socket's owner must match both and be the frame: the registered frame executable, or (what a venv really runs, since
    its pythonw.exe is a redirector that starts the base interpreter) the base pythonw.exe under that redirector. Another process
    on the same pythonw.exe (other pid), a recycled pid (other creation time), a base pythonw under any other parent and an old
    marker with no `created` all fail. The frame's own toast poller is this process, not a WebView2 child, which is why frame_owned
    cannot admit it. Same-user tampering with instance.json is the
    accepted limit layout.frame_tray names.
    POSIX: pid, start time and exe realpath all equal instance.json's (_posix_frame_host_owned); `image`, `parents` and `base`
    are not read, because tsar-frame is one native binary with no redirector."""
    if not platform.IS_WINDOWS:
        return _posix_frame_host_owned(pid, state, process)
    marker, frame = _marker(state), image()
    if marker is None:
        return False, "the frame's instance marker is absent, malformed or has no creation time"
    if frame is None:
        return False, "the cockpit frame's executable cannot be resolved from the machine config"
    info = process(pid) if type(pid) is int and pid > 0 else None
    if info is None or pid != marker[0] or info[1] != marker[1]:
        return False, "the calling process is not the frame instance"
    if _normal(info[0]) != frame and not _started_by_redirector(pid, info, frame, parents, process, base):
        return False, "the calling process is not the frame instance"
    return True, ""


def vendor_ancestor(pid, images, parents=_parents, process=_process):
    """-> (pid, creation FILETIME, image) of the nearest process at or above `pid` whose image file is one of `images` (e.g.
    ("claude.exe", "codex.exe")), else the reason as a str. The walk stops at the FIRST match of any of them, so a nearer vendor is never
    walked past to a farther one; it gives up after MAX_HOPS parents and refuses a chain with an unreadable process or a parent that
    started after its child (a recycled pid), as frame_owned does."""
    table, child, names = parents(), None, "/".join(images)
    for _ in range(MAX_HOPS + 1):
        info = process(pid) if pid else None
        if info is None:
            return f"no {names} above this connection (a process in its chain cannot be read)"
        if child is not None and info[1] > child:
            return "the connection's parent chain is not trustworthy (a parent started after its child)"
        for image in images:
            if _is_image(info[0], (image if platform.IS_WINDOWS else _posix_image_name(image),)):
                return pid, info[1], image
        child, pid = info[1], table.get(pid)
    return f"no {names} within {MAX_HOPS} parents of this connection"


# ---------------------------------------------------------------------------------------------------------------- POSIX

class PeerReadError(Exception):
    """A /proc table that exists but cannot be read or parsed. Raised inside this module only; every public answer turns it
    into a refusal (None or (False, why)), never an admit."""


def _posix_image_name(image):
    """'claude.exe' -> 'claude': the Windows image name a caller passes, as the Linux file name it means."""
    return image[:-4] if image.lower().endswith(".exe") else image


def _proc(*parts):
    return os.path.join(platform.PROC_ROOT, *parts)


def _posix_stat(pid):
    """-> (parent pid, start time) from ONE read of /proc/<pid>/stat, so the two describe the same process. Raises on any failure."""
    fields = platform._stat_fields(pid)
    return int(fields[4 - 3]), int(fields[22 - 3])


def _posix_process(pid):
    """-> (exe path as the kernel reports it, start time in clock ticks) or None on ANY failure (gone, another user's, a kernel
    thread, a zombie, a garbled stat, a deleted binary). The start time is read before and after the exe link and must agree,
    so a pid that died and was reused between the two reads is never described with the wrong image."""
    if type(pid) is not int or pid <= 0:
        return None
    try:
        before = platform.proc_start_time(pid)
        exe = os.readlink(_proc(str(pid), "exe"))
        after = platform.proc_start_time(pid)
    except (platform.PlatformError, OSError, ValueError, IndexError):
        return None
    if before != after or not os.path.isabs(exe) or exe.endswith(" (deleted)"):
        return None
    return os.path.normpath(exe), before


class _ProcParents:
    """The POSIX parent table: `.get(pid)` reads /proc/<pid>/stat's ppid when asked, and is None on any failure or for ppid 0.
    Live rather than a snapshot; the callers' start-time rule (a parent started no later than its child) is what rejects a
    parent pid reused between reads, exactly as it rejects one reused before a Windows snapshot."""

    def get(self, pid, default=None):
        if type(pid) is not int or pid <= 0:
            return default
        try:
            ppid = _posix_stat(pid)[0]
        except (platform.PlatformError, OSError, ValueError, IndexError):
            return default
        return ppid if ppid > 0 else default


def _hex_addr(text):
    """'0100007F' (IPv4, one little-endian word) or 32 hex digits (IPv6, four little-endian words) -> the address as text."""
    raw = bytes.fromhex(text)
    if len(raw) == 4:
        return socket.inet_ntop(socket.AF_INET, raw[::-1])
    if len(raw) == 16:
        return socket.inet_ntop(socket.AF_INET6, b"".join(raw[i:i + 4][::-1] for i in range(0, 16, 4)))
    raise ValueError(f"address {text!r} is neither 4 nor 16 bytes")


def _loopback(addr):
    return addr in (LOOPBACK_V4, "::ffff:" + LOOPBACK_V4)


def _tcp_inodes(client_port, server_port):
    """-> the set of socket inodes for ESTABLISHED rows 127.0.0.1:client_port -> *:server_port owned by this uid, from
    /proc/net/tcp and /proc/net/tcp6. A missing tcp6 (IPv6 off) holds no rows. Raises PeerReadError on any other failure,
    including one garbled row: a table that cannot be read whole is not trusted in part."""
    uid, inodes = os.getuid(), set()
    for name in ("tcp", "tcp6"):
        path = _proc("net", name)
        try:
            with open(path, "rb") as f:
                lines = f.read().decode("ascii").splitlines()
        except FileNotFoundError:
            if name == "tcp6":
                continue
            raise PeerReadError(f"{path} is missing") from None
        except (OSError, UnicodeDecodeError) as e:
            raise PeerReadError(f"{path} will not read: {e}") from e
        for line in lines[1:]:                                          # line 0 is the header
            fields = line.split()
            try:
                local, remote, state, row_uid, inode = fields[1], fields[2], fields[3], int(fields[7]), int(fields[9])
                laddr, lport = local.split(":")
                _, rport = remote.split(":")
                lport, rport, laddr = int(lport, 16), int(rport, 16), _hex_addr(laddr)
            except (IndexError, ValueError) as e:
                raise PeerReadError(f"{path} has a row that will not parse: {line[:120]!r}") from e
            if state == TCP_ESTABLISHED_HEX and lport == client_port and rport == server_port and _loopback(laddr):
                if row_uid != uid:
                    raise PeerReadError(f"the connection from port {client_port} belongs to uid {row_uid}, not this user")
                inodes.add(inode)
    return inodes


def _socket_holders(inode):
    """-> the set of pids with an fd on socket `inode`. A process that vanishes mid-scan, or whose fd folder this user may not
    list, is passed over (see the module docstring). Raises PeerReadError when /proc itself cannot be listed."""
    target, pids = f"socket:[{inode}]", set()
    try:
        names = os.listdir(platform.PROC_ROOT)
    except OSError as e:
        raise PeerReadError(f"{platform.PROC_ROOT} will not list: {e}") from e
    for name in names:
        if not name.isdigit():
            continue
        fd_dir = _proc(name, "fd")
        try:
            fds = os.listdir(fd_dir)
        except (FileNotFoundError, ProcessLookupError, PermissionError, NotADirectoryError):
            continue
        for fd in fds:
            try:
                if os.readlink(os.path.join(fd_dir, fd)) == target:
                    pids.add(int(name))
                    break
            except (FileNotFoundError, ProcessLookupError, PermissionError):
                continue
    return pids


def _posix_owner_pid(client_port, server_port):
    """owner_pid on POSIX: None unless exactly one established socket and exactly one process holding it are found."""
    if type(client_port) is not int or type(server_port) is not int:
        return None
    try:
        inodes = _tcp_inodes(client_port, server_port)
        if len(inodes) != 1:
            return None
        inode = inodes.pop()
        if inode <= 0:                                                  # an orphaned socket: no fd holds it
            return None
        pids = _socket_holders(inode)
    except PeerReadError:
        return None
    return pids.pop() if len(pids) == 1 else None


def _frame_state():
    return FRAME_STATE if FRAME_STATE is not None else platform.frame_state_root()


def _posix_marker(state=None):
    """-> (pid, start_time, exe realpath normalized) from the frame's instance.json (format: module docstring), or None when
    anything about it is missing, malformed or does not name an existing tsar-frame."""
    try:
        inst = json.loads((pathlib.Path(state or _frame_state()) / "instance.json").read_text(encoding="utf-8"))
        pid, start, exe = inst["pid"], inst["start_time"], inst["exe"]
    except (OSError, ValueError, KeyError, TypeError, IndexError, platform.PlatformError):
        return None
    if not (type(pid) is int and pid > 0 and type(start) is int and start > 0 and type(exe) is str and os.path.isabs(exe)
            and os.path.basename(exe) == FRAME_EXE_NAME):
        return None
    try:
        real = os.path.realpath(exe, strict=True)
    except (OSError, ValueError):
        return None
    if os.path.basename(real) != FRAME_EXE_NAME:
        return None
    return pid, start, _normal(real)


def _posix_frame_image(state=None, process=_process):
    """-> the tsar-frame path from instance.json, normalized, only while the instance it names is running: its pid has that start
    time and that exe. None otherwise, so frame_owned refuses with FRAME_UNRESOLVED."""
    marker = _posix_marker(state)
    if marker is None:
        return None
    pid, start, exe = marker
    info = process(pid)
    if info is None or info[1] != start or _normal(info[0]) != exe:
        return None
    return exe


def _posix_frame_host_owned(pid, state=None, process=_process):
    """frame_host_owned on POSIX: the caller's pid, start time and exe all equal instance.json's."""
    marker = _posix_marker(state)
    if marker is None:
        return False, "the frame's instance marker is absent, malformed or does not name an installed tsar-frame"
    info = process(pid) if type(pid) is int and pid > 0 else None
    if info is None or pid != marker[0] or info[1] != marker[1] or _normal(info[0]) != marker[2]:
        return False, "the calling process is not the frame instance"
    return True, ""
