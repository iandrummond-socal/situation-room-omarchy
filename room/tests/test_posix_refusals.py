"""Plan Task 2.8 (the Linux port): the POSIX refusals by name, the /proc census and the POSIX branches of the 2.8 rows.

Every test here is POSIX only and skipped by name on Windows, where upstream's own tests cover the Windows branch.
The /proc readers are pointed at a fixture tree (room.platform.PROC_ROOT), so nothing here reads or signals a real process
except this test's own pid where a positive control needs it.
"""
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
import urllib.request
from unittest import mock

from room import platform

def setUpModule():
    """room.config reads the machine registry at import: give it a scratch one for this module's tests only. The variable and
    the folder are undone when the module finishes, so no later module reads this registry instead of its own."""
    if os.environ.get("ROOM_REGISTRY"):
        return
    reg = tempfile.mkdtemp(prefix="tsar-posix-refusals-")
    unittest.addModuleCleanup(__import__("shutil").rmtree, reg, ignore_errors=True)
    code = pathlib.Path(__file__).resolve().parent.parent.parent
    pathlib.Path(reg, "rooms.json").write_text(json.dumps({"version": 1, "rooms": {"tsar": {
        "id": "tsar", "display_name": "The Situation Room", "project_dir": str(code), "arc": "HARNESS_tsar", "port": 8787,
        "room_home": str(code.parent / f"{code.name}-room"), "canon_foundation": str(code / "canon" / "foundation"),
        "hidden": False}}}), encoding="utf-8")
    os.environ["ROOM_REGISTRY"] = str(pathlib.Path(reg, "rooms.json"))
    unittest.addModuleCleanup(os.environ.pop, "ROOM_REGISTRY", None)

POSIX_ONLY = unittest.skipIf(platform.IS_WINDOWS, "POSIX branch: Windows keeps upstream's behaviour and upstream's tests")


class FakeProc:
    """A /proc fixture: add(pid, comm, argv, start, ppid, pgid, state) writes stat, comm, cmdline and status."""

    def __init__(self, test):
        tmp = tempfile.TemporaryDirectory()
        test.addCleanup(tmp.cleanup)
        self.root = pathlib.Path(tmp.name)
        patch = mock.patch.object(platform, "PROC_ROOT", str(self.root))
        patch.start()
        test.addCleanup(patch.stop)
        me = os.getpid()                                   # the positive control: this process, with a start time of its own
        self.add(me, "python3", [sys.executable, "-m", "unittest"], start=111)

    def add(self, pid, comm, argv, start=1000, ppid=1, pgid=None, state="S", rss_kb=2048):
        d = self.root / str(pid)
        d.mkdir(exist_ok=True)
        rest = [state, str(ppid), str(pgid if pgid is not None else pid)] + ["0"] * 16 + [str(start)] + ["0"] * 5
        (d / "stat").write_text(f"{pid} ({comm}) " + " ".join(rest) + "\n")
        (d / "comm").write_text(comm + "\n")
        (d / "cmdline").write_bytes(b"".join(a.encode() + b"\0" for a in argv))
        (d / "status").write_text(f"Name:\t{comm}\nVmRSS:\t{rss_kb} kB\nVmHWM:\t{rss_kb} kB\nRssAnon:\t{rss_kb} kB\n")
        return pid


def _never(*a, **k):
    raise AssertionError(f"a vendor download URL was fetched on POSIX: {a!r}")


