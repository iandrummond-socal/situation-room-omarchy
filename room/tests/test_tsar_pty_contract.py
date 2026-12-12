"""CP5 Task 5.4: `tsar-pty pane --headless` against the room's own Python side (crates/tsar-pty/CONTRACT.md section 1).

The upstream Windows shim tests (test_shim.py Headless, Generations, Answer) drive room/shim.py over its named pipe. Here the same
inputs drive the REAL tsar-pty binary, launched with the argv spawn.shim_command builds, through the room's own readers and verbs:
shim.json read as spawn reads it, the feed read by room/feed.py, every message through shim._call's JSON-lines socket, and stop
verified by shim.stop. The replies are compared with what upstream's own handlers (shim._answer) answer for the same message.

Nothing here touches the real XDG folders or $XDG_RUNTIME_DIR: the socket folder, the log and the chair dir are in a temp dir.
Every vendor is a Python stand-in that ends itself after two minutes, so a killed test run strands nothing for long.

    cargo build -p tsar-pty
    python -m unittest room.tests.test_tsar_pty_contract -v
"""
import base64
import json
import os
import pathlib
import secrets
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

from room import platform

REPO = pathlib.Path(__file__).resolve().parents[2]
BIN = REPO / "target" / "debug" / "tsar-pty"
ROOM = "ct"
CAP_S = 120
NEEDS_BIN = unittest.skipUnless(os.access(BIN, os.X_OK), f"tsar-pty is not built at {BIN}: run `cargo build -p tsar-pty`")
POSIX_ONLY = unittest.skipIf(platform.IS_WINDOWS, "tsar-pty is the POSIX pane host; Windows runs test_shim.py")
UPSTREAM_REPORT = {"chair", "key", "nonce", "shim_pid", "shim_created", "child_pid", "child_created", "argv", "cwd", "started_at",
                   "exited_at", "exit_code", "stopped_by", "headless", "feed"}
ERROR_REPORT = {"chair", "key", "nonce", "headless", "error", "exit_code", "exited_at"}      # upstream shim.main's except branch

# test_shim.HEADLESS_BODY with a pty's stdin/stdout in place of CONIN$/CONOUT$.
BODY = ("import sys\n"
        "sys.stdout.write('HEADLESS-HELLO\\n'); sys.stdout.flush()\n"
        "f=open(sys.argv[1],'a',encoding='utf-8')\n"
        "for line in sys.stdin:\n"
        "    f.write(line); f.flush(); sys.stdout.write('ECHO:'+line.strip()+'\\n'); sys.stdout.flush()\n"
        "    if line.strip()=='QUIT': break\n")
# test_shim.GEN_CHILD: a grandchild in the vendor's job, its pid written down, then the body.
GEN_BODY = ("import subprocess, sys\n"
            "g = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)'])\n"
            "open(sys.argv[2], 'w').write(str(g.pid))\n" + BODY)


def _capped(source, seconds=CAP_S):
    return ("import os, threading\n"
            f"_cap = threading.Timer({seconds}, os._exit, [0]); _cap.daemon = True; _cap.start()\n") + source


def _load_shim():
    from room import shim
    return shim


