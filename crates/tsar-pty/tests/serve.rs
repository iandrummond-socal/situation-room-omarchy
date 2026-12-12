//! `tsar-pty serve` end to end: JSON lines on stdio, the ring, the events, and the job ended on stop and stdin EOF.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use base64::Engine as _;
use common::*;
use serde_json::{json, Value};

struct Serve {
    _t: tempfile::TempDir,
    proc: Child,
    stdin: Option<ChildStdin>,
    events: Receiver<Value>,
    seen: Vec<Value>,
}

impl Serve {
    fn new() -> Serve {
        let t = tempfile::tempdir().unwrap();
        let mut proc = tsar_pty(&tmp_path(&t, "home"))
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = proc.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                let v: Value = serde_json::from_str(&line).expect("every stdout line is JSON");
                if tx.send(v).is_err() {
                    return;
                }
            }
        });
        let stdin = proc.stdin.take();
        Serve {
            _t: t,
            proc,
            stdin,
            events: rx,
            seen: Vec::new(),
        }
    }

    fn send(&mut self, v: Value) {
        let w = self.stdin.as_mut().unwrap();
        w.write_all(format!("{v}\n").as_bytes()).unwrap();
        w.flush().unwrap();
    }

    /// The next event matching `f`, keeping everything seen.
    fn until(&mut self, timeout: Duration, f: impl Fn(&Value) -> bool) -> Value {
        if let Some(v) = self.seen.iter().find(|v| f(v)) {
            return v.clone();
        }
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let v = self
                .events
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no matching event; seen {:?}", self.seen));
            self.seen.push(v.clone());
            if f(&v) {
                return v;
            }
        }
    }

    fn reply(&mut self, req: Value, id: i64) -> Value {
        let mut req = req;
        req["id"] = json!(id);
        self.send(req);
        self.until(Duration::from_secs(15), |v| v["id"] == json!(id))
    }

    /// Every output event's bytes so far, decoded, in order.
    fn output(&mut self) -> String {
        while let Ok(v) = self.events.try_recv() {
            self.seen.push(v);
        }
        let mut out = Vec::new();
        for v in self.seen.iter().filter(|v| v["event"] == json!("output")) {
            out.extend(b64(&v["data"]));
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn output_contains(&mut self, s: &str, timeout: Duration) -> bool {
        wait_until(timeout, || self.output().contains(s))
    }

    fn exits(&mut self, timeout: Duration) -> Option<i32> {
        let mut code = None;
        wait_until(timeout, || match self.proc.try_wait().unwrap() {
            Some(s) => {
                code = s.code();
                true
            }
            None => false,
        });
        code
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        self.stdin.take(); // EOF: serve ends its shell's job
        if self.exits(Duration::from_secs(10)).is_none() {
            let _ = self.proc.kill();
        }
    }
}

fn b64(v: &Value) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(v.as_str().unwrap())
        .unwrap()
}

