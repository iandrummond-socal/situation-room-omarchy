"""room.install and room.init on POSIX (port Task 2.7): a version staged from a temp product clone, no csc, no exe, no .vbs,
and current.txt, python.txt and path.txt written for `tsar launch`; init's refusals naming HOME/XDG and tsar-frame."""
import contextlib
import io
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from room import codeboard_language_catalog as catalog
from room import install, platform as room_platform
from room.tests import test_posix_runtime_cache as posix_cache
from tools import codeboard_build

FILES = {"room/a.py": "print('a')\n", "room/launcher_src/TsarLaunch.cs": "class X {}\n",
         "room/canon_stdio_launch.py": "# forwarder\n", "web/x.js": "x\n", "pushbroker/p.py": "p\n",
         "canon/project/c.md": "c\n", "_scratch/skip.txt": "no\n"}
PAYLOAD = {"room/a.py", "room/launcher_src/TsarLaunch.cs", "room/canon_stdio_launch.py", "web/x.js", "pushbroker/p.py",
           "canon/project/c.md"}


def git(repo, *args):
    done = subprocess.run(["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t", *args],
                          capture_output=True, text=True, check=True)
    return done.stdout.strip()


@contextlib.contextmanager
def scratch_home(home, **xdg):
    """HOME at `home`, every XDG variable unset unless given: the member's real XDG folders are never touched."""
    env = {key: value for key, value in os.environ.items() if not key.startswith("XDG_")}
    env.update(HOME=str(home), **xdg)
    with mock.patch.dict(os.environ, env, clear=True):
        yield


@unittest.skipIf(sys.platform == "win32", "the POSIX install branch")
class PosixInstall(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = pathlib.Path(tmp.name).resolve()
        home = scratch_home(self.home)
        home.__enter__()
        self.addCleanup(home.__exit__, None, None, None)
        self.repo = room_platform.product_root()                     # $HOME/.local/share/tsar/src: the product clone
        self.repo.mkdir(parents=True)
        git(self.repo, "init", "-q", "-b", "main")
        self.first = self.commit(FILES)

    def commit(self, files):
        for name, text in files.items():
            path = self.repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "--allow-empty", "-m", "c")
        return git(self.repo, "rev-parse", "HEAD")

    def test_the_layout_is_under_xdg_data_and_cache(self):
        self.assertEqual(install.default_root(), self.home / ".local/share/tsar/app")
        self.assertEqual(install.default_cache(), self.home / ".cache/tsar/codeboard-runtime")
        self.assertEqual(install.default_repo(), self.home / ".local/share/tsar/src")

    def test_stages_the_product_clone_and_writes_the_three_launch_files_and_no_windows_launcher(self):
        with mock.patch.object(install, "_csc", side_effect=AssertionError("csc must not be looked for on POSIX")):
            out = install.install()                                    # every default: the product clone, the XDG root
        root = install.default_root()
        self.assertEqual((out["action"], out["sha"], out["current"]), ("installed", self.first, {"ref": self.first, "error": None}))
        self.assertEqual(install._files(root / self.first), PAYLOAD | {"INSTALLED_REF"})
        self.assertEqual({p.name for p in root.iterdir()}, {self.first, "current.txt", "python.txt", "path.txt", "canon_stdio.py"})
        self.assertEqual((root / "current.txt").read_text(encoding="ascii"), self.first + "\n")
        self.assertEqual((root / "python.txt").read_text(encoding="ascii"), sys.executable + "\n")
        self.assertEqual(install.read_python(root), sys.executable)
        folders = (root / "path.txt").read_text(encoding="ascii").rstrip("\n").split(";")
        self.assertEqual(folders[0], os.path.dirname(os.path.abspath(sys.executable)))
        self.assertIn(os.path.dirname(os.path.abspath(shutil.which("git"))), folders)
        self.assertTrue(all(os.path.isabs(folder) and os.path.isdir(folder) for folder in folders))
        self.assertEqual((root / "canon_stdio.py").read_text(), "# forwarder\n")
        self.assertEqual(list(root.glob("*.exe")) + list(root.glob("*.vbs")) + list(root.glob(".*")), [])

    def test_reselecting_an_installed_version_changes_only_the_pointer(self):
        install.install()
        second = self.commit({"room/a.py": "print('b')\n"})
        self.assertEqual(install.install()["current"]["ref"], second)
        out = install.install(self.first)
        self.assertEqual((out["action"], out["current"]["ref"]), ("selected existing version", self.first))
        self.assertTrue((install.default_root() / second / "INSTALLED_REF").is_file())

    def test_a_commit_off_main_installs_nothing(self):
        git(self.repo, "checkout", "-q", "-b", "side")
        side = self.commit({"room/a.py": "side\n"})
        with self.assertRaisesRegex(install.InstallError, "is not on main"):
            install.install(side)
        self.assertFalse(install.default_root().exists())

    def test_git_off_path_is_refused_before_anything_is_written(self):
        with mock.patch.object(install.shutil, "which", return_value=None):
            with self.assertRaisesRegex(install.InstallError, "git is not on PATH, so path.txt cannot name it"):
                install.install()
        self.assertFalse(install.default_root().exists())

    def test_windows_task_acts_are_refused_by_name(self):
        with self.assertRaisesRegex(install.InstallError, "Steward is a Windows scheduled task"):
            install.install(steward=object())
        with self.assertRaisesRegex(install.InstallError, "--restart hands activation to a Windows restart task"):
            install.activate("room-1")
        for flag in ("--start-host", "--force-host"):
            with contextlib.redirect_stderr(io.StringIO()) as said, self.assertRaises(SystemExit):
                install.main([flag])
            self.assertIn("drive Windows scheduled tasks", said.getvalue())

    def test_a_reinstall_keeps_the_folders_setup_merged_into_path_txt_after_its_own(self):
        """D10: `tsar setup` appends the claude/codex wrapper folders and ~/.local/bin; an install it did not run keeps them."""
        install.install()
        root = install.default_root()
        own = (root / "path.txt").read_text(encoding="ascii").rstrip("\n")
        wrappers, local_bin = self.home / "mise" / "shims", self.home / ".local" / "bin"
        wrappers.mkdir(parents=True)
        local_bin.mkdir(parents=True)
        gone = self.home / "gone"
        (root / "path.txt").write_text(f"{own};{wrappers};relative;{gone};{self.home}/has%percent;{local_bin}\n", encoding="ascii")
        self.commit({"room/a.py": "print('c')\n"})
        install.install()
        self.assertEqual((root / "path.txt").read_text(encoding="ascii"), f"{own};{wrappers};{local_bin}\n")
        self.assertEqual(install.keep_extra_folders(own, f"{wrappers};{own}"), f"{own};{wrappers}")       # install's own stay first, once
        self.assertEqual(install.keep_extra_folders(own, ""), own)

    def test_a_home_outside_the_fence_is_refused_by_name(self):
        with scratch_home("relative/home"):
            with self.assertRaisesRegex(install.InstallError, "no place to install: HOME is 'relative/home'"):
                install.default_root()

    def test_the_cli_installs_and_reports(self):
        with contextlib.redirect_stdout(io.StringIO()) as said:
            self.assertEqual(install.main([]), 0)
        self.assertEqual(json.loads(said.getvalue())["current"]["ref"], self.first)

    def test_a_commit_shipping_the_semantic_worker_gets_the_linux_node_from_the_xdg_cache(self):
        stand_in = posix_cache.PosixRuntime()
        stand_in.setUp()
        self.addCleanup(stand_in.doCleanups)
        stand_in.prepare()
        self.commit({"codeboard/src/a.ts": "1\n", "codeboard/runtime-manifest.json": json.dumps(stand_in.manifest),
                     "codeboard/THIRD_PARTY_NOTICES.md": "n\n", "codeboard-runtime/semantic/worker.mjs": "worker\n"})
        with mock.patch.object(codeboard_build, "REPO", self.repo):
            codeboard_build.stamp(install.SEMANTIC, git(self.repo, "rev-parse", "HEAD:codeboard"))
        sha = self.commit({})
        shutil.copytree(stand_in.cache, install.default_cache())
        with mock.patch.object(catalog.host, "machine", return_value="x86_64"):
            out = install.install()
            self.assertEqual((out["action"], out["current"]["ref"], "stale_bundle" in out), ("installed", sha, False), out)
            runtime = install.default_root() / sha / "codeboard-runtime"
            self.assertEqual((runtime / "node/bin/node").read_bytes(), b"node-elf")
            self.assertEqual((runtime / "node/bin/node").stat().st_mode & 0o777, 0o755)
            self.assertFalse((runtime / "node/node.exe").exists())
            (runtime / "node/bin/node").write_bytes(b"swapped")
            install.install(self.first)
            with self.assertRaisesRegex(install.InstallError, "staged file changed: node/bin/node"):
                install.install(sha)


