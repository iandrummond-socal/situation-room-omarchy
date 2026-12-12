"""Task 2.5: room/peer.py on POSIX. The frame and host gates are proved two ways:

    - a fake /proc tree (platform.PROC_ROOT pointed at it) judges every branch: the ancestry walk accepts a correct chain and refuses a
      reparented one (a parent that started after its child), a missing or garbled instance.json, a wrong exe, and every read error;
    - this test process, a plain urllib client on the real /proc, is refused by the real gates: the terminal route's _from_frame, the
      toast GETs' _is_frame_host, and the switchboard's machine writes (frame_gate).

Until CP3's tsar-frame writes instance.json those routes stay refused, which is correct (CP3 Task 3.8 proves the live accept).

    python -m unittest room.tests.test_posix_peer -v
"""
import json
import os
import pathlib
import socket
import sys
import tempfile
import threading
import types
import unittest
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer
from unittest import mock

if sys.platform != "win32":                       # config binds a room home at import; a test never reads the machine registry
    os.environ.setdefault("ROOM_HOME", tempfile.mkdtemp(prefix="tsar-peer-room-"))

from room import peer, platform                    # noqa: E402

V4_LO = "0100007F"                                 # 127.0.0.1 as /proc/net/tcp prints it
V4_OTHER = "0101A8C0"                              # 192.168.1.1
V6_MAPPED_LO = "0000000000000000FFFF00000100007F"  # ::ffff:127.0.0.1
V6_LO = "00000000000000000000000001000000"         # ::1 (the room binds 127.0.0.1, so this is never the room's peer)
UID = os.getuid() if hasattr(os, "getuid") else 0
POSIX = unittest.skipIf(platform.IS_WINDOWS, "the POSIX branch; Windows keeps upstream's tests (test_peer.py)")


def _stat_line(pid, comm, ppid, start, state="S"):
    """A /proc/<pid>/stat line: field 3 state, 4 ppid, 5..21 zeros, 22 starttime, then a few trailing fields."""
    return f"{pid} ({comm}) {state} {ppid} " + " ".join(["0"] * 17) + f" {start} 0 0 0\n"


class FakeProc:
    """A /proc tree on disk: <pid>/stat, <pid>/exe (a symlink to any string), <pid>/fd/<n> (symlinks to socket:[inode]), net/tcp{,6}."""

    def __init__(self, root):
        self.root = pathlib.Path(root)
        (self.root / "net").mkdir(parents=True)
        self.tcp([])

    def add(self, pid, exe, start, ppid=1, inodes=(), comm=None):
        d = self.root / str(pid)
        (d / "fd").mkdir(parents=True)
        (d / "stat").write_text(_stat_line(pid, comm or os.path.basename(exe or "x")[:15], ppid, start), encoding="ascii")
        if exe is not None:
            os.symlink(exe, d / "exe")
        for n, inode in enumerate(inodes, start=3):
            os.symlink(f"socket:[{inode}]", d / "fd" / str(n))
        os.symlink("/dev/null", d / "fd" / "0")
        return d

    @staticmethod
    def row(local, lport, remote, rport, inode, st="01", uid=UID):
        return (f"   0: {local}:{lport:04X} {remote}:{rport:04X} {st} 00000000:00000000 00:00000000 00000000 "
                f"{uid:5d}        0 {inode} 1 0000000000000000 20 4 30 10 -1")

    def tcp(self, rows, name="tcp"):
        header = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode"
        (self.root / "net" / name).write_text("\n".join([header, *rows]) + "\n", encoding="ascii")


