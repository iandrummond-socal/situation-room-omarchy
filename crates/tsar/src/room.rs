//! `tsar room <op> <id>` and `tsar switchboard <op>`: a room's and the switchboard's lifecycle on systemd user units,
//! in place of upstream's Scheduled Tasks (`room/room_tasks.ps1`, `room/switchboard_task.ps1`).
//!
//! Operations: `status`, `start` (waits for the daemon to answer, as StartSelected), `launch` (asks and returns at once
//! with one of LaunchSelected's words), `stop` (disable, then stop, then the port must be free and no daemon left, as
//! StopSelected), `restart` (`systemctl --user restart --no-block`, then, unless called from inside the unit's own
//! cgroup or with `--no-wait`, waits for a NEW boot id).
//!
//! `status --json` is `room_tasks.ps1`'s RoomState field for field: `{id, port, up, occupied, pid, boot_id, code_ref,
//! task_state, error}` (`old_boot_id` added by restart). The switchboard's is `switchboard_task.ps1`'s SwitchboardState:
//! `{port, up, occupied, pending, pid, boot_id, version, entry, task_name, task_state, action_shape, task_form,
//! helper_form, error}`. `task_state` keeps the Scheduler's words so the engine's checks read the same:
//!
//! | systemd                                                   | task_state |
//! |-----------------------------------------------------------|------------|
//! | unit not found (or, for a room, no `tsar room` drop-in)   | `Missing`  |
//! | ActiveState active, activating, deactivating, reloading   | `Running`  |
//! | otherwise, enabled                                        | `Ready`    |
//! | otherwise                                                 | `Disabled` |
//!
//! `stop` disables the unit (upstream's Disable-ScheduledTask), so a stopped room reads `Disabled`, as
//! `room_stop.py` S1 expects; `start` and `restart` enable it again.
//!
//! Every systemd act is refused unless the user manager loads the unit from tsar's own units dir, so a unit of the
//! same name installed some other way is never driven. The doors to the machine (`Systemd`, `World`) are traits; the
//! status x operation grid is tested against a simulation.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::paths::Roots;
use crate::units;

pub const SWITCHBOARD_PORT: u16 = 8780;
pub const START_WAIT: Duration = Duration::from_secs(300); // room_tasks.ps1 $startWaitS
pub const SWITCHBOARD_START_WAIT: Duration = Duration::from_secs(120);
pub const FREE_WAIT: Duration = Duration::from_secs(10); // 40 polls x 250 ms
pub const POLL: Duration = Duration::from_millis(250);

/// What `systemctl --user show` says about one unit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitInfo {
    pub load_state: String,
    pub active_state: String,
    pub unit_file_state: String,
    pub fragment_path: String,
}

impl UnitInfo {
    pub fn active(&self) -> bool {
        matches!(
            self.active_state.as_str(),
            "active" | "activating" | "deactivating" | "reloading" | "refreshing"
        )
    }
}

pub trait Systemd {
    fn show(&self, unit: &str) -> Result<UnitInfo, String>;
    /// `systemctl --user <args>`.
    fn ctl(&self, args: &[&str]) -> Result<(), String>;
}

/// An HTTP GET's outcome, by kind.
#[derive(Debug, Clone, PartialEq)]
pub enum Http {
    Json(serde_json::Value),
    NotFound,
    Refused,
    Timeout,
    Other(String),
}

pub trait World {
    /// Pids listening on 127.0.0.1/any `port`.
    fn listeners(&self, port: u16) -> Result<Vec<u32>, String>;
    fn get(&self, port: u16, path: &str, timeout: Duration) -> Http;
    /// Every live process's command line, arguments joined by single spaces.
    fn processes(&self) -> Vec<(u32, String)>;
    /// Whether this process runs inside `unit`'s cgroup.
    fn in_unit(&self, unit: &str) -> bool;
    fn now(&self) -> Duration;
    fn sleep(&self, d: Duration);
}

pub struct Ctx<'a> {
    pub sd: &'a dyn Systemd,
    pub w: &'a dyn World,
    pub units_dir: PathBuf,
    pub tsar: PathBuf,
    pub roots: Roots,
}

/// One room's registry row, the fields the lifecycle reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomRow {
    pub id: String,
    pub port: u16,
    pub room_home: PathBuf,
    pub project_dir: PathBuf,
}

/// A lifecycle failure: the message, as upstream's thrown text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct OpError(pub String);

fn err<T>(s: impl Into<String>) -> Result<T, OpError> {
    Err(OpError(s.into()))
}

fn task_state(info: &UnitInfo) -> &'static str {
    if info.load_state == "not-found" {
        "Missing"
    } else if info.active() {
        "Running"
    } else if info.unit_file_state == "enabled" {
        "Ready"
    } else {
        "Disabled"
    }
}

fn str_field(v: &serde_json::Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(str::to_string)
}

/// The command-line tokens, for the end-anchored daemon patterns.
fn tokens(cmd: &str) -> Vec<&str> {
    cmd.split_whitespace().collect()
}

fn is_python(argv0: &str) -> bool {
    Path::new(argv0)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.starts_with("python"))
        .unwrap_or(false)
}

/// `room_tasks.ps1` DaemonPattern: `-u -m room --room <id>` at the end (tsar also the bare `-u -m room`).
pub fn is_room_daemon(cmd: &str, id: &str) -> bool {
    let t = tokens(cmd);
    if t.is_empty() || !is_python(t[0]) {
        return false;
    }
    t.ends_with(&["-u", "-m", "room", "--room", id])
        || (id == "tsar" && t.ends_with(&["-u", "-m", "room"]))
}

/// `switchboard_task.ps1`: `-u -m room.(switchboard|host)` at the end. -> the entry.
pub fn switchboard_entry(cmd: &str) -> Option<&'static str> {
    let t = tokens(cmd);
    if t.is_empty() || !is_python(t[0]) {
        return None;
    }
    if t.ends_with(&["-u", "-m", "room.host"]) {
        Some("host")
    } else if t.ends_with(&["-u", "-m", "room.switchboard"]) {
        Some("switchboard")
    } else {
        None
    }
}

// ------------------------------------------------------------------------------------------------------------ room

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoomStatus {
    pub id: String,
    pub port: u16,
    pub up: bool,
    pub occupied: bool,
    pub pid: Option<u32>,
    pub boot_id: Option<String>,
    pub code_ref: Option<String>,
    pub task_state: String,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_boot_id: Option<Option<String>>,
}

