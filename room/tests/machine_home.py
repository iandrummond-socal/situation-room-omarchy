"""A scratch machine home for tests that write the machine's TSaR folder (machine\\, switchboard_secret\\, rooms\\, app\\ ...).

Patching LOCALAPPDATA alone isolates a test on Windows only: on POSIX room.platform.data_root() is $XDG_DATA_HOME/tsar
(default ~/.local/share/tsar), so such a test reads and writes the member's real registry. `isolate` points every root
room.platform computes at a temporary folder, on both systems, for the test's life, and restores the environment after:

    Windows   LOCALAPPDATA and USERPROFILE -> <tmp>\\local, <tmp>\\profile
    POSIX     HOME -> <tmp>/home; XDG_DATA_HOME, XDG_CONFIG_HOME, XDG_CACHE_HOME, XDG_STATE_HOME under it; XDG_RUNTIME_DIR unset

It returns platform.data_root() there (the folder upstream spells %LOCALAPPDATA%\\TSaR), so a test asserts against that
rather than spelling LOCALAPPDATA\\TSaR. `refuse_real_home` is the tripwire: a test module that calls it in setUpModule fails
by name if anything resolves the machine home outside a temporary folder.
"""
import os
import pathlib
import tempfile
from unittest import mock

from room import platform

XDG = ("XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR")


def environ(base):
    """-> (the variables to set, the variables to remove) that put every machine root under the folder `base`."""
    base = pathlib.Path(base)
    if platform.IS_WINDOWS:
        return {"LOCALAPPDATA": str(base / "local"), "USERPROFILE": str(base / "profile")}, ()
    home = base / "home"
    return {"HOME": str(home), "XDG_DATA_HOME": str(home / ".local" / "share"), "XDG_CONFIG_HOME": str(home / ".config"),
            "XDG_CACHE_HOME": str(home / ".cache"), "XDG_STATE_HOME": str(home / ".local" / "state")}, ("XDG_RUNTIME_DIR",)


def data_root_under(base):
    """-> the data root `environ(base)` gives, computed without touching the environment (for a child process's env)."""
    base = pathlib.Path(base)
    return base / "local" / "TSaR" if platform.IS_WINDOWS else base / "home" / ".local" / "share" / "tsar"


def child_env(base, environ_=None, **extra):
    """-> a copy of `environ_` (default os.environ) with every ROOM_* removed and the machine home moved under `base`."""
    values, drop = environ(base)
    env = {k: v for k, v in (os.environ if environ_ is None else environ_).items() if not k.startswith("ROOM_") and k not in drop}
    env.update(values, **extra)
    return env


def frame_on_path(test, folder):
    """POSIX: a stub `tsar-frame` in `folder`, put first on PATH until the test ends (room.init's product-clone check wants
    the native frame there). Windows: nothing; the frame there is the clone's frame\\run.cmd."""
    if platform.IS_WINDOWS:
        return
    folder = pathlib.Path(folder)
    folder.mkdir(parents=True, exist_ok=True)
    frame = folder / "tsar-frame"
    frame.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    frame.chmod(0o755)
    patch = mock.patch.dict(os.environ, {"PATH": f"{folder}{os.pathsep}{os.environ.get('PATH', '')}"})
    patch.start()
    test.addCleanup(patch.stop)


def isolate(test, base=None):
    """Point the machine home at a temporary folder (or at `base`, made if missing) until the test ends. -> data_root() there.
    The home folder itself is created, so the HOME fence (platform._fence) resolves it; nothing under it is."""
    if base is None:
        tmp = tempfile.TemporaryDirectory()
        test.addCleanup(tmp.cleanup)
        base = tmp.name
    base = pathlib.Path(base).resolve()
    values, drop = environ(base)
    patch = mock.patch.dict(os.environ, values)
    patch.start()
    test.addCleanup(patch.stop)                    # patch.dict restores the whole mapping, the removed names included
    for name in drop:
        os.environ.pop(name, None)
    for key in ("HOME", "LOCALAPPDATA", "USERPROFILE"):
        if key in values:
            pathlib.Path(values[key]).mkdir(parents=True, exist_ok=True)
    root = platform.data_root()
    refuse_real_home(root)
    return root


def refuse_real_home(root=None):
    """Raise AssertionError unless the machine home (`root`, or data_root() now) sits under the temporary folder."""
    root = pathlib.Path(os.path.realpath(root if root is not None else platform.data_root()))
    scratch = pathlib.Path(os.path.realpath(tempfile.gettempdir()))
    if scratch not in root.parents:
        raise AssertionError(f"the machine home {root} is not under {scratch}: a test would write the real machine folder")
