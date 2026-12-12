//! `/proc` reads, the vendor's "job" (its session and group), and waiting on a child without reaping it.
//!
//! CONTRACT.md section 1.5 "The job": the vendor is a session leader on its pty (portable-pty calls `setsid`), so every
//! process whose session id or process group id is the vendor's pid belongs to it.

use std::fs;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::signal::{kill, killpg, SigSet, Signal};
use nix::sys::wait::{waitid, waitpid, Id, WaitPidFlag, WaitStatus};
use nix::unistd::Pid;

/// The fields of `/proc/<pid>/stat` this crate reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stat {
    pub state: char,
    pub pgrp: i32,
    pub session: i32,
    /// Field 22: start time in clock ticks since boot (`room.platform.proc_start_time`).
    pub start: u64,
}

/// Parse a `/proc/<pid>/stat` line. The command name (field 2) may hold spaces and parentheses, so fields are counted
/// from after the LAST `)`.
pub fn parse_stat(text: &str) -> Option<Stat> {
    let close = text.rfind(')')?;
    let rest: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let field = |n: usize| rest.get(n - 3).copied();
    Some(Stat {
        state: field(3)?.chars().next()?,
        pgrp: field(5)?.parse().ok()?,
        session: field(6)?.parse().ok()?,
        start: field(22)?.parse().ok()?,
    })
}

pub fn stat(pid: i32) -> Option<Stat> {
    parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// The process's start tick, the identity `shim.alive(pid, created)` compares.
pub fn start_tick(pid: i32) -> Option<u64> {
    stat(pid).map(|s| s.start)
}

/// The process's short name (`/proc/<pid>/comm`), `?` when it cannot be read: retire's `image`.
pub fn comm(pid: i32) -> String {
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|s| s.trim_end().to_string())
        .unwrap_or_else(|_| "?".to_string())
}

/// True when `s` belongs to the job led by `leader`.
pub fn in_job(s: &Stat, leader: i32) -> bool {
    !matches!(s.state, 'Z' | 'X') && (s.session == leader || s.pgrp == leader)
}

/// Every live (non-zombie) pid in the job led by `leader`, sorted.
pub fn job_members(leader: i32) -> Vec<i32> {
    let mut out = Vec::new();
    let Ok(dir) = fs::read_dir("/proc") else {
        return out;
    };
    for entry in dir.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        if let Some(s) = stat(pid) {
            if in_job(&s, leader) {
                out.push(pid);
            }
        }
    }
    out.sort_unstable();
    out
}

/// Send `sig` to the whole job led by `leader`: its process group, then each member found in `/proc`. A member that
/// is already gone is the goal reached.
pub fn signal_job(leader: i32, sig: Signal) {
    if leader <= 1 {
        return; // never signal init or "every process"
    }
    let _ = killpg(Pid::from_raw(leader), sig);
    for pid in job_members(leader) {
        let _ = kill(Pid::from_raw(pid), sig);
    }
}

/// SIGKILL one process; true when the signal was delivered.
pub fn kill_one(pid: i32) -> bool {
    kill(Pid::from_raw(pid), Signal::SIGKILL).is_ok()
}

/// Block until `pid` (our child) has exited, WITHOUT reaping it: while it is a zombie its pid, and so its group id,
/// cannot be reused, so the job can still be killed by that id.
pub fn wait_exit_unreaped(pid: i32) -> Result<(), Errno> {
    loop {
        match waitid(
            Id::Pid(Pid::from_raw(pid)),
            WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT,
        ) {
            Ok(_) => return Ok(()),
            Err(Errno::EINTR) => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Reap `pid` and return its exit code: n for an exit, 128 + s for a signal (CONTRACT.md 1.3).
pub fn reap(pid: i32) -> Option<i32> {
    loop {
        match waitpid(Pid::from_raw(pid), None) {
            Ok(WaitStatus::Exited(_, code)) => return Some(code),
            Ok(WaitStatus::Signaled(_, sig, _)) => return Some(128 + sig as i32),
            Ok(_) | Err(Errno::EINTR) => continue,
            Err(_) => return None,
        }
    }
}

/// The signals that end a pane or serve process. Blocked on the calling thread (call it before any thread starts, so
/// every thread inherits the mask) and taken by one thread with [`take_signal`]. The vendor does not inherit the mask:
/// portable-pty clears it before exec.
pub fn block_exit_signals() -> Result<SigSet, Errno> {
    let mut set = SigSet::empty();
    for s in [
        Signal::SIGTERM,
        Signal::SIGINT,
        Signal::SIGHUP,
        Signal::SIGQUIT,
    ] {
        set.add(s);
    }
    set.thread_block()?;
    Ok(set)
}

/// Wait for one of the blocked exit signals.
pub fn take_signal(set: &SigSet) -> Result<Signal, Errno> {
    loop {
        match set.wait() {
            Err(Errno::EINTR) => continue,
            other => return other,
        }
    }
}

/// A one-way "the child has exited" flag others can wait on with a timeout.
#[derive(Default)]
pub struct Life {
    done: Mutex<bool>,
    cv: Condvar,
}

impl Life {
    pub fn set(&self) {
        *self.done.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cv.notify_all();
    }

    pub fn is_done(&self) -> bool {
        *self.done.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True if done within `timeout`.
    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = self.done.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = self
            .cv
            .wait_timeout_while(guard, timeout, |done| !*done)
            .unwrap_or_else(|e| e.into_inner());
        *guard
    }
}

/// End the job led by `leader` the way closing a console does: SIGHUP (and SIGCONT, so a stopped process sees it),
/// `grace` for the leader to go, then SIGKILL for everything left.
pub fn end_job(leader: i32, life: &Life, grace: Duration) {
    signal_job(leader, Signal::SIGHUP);
    signal_job(leader, Signal::SIGCONT);
    if !life.wait(grace) {
        signal_job(leader, Signal::SIGKILL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_stat_reads_fields_after_the_last_paren() {
        // A command name with spaces and a ")" inside must not shift the fields.
        let line = "4242 (we ird) name) S 1 4240 4239 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654 1000 10";
        let s = parse_stat(line).expect("parses");
        assert_eq!(
            s,
            Stat {
                state: 'S',
                pgrp: 4240,
                session: 4239,
                start: 987654
            }
        );
    }

    #[test]
    fn parse_stat_refuses_a_short_line() {
        assert_eq!(parse_stat("1 (x) S 0 1"), None);
        assert_eq!(parse_stat("no paren at all"), None);
    }

    #[test]
    fn in_job_skips_zombies_and_matches_session_or_group() {
        let s = |state, pgrp, session| Stat {
            state,
            pgrp,
            session,
            start: 1,
        };
        assert!(in_job(&s('S', 99, 10), 10));
        assert!(in_job(&s('R', 10, 77), 10));
        assert!(!in_job(&s('Z', 10, 10), 10));
        assert!(!in_job(&s('S', 11, 12), 10));
    }

    #[test]
    fn start_tick_of_this_process_is_readable() {
        let me = std::process::id() as i32;
        assert!(start_tick(me).is_some_and(|t| t > 0));
        assert_ne!(comm(me), "?");
    }

    #[test]
    fn life_wait_times_out_then_sees_set() {
        let life = Life::default();
        assert!(!life.wait(Duration::from_millis(10)));
        life.set();
        assert!(life.is_done());
        assert!(life.wait(Duration::from_millis(1)));
    }
}
