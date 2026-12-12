//! Shared helpers for the binary-level tests. Every run gets its own temp HOME with the XDG variables removed, and
//! the pane gets an explicit `--runtime-dir`, so nothing here touches the member's real XDG folders.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub const BIN: &str = env!("CARGO_BIN_EXE_tsar-pty");

/// A command for the binary with a private HOME and no XDG variables.
pub fn tsar_pty(home: &Path) -> Command {
    let mut c = Command::new(BIN);
    c.env("HOME", home);
    for v in [
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
    ] {
        c.env_remove(v);
    }
    c
}

pub fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}

/// Fields 5 and 6 of /proc/<pid>/stat (pgrp, session), and its state; None when gone.
pub fn stat(pid: i32) -> Option<(char, i32, i32, u64)> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest: Vec<&str> = text[text.rfind(')')? + 1..].split_whitespace().collect();
    Some((
        rest[0].chars().next()?,
        rest[2].parse().ok()?,
        rest[3].parse().ok()?,
        rest[19].parse().ok()?,
    ))
}

pub fn alive(pid: i32) -> bool {
    stat(pid).is_some_and(|(s, ..)| s != 'Z' && s != 'X')
}

/// Live pids whose session or group is `leader`.
pub fn job(leader: i32) -> Vec<i32> {
    let mut out: Vec<i32> = fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&p| {
            stat(p).is_some_and(|(s, pg, sid, _)| {
                s != 'Z' && s != 'X' && (pg == leader || sid == leader)
            })
        })
        .collect();
    out.sort_unstable();
    out
}

pub fn comm(pid: i32) -> String {
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .unwrap_or_default()
        .trim()
        .to_string()
}

pub fn tmp_path(t: &tempfile::TempDir, rel: &str) -> PathBuf {
    let p = t.path().join(rel);
    fs::create_dir_all(&p).unwrap();
    p
}