@POSIX_ONLY
class NoVendorDownload(unittest.TestCase):
    """CREATE: no vendor download URL is fetched on POSIX; urlopen (both doors) asserts it is never called."""

    def test_install_step_refuses_every_provider_by_name_and_fetches_nothing(self):
        from room import os_tls, preview_setup
        with tempfile.TemporaryDirectory() as local, mock.patch.object(urllib.request, "urlopen", _never), \
                mock.patch.object(os_tls, "urlopen", _never), mock.patch.object(preview_setup, "_signature", _never):
            ctx = type("Ctx", (), {"local": local, "runner": _never, "progress": None})()
            for provider in preview_setup.VENDOR_INSTALL:
                with self.assertRaises(preview_setup.NotOnThisPlatform) as caught:
                    preview_setup.install_step(provider, ctx)
                self.assertIn("Windows builds", str(caught.exception))
                self.assertIn("tsar doctor", caught.exception.hint)
                self.assertIsInstance(caught.exception, preview_setup.Refusal)
            self.assertEqual(list(pathlib.Path(local).iterdir()), [], "no folder was made")

    def test_the_default_fetch_is_not_reached_even_without_a_fetch_seam(self):
        from room import os_tls, preview_setup
        with mock.patch.object(os_tls, "urlopen", _never), mock.patch.object(urllib.request, "urlopen", _never), \
                mock.patch.object(preview_setup, "_fetch", _never):
            with self.assertRaises(preview_setup.NotOnThisPlatform):
                preview_setup.install_step("claude")

    def test_the_switchboard_answers_the_refusal_as_a_named_501(self):
        from room import preview_setup, switchboard_preview
        deps = mock.Mock(errors=(preview_setup.Notice,), install_step=lambda p: preview_setup.install_step(p))
        with mock.patch.object(urllib.request, "urlopen", _never):
            with self.assertRaises(switchboard_preview.Refusal) as caught:
                switchboard_preview._install("codex", deps)
        self.assertEqual(caught.exception.status, 501)
        self.assertIn("tsar doctor", caught.exception.message)

    def test_the_tsar_dir_is_the_platform_data_root(self):
        from room import preview_setup
        with tempfile.TemporaryDirectory() as home, mock.patch.dict(os.environ, {"HOME": home}):
            for var in ("XDG_DATA_HOME",):
                os.environ.pop(var, None)
            self.assertEqual(preview_setup._tsar_dir(), pathlib.Path(home) / ".local" / "share" / "tsar")


@POSIX_ONLY
class Refusals(unittest.TestCase):
    def test_runner_refuses_by_name_and_runs_nothing(self):
        from room import runner
        run = mock.Mock(side_effect=AssertionError("schtasks was run"))
        for call in (lambda: runner.start(run), lambda: runner.submit("status_pair"), lambda: runner.read("0" * 32),
                     runner.count_left):
            with self.assertRaises(runner.RunnerError) as caught:
                call()
            self.assertIn("Local only", str(caught.exception))
            self.assertIn("tsar doctor", str(caught.exception))
        run.assert_not_called()

    def test_runner_with_an_explicit_root_still_checks_files(self):
        from room import runner
        with tempfile.TemporaryDirectory() as root:
            self.assertEqual(runner.count_left(pathlib.Path(root)), 0)

    def test_gh_create_refuses_by_name_before_gh_starts(self):
        from room import gh_remote
        run = mock.Mock(side_effect=AssertionError("gh was run"))
        client = gh_remote.Gh(run=run, which=lambda n: "/usr/bin/gh", env={})
        with self.assertRaises(gh_remote.GhError) as caught:
            client.create("a", "w", "c0ffee0123456789")
        self.assertEqual(caught.exception.name, "not_on_this_platform")
        self.assertIn(caught.exception.name, gh_remote.NAMES)
        self.assertIn("Local only", caught.exception.detail)
        run.assert_not_called()

    def test_gh_reads_are_not_refused(self):
        from room import gh_remote
        done = subprocess.CompletedProcess([], 0, "octocat\n", "")
        client = gh_remote.Gh(run=lambda *a, **k: done, which=lambda n: "/usr/bin/gh", env={})
        self.assertEqual(client.login(), "octocat")

    def test_frame_broker_calls_answer_501_by_name(self):
        from room import frame_client
        with tempfile.TemporaryDirectory() as state:
            client = frame_client.FrameClient(state)
            with self.assertRaises(frame_client.FrameNotOnThisPlatform) as caught:
                client.call({"op": "screenshot"})
        self.assertEqual(caught.exception.status, 501)
        self.assertIsInstance(caught.exception, ValueError)          # mcp's _frame_run catches ValueError: it stays a refusal
        self.assertIn("Windows named-pipe service", str(caught.exception))

    def test_frame_state_comes_from_the_platform(self):
        from room import frame_client
        with tempfile.TemporaryDirectory() as home, mock.patch.dict(os.environ, {"HOME": home}):
            os.environ.pop("XDG_STATE_HOME", None)
            self.assertEqual(frame_client.FrameClient().state, pathlib.Path(home) / ".local" / "state" / "tsar" / "frame")

    def test_switchboard_restart_receipt_is_under_the_data_root(self):
        from room import switchboard_restart
        with tempfile.TemporaryDirectory() as home, mock.patch.dict(os.environ, {"HOME": home}):
            os.environ.pop("XDG_DATA_HOME", None)
            os.environ.pop("LOCALAPPDATA", None)
            self.assertEqual(switchboard_restart.receipt_path(),
                             pathlib.Path(home) / ".local" / "share" / "tsar" / "switchboard" / "restart.json")