@unittest.skipIf(sys.platform == "win32", "the POSIX init branch")
class PosixInit(unittest.TestCase):
    def setUp(self):
        from room import init
        self.init = init
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = pathlib.Path(tmp.name).resolve()

    def test_the_machine_home_is_xdg_data_and_a_bad_home_is_named(self):
        with scratch_home(self.home):
            self.assertEqual(self.init._local(), self.home / ".local/share/tsar")
        with scratch_home(self.home, XDG_DATA_HOME=str(self.home / "data")):
            self.assertEqual(self.init._local(), self.home / "data/tsar")
        with scratch_home(self.home, XDG_DATA_HOME="/elsewhere"):
            with self.assertRaisesRegex(self.init.InitError, "check: no machine home: data_root resolves to /elsewhere/tsar, "
                                                             "which is outside HOME"):
                self.init._local()
        with scratch_home(""):
            with self.assertRaisesRegex(self.init.InitError, "HOME is ''.*XDG_DATA_HOME"):
                self.init._local()

    def test_the_product_clone_needs_tsar_frame_on_path_not_the_windows_frame_files(self):
        clone = self.home / "clone"
        clone.mkdir()
        with scratch_home(self.home), mock.patch.object(self.init.shutil, "which", return_value=None):
            with self.assertRaisesRegex(self.init.InitError, "check: tsar-frame is not on PATH"):
                self.init._product_root(str(clone))
        with scratch_home(self.home), mock.patch.object(self.init.shutil, "which", return_value="/usr/bin/tsar-frame"):
            self.assertEqual(pathlib.Path(self.init._product_root(str(clone))), clone)   # no frame/run.cmd needed

    def test_the_command_line_help_runs(self):
        with scratch_home(self.home):
            done = subprocess.run([sys.executable, "-m", "room.init", "--help"], capture_output=True, text=True,
                                  cwd=pathlib.Path(__file__).resolve().parents[2], timeout=60, check=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("--product-root", done.stdout)


if __name__ == "__main__":
    unittest.main()