/// The common view the generic lifecycle reads from either status.
struct View {
    up: bool,
    occupied: bool,
    error: Option<String>,
    boot_id: Option<String>,
    running_unit: bool,
}

trait Subject {
    type S: Clone;
    fn unit(&self) -> String;
    fn name(&self) -> String;
    fn port(&self) -> u16;
    fn wait(&self) -> Duration;
    /// Whether tsar has set this subject up (a room's drop-in; the switchboard's unit file).
    fn has_unit(&self, c: &Ctx) -> bool;
    /// Make the unit ready to start; refuses a unit tsar did not render.
    fn ensure(&self, c: &Ctx) -> Result<(), OpError>;
    fn state(&self, c: &Ctx, started: bool) -> Self::S;
    fn view(s: &Self::S) -> View;
    fn assert_running(&self, c: &Ctx, s: &Self::S) -> Result<(), OpError>;
    fn daemons(&self, c: &Ctx) -> usize;
    fn with_old_boot(s: Self::S, old: Option<String>) -> Self::S;
}

/// The manager loads `unit` from tsar's own file `expected`, or the act is refused.
fn ours(c: &Ctx, unit: &str, expected: &Path) -> Result<UnitInfo, OpError> {
    let info = c.sd.show(unit).map_err(OpError)?;
    if info.load_state == "not-found" {
        return err(format!("{unit} is not installed; run `tsar setup`"));
    }
    if Path::new(&info.fragment_path) != expected {
        return err(format!(
            "the user manager loads {unit} from {:?}, not tsar's {}; not touching it",
            info.fragment_path,
            expected.display()
        ));
    }
    Ok(info)
}

struct Room<'r>(&'r RoomRow);

impl Subject for Room<'_> {
    type S = RoomStatus;

    fn unit(&self) -> String {
        units::room_unit(&self.0.id)
    }
    fn name(&self) -> String {
        format!("room {}", self.0.id)
    }
    fn port(&self) -> u16 {
        self.0.port
    }
    fn wait(&self) -> Duration {
        START_WAIT
    }

    fn has_unit(&self, c: &Ctx) -> bool {
        units::dropin_path(&c.units_dir, &self.0.id).is_file()
    }

    fn ensure(&self, c: &Ctx) -> Result<(), OpError> {
        ours(c, &self.unit(), &c.units_dir.join(units::ROOM_TEMPLATE))?;
        let log = units::room_log(&self.0.id, &self.0.room_home, &self.0.project_dir);
        let text = units::render_room_dropin(&c.tsar, &self.0.id, &log)
            .map_err(|e| OpError(e.to_string()))?;
        if units::write_managed(&units::dropin_path(&c.units_dir, &self.0.id), &text)
            .map_err(|e| OpError(e.to_string()))?
        {
            c.sd.ctl(&["daemon-reload"]).map_err(OpError)?;
        }
        Ok(())
    }

    fn state(&self, c: &Ctx, _started: bool) -> RoomStatus {
        let row = self.0;
        let task = if self.has_unit(c) {
            match c.sd.show(&self.unit()) {
                Ok(info) => task_state(&info).to_string(),
                Err(_) => "Unknown".to_string(),
            }
        } else {
            "Missing".to_string()
        };
        let mut s = RoomStatus {
            id: row.id.clone(),
            port: row.port,
            up: false,
            occupied: false,
            pid: None,
            boot_id: None,
            code_ref: None,
            task_state: task,
            error: None,
            old_boot_id: None,
        };
        let pids = match c.w.listeners(row.port) {
            Ok(p) => p,
            Err(e) => {
                s.error = Some(format!(
                    "port {} listeners could not be read: {e}",
                    row.port
                ));
                return s;
            }
        };
        s.occupied = !pids.is_empty();
        if pids.len() > 1 {
            s.error = Some(format!("port {} has multiple listeners", row.port));
            return s;
        }
        let Some(&pid) = pids.first() else { return s };
        s.pid = Some(pid);
        let timeout = Duration::from_secs(20);
        let (answer, identity) = match c.w.get(row.port, "/api/identity", timeout) {
            Http::NotFound => (c.w.get(row.port, "/api/state", timeout), false),
            other => (other, true),
        };
        match answer {
            Http::Json(v) => {
                let room_id = str_field(&v, "room_id").unwrap_or_default();
                if room_id == row.id {
                    s.up = true;
                    s.boot_id = str_field(&v, "boot_id");
                    if identity {
                        s.code_ref = str_field(&v, "code_ref");
                    }
                } else {
                    s.error = Some(format!(
                        "port {} reports room_id '{room_id}', expected '{}'",
                        row.port, row.id
                    ));
                }
            }
            other => {
                s.error = Some(format!(
                    "port {} answered without a readable room identity: {}",
                    row.port,
                    describe(&other)
                ))
            }
        }
        s
    }

    fn view(s: &RoomStatus) -> View {
        View {
            up: s.up,
            occupied: s.occupied,
            error: s.error.clone(),
            boot_id: s.boot_id.clone(),
            running_unit: s.task_state == "Running",
        }
    }

    fn assert_running(&self, c: &Ctx, s: &RoomStatus) -> Result<(), OpError> {
        let found: Vec<u32> =
            c.w.processes()
                .into_iter()
                .filter(|(_, cmd)| is_room_daemon(cmd, &self.0.id))
                .map(|(p, _)| p)
                .collect();
        if found.len() != 1 || Some(found[0]) != s.pid {
            return err(format!(
                "port {} is not owned by the one room {} daemon",
                self.0.port, self.0.id
            ));
        }
        Ok(())
    }

    fn daemons(&self, c: &Ctx) -> usize {
        c.w.processes()
            .iter()
            .filter(|(_, cmd)| is_room_daemon(cmd, &self.0.id))
            .count()
    }

    fn with_old_boot(mut s: RoomStatus, old: Option<String>) -> RoomStatus {
        s.old_boot_id = Some(old);
        s
    }
}

fn describe(h: &Http) -> String {
    match h {
        Http::Json(_) => "json".into(),
        Http::NotFound => "404".into(),
        Http::Refused => "connection refused".into(),
        Http::Timeout => "timed out".into(),
        Http::Other(e) => e.clone(),
    }
}

// ------------------------------------------------------------------------------------------------------ switchboard

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SwitchboardStatus {
    pub port: u16,
    pub up: bool,
    pub occupied: bool,
    pub pending: bool,
    pub pid: Option<u32>,
    pub boot_id: Option<String>,
    pub version: Option<String>,
    pub entry: Option<String>,
    pub task_name: String,
    pub task_state: String,
    pub action_shape: String,
    pub task_form: String,
    pub helper_form: String,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_boot_id: Option<Option<String>>,
}

