# What upstream's agent setup guide said that is not about Windows

Upstream shipped a setup guide for a coding agent (`TSaR_Agent_Setup.md` plus `TSaR_Agent_Setup/Part-1.md` and `Part-2.md`).
It was a PowerShell walk: install Python and Git for Windows, clone to `C:\TSaR`, build `frame\.venv`, register Scheduled Tasks.
The Linux port removed the two part files in CP6 Task 6.3 (`decisions.md` 21); on Omarchy the install is `README.md`.
The parts below describe the engine, not Windows, so they are kept here, condensed.
They are upstream's statements about the engine; they were not re-proved on Linux unless `walk.md` says so.
The full text stays readable with `git show 376a3990ecf52efe6d78314909cbb4a657a953b1:TSaR_Agent_Setup/Part-1.md` (and `Part-2.md`).

## Review modes: FULL and LIMITED (upstream §1)

The mode is decided by configuration, not by what is installed: the one switch is whether the machine config pins a Codex build (`codex_pin`, set by `python -m room.pin_codex`).
Nothing else enters it: not whether Codex is signed in, and not whether a Codex chair has ever started.

- **FULL:** a Codex build is pinned.
  The review chair (REV) runs on the other vendor from the lead chair (OC) it checks.
  For REV to actually work Codex must also be signed in; FULL mode does not check that.
- **LIMITED:** no Codex build is pinned.
  REV runs on Claude too, on a different underlying model from OC's (OC on Opus gives REV Sonnet).
  Two ids of one model (for example a 1M-context variant) count as the same model.
  The room refuses a REV and OC on the same underlying model, by name: a change that would make that pair is refused, even from the cockpit, and a pair the room already holds at start stops the start.
  The cockpit shows a **Review: LIMITED** badge, read from the pin as the room found it at start; it is not proof that any chair started.
  LIMITED is a real mode, not a failure.

A pin set while the host is running takes effect only when the Steward or the room restarts.
`room.pin_codex` refuses a different pin already set unless `--replace` is given, and a read-back that disagrees with its write means the file's state is unknown: stop and look, do not re-run.

## The universal canon (upstream §9)

The universal canon is a folder of short `.md` files every chair reads at boot, the first being the owner's rules file.
A folder path may have spaces; the file names may not (letters, digits, `_`, `.`, `-`, ending `.md`).
`room.init` refuses an empty file: the person's own content is required and init authors none.
If the person has none yet, write two or three short files that say something real (how the team should work, what "done" means), and save each only after the person approves its text.

## The first room's team (upstream §14)

The bundled room's form names no roster, so it gets the default team: the lead chair (Claude, OC, which decides and coordinates) plus one each of DESK (lands finished changes), REV (reviews OC's decisions), VAL (approves and reports test runs) and QCA (checks code quality).
There is no engineer chair (ENG, which builds changes) until one is added from the cockpit's seat form.
In FULL mode REV runs on Codex; in LIMITED mode it runs on Claude on another model.
The room id is the slug of the project folder's name (`tsar` for the TSaR clone); a taken id gets a `_2` suffix.

Creating a room writes the room's instruction stubs into the project as untracked files: `AGENTS.md`, `CLAUDE.md`, `canon/BOOT.md`, `canon/changelog/` and `canon/foundation/`.
They are expected, not a problem.

The room's instruction file `@import`s the universal canon from outside the project, and Claude Code asks once per project, at an interactive start, before it loads external imports.
Create writes that per-project approval itself, so the dialog may not appear; if a chair never acknowledges its boot, look for that prompt first.

A room that refuses to start keeps its last refusal, and the switchboard's Projects row shows it as the boot failure with its time.
That time is the last failed start, not proof about the current one; a failure before the room's registry row resolves writes no new record.

## Checking it works (upstream §15)

In the room's cockpit, message the lead chair: `Call mcp__room__anchor now and list each doc it serves.`
It passes only if the list names both `TSaR_Project_Canon.md` and `TSaR_Infrastructure.md` as well as the person's universal docs, with no error.

## Refusals you may meet (upstream §16, the engine ones)

Most refusals name their cause and write nothing.
Two can leave a partial or unknown effect, and for those you stop and show the person: a `pin_codex` read-back disagreement after its write, and a `vendor_mcp` run that wrote one vendor and refused the other.

- `init: ... already exists`: the machine was seeded before. Delete nothing; ask the person.
- `<rev> (REV) and <oc> (OC) both run on <model>: LIMITED review ... needs the reviewer on a different underlying model`: pick a different model for one of them.
- `vendor_mcp` `refused: ...`: it never overwrites an existing `tsar` MCP entry; a different one is refused by field name.
- `gh_missing` / `gh_not_logged_in`: only a GitHub-backed Create needs `gh`.
- A canon listing that says "MANIFEST BEHIND DISK ... check §9" is the normal state on a new machine; that "§9" is the diagnostic's own document.

Not covered by setup, all optional: the Telegram phone bridge, the push broker, the elevated runner, role skills and browser page tests. Relay and Telegram are off in a new room.
