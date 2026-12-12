"""The Code Map runtime cache's POSIX branch (port Task 2.7): the linux-x64 Node .tar.xz, on small synthetic archives.

The pinned row's archive sha256 is the line for node-v24.22.3-linux-x64.tar.xz in nodejs.org/dist/v24.22.3/SHASUMS256.txt,
and its exeSha256 is that tarball's bin/node. Nothing here reaches a network.
"""
import base64
import copy
import hashlib
import io
import json
import os
import pathlib
import tarfile
import tempfile
import unittest
from unittest import mock

from room import codeboard_language_catalog as catalog
from room import codeboard_runtime_cache as cache
from room import platform as room_platform

ROOT = pathlib.Path(__file__).resolve().parents[2]
COMMITTED = catalog.read_manifest(ROOT / "codeboard" / "runtime-manifest.json")
SHASUMS_LINE = "4f2b175a6d53a5c617a80dba2676238a0688cef28c6da4eba35c7d844e66fcfb  node-v24.22.3-linux-x64.tar.xz"


def node_tar(top, files=None, links=(), hardlinks=(), raw_names=()):
    """A .tar.xz whose members are `files` ({name under top: bytes}), symlinks (name, target), hard links (name, target),
    and `raw_names` (exact member names, outside the top-folder prefixing) as tiny regular files."""
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w:xz") as archive:
        for name, data in (files or {}).items():
            member = tarfile.TarInfo(f"{top}/{name}")
            member.size, member.mode = len(data), 0o755
            archive.addfile(member, io.BytesIO(data))
        for name in raw_names:
            member = tarfile.TarInfo(name)
            member.size = 1
            archive.addfile(member, io.BytesIO(b"x"))
        for kind, rows in ((tarfile.SYMTYPE, links), (tarfile.LNKTYPE, hardlinks)):
            for name, target in rows:
                member = tarfile.TarInfo(f"{top}/{name}")
                member.type, member.linkname = kind, target
                archive.addfile(member)
    return out.getvalue()


def plain_tgz(files):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w:gz") as archive:
        for name, data in files.items():
            member = tarfile.TarInfo(name)
            member.size = len(data)
            archive.addfile(member, io.BytesIO(data))
    return out.getvalue()


class CommittedPin(unittest.TestCase):
    def test_the_linux_row_is_the_official_tarball_and_its_bin_node(self):
        row = COMMITTED[catalog.POSIX_NODE]
        digest, name = SHASUMS_LINE.split("  ")
        self.assertEqual(row["url"], f"https://nodejs.org/dist/v{row['version']}/{name}")
        self.assertEqual(row["archiveSha256"], digest)
        self.assertEqual(row["exe"], "node/bin/node")
        self.assertRegex(row["exeSha256"], r"^[0-9a-f]{64}$")
        self.assertEqual(set(row), set(COMMITTED["node"]))              # the same seven fields as the Windows row
        self.assertEqual(row["version"], COMMITTED["node"]["version"])

    def test_the_path_runtime_hands_the_semantic_worker_is_the_pinned_exe_on_each_system(self):
        for windows, key in ((True, "node"), (False, catalog.POSIX_NODE)):
            with mock.patch.object(room_platform, "IS_WINDOWS", windows):
                self.assertEqual(catalog.node_exe_path(), COMMITTED[key]["exe"])

    def test_the_windows_row_is_untouched_and_still_picked_on_windows(self):
        with mock.patch.object(room_platform, "IS_WINDOWS", True):
            self.assertIs(catalog.node_pin(COMMITTED), COMMITTED["node"])
        self.assertEqual(COMMITTED["node"]["exe"], "node/node.exe")

    def test_another_cpu_or_a_manifest_without_the_row_is_refused_by_name(self):
        with mock.patch.object(room_platform, "IS_WINDOWS", False):
            with mock.patch.object(catalog.host, "machine", return_value="aarch64"):
                with self.assertRaisesRegex(catalog.Unavailable, "linux-x64 only; this machine is aarch64"):
                    catalog.node_pin(COMMITTED)
            with mock.patch.object(catalog.host, "machine", return_value="x86_64"):
                older = {key: value for key, value in COMMITTED.items() if key != catalog.POSIX_NODE}
                with self.assertRaisesRegex(catalog.Unavailable, "no 'node-linux-x64' row"):
                    catalog.node_pin(older)
                with self.assertRaisesRegex(cache.CacheError, "no 'node-linux-x64' row"):
                    cache.artifacts(older)


