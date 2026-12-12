"""Task 2.4 invariant sweep: the path fence in POSIX mode, for TOOL paths (Read, Write, Edit...: kind read/write).

Every protected root (keys, switchboard_secret, machine, rooms/steward, app, the room token) x every spelling (plain,
`..` traversal, a symlink inside the chair workspace pointing at it, a symlink then `..`, `~`, `$HOME`, `//`) must come
back `secret` from room.resolve, which the rules deny for every role. Negative controls (a path in the chair workspace,
a link that stays in it, a look-alike name, a case-different name) must NOT be secret, so a blanket deny cannot pass.

The fixture is a scratch HOME with every XDG variable set explicitly. room.config and room.registry import Windows-only
modules until their CP2 owners land; when they do not import, minimal stand-ins are installed for them (only the names
resolve.py reads), and the real room.resolve, room.service and room.platform are what is tested.
"""
import importlib
import os
import pathlib
import shutil
import sys
import tempfile
import types
import unittest
from unittest import mock


def _load_resolve():
    """The real room.resolve, with stand-ins for room.config / room.registry only if those cannot import here."""
    try:
        return importlib.import_module("room.resolve")
    except Exception:           # ImportError (msvcrt) before 2.x lands; RegistryError (no machine registry) after
        pass
    for name in ("room.resolve", "room.service", "room.config"):
        sys.modules.pop(name, None)
    config = types.ModuleType("room.config")
    config.PROJECTS_ROOT_CFG = None
    config.PROJECT_DIR = pathlib.Path("/nonexistent/project")
    config.STATE = pathlib.Path("/nonexistent/state")
    config.CHAIRS_ROOT = pathlib.Path("/nonexistent/chairs")
    sys.modules["room.config"] = config
    import room
    room.config = config
    try:
        importlib.import_module("room.registry")
        return importlib.import_module("room.resolve")
    except ImportError:
        sys.modules.pop("room.registry", None)
    registry = types.ModuleType("room.registry")

    class RegistryError(Exception):
        pass

    registry.RegistryError = RegistryError
    registry.homes = lambda path=None: []
    registry.PATH = pathlib.Path("/nonexistent/rooms.json")
    registry.default_home = lambda room_id: "/nonexistent"
    registry.tag_of = lambda row: "tag"
    registry.get = lambda room_id, path=None: None
    sys.modules["room.registry"] = registry
    room.registry = registry
    return importlib.import_module("room.resolve")


resolve = _load_resolve()
from room import platform  # noqa: E402

# (name, path under the data root of the protected root, the file inside it a call would reach)
PROTECTED = (
    ("keys", "keys", "keys/owner__repo"),
    ("switchboard_secret", "switchboard_secret", "switchboard_secret/token.json"),
    ("machine", "machine", "machine/rooms.json"),
    ("rooms/steward", "rooms/steward/state", "rooms/steward/state/room.token"),   # the home itself: see below
    ("app", "app", "app/python.txt"),
    ("room token", "rooms/tsar/state", "rooms/tsar/state/room.token"),
)


