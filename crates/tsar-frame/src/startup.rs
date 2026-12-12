//! `startup`: the frame's startup record (upstream `frame/startup.py`), and where the frame's state lives.
//!
//! One flushed JSON line per stage goes to `<state>/startup.log` (`at` in UTC, `ms` since launch, `pid`, `stage`, fields).
//! A failed launch is recorded with its error (a panic with its backtrace). A silent hang is bounded: when the launch has
//! reached no end state within BOUND_S (`TSAR_FRAME_STARTUP_BOUND_S` overrides), the last stage is recorded,
//! `<state>/startup.json` says "stalled", ONE notification names the log, and the process exits 3. A failure exits 2.
//! The record is a diagnostic, never a cause or a fix for any hang.
//!
//! End states (`finish`): "rendered", "waiting_page", "second_instance", "up_unwatched", "exit" and "failed". The first
//! one cancels the watchdog, so it can never end a session that has already started; every one rewrites startup.json.
//!
//! Differences from upstream: no faulthandler (a Rust panic records its own backtrace instead, and a stall records the
//! last stage only); the stall says so in a desktop notification rather than a modal box, so the exit does not wait on
//! a click. `at` is UTC (there is no time-zone table in this crate).

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

pub const BOUND_S: u64 = 90;
pub const BOUND_ENV: &str = "TSAR_FRAME_STARTUP_BOUND_S";
pub const LOG: &str = "startup.log";
pub const STATUS: &str = "startup.json";
pub const EXIT_FAILED: i32 = 2;
pub const EXIT_STALLED: i32 = 3;

// ---- where the frame's state lives --------------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("HOME is {0:?}: it must be set to an absolute path")]
    NoHome(String),
    #[error("{what} resolves to {real}, which is outside HOME ({home}); the frame refuses to write there")]
    OutsideHome {
        what: &'static str,
        real: String,
        home: String,
    },
}

