//! `tsar-pty pane`: one chair generation's vendor under a pty (CONTRACT.md section 1), the POSIX `room/shim.py`.
//!
//! Order (upstream `run_headless`/`_serve`): key, feed, socket, vendor, pumps and server, then `shim.json`. The vendor
//! is the leader of its own session; that session is "the job" (procs.rs), killed on stop, on the pane's exit signals,
//! and when the vendor exits.

use std::fs::{self, DirBuilder};
use std::io::{self, BufReader, IsTerminal, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nix::sys::signal::Signal;
use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use nix::sys::termios::{self, SetArg, Termios};
use nix::unistd::getuid;
use portable_pty::MasterPty;
use serde_json::{json, Value};

use crate::feed::{self, Feed, FEED_MAX};
use crate::procs::{self, Life};
use crate::proto::{self, Pane as _, MAX_SIZE, MIN_SIZE};
use crate::pty;

pub const HEADLESS_SIZE: (u16, u16) = (120, 40);
/// A windowed pane whose terminal will not say its size (upstream `run`: 120x30).
pub const WINDOWED_FALLBACK: (u16, u16) = (120, 30);
pub const STOP_GRACE: Duration = Duration::from_secs(5);
pub const RETIRE_SETTLE: Duration = Duration::from_secs(1);
pub const RETIRE_AGAIN: Duration = Duration::from_secs(2);
pub const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// `sockaddr_un.sun_path` is 108 bytes with its NUL.
pub const SUN_PATH_MAX: usize = 107;
const RESIZE_POLL: Duration = Duration::from_millis(250);
const DRAIN: Duration = Duration::from_secs(2);
const HOLD_ON_ERROR: Duration = Duration::from_secs(30);

#[derive(clap::Args, Debug)]
pub struct PaneArgs {
    /// The chair, `c1`.
    #[arg(long)]
    pub chair: String,
    /// The runtime key, `c1.g7`; the chair when absent.
    #[arg(long)]
    pub key: Option<String>,
    /// The room id; the socket is `<runtime dir>/<room>-<key>.sock`.
    #[arg(long)]
    pub room: String,
    /// The generation dir: `inject.key` in; `shim.json` and the feed out.
    #[arg(long)]
    pub dir: PathBuf,
    /// This spawn's nonce, echoed in `shim.json`.
    #[arg(long)]
    pub nonce: String,
    /// The vendor's working directory.
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// No outer terminal: the screen goes only to the feed (the chair default).
    #[arg(long)]
    pub headless: bool,
    /// COLSxROWS; default 120x40 headless, the outer terminal's size windowed.
    #[arg(long)]
    pub size: Option<String>,
    /// The socket's folder; default `$XDG_RUNTIME_DIR/tsar` (room.platform.runtime_dir's rule).
    #[arg(long)]
    pub runtime_dir: Option<PathBuf>,
    /// `--` then the vendor command.
    #[arg(last = true, required = true, num_args = 1..)]
    pub argv: Vec<String>,
}

/// Run the pane; -> the process exit code (CONTRACT.md 1.3).
pub fn run(a: PaneArgs) -> u8 {
    let key = a.key.clone().unwrap_or_else(|| a.chair.clone());
    // Before any thread exists, so every thread inherits the mask and one thread takes the signals.
    let sigs = match procs::block_exit_signals() {
        Ok(s) => s,
        Err(e) => return fail(&a, &key, &format!("could not block the exit signals: {e}")),
    };
    match start(&a, &key) {
        Ok(started) => live(&a, key, started, sigs),
        Err(e) => fail(&a, &key, &e),
    }
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// The upstream error report (`shim.main`'s headless `except`), then exit 1.
fn fail(a: &PaneArgs, key: &str, error: &str) -> u8 {
    tracing::error!(chair = %a.chair, key, "pane failed before its vendor ran: {error}");
    let report = json!({
        "chair": a.chair, "key": key, "nonce": a.nonce, "headless": a.headless,
        "error": error, "exit_code": 1, "exited_at": now(),
    });
    let _ = feed::write_json_atomic(&a.dir.join("shim.json"), &report);
    if !a.headless {
        eprintln!("\n[tsar-pty pane] chair {}: {error}", a.chair);
        if io::stdout().is_terminal() {
            thread::sleep(HOLD_ON_ERROR);
        }
    }
    1
}

// ------------------------------------------------------------------------------------------------- argument checks

fn token(s: &str, first: fn(u8) -> bool, rest: fn(u8) -> bool, max: usize) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= max && first(b[0]) && b[1..].iter().all(|&c| rest(c))
}

/// spawn.TOKEN_RE: `^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$`.
pub fn valid_chair(s: &str) -> bool {
    token(
        s,
        |c| c.is_ascii_alphanumeric(),
        |c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-',
        32,
    )
}

/// The key half of upstream's PIPE grammar: `[A-Za-z0-9_.-]{1,64}`, never `.` or `..`.
pub fn valid_key(s: &str) -> bool {
    let ok = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-');
    token(s, ok, ok, 64) && s != "." && s != ".."
}

/// shim.ROOM_ID: `[a-z][a-z0-9_]{0,63}`.
pub fn valid_room(s: &str) -> bool {
    token(
        s,
        |c| c.is_ascii_lowercase(),
        |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_',
        64,
    )
}

/// `COLSxROWS` (either case of x) within the resize bounds.
pub fn parse_size_arg(s: &str) -> Option<(u16, u16)> {
    let (c, r) = s
        .to_ascii_lowercase()
        .split_once('x')
        .map(|(c, r)| (c.trim().parse::<u16>().ok(), r.trim().parse::<u16>().ok()))?;
    let (c, r) = (c?, r?);
    ((MIN_SIZE.0..=MAX_SIZE.0).contains(&c) && (MIN_SIZE.1..=MAX_SIZE.1).contains(&r))
        .then_some((c, r))
}

fn env_abs(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// The socket folder: the explicit one, else room.platform.runtime_dir's rule.
pub fn runtime_dir(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        if !p.is_absolute() {
            return Err(format!("--runtime-dir {} is not absolute", p.display()));
        }
        return Ok(p.to_path_buf());
    }
    if let Some(base) = env_abs("XDG_RUNTIME_DIR") {
        let md = fs::metadata(&base).map_err(|e| {
            format!(
                "XDG_RUNTIME_DIR is {}, which cannot be read: {e}",
                base.display()
            )
        })?;
        if md.uid() != getuid().as_raw() || md.mode() & 0o077 != 0 {
            return Err(format!(
                "XDG_RUNTIME_DIR {} is not private to this user (owner uid {}, mode {:o}); no socket goes there",
                base.display(),
                md.uid(),
                md.mode() & 0o777
            ));
        }
        return Ok(base.join("tsar"));
    }
    if let Some(state) = env_abs("XDG_STATE_HOME") {
        return Ok(state.join("tsar").join("run"));
    }
    env_abs("HOME")
        .map(|h| h.join(".local/state/tsar/run"))
        .ok_or_else(|| "no XDG_RUNTIME_DIR, XDG_STATE_HOME or HOME to put the socket under".into())
}

/// Make `dir` 0700 and prove it is a real directory owned by this uid (a looser mode on our own dir is tightened).
pub fn secure_dir(dir: &Path) -> Result<(), String> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let md =
        fs::symlink_metadata(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    if !md.file_type().is_dir() {
        return Err(format!("{} is not a directory (a link?)", dir.display()));
    }
    if md.uid() != getuid().as_raw() {
        return Err(format!(
            "{} belongs to uid {}, not this user",
            dir.display(),
            md.uid()
        ));
    }
    if md.mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("cannot make {} private: {e}", dir.display()))?;
    }
    Ok(())
}

