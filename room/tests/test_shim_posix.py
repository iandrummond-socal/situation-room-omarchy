"""shim.py on POSIX (Linux port, CP2 Task 2.2): the module imports, the library half dispatches to room.platform with
upstream's return shapes, and the pane half refuses by name (the POSIX pane host is tsar-pty, CP5).

The module under test is loaded by path with a stub `room.config`, so these tests do not depend on a machine registry
(config reads one at import). Real processes, no mocks of the OS: /proc, process groups and pidfds are the thing proven.

    python -m unittest room.tests.test_shim_posix -v
"""
import importlib.util
import inspect
import os
import pathlib
import subprocess
import sys
import tempfile
import time
import types
import unittest
from unittest import mock

from room import platform

SHIM_PATH = pathlib.Path(__file__).resolve().parent.parent / "shim.py"
POSIX_ONLY = unittest.skipIf(platform.IS_WINDOWS, "POSIX dispatch of room.shim; Windows runs test_shim.py")


def _load_shim(chairs):
    """room/shim.py as a fresh module `room._shim_posix_ut`, its `from . import config` answered by a stub."""
    stub = types.ModuleType("room.config")
    stub.CHAIRS_ROOT = pathlib.Path(chairs)
    spec = importlib.util.spec_from_file_location("room._shim_posix_ut", SHIM_PATH)
    mod = importlib.util.module_from_spec(spec)
    with mock.patch.dict(sys.modules, {"room.config": stub}):
        spec.loader.exec_module(mod)
    return mod


def _wait(pred, seconds=5.0):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if pred():
            return True
        time.sleep(0.05)
    return pred()


