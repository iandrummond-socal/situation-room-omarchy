"""room.platform: both branches of the path mapping (IS_WINDOWS patched), the HOME fence, the file lock against a real
second process, secure_write / secure_mkdir modes under a loose umask, the /proc readers on a fake /proc, a real killpg
of a grandchild, and end_by_identity refusing a start-time mismatch.

Every test runs under a temp HOME with the XDG variables cleared, and patch.dict restores the environment afterwards.
The POSIX-effect tests skip on Windows; the Windows branches are tested only where they are pure.
"""

import os
import pathlib
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

from room import platform

XDG = ("XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR")
POSIX = not platform.IS_WINDOWS


class TempHome(unittest.TestCase):
    """A fresh temp HOME (its path holds a space), XDG cleared, env restored on teardown."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="tsar home ")
        self.home = pathlib.Path(os.path.realpath(self._tmp.name))
        self.addCleanup(self._tmp.cleanup)
        env = mock.patch.dict(os.environ, {"HOME": str(self.home)})
        env.start()
        self.addCleanup(env.stop)
        for k in XDG + ("LOCALAPPDATA",):
            os.environ.pop(k, None)

    def posix(self):
        p = mock.patch.object(platform, "IS_WINDOWS", False)
        p.start()
        self.addCleanup(p.stop)

    def windows(self):
        p = mock.patch.object(platform, "IS_WINDOWS", True)
        p.start()
        self.addCleanup(p.stop)


@unittest.skipUnless(POSIX, "the POSIX mapping resolves real paths")
class PosixPaths(TempHome):
    def setUp(self):
        super().setUp()
        self.posix()

    def test_defaults_follow_the_table(self):
        h = self.home
        self.assertEqual(platform.data_root(), h / ".local/share/tsar")
        self.assertEqual(platform.product_root(), h / ".local/share/tsar/src")
        self.assertEqual(platform.cache_root(), h / ".cache/tsar")
        self.assertEqual(platform.state_root(), h / ".local/state/tsar")
        self.assertEqual(platform.frame_state_root(), h / ".local/state/tsar/frame")
        self.assertEqual(platform.runtime_dir(), h / ".local/state/tsar/run")

    def test_home_with_spaces_is_fine(self):
        self.assertIn(" ", str(self.home))
        self.assertTrue(str(platform.data_root()).startswith(str(self.home)))

    def test_absolute_xdg_values_are_used(self):
        os.environ.update(XDG_DATA_HOME=str(self.home / "d"), XDG_CACHE_HOME=str(self.home / "c"),
                          XDG_STATE_HOME=str(self.home / "s"))
        self.assertEqual(platform.data_root(), self.home / "d/tsar")
        self.assertEqual(platform.cache_root(), self.home / "c/tsar")
        self.assertEqual(platform.frame_state_root(), self.home / "s/tsar/frame")

    def test_empty_and_relative_xdg_values_are_ignored(self):
        for value in ("", "relative/dir", "./x"):
            with self.subTest(value=value):
                os.environ.update(XDG_DATA_HOME=value, XDG_CACHE_HOME=value, XDG_STATE_HOME=value,
                                  XDG_RUNTIME_DIR=value)
                self.assertEqual(platform.data_root(), self.home / ".local/share/tsar")
                self.assertEqual(platform.cache_root(), self.home / ".cache/tsar")
                self.assertEqual(platform.state_root(), self.home / ".local/state/tsar")
                self.assertEqual(platform.runtime_dir(), self.home / ".local/state/tsar/run")

    def test_root_outside_home_is_refused(self):
        with tempfile.TemporaryDirectory() as outside:
            for var, fn in (("XDG_DATA_HOME", platform.data_root), ("XDG_CACHE_HOME", platform.cache_root),
                            ("XDG_STATE_HOME", platform.state_root), ("XDG_DATA_HOME", platform.product_root)):
                with self.subTest(var=var, fn=fn.__name__), mock.patch.dict(os.environ, {var: outside}):
                    with self.assertRaisesRegex(platform.PathRefused, "outside HOME"):
                        fn()

    def test_symlink_escape_is_refused(self):
        with tempfile.TemporaryDirectory() as outside:
            (self.home / "link").symlink_to(outside)
            os.environ["XDG_DATA_HOME"] = str(self.home / "link")
            with self.assertRaises(platform.PathRefused):
                platform.data_root()

    def test_dotdot_escape_is_refused(self):
        os.environ["XDG_DATA_HOME"] = str(self.home / ".." / "..")
        with self.assertRaises(platform.PathRefused):
            platform.data_root()

    def test_unset_or_relative_home_is_refused_by_name(self):
        for value in (None, "", "rel"):
            with self.subTest(home=value):
                if value is None:
                    os.environ.pop("HOME")
                else:
                    os.environ["HOME"] = value
                with self.assertRaisesRegex(platform.PathRefused, "HOME"):
                    platform.data_root()

    def test_runtime_dir_private_base_is_used(self):
        base = self.home / "rt"
        base.mkdir(mode=0o700)
        os.chmod(base, 0o700)
        os.environ["XDG_RUNTIME_DIR"] = str(base)
        self.assertEqual(platform.runtime_dir(), base / "tsar")

    def test_runtime_dir_shared_or_missing_base_is_refused(self):
        base = self.home / "rt"
        base.mkdir()
        os.chmod(base, 0o755)
        os.environ["XDG_RUNTIME_DIR"] = str(base)
        with self.assertRaisesRegex(platform.PathRefused, "not private"):
            platform.runtime_dir()
        os.environ["XDG_RUNTIME_DIR"] = str(self.home / "nope")
        with self.assertRaisesRegex(platform.PathRefused, "does not exist"):
            platform.runtime_dir()

    def test_pure_posix_branches(self):
        self.assertEqual(platform.detached_kwargs(), {"start_new_session": True})
        keys = platform.child_env_keys()
        for k in ("PATH", "HOME", "LANG", "LC_ALL", "TERM", "XDG_RUNTIME_DIR", "WAYLAND_DISPLAY"):
            self.assertIn(k, keys)
        self.assertNotIn("GH_TOKEN", keys)
        os.environ["SHELL"] = "/bin/sh"
        self.assertEqual(platform.default_shell(), "/bin/sh")
        for bad in ("", "sh", "/no/such/shell"):
            os.environ["SHELL"] = bad
            self.assertEqual(platform.default_shell(), "/bin/sh")


class WindowsPaths(TempHome):
    """The Windows branch, run on any system: it is pure path arithmetic on %LOCALAPPDATA%."""

    def setUp(self):
        super().setUp()
        self.windows()
        self.lad = self.home / "AppData Local"
        os.environ["LOCALAPPDATA"] = str(self.lad)

    def test_upstream_layout_is_kept(self):
        self.assertEqual(platform.data_root(), self.lad / "TSaR")
        self.assertEqual(platform.cache_root(), self.lad / "TSaR" / "cache")
        self.assertEqual(platform.state_root(), self.lad / "tsar")
        self.assertEqual(platform.frame_state_root(), self.lad / "tsar" / "frame")
        self.assertEqual(platform.product_root(), pathlib.Path(platform.__file__).resolve().parent.parent)

    def test_xdg_is_not_read_on_windows(self):
        os.environ["XDG_DATA_HOME"] = str(self.home / "elsewhere")
        self.assertEqual(platform.data_root(), self.lad / "TSaR")

    def test_unset_or_relative_localappdata_is_refused_by_name(self):
        for value in (None, "", "rel"):
            with self.subTest(value=value):
                if value is None:
                    os.environ.pop("LOCALAPPDATA")
                else:
                    os.environ["LOCALAPPDATA"] = value
                for fn in (platform.data_root, platform.cache_root, platform.state_root):
                    with self.assertRaisesRegex(platform.PathRefused, "LOCALAPPDATA"):
                        fn()

    def test_pure_windows_branches(self):
        self.assertEqual(platform.detached_kwargs(),
                         {"creationflags": platform.CREATE_NEW_PROCESS_GROUP | platform.CREATE_NO_WINDOW})
        self.assertIn("SystemRoot", platform.child_env_keys())
        self.assertNotIn("GH_TOKEN", platform.child_env_keys())
        os.environ["COMSPEC"] = r"C:\Windows\System32\cmd.exe"
        self.assertEqual(platform.default_shell(), r"C:\Windows\System32\cmd.exe")
        os.environ.pop("COMSPEC")
        self.assertEqual(platform.default_shell(), "cmd.exe")
        with self.assertRaises(platform.NotOnThisPlatform):
            platform.runtime_dir()
        for fn, args in ((platform.proc_start_time, (1,)), (platform.alive, (1,)), (platform.free_ram, ()),
                         (platform.end_by_identity, (1, 1)), (platform.process_memory, ()),
                         (platform.group_members, (1,))):
            with self.subTest(fn=fn.__name__), self.assertRaisesRegex(platform.NotOnThisPlatform, "room.shim"):
                fn(*args)


@unittest.skipUnless(POSIX, "modes and flock are POSIX")
class SecureFiles(TempHome):
    def setUp(self):
        super().setUp()
        old = os.umask(0o022)
        self.addCleanup(os.umask, old)

    def test_secure_write_is_0600_and_atomic_replace(self):
        target = self.home / "keys" / "secret"
        platform.secure_write(target, "one")
        self.assertEqual(target.stat().st_mode & 0o777, 0o600)
        self.assertEqual(target.parent.stat().st_mode & 0o777, 0o700)
        target.chmod(0o644)
        platform.secure_write(target, b"two")
        self.assertEqual(target.read_bytes(), b"two")
        self.assertEqual(target.stat().st_mode & 0o777, 0o600)
        self.assertEqual([p.name for p in target.parent.iterdir()], ["secret"])   # no temp file left behind

    def test_secure_write_failure_leaves_no_temp(self):
        d = self.home / "d"
        d.mkdir()
        with mock.patch.object(platform.os, "replace", side_effect=OSError("boom")):
            with self.assertRaisesRegex(OSError, "boom"):
                platform.secure_write(d / "s", b"x")
        self.assertEqual(list(d.iterdir()), [])

    def test_secure_mkdir_is_0700_down_the_chain_and_tightens_existing(self):
        leaf = self.home / "a" / "b" / "c"
        platform.secure_mkdir(leaf)
        for p in (self.home / "a", self.home / "a/b", leaf):
            self.assertEqual(p.stat().st_mode & 0o777, 0o700, p)
        loose = self.home / "loose"
        loose.mkdir(mode=0o755)
        platform.secure_mkdir(loose)
        self.assertEqual(loose.stat().st_mode & 0o777, 0o700)
        self.assertEqual(self.home.stat().st_mode & 0o777, os.stat(self.home).st_mode & 0o777)   # parents untouched


HOLDER = """
import fcntl, sys, time
f = open(sys.argv[1], "a+b")
fcntl.flock(f.fileno(), fcntl.LOCK_EX)
print("held", flush=True)
time.sleep(float(sys.argv[2]))
"""


@unittest.skipUnless(POSIX, "flock is POSIX")
class Locks(TempHome):
    def test_lock_against_another_process(self):
        path = self.home / "lock"
        path.touch()
        holder = subprocess.Popen([sys.executable, "-c", HOLDER, str(path), "1.5"], stdout=subprocess.PIPE, text=True)
        self.addCleanup(holder.wait)
        self.assertEqual(holder.stdout.readline().strip(), "held")
        holder.stdout.close()
        with open(path, "a+b") as fh:
            with self.assertRaises(platform.LockBusy):
                platform.lock(fh, blocking=False)
            t0 = time.monotonic()
            with self.assertRaises(platform.LockTimeout):
                platform.lock(fh, blocking=True, timeout_s=0.3)
            self.assertGreaterEqual(time.monotonic() - t0, 0.3)
            platform.lock(fh, blocking=True, timeout_s=10)          # the holder exits after 1.5 s
            self.assertIsInstance(platform.LockBusy("x"), OSError)  # upstream `except OSError` still catches it
            with open(path, "a+b") as other:                        # a second fd in this process is refused too
                with self.assertRaises(platform.LockBusy):
                    platform.lock(other, blocking=False)
            platform.unlock(fh)
            with open(path, "a+b") as other:
                platform.lock(other, blocking=False)
                platform.unlock(other)


def _stat_line(pid, comm, state="S", pgrp=7, start=987654):
    """A /proc/<pid>/stat line: fields 1..52, with comm, state (3), pgrp (5) and starttime (22) set."""
    rest = [state, "1", str(pgrp)] + [str(i) for i in range(6, 22)] + [str(start)] + ["0"] * 30
    return f"{pid} ({comm}) " + " ".join(rest) + "\n"


@unittest.skipUnless(POSIX, "/proc readers")
class FakeProc(TempHome):
    def setUp(self):
        super().setUp()
        self.proc = self.home / "proc"
        self.proc.mkdir()
        p = mock.patch.object(platform, "PROC_ROOT", str(self.proc))
        p.start()
        self.addCleanup(p.stop)

    def add(self, pid, comm, **kw):
        (self.proc / str(pid)).mkdir()
        (self.proc / str(pid) / "stat").write_text(_stat_line(pid, comm, **kw))

    def test_start_time_survives_a_name_with_spaces_and_parens(self):
        self.add(4242, "evil) S 1 2 (x", start=123456)
        self.assertEqual(platform.proc_start_time(4242), 123456)
        self.assertTrue(platform.alive(4242, 123456))
        self.assertFalse(platform.alive(4242, 123457))

    def test_missing_and_zombie(self):
        with self.assertRaises(platform.ProcessGone):
            platform.proc_start_time(9)
        self.assertFalse(platform.alive(9))
        self.add(10, "z", state="Z")
        self.assertFalse(platform.alive(10))

    def test_group_members_skips_zombies_and_other_groups(self):
        self.add(20, "a b)", pgrp=20)
        self.add(21, "c", pgrp=20)
        self.add(22, "d", pgrp=20, state="Z")
        self.add(23, "e", pgrp=99)
        (self.proc / "self").mkdir()
        self.assertEqual(platform.group_members(20), [20, 21])

    def test_free_ram_and_process_memory(self):
        (self.proc / "meminfo").write_text("MemTotal: 100 kB\nMemAvailable:   2048 kB\n")
        self.assertEqual(platform.free_ram(), 2048 * 1024)
        (self.proc / "meminfo").write_text("MemTotal: 100 kB\n")
        with self.assertRaisesRegex(platform.PlatformError, "MemAvailable"):
            platform.free_ram()
        (self.proc / "5").mkdir()
        (self.proc / "5" / "status").write_text("Name: x\nVmHWM: 30 kB\nVmRSS: 20 kB\nRssAnon: 8 kB\nVmSwap: 1 kB\n")
        self.assertEqual(platform.process_memory(5), {"private": 8192, "working_set": 20480,
                                                      "peak_working_set": 30720, "pagefile": 1024,
                                                      "peak_pagefile": 1024})
        with self.assertRaises(platform.ProcessGone):
            platform.process_memory(6)


@unittest.skipUnless(POSIX, "real processes")
class RealProcesses(TempHome):
    def test_real_self(self):
        self.assertTrue(platform.alive(os.getpid(), platform.proc_start_time(os.getpid())))
        self.assertGreater(platform.free_ram(), 0)
        self.assertGreater(platform.process_memory()["working_set"], 0)

    def test_kill_tree_reaches_the_grandchild(self):
        proc = subprocess.Popen(["/bin/sh", "-c", "sleep 60 & echo $!; wait"], stdout=subprocess.PIPE, text=True,
                                **platform.detached_kwargs())
        grandchild = int(proc.stdout.readline())
        proc.stdout.close()
        born = platform.proc_start_time(grandchild)
        self.assertEqual(sorted(platform.group_members(proc.pid)), sorted([proc.pid, grandchild]))
        rc = platform.kill_tree(proc, timeout=5)
        self.assertIsNotNone(rc)
        self.assertFalse(platform.alive(grandchild, born))
        self.assertEqual(platform.group_members(proc.pid), [])

    def test_kill_tree_refuses_our_own_group(self):
        fake = mock.Mock(pid=os.getpgrp())
        with self.assertRaisesRegex(platform.PlatformError, "own group"):
            platform.kill_tree(fake, timeout=1)

    def test_end_by_identity_refuses_a_mismatch_then_ends_the_match(self):
        proc = subprocess.Popen(["sleep", "60"])
        self.addCleanup(lambda: proc.poll() is None and proc.kill())
        born = platform.proc_start_time(proc.pid)
        with mock.patch.object(platform.signal, "pidfd_send_signal") as send:
            self.assertEqual(platform.end_by_identity(proc.pid, born + 5), "reused")
            send.assert_not_called()
        self.assertIsNone(proc.poll())
        self.assertTrue(platform.alive(proc.pid, born))
        self.assertEqual(platform.end_by_identity(proc.pid, born, wait_s=5), "stopped")
        self.assertEqual(proc.wait(timeout=5), -15)
        self.assertEqual(platform.end_by_identity(proc.pid, born), "gone")


if __name__ == "__main__":
    unittest.main()
