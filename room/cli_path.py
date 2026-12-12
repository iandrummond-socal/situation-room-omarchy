"""orch#411 / P49-35: where a CLI the room runs lives, for a daemon whose PATH is not the person's.

A Task Scheduler launch carries the PATH its task was made with, and the claude native installer puts claude.exe in ~\\.local\\bin without
ever adding that folder to the User PATH. find() asks the daemon's own PATH, then the machine and user PATH as Windows holds them now
(gh_remote.current_which), then, for claude only, that one folder. None when nobody has it: the caller says so by name.

POSIX (the Linux port): the same order, with `~/.local/bin/claude` as claude's folder, and every hit resolved to the REAL binary
(real_binary): symlinks are followed, and a hit whose real path is the mise executable (a mise command wrapper or shim) is answered by
`mise which <tool>`. A wrapper mise cannot resolve is MiseWrapperRefused, by name, never returned: the room runs and pins binaries, not
mise. The Codex npm layout on Linux (`@openai/codex-linux-<arch>/vendor/<arch>-unknown-linux-musl/...`) is read by native_codex, so a pin
records the native binary and never the `codex.js` launcher in front of it.
"""
import glob
import os
import pathlib
import subprocess

from . import gh_remote, platform, preview_setup

MISE = "mise"                                              # any file of this name is the mise executable, wherever it is installed
MISE_TIMEOUT_S = 30
# The Codex npm package's native build per machine (os.uname().machine): the optional-dependency package and its vendor triple.
CODEX_NPM = {"x86_64": ("codex-linux-x64", "x86_64-unknown-linux-musl"),
             "aarch64": ("codex-linux-arm64", "aarch64-unknown-linux-musl")}


class CliPathError(RuntimeError):
    """A CLI that is there but cannot be resolved to one real binary. The message names the path and why."""


class MiseWrapperRefused(CliPathError):
    """A path whose real file is the mise executable, and mise did not name a real binary behind it."""


def is_mise(path):
    """True when `path`'s real file is the mise executable (/usr/bin/mise, or any file named mise)."""
    return os.path.basename(os.path.realpath(path)) == MISE


def refuse_mise(path, what="this"):
    """-> path, unchanged, when its real file is not mise. Otherwise MiseWrapperRefused naming `what`: a pin of the mise executable would
    hash mise, and run whatever tool mise picks in the folder it starts in."""
    if is_mise(path):
        raise MiseWrapperRefused(f"{what} {path} resolves to the mise executable ({os.path.realpath(path)}), not a real binary: pin the file "
                                 f"`mise which <tool>` names instead")
    return path


def real_binary(path, tool, run=None):
    """POSIX: -> the real file behind `path`, symlinks followed. When that is the mise executable, `mise which <tool>` (asked from $HOME, so
    the person's global mise config answers, not the daemon's working folder) names the binary, and its real path is returned.
    Raises MiseWrapperRefused when mise cannot run, names nothing, names a missing file, or names mise again."""
    real = os.path.realpath(path)
    if not is_mise(real):
        return real
    run = run or subprocess.run
    try:
        done = run([real, "which", tool], capture_output=True, text=True, timeout=MISE_TIMEOUT_S, cwd=os.path.expanduser("~"),
                   stdin=subprocess.DEVNULL)
    except (OSError, subprocess.SubprocessError) as exc:
        raise MiseWrapperRefused(f"{path} is a mise command wrapper ({real}) and `mise which {tool}` did not run ({type(exc).__name__})") from None
    lines = (done.stdout or "").strip().splitlines()
    answer = lines[-1].strip() if done.returncode == 0 and lines else ""
    if not answer or not os.path.isabs(answer):
        said = ((done.stderr or "").strip().splitlines() or [""])[0][:200]
        raise MiseWrapperRefused(f"{path} is a mise command wrapper ({real}) and `mise which {tool}` named no binary "
                                 f"(exit {done.returncode}{': ' + said if said else ''}); activate {tool} with `mise use -g {tool}`, or pass its real path")
    resolved = os.path.realpath(answer)
    if is_mise(resolved):
        raise MiseWrapperRefused(f"`mise which {tool}` answered {answer}, which is mise again ({resolved}), not a real binary")
    if not os.path.isfile(resolved):
        raise MiseWrapperRefused(f"`mise which {tool}` answered {answer}, and no file is there")
    return resolved


def codex_npm_layout():
    """-> (package, triple) of the Codex npm package's native build for this machine, or CliPathError naming the machine."""
    machine = os.uname().machine
    if machine not in CODEX_NPM:
        raise CliPathError(f"no known Codex npm build for machine {machine!r} (known: {', '.join(sorted(CODEX_NPM))})")
    return CODEX_NPM[machine]


def _is_script(path):
    try:
        with open(path, "rb") as fh:
            return fh.read(2) == b"#!"
    except OSError:
        return False


def native_codex(path):
    """POSIX: -> the native Codex binary for `path` (already real). A native file is itself. The npm launcher (`@openai/codex/bin/codex.js`,
    a `#!` script) is followed to the one `codex` file under its package's `vendor/<triple>/` (in the package, or in the
    `@openai/codex-linux-<arch>` package beside or inside it). None or several is CliPathError, by name: a pin of the launcher would not
    notice the binary it runs changing."""
    if not _is_script(path):
        return path
    real = pathlib.Path(path)
    pkg = next((p for p in real.parents if p.name == "codex" and p.parent.name == "@openai"), None)
    if pkg is None:
        raise CliPathError(f"{path} is a script, not the codex binary, and it is not inside an @openai/codex npm package: pass the native binary")
    package, triple = codex_npm_layout()
    patterns = (pkg / "vendor" / triple, pkg / "node_modules" / "@openai" / package / "vendor" / triple,
                pkg.parent / package / "vendor" / triple)
    found = sorted({os.path.realpath(hit) for base in patterns for hit in glob.glob(os.path.join(glob.escape(str(base)), "**", "codex"),
                                                                                    recursive=True)
                    if os.path.isfile(hit) and not _is_script(hit)})
    if not found:
        raise CliPathError(f"{path} is the npm launcher, and no native codex is under {pkg} for {package}/vendor/{triple}: reinstall Codex, "
                           "or pass the native binary")
    if len(found) > 1:
        raise CliPathError(f"{path} is the npm launcher, and several native codex builds are under {pkg}, so none is chosen: "
                           + ", ".join(found))
    return found[0]


def find(name):
    if preview_setup.vendor_selected(name):                    # a friends-preview machine: its recorded, pinned CLI or none, never whatever is on the PATH
        exe = preview_setup.vendor_exe(name)
        return str(exe) if exe else None
    found = gh_remote.current_which(name)
    if platform.IS_WINDOWS:
        if found or name != "claude":
            return found
        native = pathlib.Path.home() / ".local" / "bin" / "claude.exe"
        return str(native) if native.is_file() else None
    if found:
        return real_binary(found, name)
    if name != "claude":
        return None
    native = pathlib.Path.home() / ".local" / "bin" / "claude"
    return real_binary(str(native), name) if native.is_file() else None
