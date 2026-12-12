"""orch#419 / P21-34 (b): every visible, direct `python -m http.server` that is not the canonical loopback form asks the Validator. The canonical form
(rules.toml, owner 78566) keeps its @VAL ask and the ENG pid-stop (orch#62) stays an allow; both match first. Judged through the real rules.Rules,
strings only, nothing is run. Named residuals, NOT fenced by a raw regex and not pinned: the server inside a shell-wrapper string
(`bash -c "python -m http.server"`), `env FOO=1 python ...`, `uv run python ...`, `cmd /c`, a python option with a value before -m
(`python -X dev -m http.server`), aliases and any dynamically built command. HOME rules.toml run-local row; TRIGGER a real missed form.

    python -m unittest room.tests.test_http_server_rule
"""
import re
import unittest
from unittest import mock

from room import config, platform, resolve, rules
from room.tests import rootfix

REPO = str(config.REPO)
W = "C:/projects/sample/tsar/_scratch/wt/p21probe"
ROLES = ("ENG", "VAL", "DESK")
REPO_ROOT = "C:/projects/sample/tsar"
CANON = f"python -m http.server 8123 --bind 127.0.0.1 --directory {W}"
CANON_WHY = "a loopback static server for a page test"     # the canonical row's why (rules.toml); the catch-all says "not the loopback form"
PS_PY = "& 'C:/Program Files/Python313/python.exe'"
REDS = (
    ("Bash", f"python -m http.server 8123 --bind 0.0.0.0 --directory {W}"),                    # a non-loopback bind
    ("Bash", f"python -m http.server 8123 --bind 127.0.0.1 --directory {REPO}/room"),          # a foreign directory
    ("Bash", f"python -m http.server 8123 --directory {W}"),                                   # no --bind
    ("Bash", f"{CANON}; echo hi"),                                                             # the canonical form, chained
    ("Bash", "python -m http.server 8123 --bind 127.0.0.1 --directory _scratch/wt/p21probe"),  # a relative directory
    ("Bash", "echo a && python -m http.server 8000"), ("Bash", "python3 -u -m http.server 8000"),
    ("Bash", f"python -m http.server 8787 --bind 127.0.0.1 --directory {W}"),                  # the daemon's own port
    ("PowerShell", f"python.exe -m http.server 8123 --bind 0.0.0.0 --directory {W}"),
    ("PowerShell", f"{PS_PY} -m http.server 8123 --bind 0.0.0.0 --directory {REPO}/room"),
    ("PowerShell", r"C:\Python313\python.exe -m http.server 9000"), ("PowerShell", '. "C:\\Python313\\python.exe" -m http.server 9000'),
    ("Bash", '"C:/projects/sample/tsar/.venv/Scripts/python.exe" -m http.server 8123'),
    ("Bash", "./.venv/bin/python -m http.server 8123 --bind 0.0.0.0"), ("Bash", "py -3 -m http.server 8123"),
    ("Bash", "PYTHONUNBUFFERED=1 python -m http.server 8123"), ("Bash", "'/usr/bin/python3' -m http.server"),
    ("Bash", "echo ready\npython -m http.server 8123"), ("PowerShell", "echo ready\npython -m http.server 8123"),     # a later line (revw2 1165884)
    ("PowerShell", "$a = 1\n& 'C:/Program Files/Python313/python.exe' -m http.server 8123"),
)
PS_SKIP = "PowerShell rows are not judged on Linux"
if not platform.IS_WINDOWS:
    # POSIX twins of the PowerShell rows (a full interpreter path, unquoted; a server on a later line after an assignment)
    REDS += (("Bash", "/usr/bin/python3 -m http.server 9000"), ("Bash", "a=1\n'/usr/bin/python3' -m http.server 8123"))
CONTROLS = (
    ("Bash", "echo python -m http.server"), ("Bash", "rg -n 'http.server' room"), ("Bash", "python -m unittest room.tests.test_asks"),
    ("Bash", "curl -s http://127.0.0.1:8123/"), ("Bash", "git log --grep 'python -m http.server' -- room"),
    ("PowerShell", f"{PS_PY} -m unittest room.tests.test_asks"),
)
if not platform.IS_WINDOWS:
    CONTROLS += (("Bash", "'/usr/bin/python3' -m unittest room.tests.test_asks"),)


