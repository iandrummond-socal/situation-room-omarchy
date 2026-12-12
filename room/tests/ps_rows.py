"""PowerShell judge rows on POSIX (port policy, docs/port/decisions.md: a PowerShell call is refused by name in rules.judge).

On Linux room.rules answers every PowerShell call with "a PowerShell command is not judged on this system", so a judge row written
for the PowerShell tool has nothing to prove there. The row stays and runs on Windows unchanged; on POSIX it is skipped at the
narrowest level that holds only PowerShell rows:

    a test whose every row is PowerShell    @ps_rows.windows_only       (unittest.skipUnless(platform.IS_WINDOWS, REASON))
    one PowerShell row among bash rows      ps_rows.skip_row(self, tool), inside that row's `with self.subTest(...)`

Where a skipped rule also applies to bash and no bash row covers it on POSIX, the test carries a POSIX twin of the row
(tool "Bash") so coverage is not silently lost.
"""
import unittest

from room import platform

REASON = "PowerShell rows are not judged on Linux"
windows_only = unittest.skipUnless(platform.IS_WINDOWS, REASON)


def skip_row(test, tool="PowerShell"):
    """Skip the current subtest when `tool` is PowerShell and this is not Windows. Only inside `with test.subTest(...)`: called
    outside one it would skip the rest of the whole test, bash rows included, so it refuses instead."""
    if tool != "PowerShell" or platform.IS_WINDOWS:
        return
    if getattr(test, "_subtest", None) is None:
        raise AssertionError("ps_rows.skip_row outside a subTest would skip the whole test; use ps_rows.windows_only or a subTest")
    test.skipTest(REASON)
