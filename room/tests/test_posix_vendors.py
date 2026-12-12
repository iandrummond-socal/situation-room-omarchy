"""Task 2.6 (Linux port): processes and vendors on POSIX.

A mise command wrapper is never pinned (its real file is the mise executable); a wrapper mise can resolve pins the real binary; the npm
launcher is followed to its native build. Codex's POSIX shell wrappers (`bash -lc`, `sh -c`) are unwrapped with POSIX quoting, so the
room judges the string the shell runs. The stream and app-server children start in their own session and close by their process group.
"""
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

from room import cli_path, pin_codex, platform

POSIX = unittest.skipIf(platform.IS_WINDOWS, "the POSIX branch")


def done(code, out="", err=""):
    return subprocess.CompletedProcess([], code, out, err)


class Tree(unittest.TestCase):
    """A scratch folder with a fake `mise` executable, a real binary, and symlinks between them."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = pathlib.Path(tmp.name)
        self.mise = self.file("usr/bin/mise", b"\x7fELF fake mise")
        self.real = self.file("installs/codex/0.164.0/codex", b"\x7fELF real codex")
        self.wrapper = self.dir / "command-wrappers" / "bin" / "codex"
        self.wrapper.parent.mkdir(parents=True)
        self.wrapper.symlink_to(self.mise)
        self.calls = []

    def file(self, rel, data):
        path = self.dir / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        path.chmod(0o755)
        return path

    def runner(self, answer=None, code=0, err=""):
        def run(argv, **kw):
            self.calls.append((argv, kw))
            if argv[1:] == ["which", "codex"]:
                return done(code, f"{answer}\n" if answer else "", err)
            raise AssertionError(argv)
        return run


@POSIX
class MiseIsNeverPinned(Tree):
    def test_a_mise_wrapper_mise_cannot_resolve_is_refused_by_name_and_nothing_is_written(self):
        config = self.dir / "config.json"
        config.write_text(json.dumps({"time_zone": "UTC"}) + "\n", encoding="utf-8")
        before = config.read_bytes()
        with self.assertRaisesRegex(pin_codex.PinCodexError, r"mise command wrapper .*`mise which codex` named no binary.*not currently active"):
            pin_codex.run(exe=str(self.wrapper), file=config,
                          runner=self.runner(code=1, err="mise ERROR codex is a mise bin however it is not currently active"))
        self.assertEqual(config.read_bytes(), before)
        self.assertEqual([argv for argv, _ in self.calls], [[str(self.mise), "which", "codex"]])     # nothing ran but mise's own answer

    def test_mise_naming_mise_again_is_refused(self):
        with self.assertRaisesRegex(pin_codex.PinCodexError, "is mise again"):
            pin_codex.real_exe(str(self.wrapper), self.runner(answer=str(self.wrapper)))

    def test_mise_naming_a_missing_file_is_refused(self):
        with self.assertRaisesRegex(pin_codex.PinCodexError, "no file is there"):
            pin_codex.real_exe(str(self.wrapper), self.runner(answer=str(self.dir / "gone" / "codex")))

    def test_the_mise_executable_itself_is_refused_too(self):
        with self.assertRaises(cli_path.MiseWrapperRefused):
            cli_path.refuse_mise(str(self.mise), "the codex to pin")
        with self.assertRaisesRegex(pin_codex.PinCodexError, "named no binary"):
            pin_codex.real_exe(str(self.mise), self.runner(code=1))

    def test_a_wrapper_mise_resolves_pins_the_real_binary_asked_from_home(self):
        link = self.dir / "installs" / "codex" / "latest"
        link.symlink_to(self.real.parent)
        got = pin_codex.real_exe(str(self.wrapper), self.runner(answer=str(link / "codex")))
        self.assertEqual(got, str(self.real))
        self.assertEqual(self.calls[0][1]["cwd"], os.path.expanduser("~"))

    def test_a_plain_symlink_chain_is_followed_without_asking_mise(self):
        link = self.dir / "bin" / "codex"
        link.parent.mkdir()
        link.symlink_to(self.real)
        self.assertEqual(pin_codex.real_exe(str(link), self.runner()), str(self.real))
        self.assertEqual(self.calls, [])

    def test_the_npm_launcher_is_followed_to_its_one_native_build(self):
        package, triple = cli_path.codex_npm_layout()
        pkg = self.dir / "lib" / "node_modules" / "@openai" / "codex"
        launcher = self.file(str((pkg / "bin" / "codex.js").relative_to(self.dir)), b"#!/usr/bin/env node\n")
        native = self.file(str((pkg / "node_modules" / "@openai" / package / "vendor" / triple / "codex" / "codex").relative_to(self.dir)),
                           b"\x7fELF native")
        self.assertEqual(pin_codex.real_exe(str(launcher), self.runner()), str(native))
        self.file(str((pkg / "vendor" / triple / "bin" / "codex").relative_to(self.dir)), b"\x7fELF another")
        with self.assertRaisesRegex(pin_codex.PinCodexError, "several native codex builds"):
            pin_codex.real_exe(str(launcher), self.runner())

    def test_a_script_outside_an_openai_package_is_refused(self):
        script = self.file("bin/codex", b"#!/bin/sh\nexec something\n")
        with self.assertRaisesRegex(pin_codex.PinCodexError, "is a script, not the codex binary"):
            pin_codex.real_exe(str(script), self.runner())

    def test_find_exe_takes_codex_on_path_resolved(self):
        with mock.patch.object(pin_codex.shutil, "which", side_effect=lambda name: str(self.wrapper) if name == "codex" else None):
            self.assertEqual(pin_codex.find_exe(self.runner(answer=str(self.real))), str(self.real))

    def test_find_exe_reads_the_linux_npm_layout_under_npm_root(self):
        package, triple = cli_path.codex_npm_layout()
        root = self.dir / "npmroot"
        native = self.file(str((root / "@openai" / "codex" / "node_modules" / "@openai" / package / "vendor" / triple / "codex" / "codex")
                               .relative_to(self.dir)), b"\x7fELF native")

        def run(argv, **kw):
            if argv[1:] == ["root", "-g"]:
                return done(0, f"{root}\n")
            raise AssertionError(argv)
        with mock.patch.object(pin_codex.shutil, "which", side_effect=lambda name: "/usr/bin/npm" if name == "npm" else None):
            self.assertEqual(pin_codex.find_exe(run), str(native))
            with self.assertRaisesRegex(pin_codex.PinCodexError, "no codex-linux"):
                pin_codex.find_exe(lambda argv, **kw: done(0, f"{self.dir / 'empty'}\n"))


@POSIX
class ClaudeOnPath(Tree):
    def find(self, path_dirs, home):
        with mock.patch.dict(os.environ, {"PATH": os.pathsep.join(map(str, path_dirs))}), \
                mock.patch.object(cli_path.preview_setup, "vendor_selected", return_value=False), \
                mock.patch.object(pathlib.Path, "home", return_value=home), \
                mock.patch.object(cli_path.subprocess, "run", side_effect=self.claude_runner):
            return cli_path.find("claude")

    def claude_runner(self, argv, **kw):
        self.calls.append(argv)
        return done(0, f"{self.real_claude}\n")

    def test_a_mise_claude_on_path_is_the_real_binary_and_the_native_folder_is_claude_without_exe(self):
        self.real_claude = self.file("installs/claude/2.1.340/claude", b"\x7fELF claude")
        wrappers = self.dir / "wrappers"
        wrappers.mkdir()
        (wrappers / "claude").symlink_to(self.mise)
        self.assertEqual(self.find([wrappers], self.dir / "nohome"), str(self.real_claude))
        self.assertEqual(self.calls, [[str(self.mise), "which", "claude"]])
        home = self.dir / "home"
        native = self.file("home/.local/bin/claude", b"\x7fELF native claude")
        self.assertEqual(self.find([self.dir / "empty"], home), str(native))
        self.assertIsNone(self.find([self.dir / "empty"], self.dir / "nohome"))


@POSIX
class PosixWrappers(unittest.TestCase):
    def setUp(self):
        from room import codex
        self.unwrap = codex.unwrap

    def test_bash_and_sh_wrappers_are_read_with_posix_quoting(self):
        for text, want in (("/bin/bash -lc 'cat state/room.token'", "cat state/room.token"),
                           ("bash -lc \"echo hi && ls\"", "echo hi && ls"),
                           ("sh -c 'ls -la'", "ls -la"),
                           ("/usr/bin/sh -c 'x' arg0 arg1", "x"),
                           ("bash --norc -c 'cat f'", "cat f"),
                           ("zsh -lc 'pwd'", "pwd"),
                           ("bash -lc 'echo it'\\''s'", "echo it's"),                  # the shell's own quoting, undone exactly
                           ("bash -lc 'grep \"a b\" f'", 'grep "a b" f')):
            with self.subTest(text=text):
                self.assertEqual(self.unwrap(text), ("Bash", want))

    def test_shapes_that_are_not_a_c_form_are_judged_whole(self):
        for text in ("bash -C script.sh", "bash script.sh -c x", "bash -o pipefail -c 'x'", "bash -lc", "bash -lc 'unclosed"):
            with self.subTest(text=text):
                self.assertEqual(self.unwrap(text), ("Bash", text))

    def test_powershell_wrappers_keep_upstreams_reading(self):
        self.assertEqual(self.unwrap('pwsh -Command "Get-Content x"'), ("PowerShell", "Get-Content x"))
        self.assertEqual(self.unwrap('"C:\\\\pwsh.exe" -Command "Remove-Item x"'), ("PowerShell", "Remove-Item x"))


@POSIX
class DetachedChildren(unittest.TestCase):
    """The stream chair and the Codex app-server start in their own session, and stop by their whole group."""

    def tree(self):
        return [sys.executable, "-c", "import subprocess, sys, time; subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']);"
                " time.sleep(60)"]

    def wait_for_child(self, pgid):
        end = time.monotonic() + 5
        while time.monotonic() < end and len(platform.group_members(pgid)) < 2:
            time.sleep(0.05)
        self.assertEqual(len(platform.group_members(pgid)), 2, "the child and its grandchild share the child's group")

    def test_the_stream_process_is_its_own_group_and_stop_ends_the_tree(self):
        from room import stream
        seen = {}

        def popen(argv, **kw):
            seen.update(kw)
            return subprocess.Popen(argv, **kw)
        with tempfile.TemporaryDirectory() as d:
            prepared = {"cdir": pathlib.Path(d), "session_id": "s1", "argv": self.tree(), "cwd": d, "env": dict(os.environ)}
            proc = stream.StreamProc("x1", 1, prepared, lambda *a, **k: None, popen=popen)
            with mock.patch.object(stream, "START_GRACE_S", 0.2), mock.patch.object(stream, "STOP_GRACE_S", 0.5):
                proc.start()
                self.assertTrue(seen.get("start_new_session"))
                self.assertNotIn("creationflags", seen)
                pgid = proc.proc.pid
                self.assertEqual(os.getpgid(pgid), pgid)
                self.wait_for_child(pgid)
                rc = proc.stop()
            proc.proc.stdout.close()               # the reader thread's pipe; stop() leaves it to EOF
            self.assertIsNotNone(rc)
            self.assertEqual(platform.group_members(pgid), [])

    def test_the_app_server_is_its_own_group_and_close_ends_the_tree(self):
        from room import codex
        seen = {}

        def popen(argv, **kw):
            seen.update(kw)
            return subprocess.Popen(argv, **kw)
        with mock.patch.object(codex.subprocess, "run", side_effect=AssertionError("no taskkill on POSIX")):
            rpc = codex.Rpc(self.tree(), dict(os.environ), None, lambda *a: None, lambda *a: None, popen=popen)
            self.assertTrue(seen.get("start_new_session"))
            self.assertNotIn("creationflags", seen)
            pgid = rpc.proc.pid
            self.wait_for_child(pgid)
            rpc.close()
        self.assertIsNotNone(rpc.proc.poll())
        self.assertEqual(platform.group_members(pgid), [])


@POSIX
class SideInstall(Tree):
    def test_register_finds_the_linux_layout_and_refuses_none_or_several(self):
        from room import vendors
        package, triple = cli_path.codex_npm_layout()
        folder = self.dir / "codex-room" / "9.9.9"
        base = folder / "node_modules" / "@openai" / package / "vendor" / triple
        with self.assertRaisesRegex(vendors.VendorError, "no side install"):
            vendors._posix_side_exe(folder)
        native = self.file(str((base / "codex" / "codex").relative_to(self.dir)), b"\x7fELF native")
        self.assertEqual(vendors._posix_side_exe(folder), native)
        self.file(str((base / "bin" / "codex").relative_to(self.dir)), b"\x7fELF other")
        with self.assertRaisesRegex(vendors.VendorError, "several codex builds"):
            vendors._posix_side_exe(folder)

    def test_a_side_install_that_is_mise_is_refused(self):
        from room import vendors
        package, triple = cli_path.codex_npm_layout()
        folder = self.dir / "codex-room" / "9.9.9"
        base = folder / "node_modules" / "@openai" / package / "vendor" / triple / "codex"
        base.mkdir(parents=True)
        (base / "codex").symlink_to(self.mise)
        with self.assertRaisesRegex(vendors.VendorError, "mise executable"):
            vendors._posix_side_exe(folder)

    def test_npm_is_npm_not_npm_cmd(self):
        from room import vendors
        asked = []
        with mock.patch.object(vendors.shutil, "which", side_effect=lambda name: asked.append(name) or None):
            self.assertEqual(vendors.available(), "unknown")
        self.assertEqual(asked, ["npm"])


if __name__ == "__main__":
    unittest.main()
