//! `tsar-pty serve`: the owner terminal's session host (CONTRACT.md section 2), the POSIX stand-in for the
//! `shim.PseudoConsole` that `room/terminal.py` drives on Windows.
//!
//! JSON lines on stdio. Requests `start`, `write`, `resize`, `read`, `stop` on stdin; replies and the `output` (base64)
//! and `exit` events on stdout. Output lives only in an in-memory ring. The shell's job is ended on `stop`, on stdin
//! EOF and on the exit signals.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use nix::sys::signal::Signal;
use portable_pty::MasterPty;
use serde_json::{json, Value};

use crate::procs::{self, Life};
use crate::proto;
use crate::pty;

/// terminal.RING_BYTES.
pub const RING_BYTES: usize = 256 * 1024;
/// terminal.CHUNK_BYTES: the most one `read` or `output` event carries.
pub const CHUNK_BYTES: usize = 64 * 1024;
/// terminal.IN_MAX.
pub const IN_MAX: usize = 64 * 1024;
/// terminal.COLS / ROWS.
pub const COLS: (u16, u16) = (20, 400);
pub const ROWS: (u16, u16) = (5, 200);
/// terminal.ENV_DROP: the room's and the chair launcher's variables stay out of the owner's shell.
pub const ENV_DROP: [&str; 3] = ["ROOM_", "TSAR_", "CLAUDE_CODE_"];
pub const STOP_GRACE: Duration = Duration::from_secs(5);
pub const EOF_GRACE: Duration = Duration::from_secs(1);
const LINE_MAX: usize = 1024 * 1024;
const EVENT_QUEUE: usize = 1024;
const DRAIN: Duration = Duration::from_secs(2);
const END_WAIT: Duration = Duration::from_secs(10);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn dropped_env(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    ENV_DROP.iter().any(|p| up.starts_with(p))
}

// ---------------------------------------------------------------------------------------------------- the ring

/// terminal._Session's ring and base: the last `cap` bytes of output, addressed by absolute offset.
pub struct Ring {
    buf: VecDeque<u8>,
    base: u64,
    cap: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Chunk {
    pub cursor: u64,
    pub reset: bool,
    pub data: Vec<u8>,
    pub more: bool,
}

impl Ring {
    pub fn new(cap: usize) -> Ring {
        Ring {
            buf: VecDeque::new(),
            base: 0,
            cap,
        }
    }

    pub fn base(&self) -> u64 {
        self.base
    }

    pub fn end(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend(data);
        let over = self.buf.len().saturating_sub(self.cap);
        if over > 0 {
            self.buf.drain(..over);
            self.base += over as u64;
        }
    }

    /// terminal._follow's one step: from `cursor` (None, or one the ring has moved past: from `base`, `reset`),
    /// at most `max` bytes. A cursor past the end is refused.
    pub fn read(&self, cursor: Option<u64>, max: usize) -> Result<Chunk, String> {
        if cursor.is_some_and(|c| c > self.end()) {
            return Err("cursor is past the end of the output".into());
        }
        let reset = cursor.is_none_or(|c| c < self.base);
        let start = if reset {
            self.base
        } else {
            cursor.unwrap_or(self.base)
        };
        let from = usize::try_from(start - self.base).unwrap_or(usize::MAX);
        let data: Vec<u8> = self.buf.iter().skip(from).take(max).copied().collect();
        let cursor = start + data.len() as u64;
        Ok(Chunk {
            cursor,
            reset,
            data,
            more: cursor < self.end(),
        })
    }
}

// ------------------------------------------------------------------------------------------------- the session

struct Session {
    pid: i32,
    created: Option<u64>,
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    ring: Mutex<Ring>,
    life: Life,
    end: Mutex<Option<Value>>,
    closing: AtomicBool,
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
}

impl Session {
    fn ended(&self) -> bool {
        lock(&self.end).is_some() || self.life.is_done()
    }

    /// End the shell's job (once); the waiter thread then sends the `exit` event.
    fn close(&self, grace: Duration) {
        if self.closing.swap(true, Ordering::SeqCst) || self.life.is_done() {
            return;
        }
        procs::end_job(self.pid, &self.life, grace);
    }
}

/// Where replies and events go: one writer thread owns stdout.
#[derive(Clone)]
struct Out {
    tx: SyncSender<Msg>,
    gap: Arc<AtomicBool>,
}

impl Out {
    fn send(&self, v: Value) {
        let _ = self.tx.send(Msg::Line(v.to_string()));
    }

    /// Wait (bounded) until everything queued before this call is on stdout.
    fn flush(&self, timeout: Duration) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(Msg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(timeout);
        }
    }