def setUpModule():
    rootfix.pin(rootfix.native(REPO_ROOT))        # the fixtures spell the checkout as this literal root (P49-10 @ROOT@, P49-29 @WT_RE@)


# POSIX: a Bash row's paths under C:\projects in the running system's spelling (rootfix.native), so the row meets the root the
# module pins and its @ROOT@/@WT@ rows judge it; a PowerShell row and every other path are untouched, and on Windows nothing changes.
_UNDER_PROJECTS = re.compile(r"[A-Za-z]:[\\/]projects(?:[\\/][^\s'\"\\/;|&<>()]+)*", re.I)


def native_cmd(command, tool="Bash"):
    return _UNDER_PROJECTS.sub(lambda m: rootfix.native(m.group()), command) if tool == "Bash" else command


class HttpServerRule(unittest.TestCase):
    def setUp(self):
        patcher = mock.patch.object(resolve, "_homes", return_value=[])      # as test_command_slot: no live registry
        patcher.start()
        self.addCleanup(patcher.stop)
        self.r = rules.Rules(config.RULES, roles_of=lambda c: (c.upper(),), permissions_of=lambda c: ())
        self.assertIsNotNone(self.r.current(), self.r.error)

    def verdict(self, role, tool, command):
        return self.r.evaluate(tool, {"command": native_cmd(command, tool)}, rootfix.native(W), rootfix.native(W), chair=role.lower())

    def test_the_canonical_loopback_form_keeps_its_validator_ask(self):
        """The canonical row's worktree suffix is optional, so a loopback server over the repo root is canonical too: the same @VAL ask (revw 1165806)."""
        for role in ROLES:
            for command in (CANON, f"python -m http.server 8123 --bind 127.0.0.1 --directory {REPO_ROOT}"):
                with self.subTest(role=role, command=command):
                    v = self.verdict(role, "Bash", command)
                    self.assertEqual((v["disposition"], v["class"], v["to"]), ("escalate", "run local", "@VAL"), v)
                    self.assertIn(CANON_WHY, v["why"])      # the canonical @ROOT@/@WT@ row itself, not the catch-all below it

    def test_every_other_visible_server_asks_the_validator(self):
        for role in ROLES:
            for tool, command in REDS:
                with self.subTest(role=role, command=command):
                    if tool == "PowerShell" and not platform.IS_WINDOWS:
                        self.skipTest(PS_SKIP)
                    v = self.verdict(role, tool, command)
                    self.assertEqual((v["disposition"], v["class"], v["to"]), ("escalate", "run local", "@VAL"), v)
                    self.assertNotIn(CANON_WHY, v["why"])   # a red is never judged by the canonical row

    def test_text_about_a_server_and_other_python_do_not_ask(self):
        for role in ROLES:
            for tool, command in CONTROLS:
                with self.subTest(role=role, command=command):
                    if tool == "PowerShell" and not platform.IS_WINDOWS:
                        self.skipTest(PS_SKIP)
                    self.assertEqual(self.verdict(role, tool, command)["disposition"], "allow")

    @unittest.skipUnless(platform.IS_WINDOWS, PS_SKIP + " (the pid-stop allow is a PowerShell-only exact row; on POSIX a kill "
                                                      "meets the process escalation, test_listener_rule)")
    def test_the_eng_pid_stop_of_a_throwaway_server_stays_an_allow(self):
        stop = ("Get-CimInstance Win32_Process -Filter \"Name = 'python.exe' AND (ProcessId = 123 OR ProcessId = 456)\" | Where-Object { $_.CommandLine -match "
                r"""'^(?:"[A-Za-z]:[^"]*\\python\.exe"|[A-Za-z]:[^\s"]*\\python\.exe|python(?:\.exe)?) -m http\.server (?!8787 )\d{4,5} --bind 127\.0\.0\.1 """
                r"""--directory (?:"C:[\\/]projects[\\/]sample[\\/]tsar[\\/]_scratch[\\/]wt[\\/][\w-][\w.-]*"|C:[\\/]projects[\\/]sample[\\/]tsar[\\/]_scratch[\\/]wt[\\/][\w-][\w.-]*)$'"""
                " } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }")
        v = self.verdict("ENG", "PowerShell", stop)
        self.assertEqual((v["disposition"], v["class"]), ("allow", "run local"), v)


if __name__ == "__main__":
    unittest.main()