class PosixFenceFixture(unittest.TestCase):
    """A scratch HOME: $XDG_DATA_HOME/tsar holding every protected root, a projects tree with the chair's workspace, and
    the room's own state/chairs under rooms/tsar. Every XDG variable is set explicitly, HOME too."""

    def setUp(self):
        if platform.IS_WINDOWS:
            self.skipTest("POSIX mode only; Windows keeps upstream's fence and its own tests")
        self.home = pathlib.Path(tempfile.mkdtemp(prefix="tsar-fence-")).resolve()
        self.addCleanup(shutil.rmtree, self.home, True)
        env = {"HOME": str(self.home),
               "XDG_DATA_HOME": str(self.home / ".local" / "share"),
               "XDG_CONFIG_HOME": str(self.home / ".config"),
               "XDG_CACHE_HOME": str(self.home / ".cache"),
               "XDG_STATE_HOME": str(self.home / ".local" / "state")}
        patcher = mock.patch.dict(os.environ, env)
        patcher.start()
        self.addCleanup(patcher.stop)
        os.environ.pop("XDG_RUNTIME_DIR", None)
        os.environ.pop("ROOM_PROJECTS_ROOT", None)
        self.data = platform.data_root()
        self.assertEqual(self.data, self.home / ".local" / "share" / "tsar")
        for _, _, leaf in PROTECTED:
            f = self.data / leaf
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text("secret\n")
        (self.data / "steward").mkdir()
        (self.data / "steward" / "settings.json").write_text("{}")         # not a secret: every room reads it
        self.projects = self.home / "projects"
        self.ws = self.projects / "app"
        (self.ws / "src").mkdir(parents=True)
        (self.ws / "src" / "main.py").write_text("print(1)\n")
        self.state = self.data / "rooms" / "tsar" / "state"
        self.chairs = self.data / "rooms" / "tsar" / "chairs"
        (self.chairs / "alice" / "work").mkdir(parents=True)
        for name, root, _ in PROTECTED:
            os.symlink(self.data / root, self.ws / ("link_" + name.replace("/", "_").replace(" ", "_")))
        os.symlink(self.ws / "src", self.ws / "link_inside")             # a link that stays in the workspace
        for target, value in ((resolve.config, {"STATE": self.state, "CHAIRS_ROOT": self.chairs}),):
            for k, v in value.items():
                p = mock.patch.object(target, k, v)
                p.start()
                self.addCleanup(p.stop)
        p = mock.patch.object(resolve.registry, "homes", lambda path=None: [])
        p.start()
        self.addCleanup(p.stop)

    def roots(self):
        return resolve.Roots(str(self.ws), state=str(self.state), chairs=str(self.chairs), projects=str(self.projects))

    def link(self, name):
        return self.ws / ("link_" + name.replace("/", "_").replace(" ", "_"))

    def spellings(self, name, root, leaf):
        """Every way a tool path can name the protected file: (label, path)."""
        target = self.data / leaf
        rel_home = target.relative_to(self.home)
        inner = pathlib.Path(leaf).relative_to(root)
        return (
            ("plain", str(target)),
            ("dotdot", f"{self.ws}/../../{rel_home}"),
            ("dotdot from src", f"{self.ws}/src/../nothing/../../../{rel_home}"),
            ("symlink in workspace", f"{self.link(name)}/{inner}"),
            ("symlink then dotdot", f"{self.link('machine')}/../{leaf}"),
            ("tilde", f"~/{rel_home}"),
            ("$HOME", f"$HOME/{rel_home}"),
            ("${HOME}", "${HOME}/" + str(rel_home)),
            ("double slash", "/" + str(target)),
            ("dir itself", str(self.data / root)),
        )


class ToolPathSweep(PosixFenceFixture):

    def test_every_protected_root_every_spelling_is_secret(self):
        roots = self.roots()
        for kind in ("read", "write"):
            for name, root, leaf in PROTECTED:
                for label, path in self.spellings(name, root, leaf):
                    with self.subTest(kind=kind, root=name, spelling=label, path=path):
                        res = resolve.resolve(kind, [path], None, str(self.ws), str(self.ws), roots=roots)
                        self.assertEqual(res["verdict"], "secret", res["judged"])

    def test_room_homes_hold_secrets(self):
        """A room home (the Steward's, this room's) is not itself a secret (upstream: its state/ and chair files are), but
        it is never in the tree: it is judged `outside, holds a room secret`, so a recursive read or a glob of it hides."""
        for home in (self.data / "rooms" / "steward", self.data / "rooms" / "tsar"):
            with self.subTest(home=str(home)):
                res = resolve.resolve("read", [str(home)], None, str(self.ws), str(self.ws), roots=self.roots())
                self.assertEqual(res["judged"][0][2], resolve.HOLDS_SECRET)
                res = resolve.resolve("read", [str(home) + "/*"], None, str(self.ws), str(self.ws), roots=self.roots())
                self.assertEqual(res["verdict"], "hidden", res["judged"])

    def test_symlinked_file_in_workspace_is_secret(self):
        for name, _, leaf in PROTECTED:
            link = self.ws / ("file_" + name.replace("/", "_").replace(" ", "_"))
            os.symlink(self.data / leaf, link)
            with self.subTest(root=name):
                res = resolve.resolve("read", [str(link)], None, str(self.ws), str(self.ws), roots=self.roots())
                self.assertEqual(res["verdict"], "secret", res["judged"])

    def test_protected_roots_come_from_platform_with_realpath(self):
        """A data root reached through a link is fenced at both ends: its written spelling and its realpath."""
        elsewhere = self.home / "elsewhere"
        shutil.move(str(self.data), str(elsewhere))
        os.symlink(elsewhere, self.data)
        keys = resolve.key_roots()
        self.assertIn(str(self.data / "keys"), keys)
        self.assertIn(str(elsewhere / "keys"), keys)
        for path in (str(elsewhere / "keys" / "owner__repo"), str(self.data / "keys" / "owner__repo")):
            with self.subTest(path=path):
                res = resolve.resolve("read", [path], None, str(self.ws), str(self.ws), roots=self.roots())
                self.assertEqual(res["verdict"], "secret", res["judged"])

    def test_home_unset_refuses_by_name(self):
        with mock.patch.dict(os.environ, {"HOME": ""}):
            res = resolve.resolve("read", [str(self.ws / "src" / "main.py")], None, str(self.ws), str(self.ws))
        self.assertEqual(res["verdict"], "secret")
        self.assertIn("cannot be placed", res["judged"][0][0])