class ProcCase(unittest.TestCase):
    """A fake /proc, a fake installed tsar-frame binary, and a frame state folder, all under one temp dir."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        base = pathlib.Path(os.path.realpath(tmp.name))
        self.proc = FakeProc(base / "proc")
        self.state = base / "state"
        self.state.mkdir()
        bindir = base / "bin"
        bindir.mkdir()
        self.frame_exe = str(bindir / "tsar-frame")
        pathlib.Path(self.frame_exe).write_bytes(b"\x7fELF fake")
        self.lookalike = base / "elsewhere" / "tsar-frame"
        self.lookalike.parent.mkdir()
        self.lookalike.write_bytes(b"\x7fELF fake")
        self.webkit = "/usr/lib/webkit2gtk-4.1/WebKitNetworkProcess"
        self.webproc = "/usr/lib/webkit2gtk-4.1/WebKitWebProcess"
        for p in (mock.patch.object(platform, "PROC_ROOT", str(self.proc.root)), mock.patch.object(peer, "FRAME_STATE", self.state)):
            p.start()
            self.addCleanup(p.stop)

    def mark(self, pid=100, start=10, exe=None, **extra):
        body = {"pid": pid, "start_time": start, "exe": self.frame_exe if exe is None else exe, **extra}
        (self.state / "instance.json").write_text(json.dumps(body), encoding="utf-8")

    def chain(self):
        """The real shape: WebKitNetworkProcess 300 <- tsar-frame 100, and WebKitWebProcess 400 <- bwrap 350 <- tsar-frame 100."""
        self.proc.add(100, self.frame_exe, 10, ppid=1)
        self.proc.add(300, self.webkit, 30, ppid=100)
        self.proc.add(350, "/usr/bin/bwrap", 35, ppid=100)
        self.proc.add(400, self.webproc, 40, ppid=350)
        self.mark()


@POSIX
class FrameOwnedAncestry(ProcCase):
    def test_a_webkit_network_or_web_process_under_the_live_frame_passes(self):
        self.chain()
        self.assertEqual(peer.frame_owned(300), (True, ""))
        self.assertEqual(peer.frame_owned(400), (True, ""))            # through the bwrap sandbox: an intermediate hop is walked

    def test_a_reparented_chain_where_the_parent_started_after_the_child_is_refused(self):
        self.proc.add(100, self.frame_exe, 50, ppid=1)                 # pid 100 is a tsar-frame that started AFTER the caller
        self.proc.add(300, self.webkit, 30, ppid=100)
        self.mark(start=50)
        ok, why = peer.frame_owned(300)
        self.assertFalse(ok)
        self.assertIn("not trustworthy", why)

    def test_an_orphan_reparented_to_init_is_refused(self):
        self.proc.add(1, "/usr/lib/systemd/systemd", 1, ppid=0)
        self.proc.add(100, self.frame_exe, 10, ppid=1)
        self.proc.add(300, self.webkit, 30, ppid=1)                    # its frame died; init adopted it
        self.mark()
        ok, why = peer.frame_owned(300)
        self.assertFalse(ok)
        self.assertIn("not under the cockpit frame", why)

    def test_a_process_that_is_not_webkit_is_refused_even_directly_under_the_frame(self):
        self.chain()
        self.proc.add(500, "/usr/bin/python3.13", 50, ppid=100)
        self.proc.add(501, "/usr/lib/webkit2gtk-4.1/WebKitGPUProcess", 50, ppid=100)
        self.proc.add(502, "/home/x/WebKitNetworkProcess.sh", 50, ppid=100)
        for pid in (500, 501, 502, 100):
            with self.subTest(pid=pid):
                ok, why = peer.frame_owned(pid)
                self.assertFalse(ok)
                self.assertIn("not a WebKitGTK network or web process", why)

    def test_a_lookalike_tsar_frame_at_another_path_is_the_wrong_exe(self):
        self.proc.add(100, self.frame_exe, 10, ppid=1)
        self.proc.add(200, str(self.lookalike), 20, ppid=1)
        self.proc.add(300, self.webkit, 30, ppid=200)
        self.mark()
        ok, why = peer.frame_owned(300)
        self.assertFalse(ok)
        self.assertIn("not under the cockpit frame", why)

    def test_a_chain_longer_than_the_hop_limit_is_refused(self):
        self.proc.add(100, self.frame_exe, 1, ppid=1)
        self.mark(start=1)
        pid, n = 300, peer.MAX_HOPS + 1
        for i in range(n):
            self.proc.add(pid - i, self.webkit, 300 - i, ppid=pid - i - 1 if i < n - 1 else 100)
        self.assertFalse(peer.frame_owned(300)[0])
        self.assertEqual(peer.frame_owned(300 - n + peer.MAX_HOPS)[0], True)   # exactly MAX_HOPS parents up is still reached


@POSIX
class InstanceMarker(ProcCase):
    def setUp(self):
        super().setUp()
        self.chain()

    def refused(self, why_part="cannot be resolved"):
        ok, why = peer.frame_owned(300)
        self.assertFalse(ok)
        self.assertIn(why_part, why)
        self.assertFalse(peer.frame_host_owned(100)[0])

    def test_the_live_marker_admits_and_frame_image_is_its_exe(self):
        self.assertEqual(peer.frame_image(), peer._normal(self.frame_exe))
        self.assertEqual(peer.frame_host_owned(100), (True, ""))

    def test_a_missing_instance_json_refuses(self):
        (self.state / "instance.json").unlink()
        self.refused()
        self.assertIsNone(peer.frame_image())

    def test_a_garbled_instance_json_refuses(self):
        for text in ("not json", "", "[]", '"x"', "null", "{", json.dumps({"pid": 100, "created": 10})):   # last: the Windows shape
            with self.subTest(text=text):
                (self.state / "instance.json").write_text(text, encoding="utf-8")
                self.refused()

    def test_every_wrongly_typed_or_out_of_range_field_refuses(self):
        for over in ({"pid": True}, {"pid": 0}, {"pid": -100}, {"pid": "100"}, {"pid": 100.0},
                     {"start_time": "10"}, {"start_time": 0}, {"start_time": None}, {"start_time": False},
                     {"exe": None}, {"exe": 5}, {"exe": "bin/tsar-frame"}):
            with self.subTest(over=over):
                body = {"pid": 100, "start_time": 10, "exe": self.frame_exe, **over}
                (self.state / "instance.json").write_text(json.dumps(body), encoding="utf-8")
                self.refused()

    def test_a_marker_exe_that_is_not_an_installed_tsar_frame_refuses(self):
        python = os.path.realpath(sys.executable)
        link = self.state / "tsar-frame"
        os.symlink(python, link)                                        # named tsar-frame, but really python
        for exe in (python, str(self.state / "missing" / "tsar-frame"), str(link)):
            with self.subTest(exe=exe):
                self.mark(exe=exe)
                self.refused()

    def test_a_marker_whose_instance_is_not_running_that_exe_at_that_start_refuses(self):
        for kw in ({"pid": 999}, {"start": 11}, {"exe": str(self.lookalike)}):     # a dead pid, a recycled pid, another binary
            with self.subTest(kw=kw):
                self.mark(**kw)
                self.refused()

    def test_an_unresolvable_frame_state_root_refuses(self):
        with mock.patch.object(peer, "FRAME_STATE", None), mock.patch.dict(os.environ, {"HOME": ""}):
            self.refused()

    def test_frame_host_owned_is_the_instance_itself_only(self):
        self.assertFalse(peer.frame_host_owned(300)[0])                  # a WebKit child is not the host
        self.proc.add(101, self.frame_exe, 10, ppid=1)                   # same exe and start, other pid
        self.assertFalse(peer.frame_host_owned(101)[0])
        for bad in (None, "100", 0, -1, True):
            self.assertFalse(peer.frame_host_owned(bad)[0])

    def test_frame_host_refuses_a_recycled_pid_and_a_wrong_exe(self):
        self.mark(start=9)
        self.assertEqual(peer.frame_host_owned(100), (False, "the calling process is not the frame instance"))
        self.mark(exe=str(self.lookalike))
        self.assertFalse(peer.frame_host_owned(100)[0])


@POSIX
class ReadErrors(ProcCase):
    """Every unreadable or unparseable piece of the chain refuses; nothing raises out of a gate."""

    def setUp(self):
        super().setUp()
        self.chain()

    def assert_refused(self):
        self.assertFalse(peer.frame_owned(300)[0])

    def test_a_garbled_or_short_parent_stat_refuses(self):
        for text in ("100 tsar-frame S 1 0\n", "", "100 (tsar-frame) S\n", "100 (tsar-frame) S one 0\n"):
            with self.subTest(text=text):
                (self.proc.root / "100" / "stat").write_text(text, encoding="ascii")
                self.assert_refused()

    def test_a_garbled_caller_stat_refuses(self):
        (self.proc.root / "300" / "stat").write_text("garbage", encoding="ascii")
        self.assert_refused()

    @unittest.skipIf(hasattr(os, "geteuid") and os.geteuid() == 0, "root reads a 000 file")
    def test_an_unreadable_stat_refuses(self):
        path = self.proc.root / "100" / "stat"
        path.chmod(0)
        self.addCleanup(path.chmod, 0o644)
        self.assert_refused()

    def test_a_missing_or_unreadable_exe_link_refuses(self):
        (self.proc.root / "100" / "exe").unlink()                        # a kernel thread, a zombie, or another user's process
        self.assert_refused()

    def test_a_missing_caller_exe_or_a_vanished_parent_refuses(self):
        (self.proc.root / "300" / "exe").unlink()
        self.assert_refused()
        self.chain_gone()

    def chain_gone(self):
        for name in ("stat", "exe"):
            p = self.proc.root / "100" / name
            if p.exists() or p.is_symlink():
                p.unlink()
        self.assertFalse(peer.frame_owned(400)[0])

    def test_a_deleted_or_relative_exe_refuses(self):
        for target in (self.frame_exe + " (deleted)", "tsar-frame"):
            with self.subTest(target=target):
                (self.proc.root / "100" / "exe").unlink()
                os.symlink(target, self.proc.root / "100" / "exe")
                self.assert_refused()

    def test_a_pid_recycled_between_the_two_start_time_reads_is_not_described(self):
        with mock.patch.object(platform, "proc_start_time", side_effect=[30, 31]):
            self.assertIsNone(peer._process(300))
        with mock.patch.object(platform, "proc_start_time", side_effect=PermissionError(13, "denied")):
            self.assertIsNone(peer._process(300))
        self.assertEqual(peer._process(300), (self.webkit, 30))

    def test_a_missing_proc_root_refuses_everything(self):
        with mock.patch.object(platform, "PROC_ROOT", str(self.proc.root / "nope")):
            self.assertFalse(peer.frame_owned(300)[0])
            self.assertFalse(peer.frame_host_owned(100)[0])
            self.assertIsNone(peer.owner_pid(50000, 8787))

    def test_the_parent_table_answers_none_for_any_failure(self):
        table = peer._parents()
        self.assertEqual(table.get(300), 100)
        for bad in (None, 0, -1, "300", 12345):
            self.assertIsNone(table.get(bad))
        (self.proc.root / "300" / "stat").write_text("300 (x) S\n", encoding="ascii")
        self.assertIsNone(table.get(300))


@POSIX
class OwnerPidFixture(ProcCase):
    CLIENT, SERVER, INODE = 50000, 8787, 424242

    def owner(self):
        return peer.owner_pid(self.CLIENT, self.SERVER)

    def test_the_one_holder_of_the_established_loopback_socket_is_found(self):
        self.proc.add(300, self.webkit, 30, inodes=(self.INODE,))
        self.proc.add(301, self.webkit, 30, inodes=(self.INODE + 1,))
        self.proc.tcp([self.proc.row(V4_LO, self.SERVER, V4_LO, self.CLIENT, self.INODE + 9),     # the room's accepted side
                       self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, self.INODE)])
        self.assertEqual(self.owner(), 300)
        self.assertIsNone(peer.owner_pid(self.CLIENT, self.SERVER + 1))      # the pair must match, not just the client port
        self.assertIsNone(peer.owner_pid(self.SERVER, self.CLIENT))          # the room's own side is not the client

    def test_a_v4_mapped_tcp6_row_counts_and_a_missing_tcp6_is_no_rows(self):
        self.proc.add(300, self.webkit, 30, inodes=(self.INODE,))
        self.proc.tcp([self.proc.row(V6_MAPPED_LO, self.CLIENT, V6_MAPPED_LO, self.SERVER, self.INODE)], name="tcp6")
        self.assertEqual(self.owner(), 300)
        (self.proc.root / "net" / "tcp6").unlink()
        self.assertIsNone(self.owner())
        self.proc.tcp([self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, self.INODE)])
        self.assertEqual(self.owner(), 300)

    def test_rows_that_are_not_established_loopback_and_ours_find_nothing(self):
        self.proc.add(300, self.webkit, 30, inodes=(self.INODE,))
        for rows in ([self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, self.INODE, st="06")],          # TIME_WAIT
                     [self.proc.row(V4_OTHER, self.CLIENT, V4_LO, self.SERVER, self.INODE)],                # not loopback
                     [self.proc.row(V6_LO, self.CLIENT, V6_LO, self.SERVER, self.INODE)],                   # ::1, not the room's address
                     [self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, self.INODE, uid=UID + 1)],      # another user's socket
                     [self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, 0)],                            # an orphan, no fd
                     [self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, self.INODE),
                      self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, self.INODE + 1)]):              # two sockets: ambiguous
            with self.subTest(rows=rows):
                self.proc.tcp(rows)
                self.assertIsNone(self.owner())

    def test_two_holders_or_none_is_no_owner(self):
        self.proc.tcp([self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, self.INODE)])
        self.assertIsNone(self.owner())                                     # nobody holds it
        self.proc.add(300, self.webkit, 30, inodes=(self.INODE,))
        self.proc.add(301, "/usr/bin/curl", 31, inodes=(self.INODE,))       # an inherited fd: two holders
        self.assertIsNone(self.owner())

    def test_a_garbled_row_or_unreadable_table_refuses_the_whole_read(self):
        self.proc.add(300, self.webkit, 30, inodes=(self.INODE,))
        good = self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, self.INODE)
        for bad in ("   1: zz:zz", "   1: 0100007F:C350 0100007F:2253 01", "   1: 0100007F:XYZ 0100007F:2253 01 0:0 0:0 0 1000 0 7",
                    "   1: 01007F:C350 0100007F:2253 01 0:0 0:0 0 1000 0 7"):
            with self.subTest(bad=bad):
                self.proc.tcp([good, bad])
                self.assertIsNone(self.owner())
        (self.proc.root / "net" / "tcp").write_bytes(b"header\n\xff\xfe")
        self.assertIsNone(self.owner())
        (self.proc.root / "net" / "tcp").unlink()
        self.proc.tcp([good], name="tcp6")
        self.assertIsNone(self.owner())                                     # tcp is always there; its absence is an error

    def test_an_unlistable_process_is_passed_over_and_the_readable_holder_still_must_pass_the_frame_gate(self):
        self.proc.tcp([self.proc.row(V4_LO, self.CLIENT, V4_LO, self.SERVER, self.INODE)])
        self.proc.add(300, "/usr/bin/curl", 30, inodes=(self.INODE,))
        hidden = self.proc.add(301, "/usr/bin/gpg-agent", 31)
        real = os.listdir
        with mock.patch.object(peer.os, "listdir", side_effect=lambda p: (_ for _ in ()).throw(PermissionError(13, "denied"))
                               if str(p) == str(hidden / "fd") else real(p)):
            self.assertEqual(self.owner(), 300)
        self.assertFalse(peer.frame_owned(300)[0])                         # curl owns it: the gate still refuses

    def test_non_int_ports_find_nothing(self):
        for a, b in ((None, 1), ("50000", 8787), (50000, None)):
            self.assertIsNone(peer.owner_pid(a, b))


@POSIX
class VendorAncestorPosix(ProcCase):
    def test_the_windows_image_names_match_their_linux_file_names_and_the_asked_name_is_returned(self):
        self.proc.add(200, "/home/x/.config/Claude/claude-code/2.1.330/abc/claude", 20, ppid=1)
        self.proc.add(300, "/usr/bin/python3", 30, ppid=200)
        self.assertEqual(peer.vendor_ancestor(300, ("claude.exe", "codex.exe")), (200, 20, "claude.exe"))
        self.proc.add(210, "/usr/lib/node_modules/@openai/codex/vendor/x86_64-unknown-linux-musl/codex/codex", 21, ppid=1)
        self.proc.add(310, "/usr/bin/python3", 31, ppid=210)
        self.assertEqual(peer.vendor_ancestor(310, ("claude.exe", "codex.exe")), (210, 21, "codex.exe"))

    def test_a_lookalike_or_reused_parent_is_refused(self):
        self.proc.add(200, "/usr/bin/claude-helper", 20, ppid=1)
        self.proc.add(300, "/usr/bin/python3", 30, ppid=200)
        self.assertIsInstance(peer.vendor_ancestor(300, ("claude.exe",)), str)
        self.proc.add(201, "/usr/bin/claude", 40, ppid=1)
        self.proc.add(301, "/usr/bin/python3", 30, ppid=201)
        self.assertIn("not trustworthy", peer.vendor_ancestor(301, ("claude.exe",)))


# ------------------------------------------------------------------------------------- this test process, on the real /proc

def _loopback_pair(test):
    """-> (client port, server port) of a live loopback connection this process owns."""
    server = socket.socket()
    server.bind(("127.0.0.1", 0))
    server.listen(1)
    test.addCleanup(server.close)
    client = socket.create_connection(("127.0.0.1", server.getsockname()[1]))
    test.addCleanup(client.close)
    accepted, _ = server.accept()
    test.addCleanup(accepted.close)
    return client.getsockname()[1], server.getsockname()[1]


class _MarkerOnThisProcess(unittest.TestCase):
    """A frame state whose instance.json names THIS process (pid and real start time) but the installed tsar-frame as exe:
    the strongest lie a same-uid plain client could tell short of being tsar-frame. Every gate must still refuse."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        state = pathlib.Path(tmp.name)
        exe = state / "tsar-frame"
        exe.write_bytes(b"\x7fELF fake")
        (state / "instance.json").write_text(json.dumps({"pid": os.getpid(), "start_time": platform.proc_start_time(os.getpid()),
                                                          "exe": str(exe)}), encoding="utf-8")
        p = mock.patch.object(peer, "FRAME_STATE", state)
        p.start()
        self.addCleanup(p.stop)