pub struct Switchboard {
    pub port: u16,
}

impl Subject for Switchboard {
    type S = SwitchboardStatus;

    fn unit(&self) -> String {
        units::SWITCHBOARD_UNIT.to_string()
    }
    fn name(&self) -> String {
        "the switchboard".into()
    }
    fn port(&self) -> u16 {
        self.port
    }
    fn wait(&self) -> Duration {
        SWITCHBOARD_START_WAIT
    }

    fn has_unit(&self, c: &Ctx) -> bool {
        c.units_dir.join(units::SWITCHBOARD_UNIT).is_file()
    }

    fn ensure(&self, c: &Ctx) -> Result<(), OpError> {
        ours(c, &self.unit(), &c.units_dir.join(units::SWITCHBOARD_UNIT)).map(|_| ())
    }

    fn state(&self, c: &Ctx, started: bool) -> SwitchboardStatus {
        let path = c.units_dir.join(units::SWITCHBOARD_UNIT);
        let info = c.sd.show(units::SWITCHBOARD_UNIT).unwrap_or_default();
        let found = info.load_state != "not-found" && !info.load_state.is_empty();
        let mine = found && Path::new(&info.fragment_path) == path;
        let rendered = units::render_switchboard(&c.tsar, &c.roots).ok();
        let stable = mine && rendered.is_some() && std::fs::read_to_string(&path).ok() == rendered;
        let mut s = SwitchboardStatus {
            port: self.port,
            up: false,
            occupied: false,
            pending: false,
            pid: None,
            boot_id: None,
            version: None,
            entry: None,
            task_name: units::SWITCHBOARD_UNIT.into(),
            task_state: if found {
                task_state(&info).into()
            } else {
                "Missing".into()
            },
            action_shape: (if !found {
                "missing"
            } else if stable {
                "stable"
            } else {
                "other"
            })
            .into(),
            task_form: (if !found {
                "missing"
            } else if mine {
                "exe"
            } else {
                "other"
            })
            .into(),
            helper_form: "missing".into(),
            error: None,
            old_boot_id: None,
        };
        let pids = match c.w.listeners(self.port) {
            Ok(p) => p,
            Err(e) => {
                s.error = Some(format!(
                    "port {} listeners could not be read: {e}",
                    self.port
                ));
                return s;
            }
        };
        s.occupied = !pids.is_empty();
        if pids.len() > 1 {
            s.error = Some(format!("port {} has multiple listeners", self.port));
            return s;
        }
        let Some(&pid) = pids.first() else { return s };
        s.pid = Some(pid);
        let cmd =
            c.w.processes()
                .into_iter()
                .find(|(p, _)| *p == pid)
                .map(|(_, c)| c)
                .unwrap_or_default();
        let Some(entry) = switchboard_entry(&cmd) else {
            s.error = Some(format!(
                "port {} is held by something that is not the switchboard: port {} listener pid {pid} is not the \
                 switchboard process",
                self.port, self.port
            ));
            return s;
        };
        match c.w.get(self.port, "/api/health", Duration::from_secs(5)) {
            Http::Json(v) => {
                let service = str_field(&v, "service").unwrap_or_default();
                if service != "tsar-switchboard" {
                    s.error = Some(format!(
                        "port {} is held by something that is not the switchboard: port {} reports service '{service}'",
                        self.port, self.port
                    ));
                } else {
                    s.up = true;
                    s.boot_id = str_field(&v, "boot_id");
                    s.version = str_field(&v, "version");
                    s.entry = Some(entry.into());
                }
            }
            Http::Timeout | Http::Refused if started => s.pending = true,
            other => {
                s.error = Some(format!(
                    "port {} is held by something that is not the switchboard: {}",
                    self.port,
                    describe(&other)
                ))
            }
        }
        s
    }

    fn view(s: &SwitchboardStatus) -> View {
        View {
            up: s.up,
            occupied: s.occupied && !s.pending,
            error: s.error.clone(),
            boot_id: s.boot_id.clone(),
            running_unit: s.task_state == "Running" || s.pending,
        }
    }

    fn assert_running(&self, c: &Ctx, s: &SwitchboardStatus) -> Result<(), OpError> {
        let found: Vec<u32> =
            c.w.processes()
                .into_iter()
                .filter(|(_, cmd)| switchboard_entry(cmd).is_some())
                .map(|(p, _)| p)
                .collect();
        if found.len() != 1 || Some(found[0]) != s.pid {
            return err(format!(
                "port {} is not owned by the one switchboard process",
                self.port
            ));
        }
        Ok(())
    }

    fn daemons(&self, c: &Ctx) -> usize {
        c.w.processes()
            .iter()
            .filter(|(_, cmd)| switchboard_entry(cmd).is_some())
            .count()
    }

    fn with_old_boot(mut s: SwitchboardStatus, old: Option<String>) -> SwitchboardStatus {
        s.old_boot_id = Some(old);
        s
    }
}

// --------------------------------------------------------------------------------------------- the generic lifecycle

/// What an operation did, beside the status it reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    None,
    AlreadyRunning,
    AlreadyStopped,
    NoUnit,
    InProgress,
    LaunchRequested,
    Accepted,
}

fn wait_up<T: Subject>(t: &T, c: &Ctx, old_boot: Option<&str>) -> Result<T::S, OpError> {
    let deadline = c.w.now() + t.wait();
    loop {
        let s = t.state(c, true);
        let v = T::view(&s);
        if v.up && (old_boot.is_none() || v.boot_id.as_deref() != old_boot) {
            if v.boot_id.as_deref().unwrap_or("").is_empty() && old_boot.is_some() {
                return err(format!("{} restarted but reports no boot_id", t.name()));
            }
            t.assert_running(c, &s)?;
            return Ok(s);
        }
        if !v.up && v.occupied {
            return err(v
                .error
                .unwrap_or_else(|| format!("port {} is held", t.port())));
        }
        if !v.running_unit && !v.occupied {
            if let Ok(info) = c.sd.show(&t.unit()) {
                if info.active_state == "failed" {
                    return err(format!(
                        "{} failed before it answered on port {} (see its log)",
                        t.name(),
                        t.port()
                    ));
                }
            }
        }
        if c.w.now() >= deadline {
            return err(format!(
                "{} did not answer on port {} within {} seconds",
                t.name(),
                t.port(),
                t.wait().as_secs()
            ));
        }
        c.w.sleep(POLL);
    }
}