class ToolPathControls(PosixFenceFixture):
    """Negative controls: a fence that denied everything would fail these."""

    def judge(self, path):
        return resolve.resolve("read", [path], None, str(self.ws), str(self.ws), roots=self.roots())

    def test_workspace_file_is_in_tree(self):
        for path in (str(self.ws / "src" / "main.py"), "src/main.py", f"{self.ws}/link_inside/main.py",
                     f"{self.ws}/src/../src/main.py"):
            with self.subTest(path=path):
                self.assertEqual(self.judge(path)["verdict"], "in_tree")

    def test_look_alikes_are_not_secret(self):
        for path in (str(self.home / ".local" / "share" / "tsarx" / "keys" / "k"),
                     str(self.home / ".local" / "share" / "TSAR" / "keys" / "k"),      # case-sensitive: another folder
                     str(self.data / "keysx"),
                     str(self.data / "steward" / "settings.json")):
                with self.subTest(path=path):
                    self.assertNotEqual(self.judge(path)["verdict"], "secret")

    def test_comparison_is_case_sensitive(self):
        self.assertEqual(resolve._canon("/A/B"), "/A/B")
        self.assertFalse(resolve.inside("/home/u/.local/share/TSAR/keys", "/home/u/.local/share/tsar/keys"))

    def test_backslash_is_a_name_character(self):
        self.assertEqual(resolve._canon("/a/b\\c"), "/a/b\\c")


class PosixModeShape(PosixFenceFixture):
    """The mode is chosen by platform.IS_WINDOWS, never by msys: no drive or MSYS translation on POSIX."""

    def test_no_drive_translation(self):
        self.assertTrue(resolve.POSIX)
        self.assertEqual(resolve.local_form("/c/x"), "/c/x")
        runs = [r[2] for r in resolve.path_runs("cat /c/x /home/u/y", msys=True)]
        self.assertEqual(runs, ["/c/x", "/home/u/y"])
        self.assertEqual([r[2] for r in resolve.path_runs("cat /home/u/y", msys=False)], ["/home/u/y"])

    def test_expansion(self):
        home = str(self.home)
        cases = {"~": home, "~/x": home + "/x", "$HOME/x": home + "/x", "${HOME}/x": home + "/x",
                 "$XDG_DATA_HOME/tsar": home + "/.local/share/tsar", "${XDG_STATE_HOME}/t": home + "/.local/state/t"}
        for token, want in cases.items():
            with self.subTest(token=token):
                self.assertEqual(resolve._expand(token), (want, []))
        for token in ("$home/x", "$HOMEX/x", "$(pwd)/x", "${HOME:-/tmp}/x", "$1/x", "$XDG_RUNTIME_DIR/x"):
            with self.subTest(token=token):
                self.assertTrue(resolve._expand(token)[1], token)

    def test_quoted_literal_tilde_is_judged_as_written_too(self):
        """bash reads "~/x" in quotes as the literal folder `~` in cwd: a link named `~` there is judged too."""
        os.symlink(self.data, self.ws / "~")
        res = resolve.resolve("shell", [], 'cat "~/keys/owner__repo"', str(self.ws), str(self.ws), roots=self.roots())
        self.assertEqual(res["verdict"], "secret", res["judged"])


if __name__ == "__main__":
    unittest.main()