@POSIX_ONLY
class Layout(unittest.TestCase):
    def setUp(self):
        from room import layout
        self.layout = layout
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        saved = {"name": "desk", "windows": [{"name": "room", "chairs": ["oc", "eng"], "monitor": "m", "at": [0, 0, 9, 9]}],
                 "cockpit": [{"page": "/", "title": layout.TITLE, "monitor": "m", "at": [0, 0, 9, 9]}], "monitors": []}
        pathlib.Path(self.dir.name, "desk.json").write_text(json.dumps(saved), encoding="utf-8")

    def test_save_refuses_with_501_by_name(self):
        from room.writes import RoomError
        with self.assertRaises(RoomError) as caught:
            self.layout.save("desk", {}, directory=self.dir.name)
        self.assertEqual(caught.exception.status, 501)
        self.assertIn("compositor", caught.exception.detail)

    def test_restore_opens_tsar_frame_detached_and_reports_the_compositor(self):
        popen = mock.Mock()
        win = self.layout.Compositor(which=lambda n: "/usr/bin/tsar-frame", popen=popen)
        resume = mock.Mock(return_value="h2")
        report = self.layout.restore("desk", {"oc": "h1"}, resume, "http://127.0.0.1:8787/", win=win,
                                     ping=lambda h: h in ("h1", "h2"), directory=self.dir.name)
        argv, kwargs = popen.call_args
        self.assertEqual(argv[0], ["/usr/bin/tsar-frame", "--open", "http://127.0.0.1:8787/"])
        self.assertTrue(kwargs["start_new_session"])
        resume.assert_called_once_with("eng", "room")
        self.assertEqual(report["resumed"], ["eng into room"])
        self.assertEqual([p["placement"] for p in report["placed"]], ["by the compositor"] * 2)
        self.assertTrue(all(p["exact"] is None for p in report["placed"]))
        self.assertEqual(report["failed"], [])

    def test_a_missing_tsar_frame_is_named_with_tsar_doctor(self):
        popen = mock.Mock()
        win = self.layout.Compositor(which=lambda n: None, popen=popen)
        report = self.layout.restore("desk", {"oc": "h1", "eng": "h3"}, mock.Mock(), "http://127.0.0.1:8787",
                                     win=win, ping=lambda h: True, directory=self.dir.name)
        popen.assert_not_called()
        self.assertEqual(len(report["failed"]), 1)
        self.assertIn("tsar doctor", report["failed"][0])