/// `realpath` without requiring the path to exist: the deepest existing ancestor is resolved, the rest appended.
pub fn real_lenient(path: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut cur = path.to_path_buf();
    loop {
        if let Ok(real) = cur.canonicalize() {
            return tail
                .iter()
                .rev()
                .fold(real, |acc: PathBuf, part| acc.join(part));
        }
        match (cur.file_name().map(|n| n.to_os_string()), cur.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                cur = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// `$XDG_STATE_HOME/tsar` (an unset, empty or relative value is ignored: `~/.local/state/tsar`), fenced under HOME.
/// The same rule as `room/platform.py` `state_root`.
pub fn state_root() -> Result<PathBuf, PathError> {
    state_root_from(
        &std::env::var("HOME").unwrap_or_default(),
        std::env::var("XDG_STATE_HOME").ok().as_deref(),
    )
}

/// `state_root` over given values of HOME and XDG_STATE_HOME.
pub fn state_root_from(home: &str, xdg_state_home: Option<&str>) -> Result<PathBuf, PathError> {
    if home.is_empty() || !Path::new(home).is_absolute() {
        return Err(PathError::NoHome(home.to_string()));
    }
    let home = PathBuf::from(home);
    let base = match xdg_state_home {
        Some(v) if !v.is_empty() && Path::new(v).is_absolute() => PathBuf::from(v),
        _ => home.join(".local").join("state"),
    };
    let root = base.join("tsar");
    let (real_home, real) = (real_lenient(&home), real_lenient(&root));
    if !real.starts_with(&real_home) {
        return Err(PathError::OutsideHome {
            what: "state_root",
            real: real.display().to_string(),
            home: real_home.display().to_string(),
        });
    }
    Ok(root)
}

/// `room/platform.py` `frame_state_root()`: where `room/peer.py` reads `instance.json`.
pub fn frame_root() -> Result<PathBuf, PathError> {
    Ok(state_root()?.join("frame"))
}

/// The frame's state folder: `--state-dir`, else the frame root (`/<room>` for a room other than tsar), as upstream's.
pub fn state_dir(explicit: Option<&Path>, room: &str) -> Result<PathBuf, PathError> {
    if let Some(dir) = explicit {
        return Ok(real_lenient(
            &std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()),
        ));
    }
    let root = frame_root()?;
    Ok(if room == "tsar" {
        root
    } else {
        root.join(room)
    })
}

/// Make a private folder (0700), parents included.
pub fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

// ---- the record ---------------------------------------------------------------------------------------------------

/// Days since 1970-01-01 -> (year, month, day), proleptic Gregorian (Howard Hinnant's civil_from_days).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `YYYY-MM-DD HH:MM:SSZ` for a UNIX time.
pub fn utc_stamp(secs: i64) -> String {
    let (y, mo, d) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{mo:02}-{d:02} {:02}:{:02}:{:02}Z",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

fn now_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    utc_stamp(secs)
}

type ExitFn = Box<dyn Fn(i32) + Send + Sync>;
type NotifyFn = Box<dyn Fn(&str) + Send + Sync>;

/// One launch's record.
pub struct Startup {
    t0: Instant,
    path: Mutex<Option<PathBuf>>,
    last: Mutex<String>,
    done: Mutex<bool>,
    cv: Condvar,
    exit: ExitFn,
    notify: NotifyFn,
}

impl Startup {
    /// `exit` ends the process (tests pass a recorder); `notify` shows the one message naming the log.
    pub fn new(exit: ExitFn, notify: NotifyFn) -> Arc<Self> {
        Arc::new(Startup {
            t0: Instant::now(),
            path: Mutex::new(None),
            last: Mutex::new("none".into()),
            done: Mutex::new(false),
            cv: Condvar::new(),
            exit,
            notify,
        })
    }

    fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn log_path(&self) -> Option<PathBuf> {
        Self::lock(&self.path).clone()
    }

    pub fn last_stage(&self) -> String {
        Self::lock(&self.last).clone()
    }

    #[cfg(test)]
    pub fn is_done(&self) -> bool {
        *Self::lock(&self.done)
    }

    /// Open `<state>/startup.log` (the temp folder when the state folder cannot be made), write the launch record and
    /// start the watchdog. -> the log's path.
    pub fn begin(self: &Arc<Self>, state: &Path, argv: &[String], bound: Duration) -> PathBuf {
        let target = match make_private_dir(state).and_then(|()| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(state.join(LOG))
        }) {
            Ok(_) => state.join(LOG),
            Err(_) => std::env::temp_dir().join("tsar-frame-startup.log"),
        };
        *Self::lock(&self.path) = Some(target.clone());
        let exe = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let cwd = std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.record(
            "launch",
            json!({"argv": argv, "exe": exe, "cwd": cwd, "version": env!("CARGO_PKG_VERSION")}),
        );
        self.arm(bound);
        target
    }

    /// Append one flushed line for `stage`. Never fails the launch: a record that cannot be written is dropped.
    pub fn record(&self, stage: &str, fields: Value) {
        *Self::lock(&self.last) = stage.to_string();
        let Some(path) = self.log_path() else {
            return;
        };
        let mut line = Map::new();
        line.insert("at".into(), now_stamp().into());
        line.insert("ms".into(), (self.t0.elapsed().as_millis() as u64).into());
        line.insert("pid".into(), std::process::id().into());
        line.insert("stage".into(), stage.into());
        if let Value::Object(extra) = fields {
            line.extend(extra);
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{}", Value::Object(line));
            let _ = f.flush();
        }
    }

    fn write_status(&self, fields: Value) {
        let Some(path) = self.log_path() else {
            return;
        };
        let mut status = Map::new();
        status.insert("pid".into(), std::process::id().into());
        if let Value::Object(extra) = fields {
            status.extend(extra);
        }
        let text = serde_json::to_string_pretty(&Value::Object(status)).unwrap_or_default();
        let _ = std::fs::write(path.with_file_name(STATUS), text);
    }

    /// The launch reached an end state: record it, rewrite startup.json, and (the first time) cancel the watchdog.
    pub fn finish(&self, stage: &str, fields: Value) {
        {
            *Self::lock(&self.done) = true;
            self.cv.notify_all();
        }
        self.record(stage, fields.clone());
        let mut status = json!({"status": "ended", "stage": stage});
        if let (Value::Object(s), Value::Object(extra)) = (&mut status, fields) {
            s.extend(extra);
        }
        self.write_status(status);
    }

    /// Start the watchdog thread.
    pub fn arm(self: &Arc<Self>, bound: Duration) {
        let me = self.clone();
        let started = std::thread::Builder::new()
            .name("frame-startup-watch".into())
            .spawn(move || me.watch(bound));
        if let Err(e) = started {
            self.record("watchdog_unavailable", json!({"error": e.to_string()}));
        }
    }

    /// The watchdog's body: wait `bound` for an end state; on none, record the stall, say so once, exit 3.
    pub fn watch(&self, bound: Duration) {
        {
            let done = Self::lock(&self.done);
            let (mut done, _) = self
                .cv
                .wait_timeout_while(done, bound, |d| !*d)
                .unwrap_or_else(|e| e.into_inner());
            if *done {
                return;
            }
            *done = true;
        }
        let last = self.last_stage();
        let log = self
            .log_path()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.record(
            "stalled",
            json!({"last_stage": last, "bound_s": bound.as_secs_f64()}),
        );
        self.write_status(json!({"status": "stalled", "last_stage": last, "bound_s": bound.as_secs_f64(), "log": log}));
        (self.notify)(&format!(
            "The Situation Room did not finish starting (last stage: {last}).\n\nDetails: {log}"
        ));
        self.record("exit", json!({"code": EXIT_STALLED}));
        (self.exit)(EXIT_STALLED);
    }

    /// A launch that failed with `error`: recorded with the stage it failed after, said once. -> EXIT_FAILED.
    pub fn failed(&self, error: &str, detail: Option<&str>) -> i32 {
        let last = self.last_stage();
        self.finish("failed", json!({"error": error, "last_stage": last}));
        if let Some(text) = detail {
            self.record(
                "traceback",
                json!({"error": error, "last_stage": last, "text": text}),
            );
        }
        let log = self
            .log_path()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        (self.notify)(&format!(
            "The Situation Room failed to start ({error} after stage {last}).\n\nDetails: {log}"
        ));
        EXIT_FAILED
    }
}

/// The bound for this launch: `TSAR_FRAME_STARTUP_BOUND_S` when it is a positive number of seconds, else BOUND_S.
pub fn bound_from_env() -> Duration {
    std::env::var(BOUND_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(Duration::from_secs_f64)
        .unwrap_or(Duration::from_secs(BOUND_S))
}

static GLOBAL: OnceLock<Arc<Startup>> = OnceLock::new();

/// The process's record (set once by main).
pub fn install(startup: Arc<Startup>) {
    let _ = GLOBAL.set(startup);
}

pub fn record(stage: &str, fields: Value) {
    if let Some(s) = GLOBAL.get() {
        s.record(stage, fields);
    }
}

pub fn finish(stage: &str, fields: Value) {
    if let Some(s) = GLOBAL.get() {
        s.finish(stage, fields);
    }
}

/// Every panic, on any thread, is recorded with its location and backtrace before the default hook runs. The main
/// thread's panic then fails the launch (main catches it and exits 2).
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic".into());
        let location = info.location().map(|l| l.to_string()).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        record(
            "panic",
            json!({"error": message, "at_code": location, "thread": thread, "text": backtrace}),
        );
        tracing::error!("panic on {thread} at {location}: {message}");
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI32, Ordering};

    fn quiet() -> (Arc<Startup>, Arc<AtomicI32>, Arc<Mutex<Vec<String>>>) {
        let code = Arc::new(AtomicI32::new(-1));
        let said = Arc::new(Mutex::new(Vec::new()));
        let (c, s) = (code.clone(), said.clone());
        let st = Startup::new(
            Box::new(move |n| c.store(n, Ordering::SeqCst)),
            Box::new(move |t| s.lock().unwrap().push(t.to_string())),
        );
        (st, code, said)
    }

    fn lines(dir: &Path) -> Vec<Value> {
        std::fs::read_to_string(dir.join(LOG))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn status(dir: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(dir.join(STATUS)).unwrap()).unwrap()
    }

    #[test]
    fn startup_each_stage_is_one_flushed_json_line() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _, _) = quiet();
        st.begin(
            dir.path(),
            &["--room".into(), "tsar".into()],
            Duration::from_secs(60),
        );
        st.record(
            "home_picked",
            json!({"url": "http://127.0.0.1:8780/console"}),
        );
        let got = lines(dir.path());
        assert_eq!(got.len(), 2);
        assert_eq!(got[0]["stage"], "launch");
        assert_eq!(got[0]["argv"], json!(["--room", "tsar"]));
        assert_eq!(got[1]["stage"], "home_picked");
        assert_eq!(got[1]["pid"], std::process::id());
        for key in ["at", "ms", "pid", "stage"] {
            assert!(got[1].get(key).is_some(), "{key}");
        }
        st.finish("exit", json!({"code": 0}));
    }

    #[test]
    fn startup_an_end_state_cancels_the_watchdog_and_every_one_rewrites_the_status() {
        let dir = tempfile::tempdir().unwrap();
        let (st, code, said) = quiet();
        st.begin(dir.path(), &[], Duration::from_millis(300));
        st.finish("waiting_page", json!({"url": "http://127.0.0.1:8780/"}));
        assert_eq!(status(dir.path())["stage"], "waiting_page");
        st.finish("rendered", json!({"mark": "live"}));
        let s = status(dir.path());
        assert_eq!(
            (s["status"].as_str(), s["stage"].as_str()),
            (Some("ended"), Some("rendered"))
        );
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(
            code.load(Ordering::SeqCst),
            -1,
            "the watchdog must not fire after an end state"
        );
        assert!(said.lock().unwrap().is_empty());
    }

    #[test]
    fn startup_a_stall_is_recorded_said_once_and_exits_3() {
        let dir = tempfile::tempdir().unwrap();
        let (st, code, said) = quiet();
        st.begin(dir.path(), &[], Duration::from_secs(60));
        st.record("gui_starting", json!({}));
        st.watch(Duration::from_millis(50));
        assert_eq!(code.load(Ordering::SeqCst), EXIT_STALLED);
        let s = status(dir.path());
        assert_eq!(s["status"], "stalled");
        assert_eq!(s["last_stage"], "gui_starting");
        assert_eq!(said.lock().unwrap().len(), 1);
        assert!(said.lock().unwrap()[0].contains(LOG));
        let stages: Vec<String> = lines(dir.path())
            .iter()
            .map(|l| l["stage"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            stages[stages.len() - 2..],
            ["stalled".to_string(), "exit".to_string()]
        );
    }

    #[test]
    fn startup_a_failure_is_recorded_with_its_stage_and_exits_2() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _, said) = quiet();
        st.begin(dir.path(), &[], Duration::from_secs(60));
        st.record("mutex_claimed", json!({}));
        assert_eq!(st.failed("boom", Some("trace")), EXIT_FAILED);
        let s = status(dir.path());
        assert_eq!(
            (s["stage"].as_str(), s["last_stage"].as_str()),
            (Some("failed"), Some("mutex_claimed"))
        );
        assert!(st.is_done());
        assert_eq!(lines(dir.path()).last().unwrap()["stage"], "traceback");
        assert_eq!(said.lock().unwrap().len(), 1);
    }

    #[test]
    fn startup_an_unmakeable_state_folder_logs_to_the_temp_folder() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, "").unwrap();
        let (st, _, _) = quiet();
        let path = st.begin(&blocker.join("state"), &[], Duration::from_secs(60));
        assert_eq!(path, std::env::temp_dir().join("tsar-frame-startup.log"));
        st.finish("exit", json!({}));
    }

    #[test]
    fn startup_utc_stamps_are_civil_dates() {
        assert_eq!(utc_stamp(0), "1970-01-01 00:00:00Z");
        assert_eq!(utc_stamp(951_782_400), "2000-02-29 00:00:00Z");
        assert_eq!(utc_stamp(1_796_774_399), "2026-12-08 23:59:59Z");
    }

    #[test]
    fn startup_real_lenient_resolves_the_existing_part() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        assert_eq!(real_lenient(&dir.path().join("a/b")), real.join("a/b"));
    }

    #[test]
    fn startup_state_root_follows_xdg_and_stays_under_home() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_str().unwrap();
        let state = dir.path().join("st");
        assert_eq!(
            state_root_from(home, None).unwrap(),
            dir.path().join(".local/state/tsar")
        );
        for ignored in ["", "relative/x"] {
            assert_eq!(
                state_root_from(home, Some(ignored)).unwrap(),
                dir.path().join(".local/state/tsar")
            );
        }
        assert_eq!(
            state_root_from(home, Some(state.to_str().unwrap())).unwrap(),
            state.join("tsar")
        );
        assert!(matches!(
            state_root_from(home, Some("/etc")),
            Err(PathError::OutsideHome { .. })
        ));
        assert!(matches!(
            state_root_from("", None),
            Err(PathError::NoHome(_))
        ));
        assert!(matches!(
            state_root_from("rel", None),
            Err(PathError::NoHome(_))
        ));
    }

    #[test]
    fn startup_explicit_state_dir_wins() {
        let dir = tempfile::tempdir().unwrap();
        let got = state_dir(Some(&dir.path().join("x")), "kestrel").unwrap();
        assert_eq!(got, dir.path().canonicalize().unwrap().join("x"));
    }
}
