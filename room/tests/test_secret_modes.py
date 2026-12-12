"""Task 2.3 (Linux port): every secret writer leaves its files 0600 and its folders 0700, under a umask that would otherwise
make them 0644 and 0755.

The writers: the deploy-key store (keystore: the store, each key folder, the private key, meta.json, known_hosts), the
switchboard's credentials (switchboard_creds: the secret folder, its room/ and deliver/ folders, every token, and the room's
own copies), and the room's browser token (runtime.load_or_make_token). Each runs for real against a scratch HOME with the
XDG variables removed; only the external programs (ssh-keygen, gh) are stand-ins, and the stand-in writes its files 0644 on
purpose so the module's own tightening is what the test sees.

POSIX only: on Windows the modes are advisory and the ACL trim (icacls) is upstream's own, proven by test_keystore.
"""
import os
import pathlib
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

POSIX = sys.platform != "win32"
_XDG = ("XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR")
_BOOT_HOME = None


def setUpModule():
    """room.config resolves the room's home at import; give it a throwaway ROOM_HOME only if nothing imported it yet, so this
    module never reads (or needs) the machine registry. The env is restored at once; config keeps the value it read."""
    global _BOOT_HOME
    if not POSIX or "room.config" in sys.modules:
        return
    _BOOT_HOME = tempfile.mkdtemp(prefix="secret-modes-boot-")
    with mock.patch.dict(os.environ, {"ROOM_HOME": _BOOT_HOME}):
        import room.config  # noqa: F401


def tearDownModule():
    if _BOOT_HOME:
        shutil.rmtree(_BOOT_HOME, ignore_errors=True)


def mode(path):
    return stat.S_IMODE(os.lstat(path).st_mode)