@POSIX_ONLY
class RoomStopProcCensus(unittest.TestCase):
    def setUp(self):
        from room import room_stop
        self.rs = room_stop
        self.proc = FakeProc(self)
        self.home = pathlib.Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(self.home, ignore_errors=True))
        self.chairs = os.path.join(os.path.realpath(self.home), "chairs")

    def test_identity_state_by_start_time_with_no_slack(self):
        self.proc.add(500, "python3", ["python3"], start=4242)
        self.proc.add(501, "python3", ["python3"], start=10, state="Z")
        self.assertEqual(self.rs.identity_state(500, 4242), "live")
        self.assertEqual(self.rs.identity_state(500, 4243), "reused")              # one tick off is another process
        self.assertEqual(self.rs.identity_state(501, 10), "gone")                  # a zombie is gone
        self.assertEqual(self.rs.identity_state(502, 10), "gone")                  # no entry at all
        self.assertEqual(self.rs.identity_state(0, 10), "unreadable")
        self.assertEqual(self.rs.pid_state(500), "running")
        self.assertEqual(self.rs.pid_state(502), "gone")

    def test_an_unreadable_stat_is_never_absence(self):
        self.proc.add(503, "python3", ["python3"], start=7)
        (self.proc.root / "503" / "stat").write_text("garbage with no paren")
        self.assertEqual(self.rs.identity_state(503, 7), "unreadable")
        self.assertEqual(self.rs.pid_state(503), "unreadable")

    def test_census_finds_rows_by_chairs_folder_and_by_group_with_shapes(self):
        shim = self.proc.add(600, "python3", ["/usr/bin/python3", "/src/room/shim.py", "--dir", f"{self.chairs}/oc/g1"], start=20)
        claude = self.proc.add(601, "claude", ["claude", "--settings", f"{self.chairs}/oc/g1/s.json",
                                               "--mcp-config", f"{self.chairs}/oc/g1/m.json"], start=21)
        other = self.proc.add(602, "node", ["node", f"{self.chairs}/x.js"], start=22)
        grouped = self.proc.add(603, "bash", ["bash"], start=23, pgid=900)
        self.proc.add(604, "bash", ["bash", "/elsewhere"], start=24)              # neither: not in the census
        got = self.rs.proc_census(self.home, pgids=[900])
        shapes = {r["pid"]: r["shape"] for r in got["census"]}
        self.assertEqual(shapes, {shim: "shim", claude: "claude", other: "other", grouped: "other"})
        self.assertEqual({r["pid"]: r["created"] for r in got["census"]}[shim], 20)
        self.assertTrue(got["pid_seen"])
        self.assertEqual(got["null_lines"], [])

    def test_an_own_process_with_no_argv_is_a_null_line_and_a_kernel_thread_is_not(self):
        self.proc.add(700, "python3", [], start=30)
        self.proc.add(701, "kworker/0:1", [], start=1)
        got = self.rs.proc_census(self.home)
        self.assertEqual(got["null_lines"], [{"name": "python3", "pid": 700, "created": 30}])

    def test_the_control_fails_when_this_process_is_not_in_the_scan(self):
        __import__("shutil").rmtree(self.proc.root / str(os.getpid()))
        with mock.patch.object(platform, "proc_start_time", return_value=111):
            self.assertFalse(self.rs.proc_census(self.home)["pid_seen"])

    def test_snapshot_reads_proc_with_exact_ticks(self):
        self.proc.add(800, "python3", ["python3"], start=50)
        snap = self.rs.Snapshot(read=self.rs.proc_snapshot)
        self.assertEqual(snap.verdict(800, 51), "reused")
        self.assertEqual(snap.verdict(801, 50), "gone")
        self.assertTrue(snap.verdict(800, 50).startswith("unresolved"))

    def test_proved_stopped_still_refuses_on_any_census_row(self):
        self.proc.add(600, "python3", ["/usr/bin/python3", "/src/room/shim.py", "--dir", f"{self.chairs}/oc/g1"], start=20)
        census = self.rs.proc_census(self.home)
        entry = {"id": "r1", "room_home": str(self.home), "port": 1}
        mine = {"task_state": "Disabled", "helper_running": False, "listener": False, "listener_pid": [], "daemons": 0,
                "lifecycle": [], "census": census["census"]}
        controls = {"pid_seen": census["pid_seen"], "port_135": True, "null_lines": census["null_lines"]}
        ok, why = self.rs.proved_stopped(entry, {"up": False}, {"controls": controls, "rooms": {"r1": mine}}, probe=lambda p, s: None)
        self.assertFalse(ok)
        self.assertIn("names its chairs folder", why)
        mine["census"] = []
        controls["pid_seen"] = False
        ok, why = self.rs.proved_stopped(entry, {"up": False}, {"controls": controls, "rooms": {"r1": mine}}, probe=lambda p, s: None)
        self.assertFalse(ok)
        self.assertIn("incomplete", why)

    def test_reap_ends_by_identity_with_no_slack(self):
        self.proc.add(600, "python3", ["/usr/bin/python3", "/src/room/shim.py", "--dir", f"{self.chairs}/oc/g1"], start=20)
        census = self.rs.proc_census(self.home)
        batch = {"controls": {"pid_seen": True, "port_135": True, "null_lines": []},
                 "rooms": {"r1": {"listener": False, "daemons": 0, "lifecycle": [], "census": census["census"]}}}
        end = mock.Mock(return_value="stopped")
        out, skipped = self.rs.reap_seats({"id": "r1", "room_home": str(self.home)}, batch, end=end)
        end.assert_called_once_with(600, 20, slack=0)
        self.assertIsNone(skipped)