pub fn socket_path(dir: &Path, room: &str, key: &str) -> Result<PathBuf, String> {
    let p = dir.join(format!("{room}-{key}.sock"));
    let n = p.as_os_str().len();
    if n > SUN_PATH_MAX {
        return Err(format!(
            "the socket path {} is {n} bytes; a unix socket path holds at most {SUN_PATH_MAX}",
            p.display()
        ));
    }
    Ok(p)
}

// ----------------------------------------------------------------------------------------------------- the socket

/// The bound socket; removed on drop, but only while it is still the one this pane bound (same inode).
#[derive(Debug)]
pub struct Sock {
    pub path: PathBuf,
    ino: u64,
}

impl Drop for Sock {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|m| m.ino() == self.ino) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Bind `path` 0600. A live listener there refuses; a dead socket is replaced; anything else there refuses.
pub fn bind_socket(path: &Path) -> Result<(UnixListener, Sock), String> {
    if let Ok(md) = fs::symlink_metadata(path) {
        if !md.file_type().is_socket() {
            return Err(format!("{} exists and is not a socket", path.display()));
        }
        if UnixStream::connect(path).is_ok() {
            return Err(format!(
                "another pane is already listening on {}",
                path.display()
            ));
        }
        fs::remove_file(path)
            .map_err(|e| format!("cannot remove the dead socket {}: {e}", path.display()))?;
    }
    let listener =
        UnixListener::bind(path).map_err(|e| format!("cannot bind {}: {e}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("cannot make {} private: {e}", path.display()))?;
    let ino = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?
        .ino();
    Ok((
        listener,
        Sock {
            path: path.to_path_buf(),
            ino,
        },
    ))
}

// ------------------------------------------------------------------------------------------------------- start-up

struct Started {
    authkey: Vec<u8>,
    feed: Feed,
    listener: UnixListener,
    sock: Sock,
    spawned: pty::Spawned,
    size: (u16, u16),
    cwd: String,
    raw: Option<RawMode>,
}

fn start(a: &PaneArgs, key: &str) -> Result<Started, String> {
    if !valid_chair(&a.chair) {
        return Err(format!("chair must be a token like c1, got {:?}", a.chair));
    }
    if !valid_key(key) {
        return Err(format!("key must be 1-64 of [A-Za-z0-9_.-], got {key:?}"));
    }
    if !valid_room(&a.room) {
        return Err(format!(
            "room id {:?} is not a room id: no socket name for it",
            a.room
        ));
    }
    if a.nonce.is_empty() {
        return Err("nonce is empty".into());
    }
    if !a.headless && !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return Err(
            "a windowed pane needs a real terminal; stdin/stdout are not one (use --headless)"
                .into(),
        );
    }
    let size = match &a.size {
        Some(s) => parse_size_arg(s).ok_or_else(|| {
            format!(
                "--size must be COLSxROWS within {}x{}..{}x{}, got {s:?}",
                MIN_SIZE.0, MIN_SIZE.1, MAX_SIZE.0, MAX_SIZE.1
            )
        })?,
        None if a.headless => HEADLESS_SIZE,
        None => outer_size().unwrap_or(WINDOWED_FALLBACK),
    };
    if let Some(cwd) = &a.cwd {
        if !cwd.is_dir() {
            return Err(format!("--cwd {} is not a directory", cwd.display()));
        }
    }
    let key_path = a.dir.join("inject.key");
    let text = fs::read_to_string(&key_path)
        .map_err(|e| format!("no usable injection key at {}: {e}", key_path.display()))?;
    let authkey = proto::parse_key(&text)
        .map_err(|e| format!("no usable injection key at {}: {e}", key_path.display()))?;
    if fs::metadata(&key_path).is_ok_and(|m| m.mode() & 0o077 != 0) {
        tracing::warn!(path = %key_path.display(), "inject.key is readable by group or others; it should be 0600");
    }
    let rdir = runtime_dir(a.runtime_dir.as_deref())?;
    secure_dir(&rdir)?;
    let sock_path = socket_path(&rdir, &a.room, key)?;
    let feed = Feed::open(&a.dir, size.0, size.1, FEED_MAX)
        .map_err(|e| format!("cannot open the feed in {}: {e}", a.dir.display()))?;
    let (listener, sock) = bind_socket(&sock_path)?;
    let cwd = match &a.cwd {
        Some(c) => c.display().to_string(),
        None => std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
    };
    // Raw mode before the vendor starts, so its first keys arrive as the vendor expects them.
    let raw = if a.headless {
        None
    } else {
        Some(RawMode::enter().map_err(|e| format!("cannot put the terminal in raw mode: {e}"))?)
    };
    let spawned = pty::spawn(
        &a.argv,
        a.cwd.as_deref(),
        pty::Env::Inherit,
        &|_| false,
        size.0,
        size.1,
    )?;
    Ok(Started {
        authkey,
        feed,
        listener,
        sock,
        spawned,
        size,
        cwd,
        raw,
    })
}

// ----------------------------------------------------------------------------------------------- the live pane

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Shared {
    chair: String,
    key: String,
    child: i32,
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    size: Mutex<(u16, u16)>,
    feed: Mutex<Option<Feed>>,
    feed_error: Mutex<Option<String>>,
    retired: AtomicBool,
    stopped_by: Mutex<Option<String>>,
    life: Life,
}

impl Shared {
    fn pty_resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        lock(&self.master)
            .resize(pty::size(cols, rows))
            .map_err(|e| format!("the pty would not resize: {e}"))?;
        *lock(&self.size) = (cols, rows);
        Ok(())
    }

    /// Run `f` on the feed; a failure is recorded and the feed is dropped for the rest of the pane's life.
    fn with_feed<R>(&self, f: impl FnOnce(&mut Feed) -> io::Result<R>) -> Option<R> {
        let mut guard = lock(&self.feed);
        let feed = guard.as_mut()?;
        match f(feed) {
            Ok(r) => Some(r),
            Err(e) => {
                tracing::warn!("the feed failed and is dropped: {e}");
                *lock(&self.feed_error) = Some(format!("{e}"));
                *guard = None;
                None
            }
        }
    }

    /// Kill every live process of the job except the vendor; -> [[pid, image], ...].
    fn sweep(&self) -> Vec<Value> {
        let mut out = Vec::new();
        for pid in procs::job_members(self.child) {
            if pid == self.child {
                continue;
            }
            let image = procs::comm(pid);
            if procs::kill_one(pid) {
                out.push(json!([pid, image]));
            }
        }
        out
    }

    fn stop(&self) {
        lock(&self.stopped_by).get_or_insert_with(|| "room".into());
        procs::end_job(self.child, &self.life, STOP_GRACE);
    }
}

