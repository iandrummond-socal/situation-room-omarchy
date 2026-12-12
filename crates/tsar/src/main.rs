//! `tsar`: the Situation Room command line (setup, doctor, launch, systemd, uninstall).

mod doctor;
mod launch;
mod paths;
mod room;
mod setup;
mod uninstall;
mod units;

use clap::{ArgGroup, Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "tsar", version, about = "The Situation Room on Linux")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Seed the machine, stage the app and install the user units. Never downloads anything.
    #[command(group(ArgGroup::new("provider").args(["claude", "codex", "both"])))]
    Setup {
        /// Claude only.
        #[arg(long)]
        claude: bool,
        /// Codex only.
        #[arg(long)]
        codex: bool,
        /// Claude and Codex.
        #[arg(long)]
        both: bool,
        /// Print what each stage would do; write nothing.
        #[arg(long)]
        dry_run: bool,
        /// The local repository the product clone is made from (default: the workspace tsar was built from).
        #[arg(long)]
        source: Option<PathBuf>,
        /// The Code Map runtime's downloads (default: $XDG_CACHE_HOME/tsar/codeboard-runtime).
        #[arg(long)]
        runtime_cache: Option<PathBuf>,
        /// You have signed in to the selected tools: write the canon MCP entry.
        #[arg(long)]
        signed_in: bool,
        /// Render the units but do not start the switchboard.
        #[arg(long)]
        no_start: bool,
    },
    /// Check the machine and report what is missing, with the line that fixes it.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Print the resolved paths.
    Paths {
        #[arg(long)]
        json: bool,
    },
    /// Launch a component (the units' ExecStart): run-room, run-switchboard, restart-room, restart-switchboard.
    Launch {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Start, stop, restart or report a room.
    Room {
        op: room::Op,
        id: String,
        #[arg(long)]
        json: bool,
        /// Return once systemd has the request (start and restart).
        #[arg(long)]
        no_wait: bool,
    },
    /// Start, stop, restart or report the switchboard.
    Switchboard {
        op: room::Op,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        no_wait: bool,
    },
    /// Run a chair's pane host in its own transient scope, so a room restart does not end it (DECISIONS.md D1).
    ChairScope {
        room: String,
        seat: String,
        generation: u64,
        /// The command, after `--`.
        #[arg(last = true, required = true)]
        argv: Vec<String>,
        /// Print the systemd-run line as JSON instead of running it.
        #[arg(long)]
        print: bool,
    },
    /// Remove the units, the app and the frame state (a dry run unless --yes).
    Uninstall {
        /// Accepted for symmetry: a dry run is the default.
        #[arg(long, conflicts_with = "yes")]
        dry_run: bool,
        /// Remove for real.
        #[arg(long)]
        yes: bool,
    },
}

/// Log to `$XDG_STATE_HOME/tsar/tsar.log`, best effort, for the commands that change things.
fn init_log() {
    let Ok(roots) = paths::Roots::compute(&paths::ProcessEnv) else {
        return;
    };
    if std::fs::create_dir_all(&roots.state_root).is_err() {
        return;
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(roots.state_root.join("tsar.log"))
    else {
        return;
    };
    let _ = tracing_subscriber::fmt()
        .with_writer(std::sync::Mutex::new(file))
        .with_ansi(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("TSAR_LOG")
                .unwrap_or_else(|_| "info".into()),
        )
        .try_init();
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result: anyhow::Result<u8> = match cli.command {
        Command::Setup {
            claude,
            codex,
            both,
            dry_run,
            source,
            runtime_cache,
            signed_in,
            no_start,
        } => {
            if !dry_run {
                init_log();
            }
            let pref = match (claude, codex, both) {
                (true, _, _) => Some(setup::Pref::Claude),
                (_, true, _) => Some(setup::Pref::Codex),
                (_, _, true) => Some(setup::Pref::Both),
                _ => None,
            };
            setup::run(setup::Options {
                pref,
                dry_run,
                source,
                runtime_cache,
                signed_in,
                no_start,
            })
        }
        Command::Doctor { json } => doctor::run(json),
        Command::Paths { json } => paths::run(json).map(|()| 0),
        Command::Launch { args } => {
            init_log();
            tracing::info!(args = ?args, "launch");
            return ExitCode::from(launch::run(&args));
        }
        Command::Room {
            op,
            id,
            json,
            no_wait,
        } => {
            if op != room::Op::Status {
                init_log();
            }
            room::run_room(op, &id, json, !no_wait)
        }
        Command::Switchboard { op, json, no_wait } => {
            if op != room::Op::Status {
                init_log();
            }
            room::run_switchboard(op, json, !no_wait)
        }
        Command::ChairScope {
            room,
            seat,
            generation,
            argv,
            print,
        } => match units::chair_scope_argv(&room, &seat, generation, &argv) {
            Ok(line) if print => serde_json::to_string(&line)
                .map(|j| println!("{j}"))
                .map(|()| 0)
                .map_err(Into::into),
            Ok(line) => {
                use std::os::unix::process::CommandExt;
                let e = std::process::Command::new(&line[0]).args(&line[1..]).exec();
                Err(anyhow::anyhow!("systemd-run could not start: {e}"))
            }
            Err(e) => Err(e.into()),
        },
        Command::Uninstall { dry_run: _, yes } => {
            if yes {
                init_log();
            }
            uninstall::run(yes)
        }
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("tsar: {e}");
            ExitCode::FAILURE
        }
    }
}
