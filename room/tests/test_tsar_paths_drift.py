"""Plan Task 4.7, contract drift: `tsar paths --json` (crates/tsar/src/paths.rs) and room.platform must name the same six roots.

The Rust CLI renders the units, stages the app and runs the daemons; the engine finds its files through room.platform. If the two ever
disagree, tsar would set up one folder and the room would read another. The check runs the BUILT binary in a safe temp HOME (nothing
under the real ~/.local/share/tsar is read or written), once with every XDG variable unset and once with each set under that HOME, and
compares the six roots both sides define. tsar's three extra keys (app_root, config_root, units_dir; crates/tsar DECISIONS.md D12) have
no room.platform counterpart and are not compared.

    python -m unittest room.tests.test_tsar_paths_drift -v
"""
import json
import os
import pathlib
import subprocess
import tempfile
import unittest
from unittest import mock

from room import platform

WORKSPACE = pathlib.Path(__file__).resolve().parents[2]
TSAR = WORKSPACE / "target" / "debug" / "tsar"
SHARED = {"data_root": platform.data_root, "cache_root": platform.cache_root, "state_root": platform.state_root,
          "frame_state_root": platform.frame_state_root, "runtime_dir": platform.runtime_dir, "product_root": platform.product_root}
EXTRA = {"app_root", "config_root", "units_dir"}
XDG = ("XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR")


@unittest.skipIf(platform.IS_WINDOWS, "tsar is the Linux port's CLI; Windows keeps the Scheduler scripts")
@unittest.skipUnless(TSAR.is_file() and os.access(TSAR, os.X_OK),
                     f"tsar is not built at {TSAR}: run `cargo build -p tsar` in the workspace first")
class TsarPathsDrift(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="tsar-drift-")
        self.addCleanup(tmp.cleanup)
        self.home = pathlib.Path(os.path.realpath(tmp.name))

    def env(self, xdg):
        """The process environment for one case: HOME is the temp folder, every XDG variable is the case's or unset."""
        env = {k: v for k, v in os.environ.items() if k not in XDG}
        env.update(HOME=str(self.home), **xdg)
        return env

    def tsar_paths(self, env):
        done = subprocess.run([str(TSAR), "paths", "--json"], env=env, capture_output=True, text=True, timeout=30,
                              stdin=subprocess.DEVNULL, check=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)

    def python_paths(self, env):
        with mock.patch.dict(os.environ, env, clear=True):
            return {key: str(root()) for key, root in SHARED.items()}

    def check(self, xdg):
        env = self.env(xdg)
        rust, python = self.tsar_paths(env), self.python_paths(env)
        self.assertEqual(set(rust) - EXTRA, set(SHARED), "tsar paths --json names other roots than room.platform")
        self.assertEqual({key: rust[key] for key in SHARED}, python)
        for key, value in python.items():                     # the case is safe: every root is under the temp HOME
            self.assertTrue(value.startswith(str(self.home) + os.sep), f"{key} = {value} is outside the temp HOME")
        return python

    def test_the_defaults_with_every_xdg_variable_unset(self):
        got = self.check({})
        self.assertEqual(got["data_root"], str(self.home / ".local" / "share" / "tsar"))
        self.assertEqual(got["runtime_dir"], str(self.home / ".local" / "state" / "tsar" / "run"))

    def test_every_xdg_variable_set_under_the_home(self):
        xdg = {name: str(self.home / name.lower()) for name in XDG}
        for folder in xdg.values():
            os.makedirs(folder, mode=0o700)
        got = self.check(xdg)
        self.assertEqual(got["cache_root"], str(self.home / "xdg_cache_home" / "tsar"))
        self.assertEqual(got["runtime_dir"], str(self.home / "xdg_runtime_dir" / "tsar"))

    def test_a_relative_xdg_value_is_ignored_on_both_sides(self):
        got = self.check({name: "relative/dir" for name in XDG})
        self.assertEqual(got["state_root"], str(self.home / ".local" / "state" / "tsar"))


if __name__ == "__main__":
    unittest.main()
