"""The engineer's routine loop under oc#267 (the owner 10-7): git in a worktree, lf_sha, a worktree cut, the frame's unit tests and
process reads have no rule of their own now; a call no rule names is allowed (class "default"). What this module still pins:
a test run asks @VAL in its exact forms and is denied in every other, and the git, process and chaining controls that still
stop.

    python -m unittest room.tests.test_eng_routine_rule
"""
import re
import os
import unittest

from room import config, rules
from room import platform as room_platform
from unittest import mock
from room.tests.test_eng_rule import PORT_READ, CHROME_READ, PYTHON_READ, RESTART_READ
from room.tests import rootfix
from room.tests.test_roles import Frozen
from room.tests import ps_rows

REPO = r"C:\projects\sample\tsar"
NATIVE = rootfix.native(REPO)        # its POSIX spelling there (rootfix.native)


def setUpModule():
    rootfix.pin(rootfix.native(REPO))        # rules.toml's @ROOT@ is this literal root here (P49-10)


# POSIX: a Bash row's paths under C:\projects in the running system's spelling (rootfix.native), so the row meets the root the
# module pins and its @ROOT@/@WT@ rows judge it; a PowerShell row and every other path are untouched, and on Windows nothing changes.
_UNDER_PROJECTS = re.compile(r"[A-Za-z]:[\\/]projects(?:[\\/][^\s'\"\\/;|&<>()]+)*", re.I)


def native_cmd(command, tool="Bash"):
    return _UNDER_PROJECTS.sub(lambda m: rootfix.native(m.group()), command) if tool == "Bash" else command

