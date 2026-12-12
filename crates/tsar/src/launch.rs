//! `tsar launch <verb>`: `room/launcher_src/TsarLaunch.cs` ported verb for verb (decisions.md 2).
//!
//! ```text
//! run-room <room id> <log>                 python -u -m room --room <id>
//! run-switchboard <log>                    python -u -m room.host, or -m room.switchboard from a version without room/host.py
//! restart-room <room id> <status> <log>    python -u -m room.room_tasks restart <id> --status-file <status>
//! restart-switchboard <receipt> <log>      python -u -m room.switchboard_restart run --receipt-file <receipt>
//! ```
//!
//! `<root>` is `app_root` (`$XDG_DATA_HOME/tsar/app`; upstream used the exe's own folder, which was `app\`).
//! `<root>/current.txt` names one 40-hex version whose folder has `INSTALLED_REF` (else exit 3); `<root>/python.txt`
//! names the interpreter `room.install` recorded, one absolute path with no quote that is a file (else exit 4); the
//! working directory is the version folder. `<root>/path.txt` is optional: when it exists it must be one line of
//! absolute existing folders joined by `;` (else exit 6, never skipped), and the child's PATH gets them in front (joined
//! by `:`, the POSIX separator). A refused argument (wrong count, a quote, a bad room id) is exit 2; a child that cannot
//! start is exit 5; otherwise the exit code is the child's (128 + the signal when a signal ended it). It never falls
//! back to a checkout. The tsar room's daemon gets `PYTHONMALLOC=malloc`.
//!
//! Every launch appends START and EXIT lines to the log: `run_room <stamp> <id> START` for run-room, `<verb> <stamp>
//! [<id>] START` for the rest, never argv or config. A wrong argument count has no log path: exit 2 unlogged. A log
//! that cannot be opened is skipped, never a reason to fail the launch.
//!
//! POSIX differences, each recorded in crates/tsar/DECISIONS.md: there is no `cmd.exe /c "… >> log 2>&1"`; the child is
//! started directly with stdout and stderr appended to the log (inherited, so the journal gets them, when the log will
//! not open). Lines end in `\n`, not `\r\n`. SIGTERM, SIGINT and SIGHUP reaching this process are passed on to the
//! child, because the units' `KillMode=mixed` signals only the main process (this one) before the final SIGKILL.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

/// Exit codes, as upstream.
pub const REFUSED_ARGS: u8 = 2;
pub const NO_VERSION: u8 = 3;
pub const NO_PYTHON: u8 = 4;
pub const NO_START: u8 = 5;
pub const BAD_PATH_TXT: u8 = 6;

/// One parsed verb. The strings are the arguments exactly as given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    RunRoom {
        id: String,
        log: String,
    },
    RunSwitchboard {
        log: String,
    },
    RestartRoom {
        id: String,
        status: String,
        log: String,
    },
    RestartSwitchboard {
        receipt: String,
        log: String,
    },
}

impl Verb {
    /// The verb and its arguments, or None for a wrong verb or count (exit 2, unlogged: there is no log path).
    pub fn parse(args: &[String]) -> Option<Verb> {
        let (verb, rest) = args.split_first()?;
        let s = |i: usize| rest[i].clone();
        Some(match (verb.as_str(), rest.len()) {
            ("run-room", 2) => Verb::RunRoom {
                id: s(0),
                log: s(1),
            },
            ("run-switchboard", 1) => Verb::RunSwitchboard { log: s(0) },
            ("restart-room", 3) => Verb::RestartRoom {
                id: s(0),
                status: s(1),
                log: s(2),
            },
            ("restart-switchboard", 2) => Verb::RestartSwitchboard {
                receipt: s(0),
                log: s(1),
            },
            _ => return None,
        })
    }

    pub fn log(&self) -> &str {
        match self {
            Verb::RunRoom { log, .. }
            | Verb::RunSwitchboard { log }
            | Verb::RestartRoom { log, .. }
            | Verb::RestartSwitchboard { log, .. } => log,
        }
    }