fn status<T: Subject>(t: &T, c: &Ctx) -> T::S {
    t.state(c, false)
}

fn start<T: Subject>(t: &T, c: &Ctx, wait: bool) -> Result<(T::S, Note), OpError> {
    t.ensure(c)?;
    let before = t.state(c, false);
    let v = T::view(&before);
    if v.occupied {
        if v.up {
            t.assert_running(c, &before)?;
            return Ok((before, Note::AlreadyRunning));
        }
        return err(v
            .error
            .unwrap_or_else(|| format!("port {} is held", t.port())));
    }
    let note = if v.running_unit {
        Note::InProgress
    } else {
        c.sd.ctl(&["enable", &t.unit()]).map_err(OpError)?;
        c.sd.ctl(&["start", &t.unit()]).map_err(OpError)?;
        Note::LaunchRequested
    };
    if !wait {
        return Ok((t.state(c, true), note));
    }
    Ok((wait_up(t, c, None)?, note))
}

fn stop<T: Subject>(t: &T, c: &Ctx) -> Result<(T::S, Note), OpError> {
    let before = t.state(c, false);
    let v = T::view(&before);
    if !t.has_unit(c) {
        if v.occupied {
            return err(format!(
                "{} answers on port {} but has no tsar unit: it was not started by tsar; stop it where it was started",
                t.name(),
                t.port()
            ));
        }
        return Ok((before, Note::NoUnit));
    }
    if v.occupied && !v.up {
        return err(v
            .error
            .unwrap_or_else(|| format!("port {} is held", t.port())));
    }
    t.ensure(c)?;
    let was_running = v.up || v.running_unit;
    c.sd.ctl(&["disable", &t.unit()]).map_err(OpError)?;
    c.sd.ctl(&["stop", &t.unit()]).map_err(OpError)?;
    if let Ok(info) = c.sd.show(&t.unit()) {
        if info.active_state == "failed" {
            c.sd.ctl(&["reset-failed", &t.unit()]).map_err(OpError)?;
        }
    }
    let deadline = c.w.now() + FREE_WAIT;
    while !c.w.listeners(t.port()).map_err(OpError)?.is_empty() {
        if c.w.now() >= deadline {
            return err(format!(
                "port {} did not become free after stopping {}",
                t.port(),
                t.name()
            ));
        }
        c.w.sleep(POLL);
    }
    let left = t.daemons(c);
    if left != 0 {
        return err(format!(
            "{} has {left} matching daemons; expected 0",
            t.name()
        ));
    }
    Ok((
        t.state(c, false),
        if was_running {
            Note::None
        } else {
            Note::AlreadyStopped
        },
    ))
}

fn restart<T: Subject>(t: &T, c: &Ctx, wait: bool) -> Result<(T::S, Note), OpError> {
    let before = t.state(c, false);
    let v = T::view(&before);
    if v.occupied && !v.up {
        return err(v
            .error
            .unwrap_or_else(|| format!("port {} is held", t.port())));
    }
    t.ensure(c)?;
    let old = v.boot_id.clone();
    c.sd.ctl(&["enable", &t.unit()]).map_err(OpError)?;
    c.sd.ctl(&["restart", "--no-block", &t.unit()])
        .map_err(OpError)?;
    if !wait || c.w.in_unit(&t.unit()) {
        return Ok((T::with_old_boot(before, old), Note::Accepted));
    }
    let after = wait_up(t, c, old.as_deref())?;
    Ok((T::with_old_boot(after, old), Note::None))
}

// ------------------------------------------------------------------------------------------------------ the doors

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Op {
    Status,
    Start,
    Launch,
    Stop,
    Restart,
}

fn dispatch<T: Subject>(t: &T, c: &Ctx, op: Op, wait: bool) -> Result<(T::S, Note), OpError> {
    match op {
        Op::Status => Ok((status(t, c), Note::None)),
        Op::Start => start(t, c, wait),
        Op::Launch => start(t, c, false),
        Op::Stop => stop(t, c),
        Op::Restart => restart(t, c, wait),
    }
}

pub fn room_op(c: &Ctx, row: &RoomRow, op: Op, wait: bool) -> Result<(RoomStatus, Note), OpError> {
    dispatch(&Room(row), c, op, wait)
}

pub fn switchboard_op(
    c: &Ctx,
    port: u16,
    op: Op,
    wait: bool,
) -> Result<(SwitchboardStatus, Note), OpError> {
    dispatch(&Switchboard { port }, c, op, wait)
}

/// LaunchSelected's word for a launch outcome.
pub fn launch_word(note: &Note) -> &'static str {
    match note {
        Note::AlreadyRunning => "already running",
        Note::InProgress => "in progress",
        _ => "launch requested",
    }
}

/// The registry row for `id` from rooms.json (`ROOM_REGISTRY`, else `<data_root>/machine/rooms.json`, as
/// `room/registry.py`).
pub fn registry_row(roots: &Roots, id: &str) -> Result<RoomRow, OpError> {
    if !crate::launch::is_room_id(id) {
        return err(format!("{id:?} is not a room id"));
    }
    let path = std::env::var("ROOM_REGISTRY")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| roots.data_root.join("machine").join("rooms.json"));
    let text = std::fs::read_to_string(&path)
        .map_err(|e| OpError(format!("{} will not read: {e}", path.display())))?;
    let data: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| OpError(format!("{} will not read: {e}", path.display())))?;
    if data.get("version").and_then(|v| v.as_u64()) != Some(1) {
        return err("rooms.json needs version 1 and a rooms object");
    }
    let row = data
        .get("rooms")
        .and_then(|r| r.get(id))
        .ok_or_else(|| OpError(format!("unknown room '{id}'")))?;
    let port = row
        .get("port")
        .and_then(|p| p.as_u64())
        .filter(|p| (1024..=65535).contains(p));
    let home = row
        .get("room_home")
        .and_then(|v| v.as_str())
        .filter(|v| v.starts_with('/'));
    let project = row
        .get("project_dir")
        .and_then(|v| v.as_str())
        .filter(|v| v.starts_with('/'));
    match (port, home, project) {
        (Some(port), Some(home), Some(project)) => Ok(RoomRow {
            id: id.into(),
            port: port as u16,
            room_home: home.into(),
            project_dir: project.into(),
        }),
        _ => err(format!(
            "{id}: the row needs a port 1024-65535 and absolute room_home and project_dir"
        )),
    }
}