@unittest.skipUnless(POSIX, "file modes are POSIX; Windows uses the ACL trim")
class SecretModes(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = pathlib.Path(os.path.realpath(tmp.name)) / "owner"
        self.home.mkdir(mode=0o755)
        env = mock.patch.dict(os.environ, {"HOME": str(self.home)})
        env.start()
        self.addCleanup(env.stop)
        for name in _XDG:
            os.environ.pop(name, None)              # restored by patch.dict's stop
        old = os.umask(0o022)
        self.addCleanup(os.umask, old)

    def assertPrivateFile(self, path):
        self.assertTrue(stat.S_ISREG(os.lstat(path).st_mode), f"{path} is not a regular file")
        self.assertEqual(oct(mode(path)), oct(0o600), f"{path}")

    def assertPrivateDir(self, path):
        self.assertTrue(stat.S_ISDIR(os.lstat(path).st_mode), f"{path} is not a folder")
        self.assertEqual(oct(mode(path)), oct(0o700), f"{path}")

    def test_the_umask_alone_would_leave_files_world_readable(self):
        """The control: without the writers' own care this umask gives 0644 files and 0755 folders."""
        plain = self.home / "plain"
        plain.mkdir()
        (plain / "f").write_text("x")
        self.assertEqual((mode(plain), mode(plain / "f")), (0o755, 0o644))

    # ---------------------------------------------------------------------------------------------------------- keystore

    def _keystore(self):
        from room import keystore, platform
        store = platform.data_root() / "keys"
        self.assertFalse(store.exists())

        def fake_run(argv, **kw):
            exe = os.path.basename(argv[0])
            if exe == "ssh-keygen" and "-l" not in argv:
                key = argv[argv.index("-f") + 1]
                for path, body in ((key, "PRIVATE-BYTES"), (key + ".pub", "ssh-ed25519 AAAAFAKE tsar:test\n")):
                    with open(path, "w") as f:
                        f.write(body)
                    os.chmod(path, 0o644)            # the worst a real tool could leave; the store must not keep it
                return subprocess.CompletedProcess(argv, 0, "", "")
            if exe == "ssh-keygen":
                return subprocess.CompletedProcess(argv, 0, "256 SHA256:FAKEPRINT tsar:test (ED25519)\n", "")
            if exe == "gh" and "meta" in argv:
                return subprocess.CompletedProcess(argv, 0, "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGITHUB\n", "")
            if exe == "git":
                return subprocess.CompletedProcess(argv, 0, "abc\tHEAD\n", "")
            raise AssertionError(f"unexpected program {argv}")

        for name, value in (("run", fake_run), ("fence_loaded", lambda: None), ("unfenced_peers", lambda: []),
                            ("root", lambda: store)):
            patch = mock.patch.object(keystore, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        return keystore, store

    def test_the_key_store_its_key_folder_and_every_file_it_writes_are_private(self):
        keystore, store = self._keystore()
        view = keystore.add("o", "r")
        self.assertEqual(view["status"], "unregistered")
        self.assertPrivateDir(store)
        self.assertPrivateDir(store / "o__r")
        self.assertPrivateFile(store / "o__r" / "key")
        self.assertPrivateFile(store / "o__r" / "meta.json")
        keystore.verify("o__r")                      # pins known_hosts and rewrites meta.json
        self.assertPrivateFile(store / "known_hosts")
        self.assertPrivateFile(store / "o__r" / "meta.json")
        self.assertPrivateDir(store)

    def test_a_store_folder_left_wide_open_is_closed_again_on_the_next_write(self):
        keystore, store = self._keystore()
        store.mkdir(parents=True)
        os.chmod(store, 0o755)
        keystore.add("o", "r")
        self.assertPrivateDir(store)

    def test_the_keystore_child_env_is_the_platform_list_plus_gh_token_and_never_path_from_the_caller(self):
        from room import keystore, platform
        self.assertIn("GH_TOKEN", keystore.CHILD_ENV)
        self.assertNotIn("GH_HOST", keystore.CHILD_ENV)
        self.assertEqual(set(keystore.CHILD_ENV) - {"GH_TOKEN"}, set(platform.child_env_keys()) - {"PATH"})
        with mock.patch.dict(os.environ, {"PATH": "/evil/bin", "GH_TOKEN": "t", "GH_HOST": "evil.example"}):
            env = keystore._child_env()
        self.assertEqual(env["PATH"], keystore.CHILD_PATH)
        self.assertNotIn("/evil/bin", env["PATH"])
        self.assertEqual(env["GH_TOKEN"], "t")
        self.assertNotIn("GH_HOST", env)

    # ---------------------------------------------------------------------------------------------- switchboard credentials

    def test_every_switchboard_token_and_secret_folder_is_private(self):
        from room import platform, switchboard_creds as creds
        secret = platform.data_root() / "switchboard_secret"
        room_home = self.home / "rooms" / "alpha"
        room_home.mkdir(parents=True)
        store = creds.Store(root=secret, registered=lambda: {"alpha"}, homes=lambda room_id: str(room_home))
        store.issue_room("alpha")
        store.issue_deliver("alpha")
        for folder in (platform.data_root(), secret, secret / creds.ROOM_DIR, secret / creds.DELIVER_DIR,
                       room_home / "state"):
            self.assertPrivateDir(folder)
        for path in (secret / creds.ROOM_DIR / "alpha.token", secret / creds.DELIVER_DIR / "alpha.token",
                     room_home.joinpath(*creds.ROOM_COPY), room_home.joinpath(*creds.DELIVER_COPY)):
            self.assertPrivateFile(path)
        self.assertEqual(store.room(creds.read_token(room_home.joinpath(*creds.ROOM_COPY))), "alpha")

    def test_an_existing_state_folder_is_left_as_it_was_and_the_token_in_it_is_still_private(self):
        from room import switchboard_creds as creds
        secret = self.home / "secret"
        room_home = self.home / "rooms" / "alpha"
        (room_home / "state").mkdir(parents=True)
        os.chmod(room_home / "state", 0o750)
        store = creds.Store(root=secret, registered=lambda: {"alpha"}, homes=lambda room_id: str(room_home))
        store.issue_room("alpha")
        self.assertEqual(mode(room_home / "state"), 0o750)   # the room's own folder: not this writer's to re-mode
        self.assertPrivateFile(room_home.joinpath(*creds.ROOM_COPY))
        self.assertPrivateDir(secret)

    # --------------------------------------------------------------------------------------------------- the room token

    def test_the_room_browser_token_is_private_on_first_boot_and_on_every_rewrite(self):
        from room import runtime
        state = self.home / "roomhome" / "state"
        path = state / "room.token"
        token, note = runtime.load_or_make_token(path)
        self.assertIn("rotated", note)
        self.assertPrivateDir(state)
        self.assertPrivateFile(path)
        self.assertEqual(path.read_text(encoding="utf-8"), token)
        path.write_text("not a token")               # a damaged file is replaced, never trusted
        os.chmod(path, 0o644)
        again, note = runtime.load_or_make_token(path)
        self.assertIn("regenerated", note)
        self.assertNotEqual(again, token)
        self.assertPrivateFile(path)
        same, note = runtime.load_or_make_token(path)
        self.assertEqual((same, note.split()[0]), (again, "reused"))


if __name__ == "__main__":
    unittest.main()