    fn log_name(&self) -> &'static str {
        match self {
            Verb::RunRoom { .. } => "run_room",
            Verb::RunSwitchboard { .. } => "run_switchboard",
            Verb::RestartRoom { .. } => "restart_room",
            Verb::RestartSwitchboard { .. } => "restart_switchboard",
        }
    }

    fn room_id(&self) -> Option<&str> {
        match self {
            Verb::RunRoom { id, .. } | Verb::RestartRoom { id, .. } => Some(id),
            _ => None,
        }
    }

    fn args(&self) -> Vec<&str> {
        match self {
            Verb::RunRoom { id, log } => vec![id, log],
            Verb::RunSwitchboard { log } => vec![log],
            Verb::RestartRoom { id, status, log } => vec![id, status, log],
            Verb::RestartSwitchboard { receipt, log } => vec![receipt, log],
        }
    }
}

/// `^[a-z][a-z0-9_]{0,63}$`, the registry's room id.
pub fn is_room_id(v: &str) -> bool {
    let b = v.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// The child to start, decided without starting anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub python: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// `Some(dirs)` when path.txt exists: the folders to put in front of PATH, in order.
    pub path_prefix: Option<Vec<String>>,
    pub pythonmalloc: bool,
}

fn first_line(path: &Path) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| t.lines().next().map(|l| l.trim().to_string()))
        .unwrap_or_default()
}

