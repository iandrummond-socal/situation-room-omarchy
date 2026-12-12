//! `tsar-pty pane` end to end: report-in, the socket's auth and handlers, the feed, stop, retire and exit codes,
//! against harmless children (`cat`, `sh -c`, `sleep`), never a real vendor.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::time::Duration;

use common::*;
use serde_json::{json, Value};

const KEY_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const NONCE: &str = "n0nce42";
const RETIRED: &str = "retired: this pane is read-only scrollback; nothing typed reaches it";
const AUTH_REFUSED: &str = "refused: the auth line does not carry this pane's key";

struct Pane {
    t: tempfile::TempDir,
    dir: PathBuf,
    rdir: PathBuf,
    proc: Child,
}

impl Pane {
    fn sock(&self) -> PathBuf {
        self.rdir.join("sr-c1.g7.sock")
    }

    fn report(&self) -> Value {
        read_json(&self.dir.join("shim.json")).unwrap_or(Value::Null)
    }

    fn call(&self, auth: &str, req: &Value) -> Value {
        call(&self.sock(), auth, req)
    }

    fn ask(&self, req: Value) -> Value {
        self.call(&json!({ "auth": KEY_HEX }).to_string(), &req)
    }

    fn feed(&self) -> String {
        let mut out = Vec::new();
        for n in 0..8 {
            if let Ok(b) = fs::read(self.dir.join(format!("feed.{n}.vt"))) {
                out.extend(b);
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn wait(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let mut status = None;
        wait_until(timeout, || {
            status = self.proc.try_wait().unwrap();
            status.is_some()
        });
        status
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        // SIGTERM, not SIGKILL: the pane ends its job on SIGTERM, so no test leaves a child behind.
        if self.proc.try_wait().ok().flatten().is_none() {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(self.proc.id() as i32),
                nix::sys::signal::Signal::SIGTERM,
            );
            let _ = self.wait(Duration::from_secs(10));
        }
    }
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(p).ok()?).ok()
}

fn call(sock: &Path, auth: &str, req: &Value) -> Value {
    let mut s = UnixStream::connect(sock).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let _ = s.write_all(format!("{auth}\n").as_bytes());
    let _ = s.write_all(format!("{req}\n").as_bytes()); // may hit a closed socket after a refusal
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).expect("a reply");
    serde_json::from_str(&line).expect("the reply is JSON")
}

/// Launch a headless pane around `vendor`, as spawn will. `wait_report`: wait for its report.
fn launch(vendor: &[&str], wait_report: bool) -> Pane {
    let t = tempfile::tempdir().unwrap();
    launch_in(t, vendor, wait_report, true)
}