impl proto::Pane for Shared {
    fn chair(&self) -> &str {
        &self.chair
    }
    fn key(&self) -> &str {
        &self.key
    }
    fn child_pid(&self) -> i32 {
        self.child
    }
    fn retired(&self) -> bool {
        self.retired.load(Ordering::SeqCst)
    }
    fn write(&self, data: &[u8]) -> Result<usize, String> {
        let mut w = lock(&self.writer);
        w.write_all(data)
            .and_then(|()| w.flush())
            .map_err(|e| format!("the pty took no bytes: {e}"))?;
        Ok(data.len())
    }
    fn resize(&self, cols: u16, rows: u16) -> Result<(u16, u16), String> {
        self.pty_resize(cols, rows)?;
        self.with_feed(|f| f.index(cols, rows));
        Ok((cols, rows))
    }
    fn retire(&self) -> Result<Value, String> {
        self.retired.store(true, Ordering::SeqCst);
        self.write(b"\x1b")?;
        thread::sleep(RETIRE_SETTLE);
        let mut killed = self.sweep();
        thread::sleep(RETIRE_AGAIN);
        killed.extend(self.sweep());
        tracing::info!(key = %self.key, killed = killed.len(), "retired");
        Ok(json!({ "killed": killed, "left": procs::job_members(self.child) }))
    }
}

