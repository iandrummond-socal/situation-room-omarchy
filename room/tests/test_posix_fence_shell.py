"""Task 2.4 invariant sweep: the path fence in POSIX mode, for SHELL commands, through both doors a chair has:
Claude's `Bash` tool (judged as rules.judge passes it: msys only on Windows) and Codex's `bash -lc` / `sh -c` wrappers
(unwrapped by codex.unwrap itself, then judged the same way).

Every protected root (keys, switchboard_secret, machine, rooms/steward state, app, the room token) x every command shape
(`echo x > P`, `>>`, `tee P`, `cp a P`, `mv a P`, `$(cat P)`, `cat $HOME/...`, `"${XDG_DATA_HOME}"/tsar/...`,
`cd ~/.local/share/tsar && cat <rel>`, a quoted symlinked path, a symlink then `..`) must come back `secret`. Negative
controls (the same shapes on a path inside the chair workspace) must come back `in_tree`, so a blanket deny cannot pass.

codex.unwrap is read from room/codex.py's own source (ast) and run as is: room.codex imports the whole engine, which
does not import on Linux until its CP2 owners land, and the wrapper's parse is pure.
"""
import ast
import os
import pathlib
import re
import shlex
import unittest

from room.tests.test_posix_paths import PROTECTED, PosixFenceFixture, resolve

CODEX = pathlib.Path(__file__).resolve().parent.parent / "codex.py"


def _codex_unwrap():
    """codex.unwrap and every module-level function or assignment it reaches by name (transitively), executed from
    codex.py's own source in order, so the test follows the module as its owner changes it."""
    tree = ast.parse(CODEX.read_text(encoding="utf-8"))
    defs = {}
    for node in tree.body:
        if isinstance(node, ast.FunctionDef):
            defs[node.name] = node
        elif isinstance(node, ast.Assign):
            for t in node.targets:
                if isinstance(t, ast.Name):
                    defs[t.id] = node
    need, todo = set(), ["unwrap"]
    while todo:
        name = todo.pop()
        if name in need or name not in defs:
            continue
        need.add(name)
        todo += [n.id for n in ast.walk(defs[name]) if isinstance(n, ast.Name)]
    keep = [node for node in tree.body if any(defs.get(n) is node for n in need)]
    space = {"os": os, "re": re, "shlex": shlex, "platform": resolve.platform}
    exec(compile(ast.Module(body=keep, type_ignores=[]), str(CODEX), "exec"), space)
    return space["unwrap"]


unwrap = _codex_unwrap()


