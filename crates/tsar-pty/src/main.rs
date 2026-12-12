//! `tsar-pty`: Situation Room panes and the owner terminal over a PTY. The contract is `CONTRACT.md` beside this crate.

mod feed;
mod pane;
mod procs;
mod proto;
mod pty;
mod serve;

use std::fs::{self, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::Mutex;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "tsar-pty",
    version,
    about = "Situation Room panes and owner terminal"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run one chair generation's vendor under a PTY (the POSIX room/shim.py).
    Pane(Box<pane::PaneArgs>),
    /// Host the owner terminal: JSON lines on stdin and stdout (CONTRACT.md section 2).
    Serve,
}

/// `$XDG_STATE_HOME/tsar` (else `$HOME/.local/state/tsar`): where the log goes.
fn state_dir() -> Option<PathBuf> {
    let abs = |n: &str| {
        std::env::var_os(n)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    abs("XDG_STATE_HOME")
        .or_else(|| abs("HOME").map(|h| h.join(".local/state")))
        .map(|d| d.join("tsar"))
}

/// Log to `<state>/tsar/tsar-pty.log`, never to stdout or stderr (stdout is `serve`'s protocol). A log that cannot be
/// opened is skipped: logging never stops a pane.
fn init_logging() {
    let Some(dir) = state_dir() else { return };
    if fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .is_err()
    {
        return;
    }
    let Ok(file) = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join("tsar-pty.log"))
    else {
        return;
    };
    let filter = tracing_subscriber::EnvFilter::try_from_env("TSAR_PTY_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(Mutex::new(file))
        .try_init();
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    init_logging();
    let code = match cli.command {
        Command::Pane(args) => pane::run(*args),
        Command::Serve => serve::run(),
    };
    std::process::ExitCode::from(code)
}