WT = rf"{REPO}\_scratch\wt\stoproute"
# oc#102 (owner room:44088): a known test entrypoint asks VAL (rules.toml's @VAL rows).
TO_VAL = [
    r"SEAM_WT=C:/projects/sample/tsar/_scratch/wt/stoproute python tools/seam_run.py room.tests.test_stop",
    r"SEAM_WT=C:/projects/sample/tsar/_scratch/wt/x python C:\projects\sample\tsar\tools\seam_run.py discover -s room/tests -t . 2>&1 | grep -E '^(Ran|OK|FAILED)'",
    r"python tools\seam_run.py discover -s room/tests -p test_stop.py -t . 2>&1 | Select-String 'OK|FAIL' | Select-Object -First 5",
    r"frame\.venv\Scripts\python.exe -m unittest frame.tests.test_reload_keys",
    r"C:\projects\sample\tsar\frame\.venv\Scripts\python.exe -m unittest discover -s frame/tests -t .",
    r"SEAM_WT=C:/projects/sample/tsar/_scratch/wt/seatname python 'C:\projects\sample\tsar\tools\seam_run.py' room.tests.test_seat_name room.tests.test_seats 2>&1 | grep -E "
    + '"^(Ran|OK|FAILED|FAIL:|ERROR:)|Error"',
    r"""'C:\projects\sample\tsar\frame\.venv\Scripts\python.exe' -m unittest frame.tests.test_reload_keys""",
    # the Desk's landing suite on main (oc g67 room:50854): SEAM_WT may name the tsar root itself
    r"SEAM_WT=C:/projects/sample/tsar python C:/projects/sample/tsar/tools/seam_run.py 2>&1 | grep -E '^(Ran|OK|FAILED)'",
]
# ...but only the root itself or a _scratch\wt worktree: a sibling or a path below the root is not a test tree.
NOT_VAL = [
    r"SEAM_WT=C:/projects/sample/tsarX python C:/projects/sample/tsar/tools/seam_run.py 2>&1 | grep -E '^(Ran|OK)'",
    r"SEAM_WT=C:/projects/sample/tsar/room python C:/projects/sample/tsar/tools/seam_run.py 2>&1 | grep -E '^(Ran|OK)'",
    r"SEAM_WT=C:/projects/sample/tsarX python tools/seam_run.py room.tests.test_stop",
    r"SEAM_WT=C:/projects/sample/tsar/room python tools/seam_run.py room.tests.test_stop",
]
# No rule names these now: allowed by default, for every chair.
DEFAULT_ALLOWED = [
    r"python C:\projects\sample\tsar\_scratch\lf_sha.py room/occupancy.py room/seating.py",
    rf"git -C {WT} status",
    rf"git -C {WT} diff 8960ef6 -- room/",
    rf"git -C {WT} add room/seats.py",
    rf"git -C {WT} rebase --continue",
    rf"git -C {WT} checkout --ours -- room/seats.py",                  # not destructive (v3); `checkout -- f` still asks
    rf"git -C {WT} checkout --theirs -- room/seats.py",
    rf"git -C {WT} checkout --detach HEAD",
    rf"git -C {WT} -c core.fsmonitor=calc status",
    rf"git -C {REPO} worktree add --detach {REPO}\_scratch\wt\newone HEAD",
    rf"git -C {REPO} worktree remove {REPO}\_scratch\wt\x",
    rf"git -C {REPO} add room/seats.py",
    r'Get-CimInstance Win32_Process -Filter "ProcessId=45692 OR ProcessId=63000" | Select-Object ProcessId,Name | Format-Table',
    r"Get-Process -Id 45692,63000 -ErrorAction SilentlyContinue | Select-Object Id,ProcessName",
    r"Start-Process notepad",
    r"frame\.venv\Scripts\python.exe -m frame",
    r"python _scratch\evil.py | grep x",
]
# What still stops for an engineer: a deny, or an ask.
STILL_STOPPED = {
    r"python tools\seam_run.py room.tests.test_stop; Remove-Item x": "deny",
    r"python tools\seam_run.py room.tests.test_stop && calc": "deny",
    r"python tools\seam_run.py room.tests.test_stop | Out-File x.txt": "deny",
    r"python tools\seam_run.py room.tests.test_stop > x.txt": "deny",
    # Asks OC while the repo root holds a nested room's state (_scratch\roomb-room): a recursive grep from it meets the
    # recursive-holder guard before the deny row (oc#267). With that directory gone the deny row answers; both stop it.
    r"python tools\seam_run.py room.tests.test_stop | grep -r secret": ("escalate", "deny"),
    r"python tools\seam_run.py C:\elsewhere\tests | grep x": "deny",
    r"python tools\seam_run.py ..\..\elsewhere | grep x": "deny",
    r"SEAM_WT=C:/Users/someone python tools/seam_run.py room.tests.test_stop": "deny",
    r"SEAM_WT=C:/projects/sample/tsar/_scratch/wt/../../.. python tools/seam_run.py x": "deny",
    rf"git -C {WT} commit -m x": "deny",
    rf"git -C {WT} push origin HEAD": "deny",
    rf"git -C {WT} reset --hard HEAD": "deny",
    rf"git -C {WT} clean -fd": "deny",
    rf"git -C {WT} add x; git -C {WT} commit -m y": "deny",
    rf"git -C {WT} checkout -- room/seats.py": "escalate",
    rf"git -C {WT} stash": "escalate",
    r"Stop-Process -Id 45692": "escalate",
    r'Get-CimInstance Win32_Process -Filter "ProcessId=1" | Stop-Process': "escalate",
}