#[test]
fn serve_start_write_read_resize_stop() {
    let mut s = Serve::new();
    let r = s.reply(
        json!({"op": "start", "argv": ["cat"], "cols": 80, "rows": 24}),
        1,
    );
    assert_eq!(r["event"], json!("started"));
    let pid = r["pid"].as_i64().unwrap() as i32;
    assert_eq!(r["created"], json!(stat(pid).unwrap().3));
    assert_eq!(
        (r["cols"].clone(), r["rows"].clone()),
        (json!(80), json!(24))
    );
    assert_eq!(
        s.reply(
            json!({"op": "start", "argv": ["cat"], "cols": 80, "rows": 24}),
            2
        )["status"],
        json!(409)
    );

    let r = s.reply(json!({"op": "write", "data": "hello-ring\n"}), 3);
    assert_eq!(r, json!({"event": "written", "bytes": 11, "id": 3}));
    assert!(s.output_contains("hello-ring", Duration::from_secs(5)));

    // The ring: from the start, then from its end (nothing new, no reset), then a cursor past the end.
    let r = s.reply(json!({"op": "read", "cursor": null}), 4);
    assert_eq!(r["reset"], json!(true));
    assert_eq!(r["base"], json!(0));
    assert!(String::from_utf8_lossy(&b64(&r["data"])).contains("hello-ring"));
    let end = r["end_cursor"].as_u64().unwrap();
    assert_eq!(r["cursor"], json!(end));
    assert_eq!(r["end"], Value::Null);
    let r = s.reply(json!({"op": "read", "cursor": end}), 5);
    assert_eq!(
        (r["reset"].clone(), r["data"].clone()),
        (json!(false), json!(""))
    );
    let r = s.reply(json!({"op": "read", "cursor": end + 1}), 6);
    assert_eq!(r["error"], json!("cursor is past the end of the output"));
    let r = s.reply(json!({"op": "read", "cursor": 2, "max": 3}), 7);
    assert_eq!(r["cursor"], json!(5));
    assert_eq!(r["more"], json!(true));

    // The output events carry offsets that agree with the ring.
    let last = s
        .seen
        .iter()
        .rfind(|v| v["event"] == json!("output"))
        .cloned()
        .unwrap();
    assert_eq!(last["cursor"], json!(end));

    assert_eq!(
        s.reply(json!({"op": "resize", "cols": 100, "rows": 30}), 8),
        json!({"event": "resized", "cols": 100, "rows": 30, "id": 8})
    );
    assert_eq!(
        s.reply(json!({"op": "resize", "cols": 401, "rows": 30}), 9)["error"],
        json!("cols is an integer from 20 to 400")
    );

    assert_eq!(
        s.reply(json!({"op": "stop"}), 10),
        json!({"event": "stopping", "id": 10})
    );
    let exit = s.until(Duration::from_secs(15), |v| v["event"] == json!("exit"));
    assert_eq!(exit["reason"], json!("closed"));
    assert_eq!(exit["bytes_in"], json!(11));
    assert!(exit["bytes_out"].as_u64().unwrap() >= 11);
    assert!(!alive(pid));
    // After the end: writes are 409, the ring is still readable and says how it ended.
    assert_eq!(
        s.reply(json!({"op": "write", "data": "x"}), 11)["status"],
        json!(409)
    );
    assert_eq!(s.reply(json!({"op": "stop"}), 12)["status"], json!(409));
    let r = s.reply(json!({"op": "read"}), 13);
    assert_eq!(r["end"]["reason"], json!("closed"));
    s.stdin.take();
    assert_eq!(s.exits(Duration::from_secs(10)), Some(0));
}

#[test]
fn serve_stdin_eof_kills_the_job() {
    let mut s = Serve::new();
    let r = s.reply(
        json!({"op": "start", "argv": ["sh", "-c", "trap '' HUP; sleep 300 & sleep 301; :"], "cols": 80, "rows": 24}),
        1,
    );
    let pid = r["pid"].as_i64().unwrap() as i32;
    assert!(wait_until(Duration::from_secs(5), || job(pid).len() >= 3));
    let members = job(pid);
    s.stdin.take();
    let exit = s.until(Duration::from_secs(15), |v| v["event"] == json!("exit"));
    assert_eq!(exit["reason"], json!("closed"));
    assert_eq!(s.exits(Duration::from_secs(10)), Some(0));
    for p in members {
        assert!(!alive(p), "{p} ({}) outlived stdin's EOF", comm(p));
    }
}

#[test]
fn serve_shell_leaving_by_itself_is_exited_with_its_code() {
    let mut s = Serve::new();
    s.reply(
        json!({"op": "start", "argv": ["sh", "-c", "printf bye-now; exit 4"], "cols": 80, "rows": 24}),
        1,
    );
    let exit = s.until(Duration::from_secs(15), |v| v["event"] == json!("exit"));
    assert_eq!(
        (exit["reason"].clone(), exit["exit"].clone()),
        (json!("exited"), json!(4))
    );
    // Every output event came before the exit event.
    assert!(s.output().contains("bye-now"));
}

#[test]
fn serve_env_drops_room_variables_and_sets_term() {
    let mut s = Serve::new();
    let path = std::env::var("PATH").unwrap();
    s.reply(
        json!({
            "op": "start", "cols": 80, "rows": 24,
            "argv": ["sh", "-c", "echo \"R=[$ROOM_TOKEN] C=[$claude_code_x] T=[$TERM] P=[$PLAIN]\""],
            "env": {"PATH": path, "ROOM_TOKEN": "secret", "claude_code_x": "y", "PLAIN": "yes"},
        }),
        1,
    );
    assert!(
        s.output_contains(
            "R=[] C=[] T=[xterm-256color] P=[yes]",
            Duration::from_secs(5)
        ),
        "{}",
        s.output()
    );
}