fn live(a: &PaneArgs, key: String, s: Started, sigs: nix::sys::signal::SigSet) -> u8 {
    let Started {
        authkey,
        feed,
        listener,
        sock,
        spawned,
        size,
        cwd,
        raw,
    } = s;
    let pty::Spawned {
        pid: child,
        master,
        reader,
        writer,
        _child,
    } = spawned;
    let shared = Arc::new(Shared {
        chair: a.chair.clone(),
        key: key.clone(),
        child,
        writer: Mutex::new(writer),
        master: Mutex::new(master),
        size: Mutex::new(size),
        feed: Mutex::new(Some(feed)),
        feed_error: Mutex::new(None),
        retired: AtomicBool::new(false),
        stopped_by: Mutex::new(None),
        life: Life::default(),
    });
    let windowed = !a.headless;

    let (done_tx, done_rx) = mpsc::channel::<()>();
    {
        let sh = Arc::clone(&shared);
        thread::spawn(move || pump(&sh, reader, windowed, &done_tx));
    }
    if windowed {
        let sh = Arc::clone(&shared);
        thread::spawn(move || keyboard(&sh));
        let sh = Arc::clone(&shared);
        thread::spawn(move || follow_outer_size(&sh));
    }
    {
        let sh = Arc::clone(&shared);
        thread::spawn(move || serve(listener, &sh, &authkey));
    }
    {
        let sh = Arc::clone(&shared);
        thread::spawn(move || {
            while let Ok(sig) = procs::take_signal(&sigs) {
                lock(&sh.stopped_by).get_or_insert_with(|| format!("signal {}", sig.as_str()));
                tracing::info!(key = %sh.key, "pane got {}; ending its job", sig.as_str());
                procs::signal_job(sh.child, Signal::SIGKILL);
            }
        });
    }

    let mut report = json!({
        "chair": a.chair, "key": key, "nonce": a.nonce,
        "shim_pid": std::process::id(),
        "shim_created": procs::start_tick(std::process::id() as i32),
        "child_pid": child, "child_created": procs::start_tick(child),
        "argv": a.argv, "cwd": cwd, "started_at": now(),
        "exited_at": null, "exit_code": null, "stopped_by": null,
        "headless": a.headless, "feed": true,
        "room": a.room, "sock": sock.path.display().to_string(),
    });
    let report_path = a.dir.join("shim.json");
    if let Err(e) = feed::write_json_atomic(&report_path, &report) {
        // A pane the room cannot see is a pane nobody holds: end it rather than leave it running.
        tracing::error!(
            "cannot write {}: {e}; ending the vendor",
            report_path.display()
        );
        procs::signal_job(child, Signal::SIGKILL);
        procs::reap(child);
        return 1;
    }
    tracing::info!(chair = %a.chair, key = %key, pid = child, headless = a.headless, "pane up");

    let _ = procs::wait_exit_unreaped(child);
    shared.life.set();
    // The job is closed with the pane (upstream KILL_ON_JOB_CLOSE): everything the vendor started goes, while the
    // vendor's zombie still holds its pid so the group id cannot have been reused.
    procs::signal_job(child, Signal::SIGKILL);
    let code = procs::reap(child);
    let _ = done_rx.recv_timeout(DRAIN);

    let stopped_by = lock(&shared.stopped_by).clone();
    if let Value::Object(r) = &mut report {
        r.insert("exited_at".into(), json!(now()));
        r.insert("exit_code".into(), json!(code));
        r.insert("stopped_by".into(), json!(stopped_by));
        if let Some(e) = lock(&shared.feed_error).clone() {
            r.insert("feed_error".into(), json!(e));
        }
    }
    if let Err(e) = feed::write_json_atomic(&report_path, &report) {
        tracing::error!(
            "cannot write the exit report {}: {e}",
            report_path.display()
        );
    }
    tracing::info!(key = %key, code, stopped_by, "pane down");
    drop(raw);
    drop(sock);
    if stopped_by.as_deref() == Some("room") {
        0
    } else {
        code.and_then(|c| u8::try_from(c).ok()).unwrap_or(1)
    }
}

