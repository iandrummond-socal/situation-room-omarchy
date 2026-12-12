//! Starting one child on a fresh pty: the piece `pane` and `serve` share.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::Path;

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

/// `TERM` when the environment has none (CONTRACT.md section 1.1).
pub const DEFAULT_TERM: &str = "xterm-256color";

pub struct Spawned {
    pub pid: i32,
    pub master: Box<dyn MasterPty + Send>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    /// Held, never waited on: the pid is reaped with `procs::reap`, after the job is killed.
    pub _child: Box<dyn Child + Send + Sync>,
}

pub fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// What the child's environment is built from.
pub enum Env {
    /// This process's environment, minus the names `drop` refuses.
    Inherit,
    /// Exactly this map, minus the names `drop` refuses.
    Exact(BTreeMap<String, String>),
}

/// Start `argv` on a new pty of `cols` x `rows`, in `cwd` (which the caller has checked is a directory). The child is
/// a session leader with the pty as its controlling terminal (portable-pty's `setsid` + `TIOCSCTTY`), so its pid is its
/// job id (procs.rs). `drop` names environment variables that must not reach the child.
pub fn spawn(
    argv: &[String],
    cwd: Option<&Path>,
    env: Env,
    drop: &dyn Fn(&str) -> bool,
    cols: u16,
    rows: u16,
) -> Result<Spawned, String> {
    if argv.is_empty() {
        return Err("no command to run".into());
    }
    let pair = native_pty_system()
        .openpty(size(cols, rows))
        .map_err(|e| format!("could not open a pty: {e}"))?;
    let mut cmd = CommandBuilder::from_argv(argv.iter().map(OsString::from).collect());
    if let Some(dir) = cwd {
        cmd.cwd(dir);
    }
    match env {
        Env::Inherit => {
            let names: Vec<String> = std::env::vars_os()
                .filter_map(|(k, _)| k.into_string().ok())
                .filter(|k| drop(k))
                .collect();
            for k in names {
                cmd.env_remove(k);
            }
        }
        Env::Exact(map) => {
            cmd.env_clear();
            for (k, v) in map.into_iter().filter(|(k, _)| !drop(k)) {
                cmd.env(k, v);
            }
        }
    }
    if cmd.get_env("TERM").is_none_or(|t| t.is_empty()) {
        cmd.env("TERM", DEFAULT_TERM);
    }
    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("could not start {:?}: {e}", argv[0]))?;
    // The slave belongs to the child now; holding it here would keep the master's reads from ever ending.
    drop_slave(pair.slave);
    let pid = child
        .process_id()
        .and_then(|p| i32::try_from(p).ok())
        .ok_or_else(|| "the child has no pid".to_string())?;
    let ends = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("could not read the pty: {e}"))
        .and_then(|r| {
            let w = pair
                .master
                .take_writer()
                .map_err(|e| format!("could not write the pty: {e}"))?;
            Ok((r, w))
        });
    let (reader, writer) = match ends {
        Ok(ends) => ends,
        Err(e) => {
            // Never leave a vendor running that nothing can stop.
            crate::procs::signal_job(pid, nix::sys::signal::Signal::SIGKILL);
            crate::procs::reap(pid);
            return Err(e);
        }
    };
    Ok(Spawned {
        pid,
        master: pair.master,
        reader,
        writer,
        _child: child,
    })
}

fn drop_slave(slave: Box<dyn portable_pty::SlavePty + Send>) {
    std::mem::drop(slave);
}