    /// An `output` event never blocks the shell: dropped when the room is not reading, flagged on the next one.
    fn output(&self, at: u64, data: &[u8]) {
        let mut ev = json!({
            "event": "output", "at": at, "cursor": at + data.len() as u64,
            "data": base64::engine::general_purpose::STANDARD.encode(data),
        });
        if self.gap.load(Ordering::SeqCst) {
            ev["gap"] = json!(true);
        }
        match self.tx.try_send(Msg::Line(ev.to_string())) {
            Ok(()) => self.gap.store(false, Ordering::SeqCst),
            Err(TrySendError::Full(_)) => self.gap.store(true, Ordering::SeqCst),
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

enum Msg {
    Line(String),
    Flush(mpsc::Sender<()>),
}

fn writer_thread(rx: Receiver<Msg>) {
    let stdout = io::stdout();
    for msg in rx {
        let line = match msg {
            Msg::Line(line) => line,
            Msg::Flush(ack) => {
                let _ = ack.send(());
                continue;
            }
        };
        let mut o = stdout.lock();
        if o.write_all(line.as_bytes())
            .and_then(|()| o.write_all(b"\n"))
            .and_then(|()| o.flush())
            .is_err()
        {
            return;
        }
    }
}

/// A refusal, mirroring the RoomError terminal.py raises for the same case.
#[derive(Debug, PartialEq)]
pub struct Refused(pub u16, pub String);

fn refused<T>(status: u16, text: impl Into<String>) -> Result<T, Refused> {
    Err(Refused(status, text.into()))
}

fn clamp(v: Option<&Value>, bounds: (u16, u16), what: &str) -> Result<u16, Refused> {
    match v.and_then(Value::as_u64) {
        Some(n)
            if v.is_some_and(|v| v.is_u64() || v.is_i64())
                && (u64::from(bounds.0)..=u64::from(bounds.1)).contains(&n) =>
        {
            Ok(n as u16)
        }
        _ => refused(
            400,
            format!("{what} is an integer from {} to {}", bounds.0, bounds.1),
        ),
    }
}

pub struct Serve {
    session: Mutex<Option<Arc<Session>>>,
    out: Out,
}

impl Serve {
    fn live(&self) -> Result<Arc<Session>, Refused> {
        match lock(&self.session).as_ref() {
            Some(s) => Ok(Arc::clone(s)),
            None => refused(404, "no terminal session; start one"),
        }
    }

    /// One request -> its reply (`Ok`) or refusal.
    fn request(&self, op: &str, m: &serde_json::Map<String, Value>) -> Result<Value, Refused> {
        match op {
            "start" => self.start(m),
            "write" => self.write(m),
            "resize" => self.resize(m),
            "read" => self.read(m),
            "stop" => self.stop(),
            _ => refused(
                400,
                format!("unknown op {op:?}; one of start, write, resize, read, stop"),
            ),
        }
    }

    fn start(&self, m: &serde_json::Map<String, Value>) -> Result<Value, Refused> {
        let cols = clamp(m.get("cols"), COLS, "cols")?;
        let rows = clamp(m.get("rows"), ROWS, "rows")?;
        let argv: Vec<String> = match m.get("argv").and_then(Value::as_array) {
            Some(a) if !a.is_empty() && a.iter().all(Value::is_string) => a
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            _ => return refused(400, "argv is a non-empty list of strings"),
        };
        let cwd = match m.get("cwd") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if PathBuf::from(s).is_dir() => Some(PathBuf::from(s)),
            Some(_) => return refused(400, "cwd is an existing directory"),
        };
        let env = match m.get("env") {
            None | Some(Value::Null) => pty::Env::Inherit,
            Some(Value::Object(o)) if o.values().all(Value::is_string) => pty::Env::Exact(
                o.iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                    .collect::<BTreeMap<_, _>>(),
            ),
            Some(_) => return refused(400, "env maps names to strings"),
        };
        let mut slot = lock(&self.session);
        if slot.is_some() {
            return refused(409, "this serve already holds a session; start a new serve");
        }
        let spawned =
            pty::spawn(&argv, cwd.as_deref(), env, &dropped_env, cols, rows).or_else(|e| {
                tracing::warn!("terminal start failed: {e}");
                refused(503, format!("the terminal would not start: {e}"))
            })?;
        let s = Arc::new(Session {
            pid: spawned.pid,
            created: procs::start_tick(spawned.pid),
            writer: Mutex::new(spawned.writer),
            master: Mutex::new(spawned.master),
            ring: Mutex::new(Ring::new(RING_BYTES)),
            life: Life::default(),
            end: Mutex::new(None),
            closing: AtomicBool::new(false),
            bytes_in: AtomicU64::new(0),
            bytes_out: AtomicU64::new(0),
        });
        let (done_tx, done_rx) = mpsc::channel::<()>();
        {
            let (s, out, reader) = (Arc::clone(&s), self.out.clone(), spawned.reader);
            thread::spawn(move || pump(&s, reader, &out, &done_tx));
        }
        {
            let (s, out, child) = (Arc::clone(&s), self.out.clone(), spawned._child);
            thread::spawn(move || {
                let _child = child;
                waiter(&s, &out, &done_rx);
            });
        }
        tracing::info!(pid = s.pid, cols, rows, "terminal open");
        *slot = Some(Arc::clone(&s));
        Ok(
            json!({ "event": "started", "pid": s.pid, "created": s.created, "cols": cols, "rows": rows }),
        )
    }

    fn write(&self, m: &serde_json::Map<String, Value>) -> Result<Value, Refused> {
        let Some(data) = m.get("data").and_then(Value::as_str) else {
            return refused(400, "data is a string");
        };
        let raw = data.as_bytes();
        if raw.is_empty() || raw.len() > IN_MAX {
            return refused(400, format!("data is 1 to {IN_MAX} bytes"));
        }
        let s = self.live()?;
        if s.ended() {
            return refused(409, "the terminal has ended; open a new one");
        }
        let mut w = lock(&s.writer);
        let mut n = 0;
        while n < raw.len() {
            match w.write(&raw[n..]) {
                Ok(0) => {
                    s.bytes_in.fetch_add(n as u64, Ordering::SeqCst);
                    return refused(
                        502,
                        format!(
                            "the terminal took {n} of {} bytes, then: the pty took no bytes",
                            raw.len()
                        ),
                    );
                }
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    s.bytes_in.fetch_add(n as u64, Ordering::SeqCst);
                    return refused(
                        502,
                        format!("the terminal took {n} of {} bytes, then: {e}", raw.len()),
                    );
                }
            }
        }
        let _ = w.flush();
        s.bytes_in.fetch_add(n as u64, Ordering::SeqCst);
        Ok(json!({ "event": "written", "bytes": n }))
    }

    fn resize(&self, m: &serde_json::Map<String, Value>) -> Result<Value, Refused> {
        let cols = clamp(m.get("cols"), COLS, "cols")?;
        let rows = clamp(m.get("rows"), ROWS, "rows")?;
        let s = self.live()?;
        if s.ended() {
            return refused(409, "the terminal has ended; open a new one");
        }
        lock(&s.master)
            .resize(pty::size(cols, rows))
            .or_else(|e| refused(502, format!("the terminal would not resize: {e}")))?;
        Ok(json!({ "event": "resized", "cols": cols, "rows": rows }))
    }

    fn read(&self, m: &serde_json::Map<String, Value>) -> Result<Value, Refused> {
        let cursor = match m.get("cursor") {
            None | Some(Value::Null) => None,
            Some(v) if v.is_u64() => v.as_u64(),
            Some(_) => return refused(400, "cursor is a non-negative integer"),
        };
        let max = match m.get("max") {
            None | Some(Value::Null) => CHUNK_BYTES,
            Some(v) if v.is_u64() && v.as_u64().is_some_and(|n| n >= 1) => {
                usize::try_from(v.as_u64().unwrap_or(1))
                    .unwrap_or(CHUNK_BYTES)
                    .min(CHUNK_BYTES)
            }
            Some(_) => return refused(400, "max is a positive integer"),
        };
        let s = self.live()?;
        let end = lock(&s.end).clone();
        let ring = lock(&s.ring);
        let c = ring.read(cursor, max).or_else(|e| refused(400, e))?;
        Ok(json!({
            "event": "chunk", "cursor": c.cursor, "reset": c.reset, "base": ring.base(),
            "end_cursor": ring.end(), "more": c.more,
            "data": base64::engine::general_purpose::STANDARD.encode(&c.data), "end": end,
        }))
    }

    fn stop(&self) -> Result<Value, Refused> {
        let s = self.live()?;
        if s.ended() || s.closing.load(Ordering::SeqCst) {
            return refused(409, "the terminal has ended; open a new one");
        }
        thread::spawn(move || s.close(STOP_GRACE));
        Ok(json!({ "event": "stopping" }))
    }

    /// stdin closed or a signal: end the shell and wait (bounded) for its `exit` event to be queued.
    fn shutdown(&self, grace: Duration) {
        let s = lock(&self.session).clone();
        if let Some(s) = s {
            s.close(grace);
            let deadline = std::time::Instant::now() + END_WAIT;
            while lock(&s.end).is_none() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn pump(s: &Session, mut reader: Box<dyn Read + Send>, out: &Out, done: &mpsc::Sender<()>) {
    let mut buf = vec![0u8; CHUNK_BYTES];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let at = {
            let mut ring = lock(&s.ring);
            let at = ring.end();
            ring.push(&buf[..n]);
            at
        };
        s.bytes_out.fetch_add(n as u64, Ordering::SeqCst);
        out.output(at, &buf[..n]);
    }
    let _ = done.send(());
}

/// Wait for the shell to exit (unreaped), close its job, reap it, let the pump drain, then the one `exit` event.
fn waiter(s: &Session, out: &Out, pump_done: &Receiver<()>) {
    let _ = procs::wait_exit_unreaped(s.pid);
    s.life.set();
    procs::signal_job(s.pid, Signal::SIGKILL);
    let code = procs::reap(s.pid);
    let _ = pump_done.recv_timeout(DRAIN);
    let reason = if s.closing.load(Ordering::SeqCst) {
        "closed"
    } else {
        "exited"
    };
    let (bytes_in, bytes_out) = (
        s.bytes_in.load(Ordering::SeqCst),
        s.bytes_out.load(Ordering::SeqCst),
    );
    tracing::info!(
        pid = s.pid,
        reason,
        code,
        bytes_in,
        bytes_out,
        "terminal end"
    );
    *lock(&s.end) = Some(json!({ "reason": reason, "exit": code }));
    out.send(json!({
        "event": "exit", "reason": reason, "exit": code, "bytes_in": bytes_in, "bytes_out": bytes_out,
    }));
}

/// Handle one stdin line; -> the reply to send.
fn line_reply(serve: &Serve, line: &str) -> Value {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return json!({ "event": "error", "op": null, "status": 400, "error": format!("not JSON: {e}") })
        }
    };
    let Some(m) = msg.as_object() else {
        return json!({ "event": "error", "op": null, "status": 400, "error": "a request is a JSON object" });
    };
    let op = m.get("op").and_then(Value::as_str).unwrap_or("");
    let mut reply = match serve.request(op, m) {
        Ok(v) => v,
        Err(Refused(status, error)) => {
            json!({ "event": "error", "op": op, "status": status, "error": error })
        }
    };
    if let Some(id) = m.get("id") {
        reply["id"] = id.clone();
    }
    reply
}

/// Run `tsar-pty serve` until stdin closes; -> the process exit code.
pub fn run() -> u8 {
    let sigs = match procs::block_exit_signals() {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("could not block the exit signals: {e}");
            return 1;
        }
    };
    let (tx, rx) = mpsc::sync_channel::<Msg>(EVENT_QUEUE);
    thread::spawn(move || writer_thread(rx));
    let serve = Arc::new(Serve {
        session: Mutex::new(None),
        out: Out {
            tx,
            gap: Arc::new(AtomicBool::new(false)),
        },
    });
    {
        let serve = Arc::clone(&serve);
        thread::spawn(move || {
            if let Ok(sig) = procs::take_signal(&sigs) {
                tracing::info!("serve got {}; ending the shell", sig.as_str());
                serve.shutdown(Duration::ZERO);
                serve.out.flush(DRAIN);
                std::process::exit(0);
            }
        });
    }
    let stdin = io::stdin();
    let mut input = stdin.lock();
    loop {
        match proto::read_line_limited(&mut input, LINE_MAX) {
            Ok(Some(line)) => {
                if line.trim().is_empty() {
                    continue;
                }
                let reply = line_reply(&serve, &line);
                serve.out.send(reply);
            }
            Ok(None) => break,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                // Over-long or not UTF-8: skip to the next newline and go on.
                serve.out.send(
                    json!({ "event": "error", "op": null, "status": 400, "error": e.to_string() }),
                );
                let mut sink = Vec::new();
                if input.read_until(b'\n', &mut sink).map_or(true, |n| n == 0) {
                    break;
                }
            }
            Err(_) => break, // EOF mid-line or a read error: the room is gone
        }
    }
    tracing::info!("stdin closed; ending the shell");
    serve.shutdown(EOF_GRACE);
    serve.out.flush(DRAIN);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_ring_reads_from_cursor_and_resets() {
        let mut r = Ring::new(8);
        r.push(b"abcdef");
        let c = r.read(None, 100).unwrap();
        assert_eq!(
            c,
            Chunk {
                cursor: 6,
                reset: true,
                data: b"abcdef".to_vec(),
                more: false
            }
        );
        let c = r.read(Some(2), 3).unwrap();
        assert_eq!(
            (c.cursor, c.reset, c.data.as_slice(), c.more),
            (5, false, &b"cde"[..], true)
        );
        assert_eq!(r.read(Some(6), 10).unwrap().data, b"");
        assert!(r.read(Some(7), 10).is_err());
        r.push(b"ghijk"); // 11 bytes pushed, cap 8: base moves to 3
        assert_eq!((r.base(), r.end()), (3, 11));
        let c = r.read(Some(1), 100).unwrap(); // the ring moved past cursor 1
        assert!(c.reset);
        assert_eq!(c.data, b"defghijk");
        let c = r.read(Some(9), 100).unwrap();
        assert!(!c.reset);
        assert_eq!(c.data, b"jk");
    }

    #[test]
    fn serve_ring_caps_a_single_large_push() {
        let mut r = Ring::new(4);
        r.push(b"0123456789");
        assert_eq!((r.base(), r.end()), (6, 10));
        assert_eq!(r.read(None, 100).unwrap().data, b"6789");
    }

    #[test]
    fn serve_env_drop_is_case_insensitive_prefix() {
        assert!(
            dropped_env("ROOM_TOKEN")
                && dropped_env("tsar_x")
                && dropped_env("CLAUDE_CODE_SSE_PORT")
        );
        assert!(!dropped_env("PATH") && !dropped_env("CLAUDE") && !dropped_env("XROOM_"));
    }

    fn serve_for_test() -> (Serve, Receiver<Msg>) {
        let (tx, rx) = mpsc::sync_channel(16);
        (
            Serve {
                session: Mutex::new(None),
                out: Out {
                    tx,
                    gap: Arc::new(AtomicBool::new(false)),
                },
            },
            rx,
        )
    }

    #[test]
    fn serve_refusals_before_any_session() {
        let (s, _rx) = serve_for_test();
        let r = line_reply(&s, r#"{"op": "write", "data": "x", "id": 7}"#);
        assert_eq!(r["status"], json!(404));
        assert_eq!(r["id"], json!(7));
        assert_eq!(line_reply(&s, r#"{"op": "read"}"#)["status"], json!(404));
        assert_eq!(line_reply(&s, r#"{"op": "stop"}"#)["status"], json!(404));
        assert_eq!(line_reply(&s, r#"{"op": "nope"}"#)["status"], json!(400));
        assert_eq!(line_reply(&s, "[1]")["status"], json!(400));
        assert_eq!(line_reply(&s, "nope")["status"], json!(400));
        let r = line_reply(
            &s,
            r#"{"op": "start", "argv": ["cat"], "cols": 19, "rows": 24}"#,
        );
        assert_eq!(r["error"], json!("cols is an integer from 20 to 400"));
        let r = line_reply(
            &s,
            r#"{"op": "start", "argv": ["cat"], "cols": 80.0, "rows": 24}"#,
        );
        assert_eq!(r["status"], json!(400));
        let r = line_reply(&s, r#"{"op": "start", "argv": [], "cols": 80, "rows": 24}"#);
        assert_eq!(r["error"], json!("argv is a non-empty list of strings"));
        let r = line_reply(
            &s,
            r#"{"op": "start", "argv": ["cat"], "cols": 80, "rows": 24, "cwd": "/no/such/dir"}"#,
        );
        assert_eq!(r["error"], json!("cwd is an existing directory"));
        let r = line_reply(&s, r#"{"op": "write", "data": ""}"#);
        assert_eq!(r["error"], json!("data is 1 to 65536 bytes"));
    }

    #[test]
    fn serve_output_event_flags_a_gap_after_a_drop() {
        let (tx, rx) = mpsc::sync_channel(1);
        let out = Out {
            tx,
            gap: Arc::new(AtomicBool::new(false)),
        };
        out.output(0, b"a"); // queued
        out.output(1, b"b"); // full: dropped, gap set
        let line = |m: Msg| match m {
            Msg::Line(l) => l,
            Msg::Flush(_) => String::new(),
        };
        let first: Value = serde_json::from_str(&line(rx.recv().unwrap())).unwrap();
        assert_eq!(first["cursor"], json!(1));
        assert!(first.get("gap").is_none());
        out.output(2, b"c");
        let next: Value = serde_json::from_str(&line(rx.recv().unwrap())).unwrap();
        assert_eq!(
            (next["at"].clone(), next["gap"].clone()),
            (json!(2), json!(true))
        );
    }
}