class EngRoutine(Frozen):
    def setUp(self):
        super().setUp()
        self.r = rules.Rules(config.RULES)
        self.assertIsNotNone(self.r.current(), self.r.error)

    def ev(self, chair, command, tool="PowerShell"):
        return self.r.evaluate(tool, {"command": native_cmd(command, tool)}, NATIVE, NATIVE, chair=chair)

    @ps_rows.windows_only
    def test_the_old_routine_loop_is_allowed_by_default_for_every_chair(self):
        for chair in ("cc2", "occ", "cxc", "oc", "c1", None):
            for cmd in DEFAULT_ALLOWED:
                with self.subTest(chair=chair, cmd=cmd):
                    v = self.ev(chair, cmd)
                    self.assertEqual((v["disposition"], v["class"]), ("allow", "default"), v)

    def test_its_test_runs_ask_VAL(self):
        tool = "PowerShell" if room_platform.IS_WINDOWS else "Bash"       # the @VAL rows hold both shells; POSIX: at the pinned root's spelling
        for cmd in TO_VAL:
            with self.subTest(cmd=cmd):
                v = self.ev("cc2", cmd, tool)
                self.assertEqual((v["disposition"], v["class"], v["to"]), ("escalate", "test run", "@VAL"), v)

    def test_seam_wt_outside_the_root_or_a_worktree_is_not_a_test_run(self):
        for cmd in NOT_VAL:
            for tool in ("PowerShell", "Bash"):
                with self.subTest(cmd=cmd, tool=tool):
                    ps_rows.skip_row(self, tool)
                    v = self.ev("cc2", cmd, tool)
                    self.assertNotEqual(v.get("to"), "@VAL", v)
                    self.assertEqual(v["disposition"], "deny", v)

    @ps_rows.windows_only
    def test_every_red_control_is_still_denied_or_asks(self):
        for cmd, want in STILL_STOPPED.items():
            with self.subTest(cmd=cmd):
                v = self.ev("cc2", cmd)
                self.assertIn(v["disposition"], (want,) if isinstance(want, str) else want, v)

    def test_a_test_run_with_a_probes_redirect_is_denied(self):
        """The `test run form` catch-all names the one form that asks VAL; a redirect is not it (REV room:169876)."""
        for cmd in (r"python tools/seam_run.py room.tests.test_stop > _scratch/probes/a.out 2>&1",
                    r"SEAM_WT=C:/projects/sample/tsar/_scratch/wt/x python C:/projects/sample/tsar/tools/seam_run.py "
                    r"room.tests.test_stop room.tests.test_seats > _scratch/probes/a.out 2>&1"):
            for tool in ("Bash", "PowerShell"):
                with self.subTest(cmd=cmd, tool=tool):
                    ps_rows.skip_row(self, tool)
                    v = self.ev("cc2", cmd, tool)
                    self.assertEqual((v["disposition"], v["class"]), ("deny", "test run form"), v)

    def test_a_redirect_with_an_operator_is_not_VAL_either(self):
        for cmd in (r"python tools/seam_run.py room.tests.test_stop > a.out 2>&1; calc",
                    r"python tools/seam_run.py room.tests.test_stop > a.out 2>&1 && calc",
                    r"python tools/seam_run.py room.tests.test_stop > a.out 2>&1 | tee x.txt",
                    r"python tools/seam_run.py room.tests.test_stop >> a.out 2>&1",
                    r"python tools/seam_run.py room.tests.test_stop > $(calc) 2>&1",
                    r"python tools/seam_run.py room.tests.test_stop > a.out 2>&1 > b.out 2>&1"):
            with self.subTest(cmd=cmd):
                v = self.ev("cc2", cmd, "Bash")
                self.assertEqual(v["disposition"], "deny", v)

    def test_stash_list_and_show_leave_destructive_and_the_rest_stay(self):
        tool = "PowerShell" if room_platform.IS_WINDOWS else "Bash"       # POSIX twin: PowerShell rows are not judged on Linux
        for cmd in ("git stash list", "git stash show"):
            with self.subTest(cmd=cmd):
                self.assertNotEqual(self.ev("occ", cmd, tool)["class"], "destructive")
        for cmd in ("git stash", "git stash push", "git stash drop", "git stash pop", "git stash clear", "git stash apply",
                    "git stash list; git stash drop", "git stash list && git stash pop", "git stash show; git stash clear"):
            with self.subTest(cmd=cmd):
                self.assertEqual(self.ev("occ", cmd, tool)["class"], "destructive")
        for chair in ("cc1", "oc", "occ", None):                  # the list itself is allowed by default, for the Desk too
            with self.subTest(chair=chair):
                v = self.ev(chair, "git stash list", tool)
                self.assertEqual((v["disposition"], v["class"]), ("allow", "default"), v)
            # A `%` format token is an unlocated operand in PowerShell (`%` is ForEach-Object there): the P37-18 gate asks @OC
            # rather than defaulting to allow. In bash `%H` is plain text, so this row is PowerShell's alone.
            with self.subTest(chair=chair, tool="PowerShell"):
                ps_rows.skip_row(self)
                v = self.ev(chair, "git stash list --format=%H%x20%gs")
                self.assertEqual((v["disposition"], v["class"], v["to"]), ("escalate", "unjudged", "@OC"), v)


    # POSIX twins of the PowerShell-only tests above: the shell-neutral rows in bash, at their POSIX spelling.
    @unittest.skipIf(room_platform.IS_WINDOWS, "POSIX twin; Windows runs the PowerShell rows above")
    def test_posix_twin_the_routine_loop_is_allowed_by_default_for_every_chair(self):
        wt, repo = rootfix.native(WT), rootfix.native(REPO)
        for chair in ("cc2", "occ", "cxc", "oc", "c1", None):
            for cmd in (f"python {repo}/_scratch/lf_sha.py room/occupancy.py room/seating.py", f"git -C {wt} status",
                        f"git -C {wt} diff 8960ef6 -- room/", f"git -C {wt} add room/seats.py", f"git -C {wt} rebase --continue",
                        f"git -C {wt} checkout --ours -- room/seats.py", f"git -C {wt} checkout --detach HEAD",
                        f"git -C {repo} worktree add --detach {repo}/_scratch/wt/newone HEAD", "ps -p 45692,63000 -o pid,comm",
                        "python _scratch/evil.py | grep x"):
                with self.subTest(chair=chair, cmd=cmd):
                    v = self.ev(chair, cmd, "Bash")
                    self.assertEqual((v["disposition"], v["class"]), ("allow", "default"), v)

    @unittest.skipIf(room_platform.IS_WINDOWS, "POSIX twin; Windows runs the PowerShell rows above")
    def test_posix_twin_every_red_control_is_still_denied_or_asks(self):
        wt = rootfix.native(WT)
        for cmd, want in {"python tools/seam_run.py room.tests.test_stop; rm x": "deny",
                          "python tools/seam_run.py room.tests.test_stop && calc": "deny",
                          "python tools/seam_run.py room.tests.test_stop > x.txt": "deny",
                          f"git -C {wt} commit -m x": "deny", f"git -C {wt} push origin HEAD": "deny",
                          f"git -C {wt} reset --hard HEAD": "deny", f"git -C {wt} clean -fd": "deny",
                          f"git -C {wt} add x; git -C {wt} commit -m y": "deny",
                          f"git -C {wt} checkout -- room/seats.py": "escalate", f"git -C {wt} stash": "escalate",
                          "kill 45692": "escalate", "ps -p 1 -o pid= | xargs kill": "escalate"}.items():
            with self.subTest(cmd=cmd):
                v = self.ev("cc2", cmd, "Bash")
                self.assertEqual(v["disposition"], want, v)


