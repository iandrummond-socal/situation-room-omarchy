"""P49-10: a rules pin module's checkout root.

rules.toml spells the source checkout as @ROOT@, which rules.py expands from config.SOURCE_ROOT. A pin module whose fixtures
spell the checkout as one literal root pins SOURCE_ROOT to it for the module, so those fixtures judge the same wherever the
suite runs (a worktree included); tree=True pins PROJECT_DIR with it, so a path under that root is inside the project tree for
resolve whatever checkout the suite runs from. The new root's own proofs are room/tests/test_root_token.py, which names its root.

    def setUpModule():
        rootfix.pin(REPO)
"""
import pathlib
import unittest
from unittest import mock

from room import config, resolve
from room import platform as room_platform


def pin(root, tree=False, projects=None):
    """Patch config.SOURCE_ROOT to `root` for the calling module. tree=True also patches config.PROJECT_DIR, the tree resolve judges
    a path against, for a module whose fixtures name a path under `root` that must read as inside the project (it also makes `root`
    main's checkout for a protected write, so a module that writes there leaves it False). projects=<folder> patches
    resolve.PROJECTS_ROOT, the machine's configured projects root: a path under it is in the tree without being main's checkout.
    Undone when the module finishes."""
    patches = [(config, "SOURCE_ROOT", pathlib.Path(root))]
    if tree:
        patches.append((config, "PROJECT_DIR", pathlib.Path(root)))
    if projects:
        patches.append((resolve, "PROJECTS_ROOT", projects))
    for target, name, value in patches:
        patcher = mock.patch.object(target, name, value)
        patcher.start()
        unittest.addModuleCleanup(patcher.stop)


def native(path):
    """A fixture path written in Windows spelling, in the running system's: unchanged on Windows; on POSIX the drive dropped and
    every backslash a slash (`C:\\projects\\sample` -> `/projects/sample`), so a pin and the paths judged against it keep the
    same shape on both systems. For a module's pins and its POSIX twins; a row that tests a Windows spelling stays Windows-only."""
    if room_platform.IS_WINDOWS:
        return path
    text = str(path).replace("\\", "/")
    if len(text) >= 2 and text[1] == ":" and text[0].isalpha():
        text = text[2:] or "/"
    return text
