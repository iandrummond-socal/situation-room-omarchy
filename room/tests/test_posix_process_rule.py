"""POSIX twins of the process-stop rows (rules.toml, `@POSIX_ONLY@`).

Windows asks @OC for Stop-Process, taskkill, Stop-Service and a bare `kill`. On Linux the same stops are pkill, killall,
systemctl stop/restart/kill/disable, loginctl terminate, fuser -k and `pgrep ... | xargs kill`; before the POSIX row they came back
the default allow. Every one must now ask @OC, through Claude's Bash tool and through a Codex `bash -lc` wrapper, and the
read-only looks (pgrep, ps, ss, systemctl status, journalctl) must stay free, so a blanket ask cannot pass.

Also here: the two Run Local twins (the ENG's exact `pkill -x -f` of its own http.server, and a bash headless Chrome launch that
asks @VAL), and the token proof that a `@POSIX_ONLY@` row never matches on Windows.

    python -m unittest room.tests.test_posix_process_rule
"""
import shlex
import unittest
from unittest import mock

from room import codex, config, platform, rules
from room.tests.test_roles import Frozen

STOPS = (
    "kill 1234", "kill -9 1234", "kill $(pgrep node)",
    "pkill node", "pkill -f http.server", "/usr/bin/pkill node", "timeout 5 pkill node",
    "killall node", "killall -9 chrome", "skill node",
    "systemctl --user stop tsar", "systemctl --user restart tsar", "systemctl --user kill tsar", "systemctl stop sshd",
    "systemctl --user disable --now tsar", "systemctl --user mask tsar", "systemctl -q --user try-restart tsar",
    "systemctl reboot", "shutdown -h now", "poweroff",
    "pgrep -f http.server | xargs kill", "pgrep node | xargs -r kill -9", "pgrep node | xargs pkill",
    "loginctl terminate-user ian", "loginctl kill-session 3", "fuser -k 8080/tcp",
    "ps aux; pkill node", "true && killall node",
)
READS = (
    "pgrep node", "pgrep -af http.server", "ps aux", "ps -eo pid,args", "ss -ltnp",
    "systemctl --user status tsar", "systemctl --user show tsar", "systemctl --user list-units", "systemctl --user is-active tsar",
    "journalctl --user -u tsar -n 50", "loginctl list-sessions",
)


def doors(command):
    """(door, tool, the text the room judges) for Claude's Bash tool and a Codex `bash -lc` wrapper, unwrapped by codex.unwrap."""
    tool, inner = codex.unwrap(f"bash -lc {shlex.quote(command)}")
    return (("claude Bash", "Bash", command), ("codex bash -lc", tool, inner))


@unittest.skipIf(platform.IS_WINDOWS, "POSIX twins; Windows keeps its own PowerShell rows (test_server_stop_rule, test_runlocal_rule)")
class PosixProcessStop(Frozen):
    def setUp(self):
        super().setUp()
        self.held = ("ENG",)
        self.rule = rules.Rules(config.RULES, roles_of=lambda _: self.held, permissions_of=lambda _: ())
        self.assertIsNotNone(self.rule.current(), self.rule.error)
        self.ws = str(config.PROJECT_DIR)

    def ev(self, tool, command, held=("ENG",)):
        self.held = held
        return self.rule.evaluate(tool, {"command": command}, self.ws, self.ws, chair="c1")

    def test_every_linux_stop_asks_oc_through_both_doors(self):
        for command in STOPS:
            for door, tool, text in doors(command):
                for held in (("ENG",), ("QC",), ("DESK",)):
                    with self.subTest(command=command, door=door, held=held):
                        self.assertEqual(tool, "Bash")
                        v = self.ev(tool, text, held)
                        self.assertEqual((v["disposition"], v["class"]), ("escalate", "process"), v)

    def test_read_only_looks_stay_free(self):
        for command in READS:
            for door, tool, text in doors(command):
                with self.subTest(command=command, door=door):
                    v = self.ev(tool, text)
                    self.assertEqual((v["disposition"], v["class"]), ("allow", "default"), v)

    def wt(self):
        return "/".join(rules._wt_parts()[0])

    def test_the_eng_stops_its_own_http_server_by_its_exact_command_line(self):
        exact = (r"pkill -x -f 'python -m http\.server 9444 --bind 127\.0\.0\.1 --directory " + self.wt() + "/w1'")
        for door, tool, text in doors(exact):
            with self.subTest(door=door):
                v = self.ev(tool, text)
                self.assertEqual((v["disposition"], v["class"]), ("allow", "run local"), v)
                v = self.ev(tool, text, ("QC",))                          # ENG only, as on Windows
                self.assertEqual((v["disposition"], v["class"]), ("escalate", "process"), v)

    def test_any_other_pkill_of_a_server_still_asks(self):
        wt = self.wt()
        for command in (
                r"pkill -x -f 'python -m http\.server 8787 --bind 127\.0\.0\.1 --directory " + wt + "/w1'",       # the room's port
                f"pkill -x -f 'python -m http.server 9444 --bind 127.0.0.1 --directory {wt}/w1'",                 # dots unescaped
                r"pkill -f 'python -m http\.server 9444 --bind 127\.0\.0\.1 --directory " + wt + "/w1'",          # no -x: a substring
                r"pkill -x -f 'python -m http\.server 9444 --bind 127\.0\.0\.1 --directory /tmp/w1'",             # not a worktree
                r"pkill -x -f 'python -m http\.server 9444 --bind 127\.0\.0\.1 --directory " + wt + "/w1'; pkill node"):
            with self.subTest(command=command):
                v = self.ev("Bash", command)
                self.assertNotEqual(v["disposition"], "allow", v)

    def test_a_bash_headless_chrome_on_a_worktree_profile_asks_the_validator(self):
        wt = self.wt()
        for command in (f"chromium --headless=new --remote-debugging-port=9333 --user-data-dir={wt}/w1/prof about:blank &",
                        f"google-chrome-stable --headless=new --remote-debugging-port=9333 --user-data-dir={wt}/w1 "
                        "--window-size=1280,800 about:blank"):
            for door, tool, text in doors(command):
                with self.subTest(command=command, door=door):
                    v = self.ev(tool, text, ("QC",))
                    self.assertEqual((v["disposition"], v["class"], v["to"]), ("escalate", "run local", "@VAL"), v)


class PosixOnlyToken(unittest.TestCase):
    def test_the_token_is_nothing_on_posix_and_a_no_match_on_windows(self):
        for windows, want in ((True, rules.ROOT_NEVER + "x"), (False, "x")):
            with self.subTest(windows=windows), mock.patch.object(rules.platform, "IS_WINDOWS", windows):
                self.assertEqual(rules._expand_root("@POSIX_ONLY@x"), want)

    def test_every_posix_only_row_names_bash_alone(self):
        doc = rules.parse(config.RULES.read_text(encoding="utf-8"))
        rows = [r for r in doc["rules"] if isinstance(r.get("command"), str) and "@POSIX_ONLY@" in r["command"]]
        self.assertGreaterEqual(len(rows), 3)
        for r in rows:
            self.assertEqual(r["tool"], ["Bash"], r)
            self.assertTrue(r["command"].startswith("@POSIX_ONLY@"), r["command"])


if __name__ == "__main__":
    unittest.main()