class GitGrantControls(Frozen):
    def setUp(self):
        super().setUp()
        self.held, self.permissions = ("ENG",), ()
        self.policy = rules.Rules(config.RULES, roles_of=lambda _: self.held,
                                  permissions_of=lambda _: self.permissions)
        self.cwd = config.REPO.as_posix() + "/_scratch/wt/grant-fixture"

    def ev(self, command, tool="Bash", cwd=None):
        return self.policy.evaluate(tool, {"command": native_cmd(command, tool)}, cwd or self.cwd, self.cwd, chair="reader")

    def test_commit_push_and_unknown_globals_keep_full_verdicts(self):
        for self.held in (("ENG",), ("DESK",)):
            for self.permissions in ((), ("git_push",)):
                for tool in ("Bash", "PowerShell"):
                    push = bool(self.permissions)
                    controls = (("git commit -m 'fixture' -- room/ordinary.py",
                                 ("allow", "git commit") if push else
                                 (("allow", "default") if self.held == ("DESK",) else ("deny", "git commit"))),
                                ("git push --no-follow-tags origin HEAD:refs/heads/main",
                                 ("deny", "git push")),
                                ("git --unknown ls-files -- ordinary.py",
                                 ("allow", "default")),
                                ("git --no-pager reset --hard HEAD", ("deny", "history rewrite")),
                                ("git --no-pager clean -fd", ("deny", "history rewrite")))
                    for command, want in controls:
                        with self.subTest(held=self.held, permissions=self.permissions, tool=tool, command=command):
                            ps_rows.skip_row(self, tool)
                            got = self.ev(command, tool)
                            self.assertEqual((got["disposition"], got["class"]), want, got)
        self.permissions = ("git_push",)
        for command in ("git commit -m 'fixture' -- ../ordinary.py",
                        "git -C ../other push --no-follow-tags origin HEAD:refs/heads/main"):
            got = self.ev(command)
            self.assertEqual((got["disposition"], got["class"]), ("deny", "git push" if "push" in command else "git commit"), got)
        got = self.ev("git push origin other")
        self.assertEqual((got["disposition"], got["class"], got.get("to")), ("deny", "git push", None), got)
        got = self.ev("git commit -m 'fixture' -- ordinary.py", cwd=self.cwd + "/other")
        self.assertEqual((got["disposition"], got["class"]), ("deny", "git push"), got)

    def test_unsupported_commit_prefix_follows_the_role_rules(self):
        self.permissions = ("git_push",)
        for self.held, want in ((("DESK",), "allow"), (("ENG",), "deny")):
            for tool in ("Bash", "PowerShell"):
                with self.subTest(held=self.held, tool=tool):
                    ps_rows.skip_row(self, tool)
                    got = self.ev("git --no-pager commit -m 'fixture' -- ordinary.py", tool)
                    self.assertEqual(got["disposition"], want, got)

    def test_config_and_secret_gates_precede_grants(self):
        for self.held in (("ENG",), ("DESK",), ("OC",)):
            for self.permissions in ((), ("git_push",)):
                for tool in ("Bash", "PowerShell"):
                    for command in ("git config core.example fixture", "git --no-pager config core.example fixture"):
                        with self.subTest(held=self.held, permissions=self.permissions, tool=tool, command=command):
                            ps_rows.skip_row(self, tool)
                            got = self.ev(command, tool)
                            self.assertEqual((got["disposition"], got["class"]),
                                             ("deny" if self.held == ("OC",) else "escalate", "config surface"), got)
                    command = "git --no-pager config core.example room.token"
                    got = self.ev(command, tool)
                    self.assertEqual((got["disposition"], got["class"]), ("deny", "secret"), got)



