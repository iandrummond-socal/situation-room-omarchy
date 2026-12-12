"""room.pin_codex (P49-33): pin the person's Codex build in the machine config, the one `codex_pin` key, echo-checked.

    python -m room.pin_codex [--exe PATH] [--replace]

A fresh machine has no pin, so no Codex seat boots and review runs LIMITED (models.review_mode). This finds the codex.exe (--exe, else the one
under `npm root -g`\\@openai), checks it answers `--version`, hashes it, generates its protocol schema and hashes that, and writes
{exe, exe_sha256, schema_sha256} through machine_config.set_key (temp-validate, os.replace, read-back). The other keys are kept as they are.

Every PREFLIGHT refusal writes nothing and names why: no machine config, no exe or several, a build that does not answer --version, a failed
schema generation, a pin the reader would refuse, or a DIFFERENT pin already set (--replace). The same pin again is echoed and the file is not
replaced. A read-back that disagrees AFTER the replace fails loudly and says the file may have changed. A running Steward or room reads the pin at
boot; restart it to take the new one.

POSIX (the Linux port): the exe is the REAL binary, never what PATH holds in front of it. --exe, else `codex` on PATH, else the one native
build under `npm root -g`/@openai (cli_path.codex_npm_layout), is resolved by cli_path: symlinks followed, a mise command wrapper answered by
`mise which codex`, the npm `codex.js` launcher followed to its native build. A path whose real file is still the mise executable is REFUSED
(MiseWrapperRefused, a PinCodexError here): a pin of mise would hash mise and run whichever codex mise picks.

Imports no room.config or room.codex (a bare machine has no registry, and config binds a room home at import): the hash and the schema file name
are local, and room/tests/test_pin_codex.py pins them to codex.sha256_file and codex.MANIFEST.
"""
import argparse
import glob
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

from . import cli_path, machine_config, platform

SCHEMA_FILE = "codex_app_server_protocol.v2.schemas.json"
VERSION_RE = re.compile(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?")
NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)


class PinCodexError(RuntimeError):
    """A refusal or a failed read-back. The message names the file or the build."""


def _sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest().upper()


def find_exe(run=subprocess.run):
    """The one codex.exe under `npm root -g`\\@openai, or PinCodexError (none, several, or no npm). POSIX: find_exe_posix."""
    if not platform.IS_WINDOWS:
        return find_exe_posix(run)
    npm = shutil.which("npm")
    if not npm:
        raise PinCodexError("npm was not found, so the Codex install cannot be located: pass --exe <path to codex.exe>")
    try:
        root = run([npm, "root", "-g"], capture_output=True, text=True, timeout=60, creationflags=NO_WINDOW).stdout.strip()
    except (OSError, subprocess.SubprocessError) as exc:
        raise PinCodexError(f"`npm root -g` failed ({type(exc).__name__}): pass --exe <path to codex.exe>") from None
    found = sorted(glob.glob(os.path.join(root, "@openai", "**", "codex.exe"), recursive=True)) if root else []
    if not found:
        raise PinCodexError(f"no codex.exe under {root or 'the npm global folder'}\\@openai: install Codex, or pass --exe <path to codex.exe>")
    if len(found) > 1:
        raise PinCodexError("several codex.exe found, so none is chosen: pass --exe with one of " + ", ".join(found))
    return os.path.abspath(found[0])


def real_exe(exe, run=subprocess.run):
    """POSIX: -> the native codex binary `exe` stands for (cli_path.real_binary, then cli_path.native_codex), never the mise executable.
    Every failure is a PinCodexError naming the path; nothing is written."""
    try:
        real = cli_path.native_codex(cli_path.real_binary(exe, "codex", run))
        return cli_path.refuse_mise(real, "the codex to pin")
    except cli_path.CliPathError as exc:
        raise PinCodexError(f"{exc}") from None


def find_exe_posix(run=subprocess.run):
    """POSIX: `codex` on PATH, resolved to its real native binary; else the one native build under `npm root -g`/@openai for this machine
    (@openai/codex-linux-<arch>/vendor/<triple>/.../codex). PinCodexError when neither has one, or the npm folder has several."""
    on_path = shutil.which("codex")
    if on_path:
        return real_exe(on_path, run)
    npm = shutil.which("npm")
    if not npm:
        raise PinCodexError("codex is not on PATH and npm was not found, so the Codex install cannot be located: pass --exe <path to codex>")
    try:
        root = run([npm, "root", "-g"], capture_output=True, text=True, timeout=60).stdout.strip()
    except (OSError, subprocess.SubprocessError) as exc:
        raise PinCodexError(f"`npm root -g` failed ({type(exc).__name__}): pass --exe <path to codex>") from None
    try:
        package, triple = cli_path.codex_npm_layout()
    except cli_path.CliPathError as exc:
        raise PinCodexError(f"{exc}: pass --exe <path to codex>") from None
    pattern = os.path.join(glob.escape(root), "@openai", "**", package, "vendor", triple, "**", "codex") if root else None
    found = sorted({os.path.realpath(p) for p in glob.glob(pattern, recursive=True) if os.path.isfile(p)}) if pattern else []
    if not found:
        raise PinCodexError(f"codex is not on PATH and no {package}/vendor/{triple} build is under {root or 'the npm global folder'}/@openai: "
                            "install Codex, or pass --exe <path to codex>")
    if len(found) > 1:
        raise PinCodexError("several codex builds found, so none is chosen: pass --exe with one of " + ", ".join(found))
    return real_exe(found[0], run)


