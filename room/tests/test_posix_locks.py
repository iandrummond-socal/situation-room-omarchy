"""Task 2.3 (Linux port): the msvcrt locks became platform.lock with the mode each had, and each still excludes ANOTHER
process on POSIX (fcntl.flock). A second interpreter holds the lock file; the module under test must then refuse or wait by
name, never proceed. Also: registry.default_home refuses an unset HOME by name.

    registry._locked        LK_LOCK  -> blocking, 10 s       (waits, then LockTimeout, an OSError as msvcrt's was)
    scaffold._locked        LK_LOCK  -> blocking, 10 s
    telegram_route.locked   LK_LOCK  -> blocking, 10 s
    telegram_route.PollLock LK_NBLCK -> non-blocking          (try_acquire -> False at once)
    canon_decls.Decls.locked LK_NBLCK in its own 10 s retry    (DeclError naming the lock file)
    keystore._locked        LK_LOCK  -> blocking, 10 s       (RoomError 503)
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

POSIX = sys.platform != "win32"
_BOOT_HOME = None

HOLDER = ("import fcntl, sys, time\n"
          "f = open(sys.argv[1], 'a+b'); fcntl.flock(f.fileno(), fcntl.LOCK_EX)\n"
          "print('held', flush=True); time.sleep(30)\n")


def setUpModule():
    """As test_secret_modes: a throwaway ROOM_HOME for room.config's import-time read, only if nothing imported it yet."""
    global _BOOT_HOME
    if not POSIX or "room.config" in sys.modules:
        return
    _BOOT_HOME = tempfile.mkdtemp(prefix="posix-locks-boot-")
    with mock.patch.dict(os.environ, {"ROOM_HOME": _BOOT_HOME}):
        import room.config  # noqa: F401


def tearDownModule():
    if _BOOT_HOME:
        shutil.rmtree(_BOOT_HOME, ignore_errors=True)


@unittest.skipUnless(POSIX, "fcntl.flock is the POSIX branch; Windows keeps msvcrt (test_canon_decls covers it there)")
class HeldElsewhere(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = pathlib.Path(tmp.name)

    def hold(self, path):
        """Start a process holding an exclusive flock on `path` until the test ends."""
        path.parent.mkdir(parents=True, exist_ok=True)
        proc = subprocess.Popen([sys.executable, "-c", HOLDER, str(path)], stdout=subprocess.PIPE, text=True)
        self.addCleanup(proc.stdout.close)
        self.addCleanup(proc.wait)
        self.addCleanup(proc.kill)
        self.assertEqual(proc.stdout.readline().strip(), "held")
        return proc

    def short_wait(self, seconds=0.3):
        """platform.lock's blocking deadline is its timeout_s; shrink time so a 10 s wait is seen to end without taking 10 s."""
        from room import platform
        real = platform.time.monotonic
        start = real()
        return mock.patch.object(platform.time, "monotonic", lambda: start + (real() - start) * (10 / seconds))

    def test_poll_lock_is_non_blocking_and_free_again_when_the_holder_dies(self):
        from room import telegram_route as route
        lock = route.PollLock(self.dir, "123")
        holder = self.hold(lock.path)
        began = time.monotonic()
        self.assertFalse(lock.try_acquire())
        self.assertLess(time.monotonic() - began, 1.0)
        self.assertFalse(lock.held)
        holder.kill()
        holder.wait()
        self.assertTrue(lock.try_acquire())
        self.assertTrue(lock.held)
        other = route.PollLock(self.dir, "123")
        self.assertFalse(other.try_acquire())          # a second handle in this process is refused too (flock is per open)
        lock.release()
        self.assertTrue(other.try_acquire())
        other.release()

    def test_blocking_locks_wait_then_raise_a_named_timeout(self):
        from room import platform, registry, scaffold, telegram_route as route
        cases = (("registry", lambda p: registry._locked(p), self.dir / "rooms.json", "rooms.json.lock"),
                 ("scaffold", lambda p: scaffold._locked(p), self.dir / "scaffold", "scaffold.lock"),
                 ("telegram", lambda p: route.locked(p), self.dir / "routes.lock", "routes.lock"))
        for name, ctx, path, lockfile in cases:
            with self.subTest(name):
                self.hold(self.dir / lockfile)
                with self.short_wait(), self.assertRaises(platform.LockTimeout) as caught:
                    with ctx(path):
                        self.fail(f"{name} entered a lock another process holds")
                self.assertIsInstance(caught.exception, OSError)
                self.assertIn("still locked", str(caught.exception))

    def test_a_blocking_lock_is_taken_once_the_holder_lets_go(self):
        from room import registry
        holder = self.hold(self.dir / "rooms.json.lock")
        timer = threading.Timer(0.3, holder.kill)
        timer.start()
        self.addCleanup(timer.cancel)
        began = time.monotonic()
        with registry._locked(self.dir / "rooms.json"):
            waited = time.monotonic() - began           # reached: the wait ended when the holder died
        self.assertGreater(waited, 0.2)
        self.assertLess(waited, 5)

    def test_decls_lock_is_refused_by_name_when_another_process_holds_it(self):
        from room import canon_decls
        decls = canon_decls.Decls(folder=self.dir / "machine", rooms_off=lambda path: [])
        self.hold(decls.lockfile)
        with mock.patch.object(canon_decls, "LOCK_WAIT_S", 0.3), self.assertRaises(canon_decls.DeclError) as caught:
            with decls.locked():
                self.fail("entered a held declarations lock")
        self.assertIn("canon_decls.lock is held by another process", str(caught.exception))

    def test_keystore_lock_is_a_named_503(self):
        from room import keystore
        from room.writes import RoomError
        store = self.dir / "keys"
        self.hold(store / ".lock")
        with mock.patch.object(keystore, "root", lambda: store), self.short_wait(), self.assertRaises(RoomError) as caught:
            with keystore._locked():
                self.fail("entered a held key-store lock")
        self.assertEqual(caught.exception.status, 503)
        self.assertIn("locked by another writer", caught.exception.detail)


@unittest.skipUnless(POSIX, "the HOME refusal is the POSIX branch; Windows keeps the LOCALAPPDATA refusal")
class DefaultHome(unittest.TestCase):
    def test_an_unset_home_is_refused_by_name(self):
        from room import registry
        for value in (None, ""):
            with self.subTest(home=value), mock.patch.dict(os.environ, {}, clear=False):
                os.environ.pop("HOME", None)
                if value is not None:
                    os.environ["HOME"] = value
                with self.assertRaisesRegex(registry.RegistryError, "HOME is not set"):
                    registry.default_home("alpha")

    def test_the_home_is_under_the_data_root(self):
        from room import platform, registry
        with tempfile.TemporaryDirectory() as tmp:
            home = os.path.realpath(tmp)
            env = {"HOME": home}
            with mock.patch.dict(os.environ, env):
                os.environ.pop("XDG_DATA_HOME", None)
                self.assertEqual(pathlib.Path(registry.default_home("alpha")),
                                 pathlib.Path(home) / ".local" / "share" / "tsar" / "rooms" / "alpha")
                self.assertEqual(registry.machine_path(), platform.data_root() / "machine" / "rooms.json")


if __name__ == "__main__":
    unittest.main()
