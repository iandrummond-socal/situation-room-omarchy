# tsar-pty: the POSIX pane and owner-terminal contract

This is the contract between the room (Python, `room/`) and `tsar-pty` on Linux.
It is the POSIX form of what `room/shim.py` (the Windows ConPTY pane), `room/feed.py` (the feed reader) and `room/terminal.py` (the owner terminal) do on Windows.
Where this says "upstream" it means those files as imported; every constant named here has the same value as upstream unless a line says otherwise.
CP5 Task 5.4 (the Python side) codes against this file; the Rust side is `src/pane.rs`, `src/proto.rs`, `src/feed.rs`, `src/serve.rs` and `src/procs.rs`.

Decision 4 in `docs/port/decisions.md` holds throughout: the transport is JSON lines; pickle (`multiprocessing.connection`) is never used across processes on POSIX.

---

## 1. `tsar-pty pane` (the shim)

### 1.1 argv

```
tsar-pty pane --chair <chair> [--key <key>] --room <room> --dir <gen dir> --nonce <nonce>
              [--cwd <workspace>] [--headless] [--size COLSxROWS] [--runtime-dir <dir>]
              -- <vendor argv...>
```

| Flag | Upstream (`shim.main`) | POSIX |
|---|---|---|
| `--chair` | required | required; `^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$` (spawn's `TOKEN_RE`) |
| `--key` | optional, the chair when absent | the same; `^[A-Za-z0-9_.-]{1,64}$` (the key half of upstream's `PIPE` grammar) |
| `--pipe` | optional room-qualified pipe name | **replaced by `--room`**, required; `^[a-z][a-z0-9_]{0,63}$` (`shim.ROOM_ID`). There is no legacy, room-less name on POSIX. |
| `--dir` | the generation dir: `inject.key` in, `shim.json` and the feed out | the same |
| `--nonce` | required | required, non-empty |
| `--cwd` | the vendor's working dir | the same; it must be an existing directory or the pane fails (portable-pty would otherwise silently use `$HOME`) |
| `--headless` | no console; the screen goes only to the feed | the same; the chair default (`spawn.HEADLESS = True`) |
| `--size` | headless only, default `120x40` | the same default; must lie within `resize`'s bounds (section 1.5) |
| `--runtime-dir` | (none) | the socket's folder. Absent: `$XDG_RUNTIME_DIR/tsar` when that is set, absolute, owned by this uid and mode `0?00`; else `$XDG_STATE_HOME/tsar/run`; else `$HOME/.local/state/tsar/run`. This is `room.platform.runtime_dir()`'s rule; **the room should always pass the value `platform.runtime_dir()` returns**, so the two sides never compute it twice. |
| `-- argv` | required, at least one word | the same; the vendor is found on `PATH` |

Without `--headless` the pane is the windowed (diagnostic) form: it needs a real terminal on stdin and stdout (upstream: "the shim needs a real console"), puts it in raw mode, sizes the pty from it, copies keys in and the screen out, and polls the outer size every 0.25 s (upstream's `resizer` interval) to forward resizes. Spawn runs it as `xdg-terminal-exec -- tsar-pty pane …` (Task 5.4). A windowed pane writes the feed too (upstream oc#16 b1: a WT pane tees into one), and its report says `"headless": false`.

Environment: the vendor inherits the pane's environment (upstream `run_headless` passes none, so the shim's). `TERM` is set to `xterm-256color` when the pane's environment has none, because a pty child with no `TERM` draws nothing a terminal emulator can render (a systemd user service has no `TERM`).

### 1.2 Startup order and the report (`<dir>/shim.json`)

Order (upstream `run_headless`/`_serve`): read `inject.key` → open the feed (writes `feed.json`) → bind the socket → spawn the vendor → start the pumps and the socket server → **write `shim.json`**. A report therefore means injectable: the socket is listening when the report lands (upstream: "pipe bound, pumps running: now it is a chair").

`shim.json` is written atomically (`shim.json.tmp`, then rename), mode 0600. Fields, as upstream `_serve`:

| Field | Value |
|---|---|
| `chair`, `key`, `nonce` | as passed (`key` defaults to the chair) |
| `shim_pid` | the `tsar-pty pane` pid |
| `shim_created` | its start time in clock ticks since boot, `/proc/<pid>/stat` field 22: exactly `room.platform.proc_start_time` / `shim.created_at` on POSIX, so `shim.alive(pid, created)` and `end_by_identity` work unchanged |
| `child_pid`, `child_created` | the vendor's pid and start tick (same unit) |
| `argv` | the vendor argv |
| `cwd` | `--cwd`, else the pane's own cwd |
| `started_at` | seconds since the epoch (float) |
| `exited_at`, `exit_code`, `stopped_by` | `null` in the first report |
| `headless` | true for `--headless` |
| `feed` | true (every POSIX pane writes one) |
| `room`, `sock` | **POSIX only.** `sock` is the socket path it bound, the POSIX counterpart of upstream's `pipe`: the room's runtime handle keeps it (spawn `_runtime`) and `_call` connects to exactly that path, never a recomputation (upstream `_pipe_of`). |

When the vendor has exited the report is rewritten with `exited_at`, `exit_code` and `stopped_by` (`"room"` after a `stop`, `"signal <NAME>"` when the pane itself was sent SIGTERM/SIGINT/SIGHUP/SIGQUIT, else `null`), plus `feed_error` if the feed failed mid-life.

A pane that fails before its vendor runs writes the upstream error report and exits 1:
`{"chair", "key", "nonce", "headless", "error": "<what failed>", "exit_code": 1, "exited_at"}`.
Spawn's `wait_report` takes it as the spawn's failure (`report["error"]`). The windowed form also prints the error to stderr and, when stdout is a terminal, holds it open 30 s so the owner can read it (upstream `main`).

Timing: spawn waits up to `REPORT_TIMEOUT = 15 s` for a report with its nonce (upstream, unchanged). The pane reports within milliseconds of the vendor's start; it does not wait for the vendor to draw anything.

### 1.3 Exit codes

| Code | Meaning |
|---|---|
| 0 | the room stopped it (`stop`), as upstream (`_serve` returns 0 when stopped) |
| n | the vendor exited by itself with code n |
| 128 + s | the vendor was ended by signal s (shell convention; upstream Windows has no signals) |
| 1 | the pane failed before its vendor ran (the error report above) |
| 2 | bad arguments (clap's usage error) |

### 1.4 The transport

- One AF_UNIX stream socket per generation at `<runtime dir>/<room>-<key>.sock`. A room id has no `-`, so the name splits exactly (upstream's `-chair-` rule). The path must fit `sockaddr_un` (at most 107 bytes) or the pane fails by name.
- The runtime dir is created 0700. If it exists it must be a real directory (not a link) owned by this uid; a looser mode on it is tightened to 0700. Another owner, or a link, fails the pane.
- The socket is chmod 0600 right after bind (the dir is already 0700, so nobody else can reach it between the two).
- A leftover socket at the path is probed: a live listener there fails this pane (upstream: a pipe's first instance is exclusive, the second shim dies); a dead one is removed. Anything there that is not a socket fails the pane. On exit the pane removes the socket only if it is still the one it bound (same inode).
- Every connection's peer must be this uid (`SO_PEERCRED`), or it is refused before anything is read. This is on top of the key, not instead of it.
- **One request per connection**, served one connection at a time (upstream `serve_injections`):
  1. client → `{"auth": "<inject.key>"}\n`: the hex text of `<dir>/inject.key` exactly as spawn wrote it (`secrets.token_hex(32)`). The pane decodes it and compares it with the key bytes it read at start **in constant time**. A line that is not JSON, has no string `auth`, is not hex, or does not match gets `{"error": "refused: the auth line does not carry this pane's key"}\n` and the connection is closed; the request line is never read.
  2. client → one JSON object, `\n`-terminated (the message dicts below).
  3. pane → one JSON object, `\n`-terminated (the reply), then the pane closes the connection.
- Limits: the auth line is at most 4 KiB, the request line at most 64 KiB; each read and write times out after 10 s. A line over its limit, a timeout or a disconnect drops that connection and the pane goes on serving.
- A request line that is not JSON gets `{"error": "the request is not JSON: <why>"}`. A JSON value that is not an object is read as `{}` (upstream `_answer`), which answers `text must be a non-empty string`.
- Python's `_call` keeps its client-side lock, timeouts and error mapping (`ShimBusy`, `ShimTimeout`, `ShimError` "refused the injection: <error>"); only the wire changes. Any reply with an `error` key is a refusal.

### 1.5 Messages and replies

The same dicts upstream's handlers take, tried in upstream's order: `_on_ping`, `_on_host`, `_on_stop`, `_on_retire`, `_on_keys`, `_on_resize`, then `_on_text` takes whatever is left. "Truthy" is Python's truthiness on the JSON value (`null`, `false`, `0`, `""`, `[]`, `{}` are false). "Present" means the key exists, whatever its value.

| Request | When it applies | Reply |
|---|---|---|
| `{"ping": true}` | `ping` truthy | `{"pong": <key>}` |
| `{"host": true}` | `host` truthy | `{"key": <key>, "hwnd": null}`: there is no window handle on POSIX, headless or not |
| `{"stop": true}` | `stop` truthy | `{"stopping": <key>}`; then the pane ends the vendor (below) and stops serving |
| `{"retire": true}` | `retire` truthy | `{"killed": [[pid, image], ...], "left": [pids], "retired": <key>, "child": <child pid>}`; a failure is `{"error": "retire failed: <why>"}` |
| `{"keys": "<raw>"}` | `keys` present | `{"chair", "key", "bytes": <n written>}`. Refused: retired → `{"error": RETIRED}`; not a non-empty string of at most `KEYS_MAX = 4096` characters (code points) → `{"error": "keys must be a non-empty string of at most 4096 characters"}`. Written UTF-8, as-is, no Enter. |
| `{"resize": [cols, rows]}` | `resize` present | `{"chair", "key", "size": [cols, rows]}`; `feed.json` is rewritten with the new size. Refused unless a list of exactly two JSON integers (not floats, not booleans) within `MIN_SIZE = [20, 5]` .. `MAX_SIZE = [500, 200]`: `{"error": "resize must be [cols, rows] within [20, 5]..[500, 200]"}` |
| `{"text": "<one line>"}` | anything else | `{"chair", "key", "bytes": <n>}`: the line's UTF-8, then `SETTLE_S = 0.4 s`, then `\r`; `bytes` counts both writes. Refused, in this order: retired → `{"error": RETIRED}`; not a string with something other than whitespace → `{"error": "text must be a non-empty string"}`; holds `\n` or `\r` → `{"error": "text is one line: it would submit at the first newline"}` |

`RETIRED = "retired: this pane is read-only scrollback; nothing typed reaches it"`.

**Stop** (upstream `PseudoConsole.end`, `STOP_GRACE_S = 5`): the reply is sent first; then the pane records `stopped_by = "room"`, sends SIGHUP and SIGCONT to the vendor's session (closing a console is a hangup), waits up to 5 s for the vendor to exit, and then SIGKILLs the session. It stops accepting connections, so the room's `_verify` sees the socket closed (`ping` fails).

**Retire** (upstream `PseudoConsole.retire`, `RETIRE_SETTLE_S = 1.0`, `RETIRE_AGAIN_S = 2.0`): `keys` and `text` (and a windowed pane's own keyboard) are refused from the moment it starts; Esc (`\x1b`) is written; after 1 s every live process in the vendor's session except the vendor itself is SIGKILLed; after 2 s more the sweep runs again. `image` is `/proc/<pid>/comm`. `left` is the session's live pids afterwards, the vendor alone when it worked.

**The job.** Windows puts the vendor in a kill-on-close job. On POSIX the vendor is a session leader on its pty (portable-pty calls `setsid`), so its pid is its session id and its first process group id. "The job" is every live process whose session id or process group id is the vendor's pid (read from `/proc/<pid>/stat` fields 5 and 6). It is SIGKILLed:
- on `stop`, after the grace;
- when the vendor exits by itself (upstream closes the job when the pane ends), before the vendor is reaped, so its pid (and so the group id) cannot be reused in between;
- when the pane itself receives SIGTERM, SIGINT, SIGHUP or SIGQUIT (the pane blocks them and handles them on one thread).

Known gaps against a Windows job, as decisions.md 8 records for `run_in_job`: a descendant that calls `setsid()` itself leaves the session and is not killed; and if the pane is SIGKILLed, nothing kills the vendor (no `KILL_ON_JOB_CLOSE`). Closing them needs a cgroup (`systemd-run --user --scope`) and is left to the orchestrator.

### 1.6 The feed (`room/feed.py` reads it; unchanged)

- Segments `<dir>/feed.<n>.vt` (`shim.feed_path`), raw VT bytes from the pty, appended, opened 0600 on creation.
- `<dir>/feed.json` (`FEED_INDEX`): `{"segment": n, "cols": c, "rows": r}`, rewritten atomically (`feed.json.tmp` then rename) when a segment opens and on every resize.
- At `FEED_MAX = 4 MiB` (4 * 1024 * 1024) the segment rolls to `n + 1`, every segment numbered `<= n + 1 - FEED_KEEP` (`FEED_KEEP = 2`) is deleted, and the pty is resized one column narrower and back (floor `MIN_SIZE[0]`) so the vendor repaints and the new segment starts from a whole screen.
- A feed write that fails is recorded (`feed_error` in the final report) and the feed is dropped for the rest of the pane's life; the pump goes on reading so the vendor never blocks on a full pty (upstream's headless pump would stop instead; see deviations).

---

## 2. `tsar-pty serve` (the owner terminal)

`room/terminal.py` keeps everything it owns (the terminal token, the Origin and peer checks, the routes, the room-log metadata rows, the refusal throttle). On POSIX it replaces `shim.PseudoConsole` with one `tsar-pty serve` child process per session, spoken to over that child's stdin and stdout.

### 2.1 argv and lifetime

`tsar-pty serve` takes no arguments. It reads one JSON object per line on stdin and writes one JSON object per line on stdout. Nothing else is ever written to stdout; logs go to the log file (section 3). One serve process holds at most one session; the room starts a new process for a new session.

It ends the session's job (section 1.5 "the job": SIGHUP and SIGCONT, a 1 s grace, then SIGKILL) and exits 0 when stdin reaches EOF, so the daemon going away (its pipe closing) ends the owner's shell. It does the same, at once with SIGKILL, on SIGTERM, SIGINT, SIGHUP or SIGQUIT. It exits 1 if it cannot set itself up (the signal mask).

### 2.2 Requests

Every request may carry an `"id"` (any JSON value); its reply carries the same `"id"`. Errors are `{"event": "error", "op": <op>, "status": <http-ish code>, "error": "<why>"}`, the status mirroring the `RoomError` terminal.py raises for the same case.

| Request | Reply |
|---|---|
| `{"op": "start", "argv": [..], "cols": c, "rows": r, "cwd": "<dir>"?, "env": {..}?}` | `{"event": "started", "pid", "created", "cols", "rows"}`. `cols` 20..400 and `rows` 5..200 (`terminal.COLS/ROWS`) or 400. `argv` a non-empty list of strings (the room passes `platform.default_shell()`), else 400. `cwd` an existing directory, else 400. `env`, when given, is the shell's whole environment (upstream passes `_env()`); absent, serve's own. Either way every variable whose name starts (case-insensitively) with `ROOM_`, `TSAR_` or `CLAUDE_CODE_` is dropped (`terminal.ENV_DROP`), and `TERM` defaults to `xterm-256color`. A second `start` is 409. A spawn failure is 503 (`"the terminal would not start: …"`). |
| `{"op": "write", "data": "<text>"}` | `{"event": "written", "bytes": n}`. `data` a string of 1..`IN_MAX = 65536` UTF-8 bytes, else 400; no session 404; ended 409; a short or failed write 502 naming how many bytes it took. |
| `{"op": "resize", "cols": c, "rows": r}` | `{"event": "resized", "cols", "rows"}`; bounds as `start`; 404/409/502 as `write`. |
| `{"op": "read", "cursor": n or null, "max": m?}` | `{"event": "chunk", "cursor": <next cursor>, "reset": bool, "base", "end_cursor", "more": bool, "data": "<base64>", "end": null or {"reason", "exit"}}`. The ring's semantics are `terminal._follow`'s: `cursor` is an absolute byte offset; `null` or a cursor the ring has moved past reads from `base` with `reset: true`; a cursor past `end_cursor` is 400 `cursor is past the end of the output`; at most `max` bytes (default and ceiling `CHUNK_BYTES = 65536`). A `read` never blocks: the room waits on `output`/`exit` events, or polls. 404 with no session. |
| `{"op": "stop"}` | `{"event": "stopping"}` at once; then the session's job is ended (SIGHUP and SIGCONT, `STOP_GRACE_S = 5 s`, SIGKILL) and the `exit` event follows with `"reason": "closed"`. 404 with no session, 409 once it has ended. |

An unknown `op`, a line that is not a JSON object, or a line over 1 MiB is a 400 error event; serve goes on reading.

### 2.3 Events

- `{"event": "output", "at": <offset of the first byte>, "cursor": <offset after the last>, "data": "<base64>"}` as the pty produces output, in order. If the room stops reading stdout, output events are dropped rather than blocking the shell (the queue holds 1024 events); the next one that gets through carries `"gap": true`, and `read` recovers the bytes from the ring.
- `{"event": "exit", "reason": "exited" | "closed", "exit": <code>, "bytes_in", "bytes_out"}` once, after the last `output` event. `reason` is `closed` when a `stop`, EOF or signal ended it, `exited` when the shell left by itself (terminal.py's two reasons). `exit` follows section 1.3 (n, or 128 + s).

### 2.4 The ring buffer and credentials

- Output lives only in serve's memory: a ring of `RING_BYTES = 256 KiB` with an absolute base offset (`terminal._Session.ring/base`). Nothing is written to disk, and the room never needs a file to replay a screen.
- Serve never logs a byte of the screen, of `write` data, of `env` values or of argv; its log lines are metadata (start with pid and size, end with reason, code and byte counts), as terminal.py's room-log rows are.
- The terminal token stays in terminal.py; serve never sees it. Serve's only authority is that its stdin is the room's pipe.

---

## 3. Credentials and logs (both modes)

- `inject.key` is read once at start, hex-decoded, and held in memory; it is never logged, never put in a report, and never sent back on the wire. The auth comparison is constant-time over the decoded bytes. The pane logs a warning if the key file is readable by group or others: **Task 5.4 must write it with `platform.secure_write` (0600)**; upstream's `write_text` honours the umask (0644).
- `keys`/`text` content and feed bytes are never logged.
- Logs go to `$XDG_STATE_HOME/tsar/tsar-pty.log` (else `$HOME/.local/state/tsar/tsar-pty.log`), filter from `TSAR_PTY_LOG` (default `info`); a log that cannot be opened is skipped silently, and nothing is ever logged to stdout or stderr.

## 4. Deviations from upstream (POSIX only)

1. `--room` replaces `--pipe` and is required; there is no legacy room-less name. The report says `room` and `sock` where upstream says `pipe`.
2. Connections are also checked by peer uid (`SO_PEERCRED`), and a wrong auth line gets an error line before the close (upstream's `Listener` just drops it).
3. A pane whose feed fails keeps pumping (upstream headless would stop pumping and the vendor would block).
4. `--size` is checked against the resize bounds; `--cwd` must exist.
5. The feed files, `feed.json` and `shim.json` are created 0600.
6. A vendor killed by a signal exits 128 + s.
7. `TERM` defaults to `xterm-256color` when unset.
8. The job is the vendor's session and group (section 1.5), with the two gaps named there.
