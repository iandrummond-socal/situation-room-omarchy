"""ENG's standalone CIM reads had three exact classes; under oc#267 (the owner 10-7) every Get-CimInstance, Get-Counter and
Get-Process read is allowed by default for every chair. A Stop-Process riding in the same command still asks.
"""

import unittest
from unittest import mock

from room import config, resolve, rules
from room import platform as room_platform
from room.tests import rootfix
from room.tests.test_roles import Frozen
from room.tests import ps_rows

WS = rootfix.native(r"C:\projects\sample\tsar\_scratch\wt\ws")      # (its POSIX spelling there, rootfix.native) a chair's own tree; the repo root holds another room's state
# ...which the registry says only while a nested room is registered, so the tests that need it register one themselves.
NESTED = [(rootfix.native("c:/projects/sample/tsar/_scratch/probe-room/state"),
           rootfix.native("c:/projects/sample/tsar/_scratch/probe-room/chairs"))]   # as resolve.real spells them
READS = [
    "Get-CimInstance Win32_OperatingSystem",
    "Get-CimInstance -ClassName Win32_OperatingSystem -Property FreePhysicalMemory,TotalVisibleMemorySize",
    'Get-CimInstance Win32_Process -Filter "Name = \'claude.exe\'" -Property ProcessId,ParentProcessId,Name,CommandLine',
    "Get-CimInstance Win32_ComputerSystem -Property TotalPhysicalMemory",
    "Get-CimInstance -Query 'SELECT * FROM Win32_Process'",
    'Get-CimInstance Win32_Process -Filter "ProcessId=45692 OR ProcessId=63000" | Select-Object ProcessId,Name | Format-Table',
]
STOPS = [
    "Get-CimInstance Win32_OperatingSystem | ForEach-Object { Stop-Process 1 }",
    'Get-CimInstance Win32_Process -Filter "ProcessId=1" | Stop-Process',
    "Get-CimInstance Win32_OperatingSystem; Stop-Process -Id 4",
]


class CimReads(Frozen):
    def setUp(self):
        super().setUp()
        self.rule = rules.Rules(config.RULES)
        self.assertIsNotNone(self.rule.current(), self.rule.error)

    def verdict(self, command, chair="cc2", tool="PowerShell"):
        return self.rule.evaluate(tool, {"command": command}, WS, WS, chair=chair)

    def test_every_read_is_default_allowed_for_every_chair_and_both_shells(self):
        for command in READS:
            for chair in ("cc2", "oc", "occ", "cxc", "x1", None):
                for tool in ("PowerShell", "Bash"):
                    with self.subTest(command=command, chair=chair, tool=tool):
                        ps_rows.skip_row(self, tool)
                        v = self.verdict(command, chair, tool)
                        self.assertEqual((v["disposition"], v["class"]), ("allow", "default"), v)

    @ps_rows.windows_only
    def test_the_scriptblock_of_a_where_object_read_is_not_a_path(self):
        cim = ("Get-CimInstance Win32_Process -Filter \"Name='chrome.exe'\" | "
               "Where-Object { $_.CommandLine -like '*p14msg*' } | Measure-Object")
        for cwd in (WS, r"C:\projects\sample\tsar\_scratch\wt\ws\sub", r"C:\projects\sample\tsar"):
            with self.subTest(cwd=cwd):
                v = self.rule.evaluate("PowerShell", {"command": cim}, cwd, WS, chair="cc2")
                self.assertEqual((v["disposition"], v["class"]), ("allow", "default"), v)

    @ps_rows.windows_only
    @mock.patch.object(resolve, "_homes", lambda: NESTED)
    def test_a_stray_brace_and_a_glob_content_read_stay_hidden(self):
        home = r"C:\Users\someone"
        for command, cwd in (("Get-Content {a,b}", home),
                             ("Get-Content C:/Users/someone/*.txt", WS),
                             ("Get-Content C:/projects/sample/tsar/*.md", WS),
                             ("Select-String -Path C:/projects/sample/tsar/* x", WS)):
            with self.subTest(command=command):
                v = self.rule.evaluate("PowerShell", {"command": command}, cwd, WS, chair="cc2")
                self.assertNotEqual(v["disposition"], "allow", v)

    @mock.patch.object(resolve, "_homes", lambda: NESTED)
    def test_recursive_grep_stays_denied_and_a_names_only_listing_is_allowed(self):
        repo, claude = rootfix.native("C:/projects/sample/tsar"), rootfix.native("C:/Users/someone/.claude/projects")
        windows = ("Select-String -Path C:/projects/sample/tsar -Recurse x",) if room_platform.IS_WINDOWS else ()   # a cmdlet
        for command in (*windows, f"grep -r x {repo}", f"grep -rn x {repo}", f"grep -r x {claude}"):
            with self.subTest(command=command):
                v = self.rule.evaluate("Bash", {"command": command}, WS, WS, chair="cc2")
                self.assertNotEqual(v["disposition"], "allow", v)
        v = self.rule.evaluate("Bash", {"command": "ls *.py"}, WS, WS, chair="cc2")
        self.assertEqual((v["disposition"], v["class"]), ("allow", "default"), v)

    @ps_rows.windows_only
    def test_a_stop_in_the_same_command_still_asks(self):
        for command in STOPS:
            for chair in ("cc2", "occ", None):
                with self.subTest(command=command, chair=chair):
                    v = self.verdict(command, chair)
                    self.assertEqual((v["disposition"], v["class"]), ("escalate", "process"), v)

    @unittest.skipIf(room_platform.IS_WINDOWS, "POSIX twin; Windows runs the PowerShell rows above")
    @mock.patch.object(resolve, "_homes", lambda: NESTED)
    def test_posix_twin_a_stray_brace_and_a_glob_content_read_stay_hidden(self):
        home = "/home/someone"
        for command, cwd in (("cat {a,b}", home), ("cat /home/someone/*.txt", WS),
                             (f"cat {rootfix.native('C:/projects/sample/tsar')}/*.md", WS),
                             (f"grep x {rootfix.native('C:/projects/sample/tsar')}/*", WS)):
            with self.subTest(command=command):
                v = self.rule.evaluate("Bash", {"command": command}, cwd, WS, chair="cc2")
                self.assertNotEqual(v["disposition"], "allow", v)

    @unittest.skipIf(room_platform.IS_WINDOWS, "POSIX twin; Windows runs the PowerShell rows above")
    def test_posix_twin_a_stop_in_the_same_bash_command_still_asks(self):
        for command in ("ps -eo pid,comm | xargs kill", "pgrep -f python | xargs kill", "ps -p 1; kill -9 4"):
            for chair in ("cc2", "occ", None):
                with self.subTest(command=command, chair=chair):
                    v = self.verdict(command, chair, "Bash")
                    self.assertEqual((v["disposition"], v["class"]), ("escalate", "process"), v)