class WrappedStopPrecedence(Frozen):
    def setUp(self):
        super().setUp()
        env = mock.patch.dict(os.environ, {"LOCALAPPDATA": r"C:\Users\someone\AppData\Local"})   # the wrapper carries this profile's own pwsh
        env.start()
        self.addCleanup(env.stop)
        self.policy = rules.Rules(config.RULES, roles_of=lambda _: ("ENG",), permissions_of=lambda _: ())

    def test_raw_judge_and_builtin_refusals_precede_wrapper_recognition(self):
        from room.tests.test_eng_rule import WRAPPED_SERVER_STOP
        tool_input = {"command": WRAPPED_SERVER_STOP}
        for kind, disposition in (("secret", "deny"), ("config surface", "escalate")):
            verdict = {"class": kind, "disposition": disposition, "why": "fixture", "rule": "builtin", "to": None}
            with self.subTest(kind=kind), mock.patch.object(rules, "judge", wraps=rules.judge) as judge, \
                    mock.patch.object(rules, "builtin", return_value=verdict) as builtin, \
                    mock.patch.object(rules, "_wrapped_eng_stop", side_effect=AssertionError("must not decode")):
                got = self.policy.evaluate("Bash", tool_input, REPO, REPO, chair="reader")
                self.assertEqual(got, verdict)
                judge.assert_called_once_with("Bash", tool_input, REPO, REPO)
                self.assertEqual(builtin.call_args.args[:2], ("Bash", tool_input))

    def test_the_unchanged_rule_still_has_to_match_the_decoded_body(self):
        import re
        from room.tests.test_eng_rule import WRAPPED_SERVER_STOP
        doc = self.policy.current()
        changed = []
        for row in doc["rules"]:
            if row["class"] == "run local" and row.get("holds") == "ENG" and row["tool"] == ["PowerShell"]:
                row = dict(row, _rx=re.compile("never matches"))
            changed.append(row)
        with mock.patch.object(self.policy, "current", return_value=dict(doc, rules=changed)):
            got = self.policy.evaluate("Bash", {"command": WRAPPED_SERVER_STOP}, REPO, REPO, chair="reader")
        self.assertEqual((got["disposition"], got["class"]), ("escalate", "process"), got)