fn is_sha(v: &str) -> bool {
    v.len() == 40
        && v.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// path.txt: one non-empty line (at most 2048 bytes), every `;`-separated folder absolute, free of `"%<>{}|*?`, and
/// existing. -> the folders, or None when it is not valid.
pub fn path_dirs(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    if text.is_empty() || text.len() > 2048 || text.contains('\n') || text.contains('\r') {
        return None;
    }
    let dirs: Vec<String> = text.split(';').map(str::to_string).collect();
    for d in &dirs {
        if !d.starts_with('/')
            || d.len() < 2
            || d.contains(['"', '%', '<', '>', '{', '}', '|', '*', '?', ':'])
        {
            return None;
        }
        if !Path::new(d).is_dir() {
            return None;
        }
    }
    Some(dirs)
}

/// Every check upstream makes before it starts anything, in upstream's order. -> the plan, or the exit code.
pub fn plan(verb: &Verb, root: &Path) -> Result<Plan, u8> {
    if verb.args().iter().any(|a| a.contains('"')) {
        return Err(REFUSED_ARGS);
    }
    if let Some(id) = verb.room_id() {
        if !is_room_id(id) {
            return Err(REFUSED_ARGS);
        }
    }
    let sha = first_line(&root.join("current.txt"));
    if !is_sha(&sha) {
        return Err(NO_VERSION);
    }
    let version = root.join(&sha);
    if !version.join("INSTALLED_REF").is_file() {
        return Err(NO_VERSION);
    }
    let python = first_line(&root.join("python.txt"));
    if !python.starts_with('/') || python.contains('"') || !Path::new(&python).is_file() {
        return Err(NO_PYTHON);
    }
    let path_txt = root.join("path.txt");
    let path_prefix = if path_txt.exists() {
        Some(path_dirs(&path_txt).ok_or(BAD_PATH_TXT)?)
    } else {
        None
    };
    let mut args: Vec<String> = vec!["-u".into(), "-m".into()];
    match verb {
        Verb::RunRoom { id, .. } => args.extend(["room".into(), "--room".into(), id.clone()]),
        Verb::RunSwitchboard { .. } => {
            let entry = if version.join("room").join("host.py").is_file() {
                "room.host"
            } else {
                "room.switchboard"
            };
            args.push(entry.into());
        }
        Verb::RestartRoom { id, status, .. } => args.extend([
            "room.room_tasks".into(),
            "restart".into(),
            id.clone(),
            "--status-file".into(),
            status.clone(),
        ]),
        Verb::RestartSwitchboard { receipt, .. } => args.extend([
            "room.switchboard_restart".into(),
            "run".into(),
            "--receipt-file".into(),
            receipt.clone(),
        ]),
    }
    Ok(Plan {
        python: PathBuf::from(python),
        args,
        cwd: version,
        path_prefix,
        pythonmalloc: matches!(verb, Verb::RunRoom { id, .. } if id == "tsar"),
    })
}

/// Local time as `yyyy-MM-dd HH:mm:ss`, as upstream's `DateTime.Now`.
fn stamp() -> String {
    use nix::libc;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0);
    // SAFETY: localtime_r writes only into `tm`, which we own; `now` is a valid time_t.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&now, &mut tm).is_null() };
    if !ok {
        return "0000-00-00 00:00:00".into();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

struct Logger {
    file: String,
    name: &'static str,
    who: Option<String>,
}

impl Logger {
    fn new(verb: &Verb) -> Logger {
        let who = verb.room_id().map(|id| {
            if is_room_id(id) {
                id.to_string()
            } else {
                "?".to_string()
            }
        });
        Logger {
            file: verb.log().to_string(),
            name: verb.log_name(),
            who,
        }
    }

    /// One line, best effort: a log that will not open is skipped.
    fn line(&self, text: &str) {
        let who = self
            .who
            .as_ref()
            .map(|w| format!(" {w}"))
            .unwrap_or_default();
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
        {
            let _ = writeln!(f, "{} {}{} {}", self.name, stamp(), who, text);
        }
    }

    fn finish(&self, code: u8) -> u8 {
        self.line(&format!("EXIT {code}"));
        code
    }
}

static PENDING: AtomicI32 = AtomicI32::new(0);

extern "C" fn note_signal(sig: nix::libc::c_int) {
    PENDING.store(sig, Ordering::SeqCst);
}

fn catch_stop_signals() {
    use nix::sys::signal::{sigaction, SaFlags, SigAction, SigHandler, SigSet, Signal};
    let action = SigAction::new(
        SigHandler::Handler(note_signal),
        SaFlags::SA_RESTART,
        SigSet::empty(),
    );
    for sig in [Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP] {
        // SAFETY: the handler only stores into an atomic, which is async-signal-safe.
        let _ = unsafe { sigaction(sig, &action) };
    }
}

/// Start `plan`'s child with its output appended to `log`, wait for it, pass stop signals on. -> its exit code, or 5.
fn spawn_and_wait(plan: &Plan, log: &str) -> u8 {
    let mut cmd = Command::new(&plan.python);
    cmd.args(&plan.args)
        .current_dir(&plan.cwd)
        .stdin(Stdio::null());
    if let Ok(out) = OpenOptions::new().create(true).append(true).open(log) {
        if let Ok(err) = out.try_clone() {
            cmd.stdout(out).stderr(err);
        }
    }
    if plan.pythonmalloc {
        cmd.env("PYTHONMALLOC", "malloc");
    }
    if let Some(dirs) = &plan.path_prefix {
        let old = std::env::var("PATH").unwrap_or_default();
        cmd.env("PATH", format!("{}:{}", dirs.join(":"), old));
    }
    catch_stop_signals();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return NO_START,
    };
    let pid = nix::unistd::Pid::from_raw(child.id() as i32);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return exit_code(status),
            Ok(None) => {}
            Err(_) => return NO_START,
        }
        let sig = PENDING.swap(0, Ordering::SeqCst);
        if sig != 0 {
            if let Ok(s) = nix::sys::signal::Signal::try_from(sig) {
                let _ = nix::sys::signal::kill(pid, s);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn exit_code(status: std::process::ExitStatus) -> u8 {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(c), _) => (c & 0xff) as u8,
        (None, Some(s)) => (128 + s).min(255) as u8,
        _ => 1,
    }
}

/// The launcher against an explicit app root (tests use fixture roots).
pub fn run_in(root: Option<&Path>, args: &[String]) -> u8 {
    let Some(verb) = Verb::parse(args) else {
        return REFUSED_ARGS;
    };
    let log = Logger::new(&verb);
    log.line("START");
    let Some(root) = root else {
        return log.finish(NO_VERSION);
    };
    match plan(&verb, root) {
        Ok(p) => {
            let code = spawn_and_wait(&p, verb.log());
            log.finish(code)
        }
        Err(code) => log.finish(code),
    }
}

/// `tsar launch <verb> <args…>`: the root is app_root. A root that cannot be computed (HOME unset) is exit 3 with
/// the reason on stderr, the same code as a missing current.txt.
pub fn run(args: &[String]) -> u8 {
    match crate::paths::Roots::compute(&crate::paths::ProcessEnv) {
        Ok(roots) => run_in(Some(&roots.app_root), args),
        Err(e) => {
            if Verb::parse(args).is_some() {
                eprintln!("tsar launch: {e}");
            }
            run_in(None, args)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    /// A complete app root whose "python" is a shell script exiting `code` after writing its argv and env to `out`.
    fn fixture(code: i32) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("app");
        std::fs::create_dir_all(root.join(SHA).join("room")).unwrap();
        std::fs::write(root.join(SHA).join("INSTALLED_REF"), SHA).unwrap();
        std::fs::write(root.join("current.txt"), format!("{SHA}\n")).unwrap();
        let py = t.path().join("python");
        let out = t.path().join("argv.txt");
        std::fs::write(
            &py,
            format!(
                "#!/bin/sh\necho \"$@\" > '{}'\necho \"PWD=$PWD PATH=$PATH MALLOC=$PYTHONMALLOC\" >> '{}'\necho child-out\nexit {code}\n",
                out.display(),
                out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.join("python.txt"), format!("{}\n", py.display())).unwrap();
        (t, root)
    }

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn log_of(t: &tempfile::TempDir) -> String {
        std::fs::read_to_string(t.path().join("room.log")).unwrap_or_default()
    }

    #[test]
    fn launch_wrong_count_is_2_unlogged() {
        let (t, root) = fixture(0);
        let log = t.path().join("room.log");
        let l = log.to_str().unwrap();
        for a in [
            vec![],
            vec!["run-room", l],
            vec!["run-switchboard"],
            vec!["nope", l],
            vec!["restart-room", "x", l],
        ] {
            assert_eq!(run_in(Some(&root), &args(&a)), 2, "{a:?}");
        }
        assert!(!log.exists());
    }

    #[test]
    fn launch_quote_or_bad_room_id_is_2_logged() {
        let (t, root) = fixture(0);
        let l = t.path().join("room.log");
        let l = l.to_str().unwrap();
        assert_eq!(run_in(Some(&root), &args(&["run-room", "Bad", l])), 2);
        assert_eq!(
            run_in(Some(&root), &args(&["restart-room", "ok", "a\"b", l])),
            2
        );
        let text = log_of(&t);
        assert!(
            text.contains("run_room ") && text.contains(" ? START") && text.contains(" ? EXIT 2"),
            "{text}"
        );
        assert!(
            text.contains("restart_room ") && text.contains(" ok EXIT 2"),
            "{text}"
        );
    }

    #[test]
    fn launch_missing_or_bad_current_txt_is_3() {
        let (t, root) = fixture(0);
        let l = t.path().join("room.log");
        let a = args(&["run-room", "demo", l.to_str().unwrap()]);
        std::fs::write(root.join("current.txt"), "not-a-sha\n").unwrap();
        assert_eq!(run_in(Some(&root), &a), 3);
        std::fs::remove_file(root.join("current.txt")).unwrap();
        assert_eq!(run_in(Some(&root), &a), 3);
        std::fs::write(root.join("current.txt"), format!("{SHA}\n")).unwrap();
        std::fs::remove_file(root.join(SHA).join("INSTALLED_REF")).unwrap();
        assert_eq!(run_in(Some(&root), &a), 3);
        assert_eq!(run_in(None, &a), 3);
        assert!(log_of(&t).contains("run_room") && log_of(&t).contains(" demo EXIT 3"));
    }

    #[test]
    fn launch_bad_python_txt_is_4() {
        let (t, root) = fixture(0);
        let l = t.path().join("room.log");
        let a = args(&["run-switchboard", l.to_str().unwrap()]);
        for bad in ["relative/python", "/no/such/python", "/tmp/\"q\"", ""] {
            std::fs::write(root.join("python.txt"), format!("{bad}\n")).unwrap();
            assert_eq!(run_in(Some(&root), &a), 4, "{bad:?}");
        }
        std::fs::remove_file(root.join("python.txt")).unwrap();
        assert_eq!(run_in(Some(&root), &a), 4);
        assert!(log_of(&t).contains("run_switchboard ") && log_of(&t).contains(" EXIT 4"));
    }

    #[test]
    fn launch_child_that_cannot_start_is_5() {
        let (t, root) = fixture(0);
        let notexec = t.path().join("python-noexec");
        std::fs::write(&notexec, "not a program").unwrap();
        std::fs::write(root.join("python.txt"), format!("{}\n", notexec.display())).unwrap();
        let l = t.path().join("room.log");
        assert_eq!(
            run_in(
                Some(&root),
                &args(&["run-room", "demo", l.to_str().unwrap()])
            ),
            5
        );
        assert!(log_of(&t).contains(" demo EXIT 5"));
    }

    #[test]
    fn launch_bad_path_txt_is_6_never_skipped() {
        let (t, root) = fixture(0);
        let l = t.path().join("room.log");
        let a = args(&["run-room", "demo", l.to_str().unwrap()]);
        let good = t.path().display().to_string();
        for bad in [
            String::new(),
            "relative".to_string(),
            format!("{good};/no/such/dir"),
            format!("{good}\n{good}"),
            format!("{good}/%HOME%"),
            "/".repeat(2049),
        ] {
            std::fs::write(root.join("path.txt"), &bad).unwrap();
            assert_eq!(run_in(Some(&root), &a), 6, "{bad:?}");
        }
    }

    #[test]
    fn launch_runs_the_child_and_returns_its_code() {
        let (t, root) = fixture(7);
        let tools = t.path().join("tools");
        std::fs::create_dir(&tools).unwrap();
        std::fs::write(
            root.join("path.txt"),
            format!("{};{}\n", tools.display(), t.path().display()),
        )
        .unwrap();
        let l = t.path().join("room.log");
        assert_eq!(
            run_in(
                Some(&root),
                &args(&["run-room", "tsar", l.to_str().unwrap()])
            ),
            7
        );
        let argv = std::fs::read_to_string(t.path().join("argv.txt")).unwrap();
        assert!(argv.starts_with("-u -m room --room tsar\n"), "{argv}");
        assert!(
            argv.contains(&format!("PWD={}", root.join(SHA).display())),
            "{argv}"
        );
        assert!(
            argv.contains(&format!("PATH={}:{}:", tools.display(), t.path().display())),
            "{argv}"
        );
        assert!(argv.contains("MALLOC=malloc"), "{argv}");
        let log = log_of(&t);
        let lines: Vec<&str> = log.lines().collect();
        assert!(
            lines[0].starts_with("run_room ") && lines[0].ends_with(" tsar START"),
            "{log}"
        );
        assert_eq!(
            lines[1], "child-out",
            "the child's output is appended to the same log"
        );
        assert!(lines[2].ends_with(" tsar EXIT 7"), "{log}");
    }

    #[test]
    fn launch_other_verbs_build_upstreams_commands() {
        let (t, root) = fixture(0);
        let l = t.path().join("sb.log");
        let l = l.to_str().unwrap();
        let p = plan(&Verb::parse(&args(&["run-switchboard", l])).unwrap(), &root).unwrap();
        assert_eq!(p.args, args(&["-u", "-m", "room.switchboard"]));
        assert!(p.path_prefix.is_none() && !p.pythonmalloc);
        std::fs::write(root.join(SHA).join("room").join("host.py"), "").unwrap();
        let p = plan(&Verb::parse(&args(&["run-switchboard", l])).unwrap(), &root).unwrap();
        assert_eq!(p.args, args(&["-u", "-m", "room.host"]));
        let p = plan(
            &Verb::parse(&args(&["restart-room", "demo", "/s/restart.json", l])).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(
            p.args,
            args(&[
                "-u",
                "-m",
                "room.room_tasks",
                "restart",
                "demo",
                "--status-file",
                "/s/restart.json"
            ])
        );
        let p = plan(
            &Verb::parse(&args(&["restart-switchboard", "/r.json", l])).unwrap(),
            &root,
        )
        .unwrap();
        assert_eq!(
            p.args,
            args(&[
                "-u",
                "-m",
                "room.switchboard_restart",
                "run",
                "--receipt-file",
                "/r.json"
            ])
        );
        let p = plan(
            &Verb::parse(&args(&["run-room", "demo", l])).unwrap(),
            &root,
        )
        .unwrap();
        assert!(!p.pythonmalloc, "only tsar gets PYTHONMALLOC");
        assert_eq!(run_in(Some(&root), &args(&["run-switchboard", l])), 0);
        assert!(std::fs::read_to_string(l)
            .unwrap()
            .contains("run_switchboard "));
    }

    #[test]
    fn launch_room_id_rule() {
        assert!(is_room_id("tsar") && is_room_id("a_1") && is_room_id(&"a".repeat(64)));
        assert!(!is_room_id("") && !is_room_id("1a") && !is_room_id("A") && !is_room_id("a-b"));
        assert!(!is_room_id(&"a".repeat(65)));
    }
}