pub struct RealSystemd;

impl Systemd for RealSystemd {
    fn show(&self, unit: &str) -> Result<UnitInfo, String> {
        let out = std::process::Command::new("systemctl")
            .args([
                "--user",
                "show",
                unit,
                "-p",
                "LoadState,ActiveState,UnitFileState,FragmentPath",
            ])
            .output()
            .map_err(|e| format!("systemctl could not start: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "systemctl --user show {unit}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let mut info = UnitInfo::default();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match k {
                "LoadState" => info.load_state = v.into(),
                "ActiveState" => info.active_state = v.into(),
                "UnitFileState" => info.unit_file_state = v.into(),
                "FragmentPath" => info.fragment_path = v.into(),
                _ => {}
            }
        }
        Ok(info)
    }

    fn ctl(&self, args: &[&str]) -> Result<(), String> {
        let out = std::process::Command::new("systemctl")
            .arg("--user")
            .args(args)
            .output()
            .map_err(|e| format!("systemctl could not start: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "systemctl --user {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

pub struct RealWorld {
    pub start: std::time::Instant,
}

/// Socket inodes listening on `port`, from a /proc/net/tcp-format table.
pub fn listening_inodes(table: &str, port: u16) -> Vec<u64> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 10 || f[3] != "0A" {
                return None;
            }
            let p = u16::from_str_radix(f[1].rsplit(':').next()?, 16).ok()?;
            (p == port).then(|| f[9].parse().ok()).flatten()
        })
        .collect()
}

impl World for RealWorld {
    fn listeners(&self, port: u16) -> Result<Vec<u32>, String> {
        let mut inodes = Vec::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            if let Ok(t) = std::fs::read_to_string(table) {
                inodes.extend(listening_inodes(&t, port));
            }
        }
        if inodes.is_empty() {
            return Ok(vec![]);
        }
        let wanted: Vec<String> = inodes.iter().map(|i| format!("socket:[{i}]")).collect();
        let mut pids = Vec::new();
        for entry in std::fs::read_dir("/proc")
            .map_err(|e| e.to_string())?
            .flatten()
        {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
                continue;
            };
            if fds.flatten().any(|fd| {
                std::fs::read_link(fd.path())
                    .map(|l| wanted.iter().any(|w| l.as_os_str() == w.as_str()))
                    .unwrap_or(false)
            }) {
                pids.push(pid);
            }
        }
        if pids.is_empty() {
            return Err(format!(
                "port {port} listens, but its owner is not readable by this user"
            ));
        }
        pids.sort_unstable();
        pids.dedup();
        Ok(pids)
    }

    fn get(&self, port: u16, path: &str, timeout: Duration) -> Http {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .proxy(None)
            .http_status_as_error(true)
            .build()
            .into();
        match agent.get(&format!("http://127.0.0.1:{port}{path}")).call() {
            Ok(mut r) => match r.body_mut().read_to_string() {
                Ok(text) => serde_json::from_str(&text)
                    .map(Http::Json)
                    .unwrap_or_else(|e| Http::Other(e.to_string())),
                Err(e) => Http::Other(e.to_string()),
            },
            Err(ureq::Error::StatusCode(404)) => Http::NotFound,
            Err(ureq::Error::Timeout(_)) => Http::Timeout,
            Err(ureq::Error::Io(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                Http::Refused
            }
            Err(e) => Http::Other(e.to_string()),
        }
    }

    fn processes(&self) -> Vec<(u32, String)> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return vec![];
        };
        dir.flatten()
            .filter_map(|e| {
                let pid = e.file_name().to_str()?.parse::<u32>().ok()?;
                let raw = std::fs::read(e.path().join("cmdline")).ok()?;
                let cmd = raw
                    .split(|b| *b == 0)
                    .filter(|s| !s.is_empty())
                    .map(|s| String::from_utf8_lossy(s))
                    .collect::<Vec<_>>()
                    .join(" ");
                (!cmd.is_empty()).then_some((pid, cmd))
            })
            .collect()
    }

    fn in_unit(&self, unit: &str) -> bool {
        std::fs::read_to_string("/proc/self/cgroup")
            .map(|t| t.contains(&format!("/{unit}")))
            .unwrap_or(false)
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d)
    }
}

/// The absolute path of the running tsar, as the units name it.
pub fn own_exe() -> anyhow::Result<PathBuf> {
    Ok(std::fs::canonicalize(std::env::current_exe()?)?)
}

fn print<S: Serialize>(s: &S, json: bool) -> anyhow::Result<()> {
    let v = serde_json::to_value(s)?;
    if json {
        println!("{}", serde_json::to_string(&v)?);
    } else if let Some(m) = v.as_object() {
        for (k, v) in m {
            println!(
                "{k:<13} {}",
                if v.is_string() {
                    v.as_str().unwrap_or_default().to_string()
                } else {
                    v.to_string()
                }
            );
        }
    }
    Ok(())
}

fn note_text(note: &Note, what: &str) -> Option<String> {
    match note {
        Note::AlreadyRunning => Some(format!("{what} is already running")),
        Note::AlreadyStopped => Some(format!(
            "{what} was not running; its unit is stopped and disabled"
        )),
        Note::NoUnit => Some(format!(
            "{what} has no tsar unit (never started by tsar); nothing to stop"
        )),
        Note::InProgress => Some(format!("{what} is already starting")),
        Note::Accepted => Some(format!(
            "{what}: restart accepted; not waiting (called from inside its own unit, or --no-wait)"
        )),
        _ => None,
    }
}

fn real_ctx<'a>(sd: &'a RealSystemd, w: &'a RealWorld) -> anyhow::Result<Ctx<'a>> {
    let roots = Roots::compute(&crate::paths::ProcessEnv)?;
    Ok(Ctx {
        sd,
        w,
        units_dir: roots.units_dir.clone(),
        tsar: own_exe()?,
        roots,
    })
}

/// `tsar room <op> <id> [--json] [--no-wait]` -> exit code.
pub fn run_room(op: Op, id: &str, json: bool, wait: bool) -> anyhow::Result<u8> {
    let (sd, w) = (
        RealSystemd,
        RealWorld {
            start: std::time::Instant::now(),
        },
    );
    let c = real_ctx(&sd, &w)?;
    let row = match registry_row(&c.roots, id) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("room task: {e}");
            return Ok(1);
        }
    };
    match room_op(&c, &row, op, wait) {
        Ok((s, note)) => {
            if op == Op::Launch {
                let out = serde_json::json!({"id": s.id, "launch": launch_word(&note)});
                println!("{out}");
            } else {
                print(&s, json)?;
            }
            if let Some(t) = note_text(&note, &format!("room {id}")) {
                eprintln!("{t}");
            }
            Ok(0)
        }
        Err(e) => {
            eprintln!("room task: {e}");
            Ok(1)
        }
    }
}