/// The vendor's screen to the feed (and, windowed, to the outer terminal first: upstream `_Tee`).
fn pump(sh: &Shared, mut reader: Box<dyn Read + Send>, windowed: bool, done: &mpsc::Sender<()>) {
    let mut buf = vec![0u8; 16 * 1024];
    let mut out = windowed.then(io::stdout);
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break, // EIO: the last holder of the pty's other side is gone
        };
        let data = &buf[..n];
        if let Some(o) = out.as_mut() {
            if o.write_all(data).and_then(|()| o.flush()).is_err() {
                out = None;
            }
        }
        if sh.with_feed(|f| f.write(data)) == Some(true) {
            // A new segment: make the vendor repaint, so the segment starts from a whole screen.
            let (cols, rows) = *lock(&sh.size);
            let _ = sh.pty_resize(cols.saturating_sub(1).max(MIN_SIZE.0), rows);
            let _ = sh.pty_resize(cols, rows);
        }
    }
    let _ = done.send(());
}

/// Windowed: the owner's own keys, unless the pane is retired.
fn keyboard(sh: &Shared) {
    let mut buf = [0u8; 4096];
    let mut input = io::stdin().lock();
    loop {
        match input.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if sh.retired() {
                    continue;
                }
                if sh.write(&buf[..n]).is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
}

/// Windowed: follow the outer terminal's size (upstream `resizer`, the same 0.25 s poll).
fn follow_outer_size(sh: &Shared) {
    while !sh.life.wait(RESIZE_POLL) {
        if let Some(size) = outer_size() {
            if size != *lock(&sh.size) {
                let _ = sh.resize(size.0, size.1);
            }
        }
    }
}

fn outer_size() -> Option<(u16, u16)> {
    // SAFETY: TIOCGWINSZ writes one `winsize` into the struct we pass and reads nothing else.
    let mut ws: nix::libc::winsize = unsafe { std::mem::zeroed() };
    let r = unsafe { nix::libc::ioctl(1, nix::libc::TIOCGWINSZ, &mut ws) };
    (r == 0 && ws.ws_col > 0 && ws.ws_row > 0).then_some((ws.ws_col, ws.ws_row))
}

/// Windowed: the outer terminal in raw mode for the pane's life, restored on drop.
struct RawMode(Termios);

impl RawMode {
    fn enter() -> Result<RawMode, nix::errno::Errno> {
        let orig = termios::tcgetattr(io::stdin())?;
        let mut raw = orig.clone();
        termios::cfmakeraw(&mut raw);
        termios::tcsetattr(io::stdin(), SetArg::TCSANOW, &raw)?;
        Ok(RawMode(orig))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = termios::tcsetattr(io::stdin(), SetArg::TCSANOW, &self.0);
    }
}

// ----------------------------------------------------------------------------------------------- the server

/// Serve the room on the socket, one request per connection, one connection at a time (upstream
/// `serve_injections`), until a `stop`.
fn serve(listener: UnixListener, sh: &Shared, authkey: &[u8]) {
    let me = getuid().as_raw();
    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                if handle(&stream, sh, authkey, me) {
                    break;
                }
            }
            Err(e) => {
                tracing::warn!("accept failed: {e}");
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
    // The listener closes here: the room's `_verify` sees the socket closed.
}

fn send(stream: &UnixStream, reply: &Value) {
    let mut line = reply.to_string();
    line.push('\n');
    let mut w = stream;
    let _ = w.write_all(line.as_bytes()).and_then(|()| w.flush());
}

/// One connection. -> true when it was a stop.
fn handle(stream: &UnixStream, sh: &Shared, authkey: &[u8], me: u32) -> bool {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    match getsockopt(stream, PeerCredentials) {
        Ok(c) if c.uid() == me => {}
        other => {
            let who = other
                .map(|c| c.uid().to_string())
                .unwrap_or_else(|e| e.to_string());
            tracing::warn!(peer = %who, "refused a connection from another user");
            send(
                stream,
                &json!({ "error": "refused: the peer is not this user" }),
            );
            return false;
        }
    }
    let mut r = BufReader::new(stream);
    let Ok(Some(auth)) = proto::read_line_limited(&mut r, proto::AUTH_LINE_MAX) else {
        return false;
    };
    if !proto::check_auth(&auth, authkey) {
        tracing::warn!(key = %sh.key, "refused a connection: wrong auth line");
        send(stream, &json!({ "error": proto::AUTH_REFUSED }));
        return false;
    }
    let line = match proto::read_line_limited(&mut r, proto::REQUEST_LINE_MAX) {
        Ok(Some(l)) => l,
        Ok(None) => return false,
        Err(e) => {
            send(
                stream,
                &json!({ "error": format!("the request could not be read: {e}") }),
            );
            return false;
        }
    };
    let msg: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(e) => {
            send(
                stream,
                &json!({ "error": format!("the request is not JSON: {e}") }),
            );
            return false;
        }
    };
    let (reply, stop) = proto::answer(&msg, sh);
    send(stream, &reply);
    if stop {
        tracing::info!(key = %sh.key, "stop asked on the socket");
        sh.stop();
    }
    stop
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_args_grammars() {
        assert!(valid_chair("c1") && valid_chair("ENG_cc1-x"));
        assert!(!valid_chair("_c1") && !valid_chair("") && !valid_chair("c.1"));
        assert!(!valid_chair(&"c".repeat(33)));
        assert!(valid_key("c1.g7") && valid_key("c1"));
        assert!(!valid_key("..") && !valid_key("c1/g7") && !valid_key(""));
        assert!(!valid_key(&"k".repeat(65)));
        assert!(valid_room("sr") && valid_room("room_2"));
        assert!(!valid_room("Room") && !valid_room("2room") && !valid_room("a-b"));
    }

    #[test]
    fn pane_size_arg() {
        assert_eq!(parse_size_arg("120x40"), Some((120, 40)));
        assert_eq!(parse_size_arg("80X24"), Some((80, 24)));
        assert_eq!(parse_size_arg("19x24"), None);
        assert_eq!(parse_size_arg("80x201"), None);
        assert_eq!(parse_size_arg("80"), None);
        assert_eq!(parse_size_arg("ax24"), None);
    }

    #[test]
    fn pane_socket_path_and_length() {
        let p = socket_path(Path::new("/run/user/1000/tsar"), "sr", "c1.g7").unwrap();
        assert_eq!(p, PathBuf::from("/run/user/1000/tsar/sr-c1.g7.sock"));
        let long = "/".to_string() + &"d".repeat(100);
        assert!(socket_path(Path::new(&long), "sr", "c1.g7").is_err());
    }

    #[test]
    fn pane_runtime_dir_explicit_must_be_absolute() {
        assert!(runtime_dir(Some(Path::new("rel/dir"))).is_err());
        assert_eq!(
            runtime_dir(Some(Path::new("/x/y"))).unwrap(),
            PathBuf::from("/x/y")
        );
    }

    #[test]
    fn pane_secure_dir_makes_0700_and_tightens() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("a/b");
        secure_dir(&d).unwrap();
        assert_eq!(fs::metadata(&d).unwrap().mode() & 0o777, 0o700);
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        secure_dir(&d).unwrap();
        assert_eq!(fs::metadata(&d).unwrap().mode() & 0o777, 0o700);
        let link = t.path().join("link");
        std::os::unix::fs::symlink(&d, &link).unwrap();
        assert!(secure_dir(&link).is_err());
    }

    #[test]
    fn pane_bind_socket_refuses_live_replaces_dead_and_cleans_up() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("sr-c1.sock");
        let (l, sock) = bind_socket(&p).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().mode() & 0o777, 0o600);
        assert!(bind_socket(&p).unwrap_err().contains("already listening"));
        drop(l); // a dead socket file stays behind...
        std::mem::forget(sock);
        let (_l2, sock2) = bind_socket(&p).unwrap(); // ...and is replaced
        drop(sock2);
        assert!(!p.exists());
        fs::write(&p, b"not a socket").unwrap();
        assert!(bind_socket(&p).unwrap_err().contains("not a socket"));
    }
}