@POSIX
class LiveProc(_MarkerOnThisProcess):
    def test_a_live_loopback_connection_resolves_to_this_process_and_a_closed_one_to_nothing(self):
        server = socket.socket()
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        self.addCleanup(server.close)
        port = server.getsockname()[1]
        client = socket.create_connection(("127.0.0.1", port))
        accepted, _ = server.accept()
        client_port = client.getsockname()[1]
        self.assertEqual(peer.owner_pid(client_port, port), os.getpid())
        self.assertIsNone(peer.owner_pid(client_port, port + 1))
        client.close()
        accepted.close()
        self.assertIsNone(peer.owner_pid(client_port, port))

    def test_this_process_is_refused_by_both_gates_on_the_real_proc(self):
        self.assertEqual(peer._process(os.getpid())[1], platform.proc_start_time(os.getpid()))
        ok, why = peer.frame_owned(os.getpid())
        self.assertFalse(ok)
        self.assertIn("not a WebKitGTK", why)
        self.assertEqual(peer.frame_host_owned(os.getpid()), (False, "the calling process is not the frame instance"))

    def test_a_plain_urllib_call_is_refused_by_the_peer_gates_behind_a_loopback_server(self):
        seen = []

        class H(BaseHTTPRequestHandler):
            def do_GET(self):
                pid = peer.owner_pid(self.client_address[1], self.server.server_address[1])
                verdicts = (peer.frame_owned(pid), peer.frame_host_owned(pid)) if pid is not None else ((False, "no owner"),) * 2
                seen.append((pid, verdicts))
                self.send_response(200 if any(ok for ok, _ in verdicts) else 403)
                self.end_headers()

            def log_message(self, *a):
                pass

        srv = HTTPServer(("127.0.0.1", 0), H)
        self.addCleanup(srv.server_close)
        threading.Thread(target=srv.handle_request, daemon=True).start()
        with self.assertRaises(urllib.error.HTTPError) as caught:
            urllib.request.urlopen(f"http://127.0.0.1:{srv.server_address[1]}/", timeout=10)
        self.assertEqual(caught.exception.code, 403)
        (pid, ((frame_ok, _), (host_ok, _))), = seen
        self.assertEqual(pid, os.getpid())                                  # the owner WAS found: the refusal is the gate's
        self.assertFalse(frame_ok)
        self.assertFalse(host_ok)