@POSIX_ONLY
class ImportSafe(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.shim = _load_shim(cls.tmp.name)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def test_no_win32_binding_exists(self):
        for name in ("k32", "u32", "ntdll"):
            self.assertFalse(hasattr(self.shim, name), name)

    def test_uses_the_room_seam_not_stdlib_platform(self):
        self.assertIs(self.shim.platform, platform)
        self.assertFalse(self.shim.platform.IS_WINDOWS)

    def test_consumer_signatures_unchanged(self):
        """codex.py, adapter.py, fable.py, spool.py, memsize.py and mcp.py call these as upstream defines them."""
        want = {"alive": ["pid", "created"], "created_at": ["handle"],
                "end_by_identity": ["pid", "created", "wait_s", "slack"], "free_ram": [], "process_memory": [],
                "private_bytes": [], "job_members": ["job"], "job_limits": [],
                "run_in_job": ["argv", "timeout", "env", "data", "cwd", "what"]}
        for name, params in want.items():
            self.assertEqual(list(inspect.signature(getattr(self.shim, name)).parameters), params, name)

    def test_bare_script_loads_the_seam_by_path_and_refuses(self):
        """`python room/shim.py` (how spawn starts a Windows pane) must not pick up the stdlib `platform`, and on POSIX
        it refuses by name instead of reaching for kernel32."""
        r = subprocess.run([sys.executable, str(SHIM_PATH), "--chair", "c1", "--dir", self.tmp.name, "--nonce", "n",
                            "--", "true"], capture_output=True, text=True, timeout=30, cwd=self.tmp.name)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("PaneHostElsewhere", r.stderr)
        self.assertIn("tsar-pty", r.stderr)
        self.assertNotIn("WinDLL", r.stderr)


@POSIX_ONLY
class Library(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.shim = _load_shim(cls.tmp.name)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def _sleeper(self, **kw):
        p = subprocess.Popen(["sleep", "60"], **kw)
        self.addCleanup(lambda: (p.poll() is None and p.kill(), p.wait()))
        return p

    def test_identity_alive_and_reuse(self):
        p = self._sleeper()
        created = self.shim.created_at(p.pid)
        self.assertEqual(created, platform.proc_start_time(p.pid))
        self.assertTrue(self.shim.alive(p.pid))
        self.assertTrue(self.shim.alive(p.pid, created))
        self.assertFalse(self.shim.alive(p.pid, created + 1), "another start tick is another process")
        self.assertFalse(self.shim.alive(0))
        self.assertFalse(self.shim.alive("12"))

    def test_created_at_of_a_gone_pid_is_none(self):
        p = subprocess.Popen(["true"])
        p.wait()
        self.assertIsNone(self.shim.created_at(p.pid))

    def test_end_by_identity_refuses_reuse_then_stops_then_gone(self):
        p = self._sleeper()
        created = self.shim.created_at(p.pid)
        self.assertEqual(self.shim.end_by_identity(p.pid, created + 1000), "reused")
        self.assertIsNone(p.poll(), "a reused identity must be left untouched")
        self.assertEqual(self.shim.end_by_identity(p.pid, created, wait_s=5.0), "stopped")
        p.wait(5)
        self.assertEqual(self.shim.end_by_identity(p.pid, created), "gone")

    def test_memory_keys_match_windows(self):
        self.assertGreater(self.shim.free_ram(), 0)
        mem = self.shim.process_memory()
        self.assertEqual(set(mem), {"private", "working_set", "peak_working_set", "pagefile", "peak_pagefile"})
        self.assertGreater(mem["working_set"], 0)
        self.assertIsInstance(self.shim.private_bytes(), int)

    def test_job_members_is_the_process_group(self):
        p = self._sleeper(**platform.detached_kwargs())
        self.assertEqual(self.shim.job_members(p.pid), [p.pid])
        with self.assertRaises(self.shim.JobsNotOnPosix):
            self.shim.job_members(None)
        with self.assertRaises(self.shim.ShimError):
            self.shim.job_members(-1)

    def test_new_job_refuses_by_name(self):
        with self.assertRaises(self.shim.ShimError) as cm:
            self.shim.new_job()
        self.assertIn("process group", str(cm.exception))

    def test_job_limits_is_a_recorded_noop(self):
        out = self.shim.job_limits()
        self.assertIs(out["in_job"], False)
        self.assertIn("POSIX", out["posix"])

    def test_run_in_job_returns_upstream_shape(self):
        rc, out, err = self.shim.run_in_job(["sh", "-c", "cat; echo e >&2; exit 3"], 10, env={"PATH": os.environ["PATH"]},
                                            data=b"hello", what="the test child")
        self.assertEqual((rc, out, err), (3, "hello", "e\n"))

    def test_run_in_job_env_is_the_whole_environment(self):
        rc, out, _ = self.shim.run_in_job(["/usr/bin/env"], 10, env={"ONLY": "1"})
        self.assertEqual((rc, out.strip()), (0, "ONLY=1"))

    def test_nothing_the_child_started_outlives_the_run(self):
        pidfile = pathlib.Path(self.tmp.name) / "grandchild.pid"
        script = f"sleep 60 >/dev/null 2>&1 </dev/null & echo $! > {pidfile}; exit 0"
        rc, _, _ = self.shim.run_in_job(["sh", "-c", script], 10, env={"PATH": os.environ["PATH"]})
        self.assertEqual(rc, 0)
        grandchild = int(pidfile.read_text().strip())
        self.assertTrue(_wait(lambda: not platform.alive(grandchild)), f"grandchild {grandchild} outlived the run")

    def test_timeout_ends_the_whole_group_and_raises(self):
        pidfile = pathlib.Path(self.tmp.name) / "timeout.pid"
        script = f"sleep 60 & echo $! > {pidfile}; wait"
        t0 = time.monotonic()
        with self.assertRaises(subprocess.TimeoutExpired):
            self.shim.run_in_job(["sh", "-c", script], 1, env={"PATH": os.environ["PATH"]})
        self.assertLess(time.monotonic() - t0, 10)
        grandchild = int(pidfile.read_text().strip())
        self.assertTrue(_wait(lambda: not platform.alive(grandchild)), "the timed-out group's grandchild survived")

    def test_run_in_job_never_shares_our_group(self):
        rc, out, _ = self.shim.run_in_job([sys.executable, "-c", "import os; print(os.getpgrp(), os.getpid())"], 10,
                                          env={"PATH": os.environ["PATH"]})
        pgrp, pid = map(int, out.split())
        self.assertEqual(pgrp, pid, "the child must lead its own group")
        self.assertNotEqual(pgrp, os.getpgrp())


@POSIX_ONLY
class PaneRefusesByName(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.shim = _load_shim(cls.tmp.name)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def _refused(self, fn, *a, **kw):
        with self.assertRaises(self.shim.PaneHostElsewhere) as cm:
            fn(*a, **kw)
        e = cm.exception
        self.assertIsInstance(e, self.shim.ShimError)
        self.assertIsInstance(e, platform.NotOnThisPlatform)
        self.assertIn("tsar-pty", str(e))
        self.assertIn("CP5", str(e))

    def test_every_pane_entrypoint(self):
        target = {"key": "c1.g1", "dir": self.tmp.name}
        self._refused(self.shim.PseudoConsole, 80, 24)
        self._refused(self.shim.listen, "c1.g1", b"k")
        self._refused(self.shim.host_window)
        self._refused(self.shim.run, "c1", self.tmp.name, "n", ["true"])
        self._refused(self.shim.run_headless, "c1", self.tmp.name, "n", ["true"])
        self._refused(self.shim.main, ["--chair", "c1", "--dir", self.tmp.name, "--nonce", "n", "--", "true"])

    def test_call_without_a_reported_socket_refuses_before_reading_any_key_or_taking_a_lock(self):
        """CP5 Task 5.4: `_call` speaks tsar-pty's socket (test_tsar_pty_contract drives it for real). A handle with no `sock`
        (a pane that reported none) or a `sock` that is not this pane's name is a ShimError, never a recomputed path."""
        for target in ({"key": "c9.g9", "dir": "/nonexistent"},
                       {"key": "c9.g9", "dir": "/nonexistent", "sock": "relative/r-c9.g9.sock"},
                       {"key": "c9.g9", "dir": "/nonexistent", "sock": "/run/x/r-c9.g8.sock"},
                       {"key": "c9.g9", "dir": "/nonexistent", "sock": "/run/x/R-c9.g9.sock"}):
            with self.subTest(sock=target.get("sock")):
                for fn, args in ((self.shim._call, ({"ping": True},)), (self.shim.inject, ("hello",)), (self.shim.keys, ("\x1b",)),
                                 (self.shim.resize, (80, 24)), (self.shim.retire, ()), (self.shim.host, ())):
                    with self.assertRaises(self.shim.ShimError) as cm:
                        fn(target, *args)
                    self.assertNotIsInstance(cm.exception, self.shim.PaneHostElsewhere)
                    self.assertIn("sock", str(cm.exception))
        self.assertNotIn("c9.g9", self.shim._pane_locks)

    def test_ping_reads_a_refused_pane_as_down(self):
        self.assertFalse(self.shim.ping({"key": "c1.g1", "dir": self.tmp.name}))

    def test_stop_falls_back_to_identity_and_proves_it(self):
        """With no pipe to ask, stop ends the recorded shim by identity, and verifies both processes are gone."""
        shim_p = subprocess.Popen(["sleep", "60"])
        self.addCleanup(lambda: (shim_p.poll() is None and shim_p.kill(), shim_p.wait()))
        child_p = subprocess.Popen(["sleep", "60"])
        self.addCleanup(lambda: (child_p.poll() is None and child_p.kill(), child_p.wait()))
        runtime = {"key": "c1.g1", "dir": self.tmp.name,
                   "shim": {"pid": shim_p.pid, "created": self.shim.created_at(shim_p.pid)},
                   "child": {"pid": child_p.pid, "created": self.shim.created_at(child_p.pid)}}
        child_p.kill()
        child_p.wait()
        # Reap the shim stand-in as soon as it dies, as the real shim's parent (WT, or tsar-pty) would.
        reaper = __import__("threading").Thread(target=shim_p.wait, daemon=True)
        reaper.start()
        out = self.shim.stop(runtime, timeout=5)
        self.assertEqual(out["stopped"], "c1.g1")
        self.assertIn("terminated by identity", out["verified"]["how"])
        self.assertTrue(out["verified"]["shim_gone"] and out["verified"]["child_gone"] and out["verified"]["pipe_closed"])

    def test_stop_never_force_ends_an_orphan(self):
        p = subprocess.Popen(["sleep", "60"])
        self.addCleanup(lambda: (p.poll() is None and p.kill(), p.wait()))
        created = self.shim.created_at(p.pid)
        runtime = {"key": "c1.g2", "dir": self.tmp.name, "orphan": True,
                   "shim": {"pid": p.pid, "created": created}, "child": {"pid": p.pid, "created": created}}
        with self.assertRaises(self.shim.ShimError):
            self.shim.stop(runtime)
        self.assertIsNone(p.poll(), "an orphan found on disk is never force-ended")


if __name__ == "__main__":
    unittest.main()