class PosixRuntime(unittest.TestCase):
    def setUp(self):
        for patch in (mock.patch.object(room_platform, "IS_WINDOWS", False),
                      mock.patch.object(catalog.host, "machine", return_value="x86_64")):
            patch.start()
            self.addCleanup(patch.stop)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = pathlib.Path(folder.name).resolve()
        self.cache, self.out = self.base / "cache", self.base / "runtime"
        self.manifest = copy.deepcopy(COMMITTED)
        self.node = self.manifest[catalog.POSIX_NODE]
        self.top = self.node["url"].rsplit("/", 1)[1].removesuffix(".tar.xz")
        self.served = {}
        self.node["exeSha256"] = hashlib.sha256(b"node-elf").hexdigest()
        self.node["notices"] = {"LICENSE": hashlib.sha256(b"notices").hexdigest()}
        self.serve_node(node_tar(self.top, {"bin/node": b"node-elf", "LICENSE": b"notices", "README.md": b"not kept",
                                            "lib/node_modules/npm/bin/npm-cli.js": b"npm"},
                                 links=[("bin/npm", "../lib/node_modules/npm/bin/npm-cli.js")]))
        entries = {"pyright": ("langserver.index.js",), "typescript-language-server": ("lib/cli.mjs",),
                   "typescript": ("lib/tsserver.js",)}
        for package in self.manifest["packages"]:
            files = {"package/package.json": json.dumps({"version": package["version"]}).encode()}
            files.update({f"package/{notice}": b"terms" for notice in package["notices"]})
            files.update({f"package/{entry}": b"" for entry in entries[package["name"]]})
            package["notices"] = dict.fromkeys(package["notices"], hashlib.sha256(b"terms").hexdigest())
            data = plain_tgz(files)
            self.served[package["url"]] = data
            package["integrity"] = "sha512-" + base64.b64encode(hashlib.sha512(data).digest()).decode()

    def serve_node(self, data):
        self.served[self.node["url"]] = data
        self.node["archiveSha256"] = hashlib.sha256(data).hexdigest()

    def fetch(self, request, timeout):
        return io.BytesIO(self.served[request.full_url])

    def prepare(self):
        return cache.prepare(self.manifest, self.cache, open_url=self.fetch)

    def test_the_artifact_is_the_linux_tarball(self):
        names = [artifact.name for artifact in cache.artifacts(self.manifest)]
        self.assertEqual(names[0], "node-v24.22.3-linux-x64.tar.xz")
        self.assertNotIn("node-v24.22.3-win-x64.zip", names)

    def test_a_good_tarball_stages_bin_node_runnable_and_the_catalog_starts_it(self):
        self.prepare()
        count = cache.stage(self.manifest, self.cache, self.out)
        self.assertEqual(sorted(p.relative_to(self.out / "node").as_posix() for p in (self.out / "node").rglob("*")
                                if p.is_file()), ["LICENSE", "bin/node"])          # nothing else of the tarball, no link
        self.assertEqual((self.out / "node" / "bin" / "node").read_bytes(), b"node-elf")
        if not room_platform.IS_WINDOWS and os.name == "posix":
            self.assertEqual((self.out / "node" / "bin" / "node").stat().st_mode & 0o777, 0o755)
        self.assertGreater(count, 2)
        cache.check_staged(self.manifest, self.out)
        manifest = self.base / "manifest.json"
        manifest.write_text(json.dumps(self.manifest), encoding="utf-8")
        for language in catalog.LANGUAGES:
            launch = catalog.Catalog(manifest, self.out).resolve(language)
            self.assertEqual(launch.argv[0], os.path.join(str(self.out), "node", "bin", "node"))

    def test_an_archive_that_is_not_the_pin_is_refused(self):
        self.prepare()
        (self.cache / "node-v24.22.3-linux-x64.tar.xz").write_bytes(b"changed")
        with self.assertRaisesRegex(cache.CacheError, "linux-x64.tar.xz: its sha256 is not the pinned one"):
            cache.verify(self.manifest, self.cache)
        with self.assertRaisesRegex(cache.CacheError, "its sha256 is not the pinned one"):
            cache.stage(self.manifest, self.cache, self.out)
        self.assertFalse(self.out.exists())

    def test_a_binary_that_is_not_the_pin_is_refused_even_in_a_pinned_archive(self):
        self.node["exeSha256"] = "0" * 64
        with self.assertRaisesRegex(cache.CacheError, "the bin/node inside is not the pinned one"):
            self.prepare()
        self.assertEqual(list(self.cache.iterdir()), [])                     # the download was not kept

    def test_a_license_that_is_not_the_bound_one_is_refused(self):
        self.prepare()
        self.node["notices"]["LICENSE"] = "0" * 64
        with self.assertRaisesRegex(cache.CacheError, "node/LICENSE: not the file the manifest pins"):
            cache.stage(self.manifest, self.cache, self.out)
        self.assertEqual(list(self.out.iterdir()), [])

    def refused(self, data, words):
        self.serve_node(data)
        with self.assertRaisesRegex(cache.CacheError, words):
            self.prepare()
        self.assertFalse((self.cache / "node-v24.22.3-linux-x64.tar.xz").exists())
        self.assertEqual(list(self.base.rglob("escape*")), [])

    def test_unsafe_entries_refuse_the_whole_archive(self):
        good = {"bin/node": b"node-elf", "LICENSE": b"notices"}
        top = self.top
        cases = [
            (node_tar(top, good, raw_names=[f"{top}/../escape"]), r"refuses the entry '.*\.\./escape'"),
            (node_tar(top, good, raw_names=["/tmp/escape-abs"]), "refuses the entry '/tmp/escape-abs'"),
            (node_tar(top, good, raw_names=["other-top/escape"]), "refuses the entry 'other-top/escape'"),
            (node_tar(top, good, links=[("bin/evil", "../../../escape")]), r"refuses the link '.*bin/evil' -> '\.\./\.\./\.\./escape'"),
            (node_tar(top, good, links=[("bin/abs", "/etc/passwd")]), "refuses the link '.*bin/abs' -> '/etc/passwd'"),
            (node_tar(top, good, hardlinks=[("bin/hard", "../escape")]), r"refuses the link '.*bin/hard'"),
        ]
        for data, words in cases:
            with self.subTest(words=words):
                self.refused(data, words)

    def test_a_device_member_is_refused(self):
        out = io.BytesIO()
        with tarfile.open(fileobj=out, mode="w:xz") as archive:
            for name, data in (("bin/node", b"node-elf"), ("LICENSE", b"notices")):
                member = tarfile.TarInfo(f"{self.top}/{name}")
                member.size = len(data)
                archive.addfile(member, io.BytesIO(data))
            device = tarfile.TarInfo(f"{self.top}/dev-null")
            device.type = tarfile.CHRTYPE
            archive.addfile(device)
        self.refused(out.getvalue(), "refuses the entry '.*dev-null'")

    def test_bin_node_that_is_a_link_is_refused(self):
        data = node_tar(self.top, {"LICENSE": b"notices", "bin/real": b"node-elf"}, links=[("bin/node", "real")])
        self.refused(data, "bin/node is not a regular file")

    def test_a_tarball_without_bin_node_is_refused(self):
        self.refused(node_tar(self.top, {"LICENSE": b"notices"}), "holds no bin/node")


if __name__ == "__main__":
    unittest.main()