fn launch_in(t: tempfile::TempDir, vendor: &[&str], wait_report: bool, key: bool) -> Pane {
    let dir = tmp_path(&t, "chairs/c1/g7");
    let rdir = t.path().join("run");
    let home = tmp_path(&t, "home");
    if key {
        fs::write(dir.join("inject.key"), KEY_HEX).unwrap();
        fs::set_permissions(dir.join("inject.key"), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let proc = tsar_pty(&home)
        .args([
            "pane",
            "--headless",
            "--chair",
            "c1",
            "--key",
            "c1.g7",
            "--room",
            "sr",
        ])
        .arg("--dir")
        .arg(&dir)
        .args(["--nonce", NONCE, "--size", "100x30"])
        .arg("--cwd")
        .arg(t.path())
        .arg("--runtime-dir")
        .arg(&rdir)
        .arg("--")
        .args(vendor)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pane = Pane { t, dir, rdir, proc };
    if wait_report {
        assert!(
            wait_until(Duration::from_secs(15), || pane.report()["nonce"]
                == json!(NONCE)),
            "the pane never reported in"
        );
    }
    pane
}

#[test]
fn pane_reports_in_like_the_shim() {
    let pane = launch(&["cat"], true);
    let r = pane.report();
    let child = r["child_pid"].as_i64().unwrap() as i32;
    let shim = pane.proc.id() as i32;
    assert_eq!(r["chair"], json!("c1"));
    assert_eq!(r["key"], json!("c1.g7"));
    assert_eq!(r["shim_pid"], json!(shim));
    // The created ticks are /proc field 22: what room.platform.alive(pid, created) compares.
    assert_eq!(r["shim_created"], json!(stat(shim).unwrap().3));
    assert_eq!(r["child_created"], json!(stat(child).unwrap().3));
    assert_eq!(r["argv"], json!(["cat"]));
    assert_eq!(r["cwd"], json!(pane.t.path().display().to_string()));
    assert!(r["started_at"].as_f64().unwrap() > 1.0e9);
    for k in ["exited_at", "exit_code", "stopped_by"] {
        assert_eq!(r[k], Value::Null, "{k}");
    }
    assert_eq!(r["headless"], json!(true));
    assert_eq!(r["feed"], json!(true));
    assert_eq!(r["room"], json!("sr"));
    assert_eq!(r["sock"], json!(pane.sock().display().to_string()));
    // The vendor leads its own session: that is the job.
    let (_, pgrp, session, _) = stat(child).unwrap();
    assert_eq!((pgrp, session), (child, child));
    // The socket and its folder are private; the report is in place only after the socket listens.
    assert_eq!(fs::metadata(pane.sock()).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(&pane.rdir).unwrap().mode() & 0o777, 0o700);
    assert_eq!(
        fs::metadata(pane.dir.join("shim.json")).unwrap().mode() & 0o777,
        0o600
    );
    assert_eq!(
        read_json(&pane.dir.join("feed.json")).unwrap(),
        json!({"segment": 0, "cols": 100, "rows": 30})
    );
    assert!(pane.dir.join("feed.0.vt").exists());
    assert_eq!(pane.ask(json!({"ping": true})), json!({"pong": "c1.g7"}));
    assert_eq!(
        pane.ask(json!({"host": true})),
        json!({"key": "c1.g7", "hwnd": null})
    );
}

#[test]
fn pane_refuses_a_wrong_auth_line() {
    let pane = launch(&["cat"], true);
    let wrong = "f".repeat(64);
    for auth in [
        json!({ "auth": wrong }).to_string(),
        json!({ "auth": &KEY_HEX[..62] }).to_string(),
        json!({ "auth": 1 }).to_string(),
        json!({ "ping": true }).to_string(),
        "not json".to_string(),
    ] {
        let r = pane.call(&auth, &json!({"text": "smuggled"}));
        assert_eq!(r, json!({ "error": AUTH_REFUSED }), "{auth}");
    }
    // Nothing reached the vendor, and the pane still serves the right key (upper-case hex too).
    std::thread::sleep(Duration::from_millis(300));
    assert!(!pane.feed().contains("smuggled"));
    let upper = json!({ "auth": KEY_HEX.to_uppercase() }).to_string();
    assert_eq!(
        pane.call(&upper, &json!({"ping": 1})),
        json!({"pong": "c1.g7"})
    );
    assert_eq!(pane.ask(json!({"ping": true})), json!({"pong": "c1.g7"}));
}

#[test]
fn pane_text_keys_and_resize_reach_the_vendor() {
    // The vendor answers each line with the pty's size, so the resize is proven at the vendor, not only in feed.json.
    let pane = launch(
        &[
            "sh",
            "-c",
            "while read l; do echo \"got $l\"; stty size; done",
        ],
        true,
    );
    assert_eq!(
        pane.ask(json!({"text": "hello"})),
        json!({"chair": "c1", "key": "c1.g7", "bytes": 6})
    );
    assert!(wait_until(Duration::from_secs(5), || pane
        .feed()
        .contains("got hello")));
    assert!(wait_until(Duration::from_secs(5), || pane
        .feed()
        .contains("30 100")));
    assert_eq!(
        pane.ask(json!({"resize": [90, 25]})),
        json!({"chair": "c1", "key": "c1.g7", "size": [90, 25]})
    );
    assert_eq!(
        read_json(&pane.dir.join("feed.json")).unwrap(),
        json!({"segment": 0, "cols": 90, "rows": 25})
    );
    assert_eq!(
        pane.ask(json!({"keys": "ab\r"})),
        json!({"chair": "c1", "key": "c1.g7", "bytes": 3})
    );
    assert!(wait_until(Duration::from_secs(5), || pane
        .feed()
        .contains("got ab")));
    assert!(wait_until(Duration::from_secs(5), || pane
        .feed()
        .contains("25 90")));
    assert_eq!(
        pane.ask(json!({"resize": [19, 25]})),
        json!({"error": "resize must be [cols, rows] within [20, 5]..[500, 200]"})
    );
    assert_eq!(
        pane.ask(json!({"text": "two\nlines"})),
        json!({"error": "text is one line: it would submit at the first newline"})
    );
    assert_eq!(
        pane.ask(json!({"keys": ""})),
        json!({"error": "keys must be a non-empty string of at most 4096 characters"})
    );
    // Not JSON at all after a good auth line: named, and the pane goes on.
    let mut s = UnixStream::connect(pane.sock()).unwrap();
    s.write_all(format!("{}\nnope\n", json!({ "auth": KEY_HEX })).as_bytes())
        .unwrap();
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).unwrap();
    assert!(line.contains("the request is not JSON"), "{line}");
    assert_eq!(pane.ask(json!({"ping": true})), json!({"pong": "c1.g7"}));
}

#[test]
fn pane_stop_ends_the_whole_job_and_reports_room() {
    let mut pane = launch(&["sh", "-c", "trap '' HUP; sleep 300 & sleep 301; :"], true);
    let child = pane.report()["child_pid"].as_i64().unwrap() as i32;
    assert!(wait_until(Duration::from_secs(5), || job(child).len() >= 3));
    let members = job(child);
    assert_eq!(
        pane.ask(json!({"stop": true})),
        json!({"stopping": "c1.g7"})
    );
    let status = pane.wait(Duration::from_secs(15)).expect("the pane exits");
    assert_eq!(status.code(), Some(0), "a room stop exits 0, as upstream");
    let r = pane.report();
    assert_eq!(r["stopped_by"], json!("room"));
    assert!(r["exit_code"].is_i64());
    assert!(r["exited_at"].as_f64().is_some());
    for pid in members {
        assert!(
            !alive(pid),
            "job member {pid} ({}) outlived the stop",
            comm(pid)
        );
    }
    assert!(!pane.sock().exists(), "the socket is removed");
}

#[test]
fn pane_retire_kills_everything_but_the_vendor() {
    let pane = launch(&["sh", "-c", "trap '' HUP; sleep 300 & exec cat"], true);
    let child = pane.report()["child_pid"].as_i64().unwrap() as i32;
    assert!(wait_until(Duration::from_secs(5), || job(child).len() == 2
        && comm(child) == "cat"));
    let sleeper = *job(child).iter().find(|&&p| p != child).unwrap();
    let r = pane.ask(json!({"retire": true}));
    assert_eq!(r["retired"], json!("c1.g7"));
    assert_eq!(r["child"], json!(child));
    assert_eq!(r["killed"], json!([[sleeper, "sleep"]]));
    assert_eq!(r["left"], json!([child]));
    assert!(alive(child), "the vendor stays up as scrollback");
    assert!(wait_until(Duration::from_secs(2), || !alive(sleeper)));
    assert_eq!(pane.ask(json!({"text": "hi"})), json!({ "error": RETIRED }));
    assert_eq!(pane.ask(json!({"keys": "x"})), json!({ "error": RETIRED }));
    assert_eq!(pane.ask(json!({"ping": true})), json!({"pong": "c1.g7"}));
}

#[test]
fn pane_vendor_exit_code_is_reported_and_returned() {
    // The background sleep ignores SIGHUP, so only the pane's job close can end it.
    let mut pane = launch(
        &["sh", "-c", "trap '' HUP; sleep 300 & sleep 1; exit 3"],
        true,
    );
    let child = pane.report()["child_pid"].as_i64().unwrap() as i32;
    assert!(wait_until(Duration::from_secs(5), || job(child).len() >= 3));
    let members = job(child);
    let status = pane.wait(Duration::from_secs(10)).expect("the pane exits");
    for pid in members {
        assert!(!alive(pid), "{pid} ({}) outlived the vendor", comm(pid));
    }
    assert_eq!(status.code(), Some(3));
    let r = pane.report();
    assert_eq!(r["exit_code"], json!(3));
    assert_eq!(r["stopped_by"], Value::Null);
    assert_eq!(r["nonce"], json!(NONCE));
    assert!(!pane.sock().exists());
}

#[test]
fn pane_sigterm_ends_the_job() {
    let mut pane = launch(&["sh", "-c", "trap '' HUP; sleep 300 & exec cat"], true);
    let child = pane.report()["child_pid"].as_i64().unwrap() as i32;
    assert!(wait_until(Duration::from_secs(5), || job(child).len() == 2));
    let members = job(child);
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(pane.proc.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let status = pane.wait(Duration::from_secs(10)).expect("the pane exits");
    assert_eq!(status.code(), Some(128 + 9), "the vendor was SIGKILLed");
    assert_eq!(pane.report()["stopped_by"], json!("signal SIGTERM"));
    for pid in members {
        assert!(!alive(pid), "{pid} outlived the pane");
    }
}

#[test]
fn pane_failure_is_the_error_report() {
    // A vendor that does not exist.
    let mut pane = launch(&["/no/such/vendor-binary"], false);
    let status = pane.wait(Duration::from_secs(10)).expect("exits");
    assert_eq!(status.code(), Some(1));
    let r = pane.report();
    assert_eq!(r["nonce"], json!(NONCE));
    assert_eq!(r["exit_code"], json!(1));
    assert_eq!(r["headless"], json!(true));
    assert!(
        r["error"].as_str().unwrap().contains("vendor-binary"),
        "{r}"
    );
    assert!(!pane.sock().exists(), "a failed pane leaves no socket");

    // No inject.key: named by path.
    let t = tempfile::tempdir().unwrap();
    let mut pane = launch_in(t, &["cat"], false, false);
    assert_eq!(pane.wait(Duration::from_secs(10)).unwrap().code(), Some(1));
    assert!(pane.report()["error"]
        .as_str()
        .unwrap()
        .contains("no usable injection key"));
}

#[test]
fn pane_refuses_a_second_listener_on_the_same_socket() {
    let first = launch(&["cat"], true);
    // A second pane for the same room and key, same runtime dir, its own generation dir.
    let dir2 = tmp_path(&first.t, "chairs/c1/other");
    fs::write(dir2.join("inject.key"), KEY_HEX).unwrap();
    let home = tmp_path(&first.t, "home");
    let status = tsar_pty(&home)
        .args([
            "pane",
            "--headless",
            "--chair",
            "c1",
            "--key",
            "c1.g7",
            "--room",
            "sr",
        ])
        .arg("--dir")
        .arg(&dir2)
        .args(["--nonce", "second"])
        .arg("--runtime-dir")
        .arg(&first.rdir)
        .args(["--", "cat"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
    let r = read_json(&dir2.join("shim.json")).unwrap();
    assert!(
        r["error"].as_str().unwrap().contains("already listening"),
        "{r}"
    );
    // The first pane's socket is untouched.
    assert_eq!(first.ask(json!({"ping": true})), json!({"pong": "c1.g7"}));
}

#[test]
fn pane_needs_a_terminal_without_headless() {
    let t = tempfile::tempdir().unwrap();
    let dir = tmp_path(&t, "g1");
    fs::write(dir.join("inject.key"), KEY_HEX).unwrap();
    let out = tsar_pty(&tmp_path(&t, "home"))
        .args(["pane", "--chair", "c1", "--room", "sr", "--nonce", "x"])
        .arg("--dir")
        .arg(&dir)
        .arg("--runtime-dir")
        .arg(t.path().join("run"))
        .args(["--", "cat"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let r = read_json(&dir.join("shim.json")).unwrap();
    assert!(r["error"]
        .as_str()
        .unwrap()
        .contains("needs a real terminal"));
    assert_eq!(r["headless"], json!(false));
    assert!(String::from_utf8_lossy(&out.stderr).contains("needs a real terminal"));
}