@POSIX_ONLY
class ProcScans(unittest.TestCase):
    def setUp(self):
        self.proc = FakeProc(self)

    def test_chrome_sweep_imports_without_shell32_and_reads_proc(self):
        from room import chrome_sweep
        self.assertIsNone(chrome_sweep._shell32)                                    # nothing loaded at import
        root = tempfile.mkdtemp()
        self.addCleanup(lambda: __import__("shutil").rmtree(root, ignore_errors=True))
        wt = os.path.realpath(root)
        browser = self.proc.add(900, "chrome", ["/opt/google/chrome/chrome", "--headless=new", f"--user-data-dir={wt}/prof"], start=5)
        self.proc.add(901, "chrome", ["/opt/google/chrome/chrome", "--type=renderer"], start=6, ppid=900)
        self.proc.add(902, "firefox", ["firefox", "--headless"], start=7)
        snap = chrome_sweep.snapshot()
        self.assertEqual(sorted(r["pid"] for r in snap), [900, 901])
        row = next(r for r in snap if r["pid"] == browser)
        with mock.patch("room.resolve.real", side_effect=os.path.realpath), \
                mock.patch("room.resolve.inside", side_effect=lambda p, r: p.startswith(r + os.sep)):
            self.assertTrue(chrome_sweep.matches(row, [wt]))
            report = chrome_sweep.sweep([wt], snap=snap, end=lambda p, c: "stopped", live=lambda p, c: True)
        self.assertEqual(report["stopped"], [901, 900])                             # the child before its browser

    def test_steward_watch_reads_proc_with_posix_markers(self):
        from room import steward_watch
        self.proc.add(910, "python3", ["python3", "-m", "room"], rss_kb=1024)
        self.proc.add(911, "brave", ["brave"], rss_kb=4096)
        rows = {r["pid"]: r for r in steward_watch.processes()}
        self.assertEqual(rows[910]["ws"], 1024 * 1024)
        self.assertTrue(steward_watch.is_tsar(rows[910]["cmd"]))
        self.assertFalse(steward_watch.is_tsar(rows[911]["cmd"]))
        self.assertTrue(steward_watch.is_tsar("/home/me/.local/share/tsar/rooms/x/chairs/a"))
        self.assertNotIn("\\tsar\\rooms\\", steward_watch.MARKERS)

    def test_process_started_reads_the_start_tick_claude_records_as_procStart(self):
        from room import canon_pairs, claude_knock
        self.proc.add(920, "claude", ["claude"], start=937611)
        self.proc.add(921, "claude", ["claude"], start=5, state="Z")
        for mod in (claude_knock, canon_pairs):
            self.assertEqual(mod._process_started(920), 937611)
            self.assertIsNone(mod._process_started(921))
            self.assertIsNone(mod._process_started(922))
        self.assertTrue(claude_knock._alive({"pid": 920, "procStart": "937611"}))

    def test_decls_cutover_finds_librarians_in_proc(self):
        from room import decls_cutover
        self.proc.add(930, "python3", ["python3", "-m", "room.canon_librarian"])
        self.proc.add(931, "bash", ["bash", "canon_librarian"])
        self.assertEqual(decls_cutover.running_librarians(), [930])