class MonitorControls(Frozen):
    def setUp(self):
        super().setUp()
        self.policy = rules.Rules(config.RULES)

    def ev(self, command, tool="PowerShell"):
        return self.policy.evaluate(tool, {"command": native_cmd(command, tool)}, NATIVE, NATIVE, chair="cc2")

    def test_nonmatching_queries_preserve_the_complete_baseline_verdict(self):
        suffixes = ("; Set-Content room/x.py x", " | Out-File room/x.txt", " > room/x.txt",
                    " | Stop-Process", " | ForEach-Object { Stop-Process -Id $_.ProcessId }",
                    "; Get-Content state/x", "; Get-Content room/rules.py", "; whoami",
                    " && whoami", "\nwhoami", "`", " | Select-Object *")
        commands = [query + tail for query in (PORT_READ, CHROME_READ, PYTHON_READ, RESTART_READ) for tail in suffixes]
        commands += [RESTART_READ.replace("Where-Object {", "Where-Object {$_;"),
                     RESTART_READ.replace(" }", "", 1),
                     RESTART_READ.replace("*http.server*", "*arbitrary*"),
                     RESTART_READ.replace("$_.CommandLine", "$(whoami)", 1),
                     RESTART_READ.replace("Win32_Process", "Win32_Process -ComputerName remote", 1),
                     RESTART_READ.replace("8941,9333,18799,19333", "0,65536"),
                     "'" + RESTART_READ + "'", "& " + RESTART_READ]
        # Default allows are not converted to denies: only the new recognition must reject these.
        for command in commands:
            with self.subTest(command=command):
                ps_rows.skip_row(self)                              # PowerShell monitor queries; the Bash loop below runs
                self.assertFalse(rules._monitor_read(command))
                with mock.patch.object(rules, "_monitor_read", return_value=False):
                    before = self.ev(command)
                self.assertEqual(self.ev(command), before)
        for query in (PORT_READ, CHROME_READ, PYTHON_READ, RESTART_READ):
            with self.subTest(query=query):
                with mock.patch.object(rules, "_monitor_read", return_value=False):
                    before = self.ev(query, "Bash")
                self.assertEqual(self.ev(query, "Bash"), before)

    @ps_rows.windows_only
    def test_literal_secret_config_write_and_process_tails_keep_their_gates(self):
        for suffix, want in (("; Get-Content state/x", ("deny", "secret")),
                             (f"; Set-Content {(config.REPO / 'room/rules.py').as_posix()} x", ("escalate", "config surface")),
                             ("; Stop-Process -Id 1", ("escalate", "process"))):
            with self.subTest(suffix=suffix):
                # The nonrecursive port query has no inherited holder-cwd ambiguity.
                verdict = self.ev(PORT_READ + suffix)
                self.assertEqual((verdict["disposition"], verdict["class"]), want, verdict)