@POSIX_ONLY
@NEEDS_BIN
class PaneBase(unittest.TestCase):
    """One real `tsar-pty pane --headless` per test, started as spawn starts it, minus the systemd scope (crates/tsar DECISIONS
    D1 proves the scope live; a test's temp HOME has no user manager to start one in)."""
    body = BODY

    def setUp(self):
        from room import feed, spawn
        self.shim, self.feed, self.spawn = _load_shim(), feed, spawn
        self._tmp = tempfile.TemporaryDirectory(prefix="tp")
        self.root = pathlib.Path(self._tmp.name)
        self.run_dir = self.root / "run"
        self.chair = "t" + secrets.token_hex(4)
        self.key = f"{self.chair}.g1"
        self.dir = self.root / self.chair / "g1"
        self.dir.mkdir(parents=True)
        (self.root / "child.py").write_text(_capped(self.body), encoding="utf-8")
        platform.secure_write(self.dir / "inject.key", secrets.token_hex(32))        # spawn's own writer: 0600
        self.proc, self.rt = None, None
        self.addCleanup(self._cleanup)
        self.nonce = secrets.token_hex(4)
        self.vendor = [sys.executable, str(self.root / "child.py"), str(self.dir / "got.txt")]
        self.argv = self.pane_argv(self.vendor)
        with open(self.root / "pane.err", "ab") as err:
            self.proc = subprocess.Popen(self.argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=err, env=self.env(),
                                         **platform.detached_kwargs())
        self.report = self.wait_report()
        self.assertIsNone(self.report.get("error"), self.report)
        self.rt = spawn._runtime(self.report, self.key, 1, self.dir)

    def env(self):
        """The pane's environment: no XDG_RUNTIME_DIR, and its log under the temp dir, never the real state folder."""
        env = {k: v for k, v in os.environ.items() if not k.startswith("XDG_")}
        env.update(HOME=str(self.root), XDG_STATE_HOME=str(self.root / "state"))
        return env

    def pane_argv(self, vendor, room=ROOM):
        """spawn.shim_command's argv with tsar-pty at BIN and the socket folder in the temp dir (the launch's chair-scope wrapper,
        spawn._scoped, is left off: it is checked here, and run live by D1's proof)."""
        with mock.patch.object(self.spawn, "_exe", lambda name: str(BIN) if name == self.spawn.PTY_EXE else f"/x/{name}"), \
                mock.patch.object(platform, "runtime_dir", lambda: self.run_dir):
            argv = self.spawn.shim_command(self.chair, self.dir, self.dir, vendor, self.nonce, sys.executable, self.key,
                                           headless=True, room=room)
            self.assertEqual(self.spawn._scoped(argv)[:6], ["/x/tsar", "chair-scope", room, self.chair, "1", "--"])
        self.assertEqual(argv[:5], [str(BIN), "pane", "--headless", "--size", self.spawn.HEADLESS_SIZE])
        return [*argv[:3], "--size", "100x30", *argv[5:]]             # test_shim's HeadlessBase size

    def wait_report(self, seconds=15):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            try:
                r = json.loads((self.dir / "shim.json").read_text(encoding="utf-8"))
                if r.get("nonce") == self.nonce:
                    return r
            except (OSError, ValueError):
                pass
            time.sleep(0.05)
        self.fail(f"tsar-pty never reported in: {(self.root / 'pane.err').read_text(errors='replace')}")

    def _cleanup(self):
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGTERM)          # the pane ends its job on SIGTERM (CONTRACT.md 1.5)
            try:
                self.proc.wait(10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(5)
        if self.rt:
            ident = (self.rt["child"]["pid"], self.rt["child"]["created"])
            if self.shim.alive(*ident):
                platform.end_by_identity(*ident)
        self._tmp.cleanup()

    def screen(self, text, timeout=10.0):
        end, got = time.monotonic() + timeout, b""
        while time.monotonic() < end:
            got = base64.b64decode(self.feed.read(self.dir)["data"])
            if text.encode() in got:
                break
            time.sleep(0.05)
        return got.decode("utf-8", "replace")

    def got(self, text, timeout=10.0):
        end, path = time.monotonic() + timeout, self.dir / "got.txt"
        while time.monotonic() < end:
            if path.exists() and text in path.read_text(encoding="utf-8"):
                return True
            time.sleep(0.05)
        return False

    def raw(self, *lines):
        """The pane's reply to raw lines on its socket (no client-side checks): for the refusals _call would never send."""
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(15)
            s.connect(self.rt["sock"])
            s.sendall(b"".join(line + b"\n" for line in lines))
            buf = b""
            while b"\n" not in buf:
                got = s.recv(65536)
                if not got:
                    break
                buf += got
        return json.loads(buf.split(b"\n", 1)[0]) if buf else None


class Report(PaneBase):
    def test_shim_json_has_upstreams_fields_plus_room_and_sock_with_the_same_identities(self):
        r = self.report
        self.assertEqual(set(r), UPSTREAM_REPORT | {"room", "sock"})
        self.assertEqual((r["chair"], r["key"], r["nonce"], r["headless"], r["feed"]), (self.chair, self.key, self.nonce, True, True))
        self.assertEqual((r["exited_at"], r["exit_code"], r["stopped_by"]), (None, None, None))
        self.assertEqual((r["argv"], r["cwd"], r["room"]), (self.vendor, str(self.dir), ROOM))
        self.assertEqual(r["shim_pid"], self.proc.pid)
        # the identities are shim.created_at's own unit, so alive / end_by_identity / stop work on them unchanged
        self.assertEqual(r["shim_created"], self.shim.created_at(r["shim_pid"]))
        self.assertEqual(r["child_created"], self.shim.created_at(r["child_pid"]))
        self.assertTrue(self.shim.alive(r["child_pid"], r["child_created"]))
        self.assertEqual(r["sock"], str(self.run_dir / f"{ROOM}-{self.key}.sock"))
        self.assertIsInstance(r["started_at"], float)

    def test_the_report_socket_and_folder_are_this_users_alone(self):
        self.assertEqual(stat.S_IMODE(os.stat(self.dir / "shim.json").st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(os.stat(self.run_dir).st_mode), 0o700)
        st = os.stat(self.rt["sock"])
        self.assertTrue(stat.S_ISSOCK(st.st_mode))
        self.assertEqual(stat.S_IMODE(st.st_mode), 0o600)

    def test_the_handle_is_spawns_and_the_room_reads_it_as_a_live_pane(self):
        self.assertEqual(set(self.rt), {"key", "generation", "dir", "shim", "child", "sock"})
        self.assertTrue(self.shim.ping(self.rt))
        self.assertEqual([(g, d) for g, _, d in self.shim.live_reports(self.root / self.chair)], [(1, self.dir)])


class Feed(PaneBase):
    def test_the_feed_files_are_the_shims_and_room_feed_reads_them(self):
        ix = json.loads((self.dir / self.shim.FEED_INDEX).read_text(encoding="utf-8"))
        self.assertEqual(ix, {"segment": 0, "cols": 100, "rows": 30})
        seg = self.shim.feed_path(self.dir, 0)
        self.assertTrue(seg.exists())
        self.assertEqual(stat.S_IMODE(os.stat(seg).st_mode), 0o600)
        self.assertIn("HEADLESS-HELLO", self.screen("HEADLESS-HELLO"))
        chunk = self.feed.read(self.dir)
        self.assertEqual((chunk["cols"], chunk["rows"], chunk["cursor"].split(":")[0]), (100, 30, "0"))
        self.assertEqual(sorted(p.name for p in self.dir.glob("feed*")), ["feed.0.vt", "feed.json"])

    def test_resize_is_applied_and_named_in_the_index(self):
        self.assertEqual(self.shim.resize(self.rt, 90, 25)["size"], [90, 25])
        ix = json.loads((self.dir / "feed.json").read_text(encoding="utf-8"))
        self.assertEqual((ix["cols"], ix["rows"]), (90, 25))
        for bad in ((5, 25), (90, 999)):
            with self.assertRaises(self.shim.ShimError):
                self.shim.resize(self.rt, *bad)


class Replies(PaneBase):
    """The same message dicts as upstream's handlers, and the same replies (shim._answer on a stand-in pty is the oracle)."""

    class Pty:
        size, retired, pid = (100, 30), False, 4242

        def write(self, b):
            return len(b)

        def resize(self, c, r):
            self.size = (c, r)

    def oracle(self, msg):
        with mock.patch.object(self.shim.time, "sleep"):
            return self.shim._answer(msg, self.Pty(), self.chair, self.key, True, feed=None, headless=True)[0]

    def test_every_handler_answers_as_upstreams_does(self):
        msgs = [{"ping": True}, {"host": True}, {"ping": True, "stop": True, "text": "x"}, {"ping": 0, "keys": "\x1b"},
                {"keys": ""}, {"keys": 5}, {"keys": None, "text": "hi"}, {"keys": "x" * (self.shim.KEYS_MAX + 1)},
                {"keys": "é" * self.shim.KEYS_MAX}, {"resize": [1, 1]}, {"resize": [90.0, 25]}, {"resize": [True, 25]},
                {"resize": [90]}, {"resize": "90x25"}, {"resize": [90, 25]}, {"text": ""}, {"text": "   "}, {"text": 5},
                {"text": "a\nb"}, {"text": "a\rb"}, {}, {"text": "café"}]
        for msg in msgs:
            with self.subTest(msg=json.dumps(msg)[:60]):
                want = self.oracle(msg)
                if "error" in want:
                    with self.assertRaises(self.shim.ShimError) as c:
                        self.shim._call(self.rt, msg)
                    self.assertEqual(str(c.exception), f"chair {self.key!r} refused the injection: {want['error']}")
                else:
                    self.assertEqual(self.shim._call(self.rt, msg), want)

    def test_a_json_value_that_is_not_an_object_is_read_as_empty_and_a_non_json_line_is_named(self):
        auth = json.dumps({"auth": (self.dir / "inject.key").read_text().strip()}).encode()
        self.assertEqual(self.raw(auth, b"[1, 2]"), self.oracle([1, 2]))
        self.assertTrue(self.raw(auth, b"not json")["error"].startswith("the request is not JSON: "))

    def test_a_round_trip_reaches_the_child_and_shows_in_the_feed(self):
        self.assertEqual(self.shim.inject(self.rt, "ROUND-TRIP"), {"chair": self.chair, "key": self.key, "bytes": len("ROUND-TRIP") + 1})
        self.assertTrue(self.got("ROUND-TRIP"))
        self.assertIn("ECHO:ROUND-TRIP", self.screen("ECHO:ROUND-TRIP"))

    def test_keys_go_raw_and_a_newline_is_theirs_to_send(self):
        self.assertEqual(self.shim.keys(self.rt, "RAW-KEYS\r")["bytes"], len("RAW-KEYS\r"))
        self.assertTrue(self.got("RAW-KEYS"))

    def test_host_is_none_headless(self):
        self.assertIsNone(self.shim.host(self.rt))


class Auth(PaneBase):
    def test_a_wrong_auth_line_is_refused_and_the_request_never_runs(self):
        key = (self.dir / "inject.key").read_text().strip()
        wrong = secrets.token_hex(32)
        refused = {"error": "refused: the auth line does not carry this pane's key"}
        for auth in (json.dumps({"auth": wrong}).encode(), json.dumps({"auth": key[:-2]}).encode(), json.dumps({"auth": 5}).encode(),
                     json.dumps({"ping": True}).encode(), b"not json", json.dumps({"auth": "zz" + key[2:]}).encode()):
            with self.subTest(auth=auth[:30]):
                self.assertEqual(self.raw(auth, json.dumps({"text": "SHOULD-NOT-LAND"}).encode()), refused)
        time.sleep(0.6)
        self.assertFalse(self.got("SHOULD-NOT-LAND", timeout=0.2), "a refused connection's request reached the child")
        # the pane goes on serving the right key, upper-case hex included (the key is compared as bytes)
        self.assertEqual(self.raw(json.dumps({"auth": key.upper()}).encode(), b'{"ping": true}'), {"pong": self.key})

    def test_shims_call_with_another_key_is_a_refusal_not_a_silence(self):
        other = dict(self.rt, dir=str(self.root / "other"))
        platform.secure_write(self.root / "other" / "inject.key", secrets.token_hex(32))
        with self.assertRaises(self.shim.ShimError) as c:
            self.shim._call(other, {"ping": True})
        self.assertIn("refused the injection: refused: the auth line", str(c.exception))
        self.assertFalse(self.shim.ping(other))
        self.assertTrue(self.shim.ping(self.rt))


class Stop(PaneBase):
    def test_stop_is_verified_the_socket_goes_and_the_feed_stays_readable(self):
        self.screen("HEADLESS-HELLO")
        out = self.shim.stop(self.rt)
        v = out["verified"]
        self.assertEqual((v["shim_gone"], v["child_gone"], v["pipe_closed"], v["stopped_by"]), (True, True, True, "room"))
        self.assertEqual(self.proc.wait(10), 0, "a room stop exits the pane with 0")
        self.assertFalse(os.path.exists(self.rt["sock"]), "the pane removes the socket it bound")
        r = json.loads((self.dir / "shim.json").read_text(encoding="utf-8"))
        self.assertEqual(set(r), UPSTREAM_REPORT | {"room", "sock"})
        self.assertEqual(r["stopped_by"], "room")
        self.assertIsInstance(r["exited_at"], float)
        self.assertIn("HEADLESS-HELLO", self.screen("HEADLESS-HELLO", timeout=1))
        self.assertEqual(self.shim.live_reports(self.root / self.chair), [])

    def test_a_vendor_that_exits_by_itself_reports_its_code_and_the_pane_exits_with_it(self):
        self.shim.inject(self.rt, "QUIT")
        self.assertEqual(self.proc.wait(10), 0)
        r = json.loads((self.dir / "shim.json").read_text(encoding="utf-8"))
        self.assertEqual((r["exit_code"], r["stopped_by"]), (0, None))
        self.assertFalse(self.shim.ping(self.rt))


class Retire(PaneBase):
    body = GEN_BODY

    def pane_argv(self, vendor, room=ROOM):
        return super().pane_argv([*vendor, str(self.dir / "grandchild.pid")], room)

    def test_retire_ends_the_childs_processes_keeps_the_child_and_refuses_input(self):
        path = self.dir / "grandchild.pid"
        end = time.monotonic() + 10
        while time.monotonic() < end and not (path.exists() and path.read_text().strip()):
            time.sleep(0.05)
        gpid = int(path.read_text())
        gident = (gpid, self.shim.created_at(gpid))
        self.assertTrue(self.shim.alive(*gident), "positive control: the grandchild is running")
        out = self.shim.retire(self.rt)
        self.assertEqual((out["retired"], out["child"], out["left"]), (self.key, self.rt["child"]["pid"], [self.rt["child"]["pid"]]))
        self.assertIn(gpid, [pid for pid, _ in out["killed"]])
        self.assertFalse(self.shim.alive(*gident), "the retire did not end the grandchild")
        for ident in ((self.rt["shim"]["pid"], self.rt["shim"]["created"]), (self.rt["child"]["pid"], self.rt["child"]["created"])):
            self.assertTrue(self.shim.alive(*ident), "a retire must keep the pane up")
        for send in (lambda: self.shim.inject(self.rt, "AFTER-RETIRE"), lambda: self.shim.keys(self.rt, "x")):
            with self.assertRaises(self.shim.ShimError) as c:
                send()
            self.assertIn(self.shim.RETIRED, str(c.exception))
        self.assertTrue(self.shim.ping(self.rt))
        self.assertEqual(self.shim.resize(self.rt, 80, 20)["size"], [80, 20])
        v = self.shim.stop(self.rt)["verified"]
        self.assertEqual((v["shim_gone"], v["child_gone"], v["pipe_closed"]), (True, True, True))


@POSIX_ONLY
@NEEDS_BIN
class Refusals(unittest.TestCase):
    """A pane that cannot start writes upstream's error report and exits 1; spawn's wait_report takes it as the failure."""

    def test_a_pane_that_fails_before_its_vendor_runs_writes_the_error_report(self):
        with tempfile.TemporaryDirectory(prefix="tp") as tmp:
            d = pathlib.Path(tmp) / "c1" / "g1"
            d.mkdir(parents=True)
            env = {k: v for k, v in os.environ.items() if not k.startswith("XDG_")}
            env.update(HOME=tmp, XDG_STATE_HOME=str(pathlib.Path(tmp) / "state"))
            cases = (("no inject.key", ["--room", ROOM], "no usable injection key"),
                     ("a bad room id", ["--room", "Bad-Room"], "is not a room id"))
            for label, args, word in cases:
                with self.subTest(label):
                    nonce = secrets.token_hex(4)
                    r = subprocess.run([str(BIN), "pane", "--headless", "--chair", "c1", "--key", "c1.g1", *args, "--dir", str(d),
                                        "--nonce", nonce, "--runtime-dir", str(pathlib.Path(tmp) / "run"), "--", "true"],
                                       env=env, capture_output=True, timeout=30)
                    self.assertEqual(r.returncode, 1)
                    report = json.loads((d / "shim.json").read_text(encoding="utf-8"))
                    self.assertEqual(set(report), ERROR_REPORT)
                    self.assertEqual((report["nonce"], report["exit_code"], report["headless"]), (nonce, 1, True))
                    self.assertIn(word, report["error"])
                    self.assertEqual(r.stdout, b"", "a headless pane prints nothing")
                platform.secure_write(d / "inject.key", secrets.token_hex(32))


if __name__ == "__main__":
    unittest.main()