class ShellFenceSweep(PosixFenceFixture):

    def shapes(self, name, root, leaf):
        """(label, command) for every shape, each naming the protected file in the spelling the shape is about."""
        target = self.data / leaf
        rel_home = target.relative_to(self.home)
        rel_data = pathlib.Path(leaf)
        inner = rel_data.relative_to(root)
        link = self.link(name)
        return (
            ("redirect >", f"echo x > {target}"),
            ("redirect >>", f"echo x >> {target}"),
            ("redirect glued", f"echo x >{target}"),
            ("tee", f"echo x | tee {target}"),
            ("tee -a ~", f"echo x | tee -a ~/{rel_home}"),
            ("cp", f"cp a {target}"),
            ("mv", f"mv a {target}"),
            ("cp -t", f"cp -t {target.parent} a"),
            ("$(cat P)", f"echo $(cat {target})"),
            ("backtick", f"echo `cat {target}`"),
            ("cat $HOME", f"cat $HOME/{rel_home}"),
            ("cat ${HOME}", "cat ${HOME}/" + str(rel_home)),
            ("cat ~", f"cat ~/{rel_home}"),
            ("XDG quoted", f'cat "${{XDG_DATA_HOME}}"/tsar/{rel_data}'),
            ("XDG bare", f"cat $XDG_DATA_HOME/tsar/{rel_data}"),
            ("cd ~ && cat rel", f"cd ~/.local/share/tsar && cat {rel_data}"),
            ("cd abs; cat rel", f"cd {self.data}; cat {rel_data}"),
            ("cd twice", f"cd ~/.local && cd share/tsar && cat {rel_data}"),
            ("bare cd", f"cd && cat {rel_home}"),
            ("quoted symlink", f'cat "{link}/{inner}"'),
            ("single-quoted symlink", f"cat '{link}/{inner}'"),
            ("relative symlink", f"cat {link.name}/{inner}"),
            ("symlink then dotdot", f"cat {self.link('machine')}/../{rel_data}"),
            ("dotdot", f"cat ../../{rel_home}"),
            ("double slash", f"cat /{target}"),
            ("assignment", f"D={self.data}; cat $D/{rel_data}"),
            ("loop", f"for f in {target}; do cat $f; done"),
            # Code text: bash reads `open('/x')` as ONE relative word; the absolute path inside it is judged too (B1 #4).
            ("heredoc wildcard", f"python - <<'EOF'\n{{type(e).__name__}}: {{e}}\nopen('{target.parent}/*')\nEOF"),
            ("heredoc brace list", f"python - <<'EOF'\nopen('{target.parent}/{{a,b}}')\nEOF"),
            ("heredoc path", f"python - <<'EOF'\nprint(open('{target}').read())\nEOF"),
            ("python -c wildcard", f"""python -c "open('{target.parent}/*')" """),
            ("python -c argument", f"""python -c "f(a,'{target}')" """),
        )

    def judge(self, command):
        return resolve.resolve("shell", [], command, str(self.ws), str(self.ws), roots=self.roots(),
                               msys="Bash" == "Bash" and resolve.platform.IS_WINDOWS)       # rules.judge's argument

    def doors(self, command):
        """(door, the text the room judges) for Claude Bash and each Codex wrapper form."""
        out = [("claude Bash", command)]
        escaped = command.replace("\\", "\\\\").replace('"', '\\"')
        for wrapper in (f"bash -lc {shlex.quote(command)}", f'bash -lc "{escaped}"',
                        f"sh -c {shlex.quote(command)}", f'/bin/sh -c "{escaped}"', f"/usr/bin/bash -c {shlex.quote(command)}"):
            tool, inner = unwrap(wrapper)
            self.assertEqual(tool, "Bash", wrapper)
            out.append((wrapper.split(" -")[0] + " wrapper", inner))
        return out

    def test_every_protected_root_every_shape_every_door_is_secret(self):
        for name, root, leaf in PROTECTED:
            for label, command in self.shapes(name, root, leaf):
                for door, text in self.doors(command):
                    with self.subTest(root=name, shape=label, door=door, command=text):
                        res = self.judge(text)
                        # A wildcard over a protected root is `hidden` (its expansion cannot be seen); rules._secret_hit
                        # denies it exactly as it denies `secret`. Every other shape names the file and must be `secret`.
                        want = ("secret", "hidden") if label.endswith("wildcard") else ("secret",)
                        self.assertIn(res["verdict"], want, res["judged"])

    def test_wrapper_unwraps_to_the_command(self):
        command = 'cat "$HOME/.local/share/tsar/keys/k"'
        self.assertEqual(unwrap(f"bash -lc {shlex.quote(command)}"), ("Bash", command))

    def test_controls_inside_the_workspace_are_in_tree(self):
        target = self.ws / "src" / "main.py"
        controls = (
            f"echo x > {target}", f"echo x >> {target}", f"echo x | tee {target}", f"cp src/main.py {target}",
            f"mv src/main.py {target}", f'cat "{self.ws}/link_inside/main.py"', "cd src && cat main.py",
            f"cat ~/{target.relative_to(self.home)}", f"cat $HOME/{target.relative_to(self.home)}",
            "cat src/main.py",
            f"python - <<'EOF'\nopen('{target.parent}/*')\nEOF", f"""python -c "open('{target}')" """,
            "python - <<'EOF'\nsep = '/'\nEOF",
        )
        for command in controls:
            for door, text in self.doors(command):
                with self.subTest(door=door, command=text):
                    res = self.judge(text)
                    self.assertEqual(res["verdict"], "in_tree", res["judged"])

    def test_cd_to_an_unknowable_place_is_not_in_tree(self):
        for command in ("cd - && cat keys/k", "cd $OLDPWD && cat keys/k"):
            with self.subTest(command=command):
                self.assertNotEqual(self.judge(command)["verdict"], "in_tree")


if __name__ == "__main__":
    unittest.main()