/// `tsar switchboard <op> [--json] [--no-wait]` -> exit code.
pub fn run_switchboard(op: Op, json: bool, wait: bool) -> anyhow::Result<u8> {
    let (sd, w) = (
        RealSystemd,
        RealWorld {
            start: std::time::Instant::now(),
        },
    );
    let c = real_ctx(&sd, &w)?;
    let port = std::env::var("SWITCHBOARD_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(SWITCHBOARD_PORT);
    match switchboard_op(&c, port, op, wait) {
        Ok((s, note)) => {
            if op == Op::Launch {
                println!("{}", serde_json::json!({"launch": launch_word(&note)}));
            } else {
                print(&s, json)?;
            }
            if let Some(t) = note_text(&note, "the switchboard") {
                eprintln!("{t}");
            }
            Ok(0)
        }
        Err(e) => {
            eprintln!("switchboard task: {e}");
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// One simulated user manager + machine for a single room or the switchboard.
    #[derive(Debug, Clone)]
    struct Sim {
        loaded: bool,
        fragment: String,
        active: &'static str,
        enabled: bool,
        listening: bool,
        boot: u32,
        polls_to_up: u32,
        fail_on_start: bool,
        calls: Vec<String>,
        t: Duration,
        cmd: String,
        health: serde_json::Value,
    }

    struct Fake(RefCell<Sim>);

    impl Systemd for Fake {
        fn show(&self, _unit: &str) -> Result<UnitInfo, String> {
            let s = self.0.borrow();
            Ok(UnitInfo {
                load_state: if s.loaded {
                    "loaded".into()
                } else {
                    "not-found".into()
                },
                active_state: s.active.into(),
                unit_file_state: if s.enabled {
                    "enabled".into()
                } else {
                    "disabled".into()
                },
                fragment_path: s.fragment.clone(),
            })
        }
        fn ctl(&self, args: &[&str]) -> Result<(), String> {
            let mut s = self.0.borrow_mut();
            s.calls.push(args.join(" "));
            match args[0] {
                "enable" => s.enabled = true,
                "disable" => s.enabled = false,
                "start" if s.active != "active" && s.active != "activating" => {
                    s.active = "activating";
                    s.polls_to_up = 2;
                }
                "stop" => {
                    if s.active != "failed" {
                        s.active = "inactive";
                    }
                    s.listening = false;
                }
                "reset-failed" => s.active = "inactive",
                "restart" => {
                    s.active = "activating";
                    s.listening = false;
                    s.polls_to_up = 2;
                }
                _ => {}
            }
            Ok(())
        }
    }

    impl World for Fake {
        fn listeners(&self, _port: u16) -> Result<Vec<u32>, String> {
            Ok(if self.0.borrow().listening {
                vec![4242]
            } else {
                vec![]
            })
        }
        fn get(&self, _port: u16, path: &str, _t: Duration) -> Http {
            let s = self.0.borrow();
            if !s.listening {
                return Http::Refused;
            }
            if path == "/api/health" {
                let mut h = s.health.clone();
                h["boot_id"] = format!("b{}", s.boot).into();
                return Http::Json(h);
            }
            Http::Json(
                serde_json::json!({"room_id": "demo", "boot_id": format!("b{}", s.boot), "code_ref": "c0ffee"}),
            )
        }
        fn processes(&self) -> Vec<(u32, String)> {
            let s = self.0.borrow();
            let mut v = vec![(1, "/usr/lib/systemd/systemd --user".to_string())];
            if s.listening {
                v.push((4242, s.cmd.clone()));
            }
            v
        }
        fn in_unit(&self, _unit: &str) -> bool {
            false
        }
        fn now(&self) -> Duration {
            self.0.borrow().t
        }
        fn sleep(&self, d: Duration) {
            let mut s = self.0.borrow_mut();
            s.t += d;
            if s.active == "activating" {
                if s.fail_on_start {
                    s.active = "failed";
                } else if s.polls_to_up <= 1 {
                    s.active = "active";
                    s.listening = true;
                    s.boot += 1;
                } else {
                    s.polls_to_up -= 1;
                }
            }
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum St {
        Absent,
        Stopped,
        Starting,
        Running,
        Failed,
    }

    struct Rig {
        _t: tempfile::TempDir,
        roots: Roots,
        fake: Fake,
        row: RoomRow,
    }

    impl Rig {
        fn ctx(&self) -> Ctx<'_> {
            Ctx {
                sd: &self.fake,
                w: &self.fake,
                units_dir: self.roots.units_dir.clone(),
                tsar: "/usr/bin/tsar".into(),
                roots: self.roots.clone(),
            }
        }
        fn sim(&self) -> Sim {
            self.fake.0.borrow().clone()
        }
    }

    fn rig(state: St) -> Rig {
        let t = tempfile::tempdir().unwrap();
        let env: BTreeMap<String, String> =
            [("HOME".to_string(), t.path().display().to_string())].into();
        let roots = Roots::compute_for(&env, nix::unistd::getuid().as_raw()).unwrap();
        units::render_all(&roots.units_dir, Path::new("/usr/bin/tsar"), &roots).unwrap();
        let row = RoomRow {
            id: "demo".into(),
            port: 8801,
            room_home: roots.data_root.join("rooms/demo"),
            project_dir: t.path().join("proj"),
        };
        if !matches!(state, St::Absent) {
            let text = units::render_room_dropin(
                Path::new("/usr/bin/tsar"),
                "demo",
                &row.room_home.join("room.log"),
            );
            units::write_managed(
                &units::dropin_path(&roots.units_dir, "demo"),
                &text.unwrap(),
            )
            .unwrap();
        }
        let (active, enabled, listening) = match state {
            St::Absent | St::Stopped => ("inactive", false, false),
            St::Starting => ("activating", true, false),
            St::Running => ("active", true, true),
            St::Failed => ("failed", true, false),
        };
        let sim = Sim {
            loaded: true,
            fragment: roots
                .units_dir
                .join(units::ROOM_TEMPLATE)
                .display()
                .to_string(),
            active,
            enabled,
            listening,
            boot: 1,
            polls_to_up: 3,
            fail_on_start: false,
            calls: vec![],
            t: Duration::ZERO,
            cmd: "/d/src/.venv/bin/python -u -m room --room demo".into(),
            health: serde_json::json!({"service": "tsar-switchboard", "version": "abc"}),
        };
        Rig {
            _t: t,
            roots,
            fake: Fake(RefCell::new(sim)),
            row,
        }
    }

    fn starts(calls: &[String]) -> usize {
        calls.iter().filter(|c| c.starts_with("start ")).count()
    }

    #[test]
    fn room_grid_status() {
        let want = [
            (St::Absent, "Missing", false),
            (St::Stopped, "Disabled", false),
            (St::Starting, "Running", false),
            (St::Running, "Running", true),
            (St::Failed, "Ready", false),
        ];
        for (st, task, up) in want {
            let r = rig(st);
            let (s, _) = room_op(&r.ctx(), &r.row, Op::Status, true).unwrap();
            assert_eq!((s.task_state.as_str(), s.up), (task, up), "{st:?}");
            assert_eq!(s.occupied, up, "{st:?}");
            assert!(r.sim().calls.is_empty(), "status never acts: {st:?}");
            let v = serde_json::to_value(&s).unwrap();
            let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
            let mut want_keys = vec![
                "boot_id",
                "code_ref",
                "error",
                "id",
                "occupied",
                "pid",
                "port",
                "task_state",
                "up",
            ];
            want_keys.sort();
            assert_eq!(keys, want_keys, "room_tasks.ps1 RoomState field for field");
        }
        let r = rig(St::Running);
        let (s, _) = room_op(&r.ctx(), &r.row, Op::Status, true).unwrap();
        assert_eq!(
            (s.pid, s.boot_id.as_deref(), s.code_ref.as_deref()),
            (Some(4242), Some("b1"), Some("c0ffee"))
        );
    }

    #[test]
    fn room_grid_start() {
        for st in [
            St::Absent,
            St::Stopped,
            St::Starting,
            St::Running,
            St::Failed,
        ] {
            let r = rig(st);
            let (s, note) = room_op(&r.ctx(), &r.row, Op::Start, true).unwrap();
            assert!(s.up && s.task_state == "Running", "{st:?}: {s:?}");
            let calls = r.sim().calls;
            match st {
                St::Running => {
                    assert_eq!(note, Note::AlreadyRunning);
                    assert_eq!(starts(&calls), 0, "start-when-running is a no-op");
                    assert_eq!(s.boot_id.as_deref(), Some("b1"));
                }
                St::Starting => {
                    assert_eq!(note, Note::InProgress);
                    assert_eq!(starts(&calls), 0, "no second start while starting");
                }
                _ => {
                    assert_eq!(note, Note::LaunchRequested);
                    assert!(
                        calls.contains(&"enable tsar-room@demo.service".to_string()),
                        "{calls:?}"
                    );
                    assert_eq!(starts(&calls), 1, "{st:?}");
                }
            }
            assert!(
                units::dropin_path(&r.roots.units_dir, "demo").is_file(),
                "start ensures the drop-in"
            );
        }
    }

    #[test]
    fn room_grid_stop() {
        for st in [
            St::Absent,
            St::Stopped,
            St::Starting,
            St::Running,
            St::Failed,
        ] {
            let r = rig(st);
            let (s, note) = room_op(&r.ctx(), &r.row, Op::Stop, true).unwrap();
            assert!(!s.up && !s.occupied, "{st:?}");
            let calls = r.sim().calls;
            match st {
                St::Absent => {
                    assert_eq!(note, Note::NoUnit, "stop-when-absent is named, exit 0");
                    assert!(calls.is_empty());
                    assert_eq!(s.task_state, "Missing");
                }
                _ => {
                    assert_eq!(
                        s.task_state, "Disabled",
                        "{st:?}: stop disables, as room_stop S1 expects"
                    );
                    assert!(calls.contains(&"disable tsar-room@demo.service".to_string()));
                    assert!(calls.contains(&"stop tsar-room@demo.service".to_string()));
                    let expect = if matches!(st, St::Stopped | St::Failed) {
                        Note::AlreadyStopped
                    } else {
                        Note::None
                    };
                    assert_eq!(note, expect, "{st:?}");
                }
            }
            if matches!(st, St::Failed) {
                assert!(calls.contains(&"reset-failed tsar-room@demo.service".to_string()));
            }
        }
    }

    #[test]
    fn room_grid_restart() {
        for st in [
            St::Absent,
            St::Stopped,
            St::Starting,
            St::Running,
            St::Failed,
        ] {
            let r = rig(st);
            let (s, note) = room_op(&r.ctx(), &r.row, Op::Restart, true).unwrap();
            assert_eq!(note, Note::None, "{st:?}");
            assert!(s.up, "{st:?}: restart-when-{st:?} ends running");
            assert_eq!(s.boot_id.as_deref(), Some("b2"), "{st:?}: a new boot");
            let old = if matches!(st, St::Running) {
                Some("b1".to_string())
            } else {
                None
            };
            assert_eq!(s.old_boot_id, Some(old), "{st:?}");
            let calls = r.sim().calls;
            assert!(
                calls.contains(&"restart --no-block tsar-room@demo.service".to_string()),
                "{calls:?}"
            );
        }
    }

    #[test]
    fn room_restart_no_wait_is_accepted_with_the_old_boot() {
        let r = rig(St::Running);
        let (s, note) = room_op(&r.ctx(), &r.row, Op::Restart, false).unwrap();
        assert_eq!(note, Note::Accepted);
        assert_eq!(s.old_boot_id, Some(Some("b1".into())));
    }

    #[test]
    fn room_launch_words() {
        for (st, word) in [
            (St::Stopped, "launch requested"),
            (St::Starting, "in progress"),
            (St::Running, "already running"),
        ] {
            let r = rig(st);
            let (_, note) = room_op(&r.ctx(), &r.row, Op::Launch, true).unwrap();
            assert_eq!(launch_word(&note), word, "{st:?}");
        }
    }

    #[test]
    fn room_refusals_are_named() {
        // A port held by another room.
        let r = rig(St::Running);
        r.fake.0.borrow_mut().cmd = "/x/python -u -m room --room other".into();
        let e = room_op(&r.ctx(), &r.row, Op::Start, true).unwrap_err();
        assert!(e.0.contains("not owned by the one room demo daemon"), "{e}");
        // A unit of the same name loaded from somewhere else is never driven.
        let r = rig(St::Stopped);
        r.fake.0.borrow_mut().fragment = "/etc/systemd/user/tsar-room@.service".into();
        let e = room_op(&r.ctx(), &r.row, Op::Start, true).unwrap_err();
        assert!(e.0.contains("not touching it"), "{e}");
        assert!(r.sim().calls.is_empty());
        // No template at all.
        let r = rig(St::Stopped);
        r.fake.0.borrow_mut().loaded = false;
        assert!(room_op(&r.ctx(), &r.row, Op::Restart, true)
            .unwrap_err()
            .0
            .contains("run `tsar setup`"));
        // A daemon that fails before it answers.
        let r = rig(St::Stopped);
        r.fake.0.borrow_mut().fail_on_start = true;
        assert!(room_op(&r.ctx(), &r.row, Op::Start, true)
            .unwrap_err()
            .0
            .contains("failed before it answered"));
        // A room answering on its port without a tsar unit is not ours to stop.
        let r = rig(St::Absent);
        r.fake.0.borrow_mut().listening = true;
        assert!(room_op(&r.ctx(), &r.row, Op::Stop, true)
            .unwrap_err()
            .0
            .contains("not started by tsar"));
    }

    #[test]
    fn room_start_times_out_by_name() {
        let r = rig(St::Stopped);
        r.fake.0.borrow_mut().polls_to_up = u32::MAX;
        // `start` sets polls_to_up = 2, so make activation never finish by pinning it after the call.
        struct Never<'a>(&'a Fake);
        impl Systemd for Never<'_> {
            fn show(&self, u: &str) -> Result<UnitInfo, String> {
                self.0.show(u)
            }
            fn ctl(&self, a: &[&str]) -> Result<(), String> {
                self.0.ctl(a)?;
                self.0 .0.borrow_mut().polls_to_up = u32::MAX;
                Ok(())
            }
        }
        let never = Never(&r.fake);
        let c = Ctx {
            sd: &never,
            ..r.ctx()
        };
        let e = room_op(&c, &r.row, Op::Start, true).unwrap_err();
        assert!(
            e.0.contains("did not answer on port 8801 within 300 seconds"),
            "{e}"
        );
    }

    #[test]
    fn switchboard_status_shape_and_grid() {
        let r = rig(St::Running);
        {
            let mut s = r.fake.0.borrow_mut();
            s.fragment = r
                .roots
                .units_dir
                .join(units::SWITCHBOARD_UNIT)
                .display()
                .to_string();
            s.cmd = "/d/.venv/bin/python -u -m room.host".into();
        }
        let (s, _) = switchboard_op(&r.ctx(), 8780, Op::Status, true).unwrap();
        assert!(
            s.up && s.entry.as_deref() == Some("host")
                && s.action_shape == "stable"
                && s.task_form == "exe"
        );
        assert_eq!(s.version.as_deref(), Some("abc"));
        let v = serde_json::to_value(&s).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "action_shape",
                "boot_id",
                "entry",
                "error",
                "helper_form",
                "occupied",
                "pending",
                "pid",
                "port",
                "task_form",
                "task_name",
                "task_state",
                "up",
                "version"
            ],
            "switchboard_task.ps1 SwitchboardState field for field"
        );
        let (s, note) = switchboard_op(&r.ctx(), 8780, Op::Start, true).unwrap();
        assert_eq!(note, Note::AlreadyRunning);
        assert!(s.up);
        let (s, _) = switchboard_op(&r.ctx(), 8780, Op::Restart, true).unwrap();
        assert_eq!(
            (s.boot_id.as_deref(), s.old_boot_id.clone()),
            (Some("b2"), Some(Some("b1".into())))
        );
        let (s, _) = switchboard_op(&r.ctx(), 8780, Op::Stop, true).unwrap();
        assert!(!s.up && s.task_state == "Disabled");
        // Something else on 8780 is never treated as the switchboard.
        let r = rig(St::Running);
        r.fake.0.borrow_mut().cmd = "/usr/bin/nginx".into();
        let (s, _) = switchboard_op(&r.ctx(), 8780, Op::Status, true).unwrap();
        assert!(!s.up && s.error.unwrap().contains("not the switchboard"));
    }

    #[test]
    fn room_daemon_patterns_are_end_anchored() {
        assert!(is_room_daemon(
            "/v/bin/python -u -m room --room demo",
            "demo"
        ));
        assert!(is_room_daemon("/v/bin/python3.13 -u -m room", "tsar"));
        assert!(!is_room_daemon("/v/bin/python -u -m room", "demo"));
        assert!(!is_room_daemon(
            "/v/bin/python -u -m room --room demo2",
            "demo"
        ));
        assert!(!is_room_daemon(
            "/v/bin/python -u -m room.testrun --room demo x",
            "demo"
        ));
        assert!(!is_room_daemon("/bin/sh -u -m room --room demo", "demo"));
        assert_eq!(
            switchboard_entry("/v/python -u -m room.switchboard"),
            Some("switchboard")
        );
        assert_eq!(switchboard_entry("/v/python -u -m room.hostx"), None);
    }

    #[test]
    fn room_proc_net_tcp_listeners() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:2254 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 55501 1\n\
   1: 0100007F:2254 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 55502 1\n\
   2: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 55503 1\n";
        assert_eq!(listening_inodes(table, 8788), vec![55501]);
        assert_eq!(listening_inodes(table, 8080), vec![55503]);
        assert!(listening_inodes(table, 1).is_empty());
    }

    #[test]
    fn room_registry_row_reads_rooms_json() {
        let t = tempfile::tempdir().unwrap();
        let env: BTreeMap<String, String> =
            [("HOME".to_string(), t.path().display().to_string())].into();
        let roots = Roots::compute_for(&env, nix::unistd::getuid().as_raw()).unwrap();
        std::fs::create_dir_all(roots.data_root.join("machine")).unwrap();
        std::fs::write(
            roots.data_root.join("machine/rooms.json"),
            r#"{"version":1,"rooms":{"demo":{"id":"demo","port":8801,"room_home":"/h/r","project_dir":"/p"}}}"#,
        )
        .unwrap();
        let row = registry_row(&roots, "demo").unwrap();
        assert_eq!(
            (row.port, row.room_home.as_path()),
            (8801, Path::new("/h/r"))
        );
        assert!(registry_row(&roots, "nope")
            .unwrap_err()
            .0
            .contains("unknown room"));
        assert!(registry_row(&roots, "Bad").is_err());
    }
}