# ------------------------------------------------------------------------------------------- the real route gates

@POSIX
class RealRouteGates(_MarkerOnThisProcess):
    """The terminal route, the toast GETs and the switchboard machine writes, through their own gate functions, from this process.
    These import room.server and room.switchboard; until their CP2 owners land, an import error here is expected and named."""

    @classmethod
    def setUpClass(cls):
        from room import server, switchboard, switchboard_creds
        from room.store import Store
        from room.tests.switchboard_flags import FLAGS_OFF
        cls.server, cls.switchboard, cls.creds, cls.Store, cls.FLAGS_OFF = server, switchboard, switchboard_creds, Store, FLAGS_OFF

    def fake_handler(self):
        client_port, port = _loopback_pair(self)
        self.assertEqual(peer.owner_pid(client_port, port), os.getpid())  # the owner is found; what refuses is the frame proof
        return types.SimpleNamespace(client_address=("127.0.0.1", client_port), headers={},
                                     server=types.SimpleNamespace(server_address=("127.0.0.1", port)))

    def spy(self, name):
        p = mock.patch.object(peer, name, wraps=getattr(peer, name))
        spy = p.start()
        self.addCleanup(p.stop)
        return spy

    def test_the_terminal_routes_peer_gate_refuses_this_process(self):
        frame = self.spy("frame_owned")
        self.assertFalse(self.server.Handler._from_frame(self.fake_handler()))
        frame.assert_called_once_with(os.getpid())

    def test_the_toast_gets_refuse_this_process_without_a_token(self):
        host = self.spy("frame_host_owned")
        self.assertFalse(self.server.Handler._is_frame_host(self.fake_handler()))
        srv = self.server.make_server(self.Store(), "t", port=0)
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        for path in sorted(self.server.TOAST_GET):
            with self.subTest(path=path):
                with self.assertRaises(urllib.error.HTTPError) as caught:
                    urllib.request.urlopen(f"http://127.0.0.1:{srv.server_address[1]}{path}", timeout=10)
                self.assertEqual(caught.exception.code, 403)
        self.assertTrue(host.call_count >= 1 + len(self.server.TOAST_GET))
        self.assertTrue(all(c.args == (os.getpid(),) for c in host.call_args_list))

    def test_the_switchboard_machine_writes_refuse_this_process(self):
        frame = self.spy("frame_owned")
        ok, why = self.switchboard.frame_gate(self.fake_handler())
        self.assertFalse(ok)
        self.assertIn("not a WebKitGTK", why)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        srv = self.switchboard.Switchboard(port=0, credentials=self.creds.Store(tmp.name), flags=self.FLAGS_OFF)  # the real frame_gate
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        hits = []
        srv.router.register("POST", "/api/t/machine", lambda request, caller: hits.append(caller) or (200, {}, b"{}"), auth="machine")
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        url = self.switchboard.page_origin(srv)
        req = urllib.request.Request(url + "/api/t/machine", data=b"{}", method="POST", headers={"Origin": url})
        with self.assertRaises(urllib.error.HTTPError) as caught:
            urllib.request.urlopen(req, timeout=10)
        self.assertEqual(caught.exception.code, 401)
        self.assertIn("machine request refused", json.loads(caught.exception.read())["error"])
        self.assertEqual(hits, [])
        self.assertTrue(all(c.args == (os.getpid(),) for c in frame.call_args_list) and frame.call_count == 2)


if __name__ == "__main__":
    unittest.main()
