"""The start-page contract between upstream's frame and the Rust tsar-frame (plan CP3 Task 3.3): both run the same fixture
table, crates/tsar-frame/tests/fixtures/pick_home.json. This side runs it against upstream's own `pick_home`,
`registered_room`, `room_origin` and `read_last_room`, loaded out of frame/host.py with `ast` (the module imports
ctypes.windll and pystray at the top, so it cannot be imported on Linux). The Rust side is home.rs `home_fixture_table_matches_upstream`.

frame/ was removed in CP6 (docs/port/decisions.md 18), so the source is read, read-only, from the upstream commit the port was
imported at (NOTICE's "Imported commit"), with `git show`.

    uv run --python .venv python -m unittest room.tests.test_pick_home_drift -v
"""
import ast
import json
import logging
import pathlib
import subprocess
import tempfile
import unittest
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "crates" / "tsar-frame" / "tests" / "fixtures" / "pick_home.json"
HOST = ROOT / "frame" / "host.py"
UPSTREAM_SHA = "376a3990ecf52efe6d78314909cbb4a657a953b1"     # upstream/main as imported (CP1 Task 1.2)
NAMES = ("pick_home", "registered_room", "room_origin", "read_last_room")


def host_source():
    """frame/host.py's text: the file while it is still here, else the imported upstream commit's copy."""
    if HOST.is_file():
        return HOST.read_text(encoding="utf-8")
    return subprocess.run(["git", "-C", str(ROOT), "show", f"{UPSTREAM_SHA}:frame/host.py"], check=True,
                          capture_output=True, text=True, encoding="utf-8").stdout


def load_upstream():
    """The four functions, compiled from their own defs only, in a namespace holding just what they reference."""
    tree = ast.parse(host_source())
    defs = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in NAMES]
    missing = set(NAMES) - {d.name for d in defs}
    if missing:
        raise AssertionError(f"frame/host.py no longer defines {sorted(missing)}")
    ns = {"json": json, "urllib": urllib, "log": logging.getLogger("frame"),
          "probe_room": lambda room_id, origin: False}
    exec(compile(ast.Module(body=defs, type_ignores=[]), str(HOST), "exec"), ns)     # noqa: S102 - upstream's own code
    return ns


class PickHomeDrift(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.up = load_upstream()
        cls.table = json.loads(FIXTURE.read_text(encoding="utf-8"))

    def test_the_source_commit_is_the_one_notice_names(self):
        notice = (ROOT / "NOTICE").read_text(encoding="utf-8")
        self.assertIn(f"Imported commit: {UPSTREAM_SHA}", notice)

    def test_the_table_is_not_empty(self):
        self.assertGreaterEqual(sum(len(self.table[name]) for name in NAMES), 30)

    def test_pick_home(self):
        for case in self.table["pick_home"]:
            with self.subTest(case=case["name"]):
                asked = []

                def probe(room_id, origin, up=frozenset(case["up"])):
                    asked.append([room_id, origin])
                    return room_id in up
                got = self.up["pick_home"](case["rows"], case["last"], case["steward_port"], probe)
                self.assertEqual(got, case["expect"])
                if "asked" in case:
                    self.assertEqual(asked, case["asked"])
                if "never_asked" in case:
                    self.assertNotIn(case["never_asked"], [room_id for room_id, _ in asked])

    def test_registered_room(self):
        for case in self.table["registered_room"]:
            with self.subTest(url=case["url"], rows=case["rows"]):
                self.assertEqual(self.up["registered_room"](case["url"], case["rows"]), case["expect"])

    def test_room_origin(self):
        for case in self.table["room_origin"]:
            with self.subTest(row=case["row"]):
                self.assertEqual(self.up["room_origin"](case["row"]), case["expect"])

    def test_read_last_room(self):
        logging.getLogger("frame").addHandler(logging.NullHandler())
        for case in self.table["read_last_room"]:
            with self.subTest(file=case["file"]), tempfile.TemporaryDirectory() as d:
                state = pathlib.Path(d)
                if case["file"] is not None:
                    (state / "lastroom.json").write_text(case["file"], encoding="utf-8")
                self.assertEqual(self.up["read_last_room"](state), case["expect"])


if __name__ == "__main__":
    unittest.main()