def _version(exe, run):
    try:
        done = run([exe, "--version"], capture_output=True, text=True, timeout=30, creationflags=NO_WINDOW)
    except (OSError, subprocess.SubprocessError) as exc:
        raise PinCodexError(f"{exe} did not run ({type(exc).__name__})") from None
    found = VERSION_RE.search(done.stdout or "") if done.returncode == 0 else None
    if not found:
        raise PinCodexError(f"{exe} does not answer --version as Codex does (exit {done.returncode})")
    return found.group(0)


def _schema_sha(exe, run):
    with tempfile.TemporaryDirectory() as folder:
        try:
            done = run([exe, "app-server", "generate-json-schema", "--out", folder], capture_output=True, text=True, timeout=120,
                       creationflags=NO_WINDOW)
        except (OSError, subprocess.SubprocessError) as exc:
            raise PinCodexError(f"schema generation did not run ({type(exc).__name__})") from None
        path = os.path.join(folder, SCHEMA_FILE)
        if done.returncode != 0 or not os.path.isfile(path):
            raise PinCodexError(f"schema generation failed (exit {done.returncode}): {(done.stderr or '').strip()[:300]}")
        return _sha256(path)


def _same(left, right):
    """Two pins equal after hash case and path case are folded (a hand-written pin may be lower-case)."""
    def fold(pin):
        return (os.path.normcase(os.path.normpath(pin["exe"])), pin["exe_sha256"].upper(), pin["schema_sha256"].upper())
    return fold(left) == fold(right)


def verify(file=None, runner=subprocess.run):
    """Does the machine config's pin still name the build on this machine? Pure reads: nothing is written. -> the pin when whole; PinCodexError
    names what is off (no pin, the exe gone, either hash differs). Generating the schema takes seconds: a caller that asks often caches the answer."""
    where = pathlib.Path(file) if file else machine_config.path()
    pin = machine_config.load(where).get(machine_config.CODEX_PIN_KEY)
    if not pin:
        raise PinCodexError("no Codex build is pinned")
    if not os.path.isfile(pin["exe"]):
        raise PinCodexError(f"the pinned codex is not at {pin['exe']}")
    if _sha256(pin["exe"]) != pin["exe_sha256"].upper():
        raise PinCodexError("the codex at the pinned path is not the pinned build")
    if _schema_sha(pin["exe"], runner) != pin["schema_sha256"].upper():
        raise PinCodexError("the pinned codex speaks a different protocol schema than the pin")
    return pin


def run(exe=None, replace=False, file=None, runner=subprocess.run):
    """Pin `exe` (else the npm global one). -> {"action": "set" | "replaced" | "unchanged", "file", "version", "codex_pin", "was"};
    raises PinCodexError or MachineConfigError."""
    where = pathlib.Path(file) if file else machine_config.path()
    if not where.is_file():
        raise PinCodexError(f"{machine_config.FILE} is missing at {where}; this sets one key on a seeded machine: run `python -m room.init` first")
    document = machine_config.load(where)
    exe = os.path.abspath(exe) if exe else find_exe(runner)
    if not os.path.isfile(exe):
        raise PinCodexError(f"no codex at {exe}")
    if not platform.IS_WINDOWS:
        exe = real_exe(exe, runner)                 # the real native binary; the mise executable is refused here, before anything runs
    version = _version(exe, runner)
    pin = {"exe": exe, "exe_sha256": _sha256(exe), "schema_sha256": _schema_sha(exe, runner)}
    try:
        machine_config.check_pin(pin)
    except ValueError as exc:
        raise PinCodexError(f"codex_pin {exc}") from None
    was = document.get(machine_config.CODEX_PIN_KEY)
    echo = {"file": str(where), "version": version, "codex_pin": pin, "was": was,
            "note": "a running Steward or room keeps the pin it booted with; restart it to take this one"}
    if was and _same(was, pin):
        return {"action": "unchanged", **echo, "codex_pin": was}
    if was and not replace:
        raise PinCodexError(f"a different pin is already set ({was['exe']}); pass --replace to change it")
    try:
        held = machine_config.set_key(machine_config.CODEX_PIN_KEY, pin, where)
    except machine_config.MachineConfigError as exc:
        raise PinCodexError(f"{exc}: the file may have changed; check it before restarting anything") from None
    return {"action": "replaced" if was else "set", **echo, "codex_pin": held}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--exe", help="the codex.exe to pin (default: the one under `npm root -g`\\@openai)")
    parser.add_argument("--replace", action="store_true", help="replace a different pin that is already set")
    args = parser.parse_args(argv)
    try:
        result = run(args.exe, args.replace)
    except (PinCodexError, machine_config.MachineConfigError) as exc:
        print(f"pin_codex: {exc}", file=sys.stderr)
        return 1
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