@POSIX_ONLY
class PathsAndEnv(unittest.TestCase):
    def test_files_fence_takes_absolute_posix_paths_and_keeps_every_refusal(self):
        from room import files
        from room.writes import RoomError
        roots = mock.Mock(secret=lambda p: False)
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(files.check_path(os.path.join(d, "a.md"), roots), os.path.realpath(os.path.join(d, "a.md")))
            for bad, code in (("rel/a.md", 400), ("//host/share", 400), (os.path.join(d, ".env"), 403),
                              (os.path.join(d, ".ssh", "id_ed25519"), 403), ("C:\\x\\a.md", 400)):
                with self.assertRaises(RoomError) as caught:
                    files.check_path(bad, roots)
                self.assertEqual(caught.exception.status, code, bad)

    def test_files_open_uses_xdg_open_and_never_opens_a_desktop_file(self):
        from room import files
        launch = mock.Mock()
        with tempfile.TemporaryDirectory() as d, mock.patch.object(files, "launch", launch), \
                mock.patch.object(files.resolve, "Roots", return_value=mock.Mock(secret=lambda p: False)):
            doc = pathlib.Path(d, "a.md")
            doc.write_text("x")
            app = pathlib.Path(d, "x.desktop")
            app.write_text("[Desktop Entry]\nExec=rm -rf ~\n")
            self.assertEqual(files.open_file({"path": str(doc)})["action"], "default_app")
            self.assertEqual(launch.call_args[0][0], ["xdg-open", os.path.realpath(doc)])
            self.assertEqual(files.open_file({"path": str(app)})["action"], "reveal")
            self.assertEqual(launch.call_args[0][0], ["xdg-open", os.path.realpath(d)])

    def test_lists_accept_posix_paths_and_file_urls(self):
        from room import lists
        with tempfile.TemporaryDirectory() as d, \
                mock.patch("room.resolve.Roots", return_value=mock.Mock(secret=lambda p: False)):
            self.assertEqual(lists._link(f"{d}/a.md"), f"{d}/a.md")
            self.assertEqual(lists._link(f"file://{d}/a.md"), f"{d}/a.md")
            with self.assertRaises(lists.ListError):
                lists._link("relative/a.md")

    def test_env_allowlists_carry_no_windows_names(self):
        from room import fable, walk
        for allow in (walk.ENV_ALLOW, fable.ENV_ALLOW):
            self.assertIn("HOME", allow)
            self.assertIn("PATH", allow)
            self.assertNotIn("LOCALAPPDATA", allow)
            self.assertFalse({k for k in allow if "TOKEN" in k or k.startswith(("CLAUDE_", "ANTHROPIC_"))})

    def test_canon_trust_and_universal_roots_are_under_the_data_root(self):
        from room import canon_trust, universal_apply
        with tempfile.TemporaryDirectory() as home, mock.patch.dict(os.environ, {"HOME": home}):
            os.environ.pop("XDG_DATA_HOME", None)
            data = pathlib.Path(os.path.realpath(home)) / ".local" / "share" / "tsar"
            self.assertEqual(canon_trust.directory(), data / "switchboard_secret")
            self.assertEqual(os.path.realpath(universal_apply.default_root()), str(data / "machine" / "universal"))

    def test_feed_opens_segments_with_a_plain_open(self):
        from room import feed
        with tempfile.TemporaryDirectory() as d:
            seg = pathlib.Path(d, "seg")
            seg.write_bytes(b"abc")
            with feed._open_shared(seg) as fh:
                os.unlink(seg)                                        # a reader never blocks the prune on POSIX
                self.assertEqual(fh.read(), b"abc")


if __name__ == "__main__":
    unittest.main()
