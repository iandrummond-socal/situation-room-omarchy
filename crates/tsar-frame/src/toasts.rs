//! `toasts`: the frame tells the owner when the room is waiting on THEM, and nothing else (upstream `frame/toasts.py`).
//!
//! Two events toast: a new ask on the Desk, and a phase passing. A third source is an OC's `say to=desktop`
//! (GET /api/notices), whose poll is also the heartbeat that lets the room accept one. All three are read-only GETs that
//! carry no token: the room admits them only from the frame process itself (`room/peer.py` `frame_host_owned`, which
//! reads this process's `instance.json`).
//!
//! Every room the switchboard lists as up is polled, and every key, tag and click carries its room id
//! ("<room>/desk:room:5"). What has been toasted is kept in `toasted.json` in the frame's state folder. A first-ever run
//! seeds the rooms up at the frame's first room list silently; a later launch folds what arrived while the frame was
//! closed into ONE summary. A room first seen after that baseline toasts its open asks (a summary past LATE_CAP).
//!
//! The planner (`plan`, `plan_late`, `plan_notes`, `subject`, `split_tag`, `route`), `Opens` and `Poller::tick` are
//! ported 1:1, with their tests. Notifications go out through `notify-rust` (`DesktopNotifier`); a click comes back as
//! the notification's default action.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;

pub const DISPLAY_NAME: &str = "The Situation Room";
pub const POLL: std::time::Duration = std::time::Duration::from_secs(5);
/// A room first seen after the baseline toasts up to this many open asks one each, more as one summary.
pub const LATE_CAP: usize = 3;
/// A desktop notice's preview length.
pub const NOTE_MAX: usize = 200;
/// A room's marker key: its first poll has been taken.
pub const SEEDED: &str = "seeded";

/// One toast: `covers` are the keys it stands for, seen only once the notifier took it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub tag: String,
    pub group: String,
    pub title: String,
    pub body: String,
    pub covers: BTreeSet<String>,
}

/// What a click opens: (room id, kind, ident). Kind is "phase" (ident the number) or "desk" (ident the ask id, None for
/// the summary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub room: Option<String>,
    pub kind: &'static str,
    pub ident: Ident,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ident {
    Phase(u64),
    Ask(String),
    Summary,
}

impl Ident {
    /// The ident as the page's `roomOpen(kind, ident)` takes it.
    pub fn to_json(&self) -> Value {
        match self {
            Ident::Phase(n) => Value::from(*n),
            Ident::Ask(id) => Value::from(id.as_str()),
            Ident::Summary => Value::Null,
        }
    }
}

// ---- pure: what to toast ----------------------------------------------------------------------------------------

/// Python's `str(x)` for the JSON values these rows hold.
fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

/// `row.get(key) or default`.
fn or_default(row: &Value, key: &str, default: &str) -> String {
    match row.get(key) {
        None | Some(Value::Null) | Some(Value::Bool(false)) => default.into(),
        Some(Value::String(s)) if s.is_empty() => default.into(),
        Some(v) => py_str(v),
    }
}

/// `row.get(key, default)`.
fn get_or(row: &Value, key: &str, default: &str) -> String {
    row.get(key).map(py_str).unwrap_or_else(|| default.into())
}

fn take(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

pub fn desk_key(row: &Value) -> Option<String> {
    Some(format!("desk:{}", py_str(row.get("id")?)))
}

pub fn phase_key(entry: &Value) -> Option<String> {
    Some(format!("phase:{}", py_str(entry.get("phase")?)))
}

pub fn note_key(n: &Value) -> Option<String> {
    Some(format!("note:{}", py_str(n.get("id")?)))
}

/// What a toast's tag is about: ("phase", n), ("desk", ask id) or ("desk", summary). An ask id holds a colon (room:N):
/// only the leading `desk:` is stripped.
pub fn subject(tag: &str) -> Option<(&'static str, Ident)> {
    let (kind, rest) = tag.split_once(':').unwrap_or((tag, ""));
    match kind {
        "phase" if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) => {
            rest.parse().ok().map(|n| ("phase", Ident::Phase(n)))
        }
        "desk" if rest == "summary" => Some(("desk", Ident::Summary)),
        "desk" if !rest.is_empty() => Some(("desk", Ident::Ask(rest.to_string()))),
        _ => None,
    }
}

/// -> (room id, rest): a room-keyed tag is "<room>/<rest>"; a bare one has no room. Registry ids hold no "/".
pub fn split_tag(tag: &str) -> (Option<&str>, &str) {
    match tag.split_once('/') {
        Some((room, rest)) => (Some(room), rest),
        None => (None, tag),
    }
}

/// What a toast's click opens, or None for a tag that is about nothing.
pub fn route(tag: &str) -> Option<Target> {
    let (room, rest) = split_tag(tag);
    let (kind, ident) = subject(rest)?;
    Some(Target {
        room: room.map(str::to_string),
        kind,
        ident,
    })
}

fn desk_toast(r: &Value) -> Option<Toast> {
    let key = desk_key(r)?;
    let first = r.get("items").and_then(Value::as_array).and_then(|items| {
        items
            .iter()
            .find(|i| i.get("state").and_then(Value::as_str) == Some("open"))
    });
    let n = r.get("open").cloned().unwrap_or(Value::from(1));
    let plural = if n == 1 { "" } else { "s" };
    let body = first
        .map(|f| or_default(f, "text", ""))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| or_default(r, "file", ""));
    Some(Toast {
        tag: key.clone(),
        group: "desk".into(),
        title: format!(
            "{} asks · {} item{plural}",
            or_default(r, "from", "?"),
            py_str(&n)
        ),
        body: take(&body, 200),
        covers: BTreeSet::from([key]),
    })
}

fn fresh<'a>(
    rows: &'a [Value],
    seen: &BTreeSet<String>,
    key: fn(&Value) -> Option<String>,
) -> Vec<&'a Value> {
    rows.iter()
        .filter(|r| key(r).is_some_and(|k| !seen.contains(&k)))
        .collect()
}

/// -> (toasts, silent) for a room first seen AFTER the baseline: its open asks are never seeded silently (up to
/// LATE_CAP toast one each, more are one summary); its passed phases are history, recorded without a toast.
pub fn plan_late(
    room_id: &str,
    seen: &BTreeSet<String>,
    desk: &[Value],
    passed: &[Value],
) -> (Vec<Toast>, BTreeSet<String>) {
    let fresh_desk = fresh(desk, seen, desk_key);
    let silent = fresh(passed, seen, phase_key)
        .into_iter()
        .filter_map(phase_key)
        .collect();
    if fresh_desk.len() > LATE_CAP {
        let toast = Toast {
            tag: "desk:summary".into(),
            group: "desk".into(),
            title: format!("{room_id}: {} waiting", fresh_desk.len()),
            body: "Open Desk asks.".into(),
            covers: fresh_desk.iter().filter_map(|r| desk_key(r)).collect(),
        };
        return (vec![toast], silent);
    }
    (
        fresh_desk.into_iter().filter_map(desk_toast).collect(),
        silent,
    )
}

/// -> (toasts, seed). seed: keys recorded WITHOUT a toast, only on a first-ever run (no toasted.json): what is already
/// open is on the page. first_poll with a seeded file: what arrived while the frame was closed is one summary.
pub fn plan(
    seen: &BTreeSet<String>,
    desk: &[Value],
    passed: &[Value],
    first_poll: bool,
    seeded: bool,
) -> (Vec<Toast>, BTreeSet<String>) {
    let fresh_desk = fresh(desk, seen, desk_key);
    let fresh_phases = fresh(passed, seen, phase_key);
    if first_poll && !seeded {
        let seed = fresh_desk
            .iter()
            .filter_map(|r| desk_key(r))
            .chain(fresh_phases.iter().filter_map(|p| phase_key(p)))
            .collect();
        return (Vec::new(), seed);
    }
    let mut toasts: Vec<Toast> = fresh_phases
        .iter()
        .filter_map(|p| {
            let key = phase_key(p)?;
            let at = match p.get("at_et") {
                Some(v) => py_str(v),
                None => get_or(p, "at", ""),
            };
            Some(Toast {
                tag: key.clone(),
                group: "phase".into(),
                title: format!("Phase {} passed", py_str(&p["phase"])),
                body: format!("Recorded by {} at {at}", get_or(p, "by", "?")),
                covers: BTreeSet::from([key]),
            })
        })
        .collect();
    if first_poll && fresh_desk.len() > 1 {
        let who: BTreeSet<String> = fresh_desk
            .iter()
            .map(|r| or_default(r, "from", "?"))
            .collect();
        toasts.push(Toast {
            tag: "desk:summary".into(),
            group: "desk".into(),
            title: format!("{} new Desk asks", fresh_desk.len()),
            body: format!(
                "While the frame was closed. From {}.",
                who.into_iter().collect::<Vec<_>>().join(", ")
            ),
            covers: fresh_desk.iter().filter_map(|r| desk_key(r)).collect(),
        });
    } else {
        toasts.extend(fresh_desk.into_iter().filter_map(desk_toast));
    }
    (toasts, BTreeSet::new())
}

/// -> toasts for the room's desktop notices not yet seen. Nothing is seeded silently: the room refuses a send while
/// this frame is not polling, so a notice is always fresh.
pub fn plan_notes(seen: &BTreeSet<String>, notices: &[Value]) -> Vec<Toast> {
    notices
        .iter()
        .filter_map(|n| {
            let key = note_key(n)?;
            (!seen.contains(&key)).then(|| Toast {
                tag: key.clone(),
                group: "note".into(),
                title: format!("{} says", or_default(n, "from", "?")),
                body: take(&or_default(n, "body", ""), NOTE_MAX),
                covers: BTreeSet::from([key]),
            })
        })
        .collect()
}

// ---- a click's road to the page ---------------------------------------------------------------------------------

type SendFn = Box<dyn FnMut(&Target) -> Result<bool, String> + Send>;

struct OpensState {
    queue: VecDeque<Target>,
    pending: VecDeque<Target>,
    ready: bool,
}

/// A toast click's road to the page (P14). `click` queues the subject. `flush` (the raise path) and `ready` (the page's
/// loaded event) move the queue to `send`, which returns Ok(true) once the page took it. Until the page is up, or when
/// send errs or returns false, the subjects wait, in order. `hold` (send is about to navigate) stops delivery until
/// `ready`; `release` undoes a hold whose navigation did not start.
pub struct Opens {
    state: Mutex<OpensState>,
    send: Mutex<SendFn>,
}

impl Opens {
    pub fn new(send: impl FnMut(&Target) -> Result<bool, String> + Send + 'static) -> Self {
        Opens {
            state: Mutex::new(OpensState {
                queue: VecDeque::new(),
                pending: VecDeque::new(),
                ready: false,
            }),
            send: Mutex::new(Box::new(send)),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, OpensState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn click(&self, tag: &str) -> Option<Target> {
        let target = route(tag)?;
        self.state().queue.push_back(target.clone());
        Some(target)
    }

    pub fn hold(&self) {
        self.state().ready = false;
    }

    pub fn release(&self) {
        self.state().ready = true;
    }

    pub fn ready(&self) {
        self.state().ready = true;
        self.flush();
    }

    pub fn flush(&self) {
        // One flush at a time (upstream's lock); the state lock is not held across `send`, which may call hold().
        let mut send = self.send.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut st = self.state();
            while let Some(t) = st.queue.pop_front() {
                st.pending.push_back(t);
            }
        }
        loop {
            let next = {
                let st = self.state();
                if !st.ready {
                    return;
                }
                match st.pending.front() {
                    Some(t) => t.clone(),
                    None => return,
                }
            };
            match send(&next) {
                Ok(true) => {
                    self.state().pending.pop_front();
                }
                Ok(false) => return,
                Err(e) => {
                    tracing::warn!("toast click not delivered to the page, will retry: {e}");
                    return;
                }
            }
        }
    }
}

// ---- the notifier -----------------------------------------------------------------------------------------------

/// Shows a toast; Err when the notification server did not take it (retried next tick).
pub trait Notifier {
    fn show(&mut self, toast: &Toast) -> Result<(), String>;
}

/// notify-rust on the session bus: "The Situation Room", the frame's icon, a default action that hands the toast's tag
/// to `on_click` (raise the frame and open the subject). At most `MAX_WAITERS` notifications wait for a click at once.
pub struct DesktopNotifier {
    icon: Option<PathBuf>,
    on_click: Arc<dyn Fn(String) + Send + Sync>,
    waiting: Arc<AtomicUsize>,
}

const MAX_WAITERS: usize = 50;

impl DesktopNotifier {
    pub fn new(icon: Option<PathBuf>, on_click: Arc<dyn Fn(String) + Send + Sync>) -> Self {
        DesktopNotifier {
            icon,
            on_click,
            waiting: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl Notifier for DesktopNotifier {
    fn show(&mut self, toast: &Toast) -> Result<(), String> {
        let mut n = notify_rust::Notification::new();
        n.appname(DISPLAY_NAME)
            .summary(&toast.title)
            .body(&toast.body)
            .action("default", "Open");
        if let Some(icon) = &self.icon {
            n.icon(&icon.to_string_lossy());
        }
        let handle = n.show().map_err(|e| e.to_string())?;
        if self.waiting.load(Ordering::SeqCst) >= MAX_WAITERS {
            tracing::warn!(
                "toast {}: {MAX_WAITERS} already wait for a click; this one is shown without one",
                toast.tag
            );
            return Ok(());
        }
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let (tag, on_click, waiting) = (
            toast.tag.clone(),
            self.on_click.clone(),
            self.waiting.clone(),
        );
        let spawned = std::thread::Builder::new()
            .name("frame-toast-click".into())
            .spawn(move || {
                handle.wait_for_action(|action| {
                    if action == "default" {
                        on_click(tag);
                    }
                });
                waiting.fetch_sub(1, Ordering::SeqCst);
            });
        if let Err(e) = spawned {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            tracing::warn!("toast click waiter not started: {e}");
        }
        Ok(())
    }
}

/// One notification, no click (the startup watchdog's and the failure path's).
pub fn notify_once(title: &str, body: &str) {
    let result = notify_rust::Notification::new()
        .appname(DISPLAY_NAME)
        .summary(title)
        .body(body)
        .show();
    if let Err(e) = result {
        tracing::error!("notification not shown: {e}");
    }
}

// ---- the poller -------------------------------------------------------------------------------------------------

/// GET a room's JSON (`/api/state`, `/api/phases`, `/api/notices`); Err when it does not answer as JSON.
pub type Fetch<'a> = dyn Fn(&str) -> Result<Value, String> + Send + Sync + 'a;

/// Every POLL: for each room `rooms_fn` says is up, GET its Desk and phase ledger, toast what is new, record it.
pub struct Poller<N: Notifier> {
    path: PathBuf,
    fresh: bool,
    pub seen: BTreeSet<String>,
    pub baseline: Option<BTreeSet<String>>,
    pub notifier: N,
    pub shown: usize,
    failed: BTreeSet<String>,
}

impl<N: Notifier> Poller<N> {
    pub fn new(state: &Path, notifier: N, named: &str) -> Self {
        let path = state.join("toasted.json");
        let fresh = !path.exists();
        let loaded: BTreeSet<String> = if fresh {
            BTreeSet::new()
        } else {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
                .map(|v| v.into_iter().collect())
                .unwrap_or_default()
        };
        let mut seen: BTreeSet<String> = loaded
            .iter()
            .map(|k| {
                if k.contains('/') {
                    k.clone()
                } else {
                    format!("{named}/{k}")
                }
            })
            .collect();
        if loaded.iter().any(|k| !k.contains('/')) {
            seen.insert(format!("{named}/{SEEDED}"));
        }
        Poller {
            path,
            fresh,
            seen,
            baseline: None,
            notifier,
            shown: 0,
            failed: BTreeSet::new(),
        }
    }

    /// One poll over `rooms` (`{room: origin}`; None when the room list did not answer, and then nothing changes).
    /// -> false for that. A toast's keys become seen only after the notifier takes it.
    pub fn tick(&mut self, rooms: Option<BTreeMap<String, String>>, fetch: &Fetch<'_>) -> bool {
        let Some(rooms) = rooms else {
            return false;
        };
        let first = self.baseline.is_none();
        if first {
            self.baseline = Some(rooms.keys().cloned().collect());
        }
        let multi = rooms.len() > 1;
        let mut delivered = BTreeSet::new();
        for (room_id, origin) in &rooms {
            let base = origin.trim_end_matches('/');
            let list = |path: &str, key: &str| -> Result<Vec<Value>, String> {
                match fetch(&format!("{base}{path}"))? {
                    Value::Object(m) => Ok(m
                        .get(key)
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()),
                    _ => Err("not an object".into()),
                }
            };
            let (desk, passed) = match (list("/api/state", "desk"), list("/api/phases", "passed")) {
                (Ok(d), Ok(p)) => (d, p),
                _ => continue,
            };
            let in_baseline = first && self.baseline.as_ref().is_some_and(|b| b.contains(room_id));
            delivered.extend(self.room(room_id, &desk, &passed, in_baseline, multi));
            let notices = list("/api/notices", "notices");
            delivered.extend(self.notes(room_id, notices, multi));
        }
        if !delivered.is_empty() || first {
            self.seen.extend(delivered);
            if let Err(e) = self.persist() {
                tracing::error!("toasted.json not written: {e}");
            }
        }
        true
    }

    fn persist(&self) -> std::io::Result<()> {
        let tmp = self.path.with_extension("tmp");
        let keys: Vec<&String> = self.seen.iter().collect();
        std::fs::write(&tmp, serde_json::to_string(&keys)?)?;
        std::fs::rename(&tmp, &self.path)
    }

    fn mine(&self, room_id: &str) -> BTreeSet<String> {
        let prefix = format!("{room_id}/");
        self.seen
            .iter()
            .filter_map(|k| k.strip_prefix(&prefix).map(str::to_string))
            .collect()
    }

    fn room(
        &mut self,
        room_id: &str,
        desk: &[Value],
        passed: &[Value],
        baseline: bool,
        multi: bool,
    ) -> BTreeSet<String> {
        let mine = self.mine(room_id);
        let (toasts, silent, late) = if mine.contains(SEEDED) {
            let (t, s) = plan(&mine, desk, passed, baseline, true);
            (t, s, false)
        } else if baseline && self.fresh {
            let (t, mut s) = plan(&mine, desk, passed, true, false);
            s.insert(SEEDED.into());
            (t, s, false)
        } else {
            let (t, s) = plan_late(room_id, &mine, desk, passed);
            (t, s, true)
        };
        let (mut delivered, all_taken) = self.show(room_id, toasts, multi);
        delivered.extend(silent.into_iter().map(|k| format!("{room_id}/{k}")));
        if late && all_taken {
            delivered.insert(format!("{room_id}/{SEEDED}"));
        }
        delivered
    }

    fn notes(
        &mut self,
        room_id: &str,
        notices: Result<Vec<Value>, String>,
        multi: bool,
    ) -> BTreeSet<String> {
        let Ok(notices) = notices else {
            return BTreeSet::new();
        };
        let toasts = plan_notes(&self.mine(room_id), &notices);
        self.show(room_id, toasts, multi).0
    }

    fn show(&mut self, room_id: &str, toasts: Vec<Toast>, multi: bool) -> (BTreeSet<String>, bool) {
        let (mut delivered, mut all_taken) = (BTreeSet::new(), true);
        for t in toasts {
            let mut t = Toast {
                tag: format!("{room_id}/{}", t.tag),
                covers: t.covers.iter().map(|k| format!("{room_id}/{k}")).collect(),
                ..t
            };
            if multi && !t.title.starts_with(&format!("{room_id}: ")) {
                t.title = format!("{room_id}: {}", t.title);
            }
            if let Err(e) = self.notifier.show(&t) {
                if !self.failed.contains(&t.tag) {
                    tracing::error!("toast {} not delivered, will retry: {e}", t.tag);
                }
                self.failed.insert(t.tag);
                all_taken = false;
                continue;
            }
            self.failed.remove(&t.tag);
            delivered.extend(t.covers);
            self.shown += 1;
            tracing::info!("toast {}: {}", t.tag, t.title);
        }
        (delivered, all_taken)
    }
}

#[cfg(test)]
mod tests {
    //! Upstream frame/tests/test_toasts.py, ported 1:1 (Plan, PlanLate, Tick, Subject, Opens, Notes), plus the cold-start
    //! twin. The XML-escaping test has no twin: notify-rust sends plain text, there is no toast XML.
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn ask_n(n: u32, frm: &str, items: u32) -> Value {
        json!({"id": format!("room:{n}"), "from": frm, "file": format!("from_{frm}_to_jake_{n}.md"), "open": items,
               "items": (0..items).map(|i| json!({"tag": format!("A{}", i + 1), "text": format!("do thing {}", i + 1), "state": "open"})).collect::<Vec<_>>()})
    }
    fn ask(n: u32) -> Value {
        ask_n(n, "oc", 1)
    }
    fn phase(n: u32) -> Value {
        json!({"phase": n.to_string(), "by": "oc", "at_et": "2026-09-23 13:01:54 ET"})
    }
    fn set(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }
    fn covered(toasts: &[Toast]) -> BTreeSet<String> {
        toasts.iter().flat_map(|t| t.covers.clone()).collect()
    }
    fn tags(toasts: &[Toast]) -> Vec<String> {
        toasts.iter().map(|t| t.tag.clone()).collect()
    }

    // ---- Plan ----

    #[test]
    fn toasts_first_ever_run_records_what_is_open_and_toasts_nothing() {
        let (toasts, seed) = plan(
            &set(&[]),
            &[ask(1), ask(2)],
            &[phase(1), phase(2)],
            true,
            false,
        );
        assert!(toasts.is_empty());
        assert_eq!(
            seed,
            set(&["desk:room:1", "desk:room:2", "phase:1", "phase:2"])
        );
    }

    #[test]
    fn toasts_a_new_ask_is_one_toast_with_who_how_many_and_the_first_open_item() {
        let (toasts, seed) = plan(
            &set(&["desk:room:1"]),
            &[ask(1), ask_n(2, "cc1", 2)],
            &[],
            false,
            true,
        );
        assert_eq!(toasts.len(), 1);
        assert_eq!(toasts[0].tag, "desk:room:2");
        assert_eq!(toasts[0].title, "cc1 asks · 2 items");
        assert_eq!(toasts[0].body, "do thing 1");
        assert_eq!(
            (toasts[0].covers.clone(), seed),
            (set(&["desk:room:2"]), set(&[]))
        );
    }

    #[test]
    fn toasts_a_seen_ask_never_toasts_again() {
        assert_eq!(
            plan(&set(&["desk:room:1"]), &[ask(1)], &[], false, true),
            (vec![], set(&[]))
        );
    }

    #[test]
    fn toasts_asks_that_arrived_while_closed_are_one_summary_covering_each() {
        let (toasts, _) = plan(
            &set(&["desk:room:1"]),
            &[ask(1), ask_n(2, "oc", 1), ask_n(3, "cc2", 1)],
            &[],
            true,
            true,
        );
        assert_eq!(tags(&toasts), ["desk:summary"]);
        assert_eq!(toasts[0].title, "2 new Desk asks");
        assert!(toasts[0].body.contains("cc2, oc"));
        assert_eq!(covered(&toasts), set(&["desk:room:2", "desk:room:3"]));
    }

    #[test]
    fn toasts_one_ask_that_arrived_while_closed_is_its_own_toast() {
        let (toasts, _) = plan(&set(&[]), &[ask(4)], &[], true, true);
        assert_eq!(tags(&toasts), ["desk:room:4"]);
    }

    #[test]
    fn toasts_a_phase_passing_toasts_once() {
        let seen = set(&["phase:1", "phase:2", "phase:3"]);
        let (toasts, _) = plan(
            &seen,
            &[],
            &[phase(1), phase(2), phase(3), phase(4)],
            false,
            true,
        );
        assert_eq!(
            toasts
                .iter()
                .map(|t| (t.tag.as_str(), t.title.as_str()))
                .collect::<Vec<_>>(),
            [("phase:4", "Phase 4 passed")]
        );
        assert_eq!(toasts[0].body, "Recorded by oc at 2026-09-23 13:01:54 ET");
        let seen: BTreeSet<String> = seen.union(&covered(&toasts)).cloned().collect();
        assert_eq!(
            plan(&seen, &[], &[phase(4)], false, true),
            (vec![], set(&[]))
        );
    }

    #[test]
    fn toasts_an_answered_ask_leaving_the_desk_is_not_an_event() {
        assert_eq!(
            plan(
                &set(&["desk:room:1", "desk:room:2"]),
                &[ask(2)],
                &[],
                false,
                true
            ),
            (vec![], set(&[]))
        );
    }

    // ---- PlanLate ----

    #[test]
    fn toasts_late_up_to_the_cap_each_ask_toasts_and_passed_phases_are_recorded_without_a_toast() {
        let (toasts, silent) = plan_late(
            "kestrel",
            &set(&["desk:room:1"]),
            &[ask(1), ask(2), ask(3), ask(4)],
            &[phase(1), phase(2)],
        );
        assert_eq!(tags(&toasts), ["desk:room:2", "desk:room:3", "desk:room:4"]);
        assert_eq!(silent, set(&["phase:1", "phase:2"]));
    }

    #[test]
    fn toasts_late_more_than_the_cap_is_one_summary_naming_the_room_and_covering_each() {
        let desk: Vec<Value> = (1..5).map(ask).collect();
        let (toasts, _) = plan_late("kestrel", &set(&[]), &desk, &[]);
        assert_eq!(
            toasts
                .iter()
                .map(|t| (t.tag.as_str(), t.title.as_str()))
                .collect::<Vec<_>>(),
            [("desk:summary", "kestrel: 4 waiting")]
        );
        assert_eq!(
            covered(&toasts),
            (1..5).map(|n| format!("desk:room:{n}")).collect()
        );
    }

    // ---- Tick ----

    /// Takes a toast unless its tag is in `fail` (the notification server refusing).
    #[derive(Default, Clone)]
    struct FakeToaster(Rc<RefCell<ToasterLog>>);
    #[derive(Default)]
    struct ToasterLog {
        fail: BTreeSet<String>,
        shown: Vec<String>,
        titles: BTreeMap<String, String>,
    }
    impl Notifier for FakeToaster {
        fn show(&mut self, toast: &Toast) -> Result<(), String> {
            let mut log = self.0.borrow_mut();
            if log.fail.contains(&toast.tag) {
                return Err("injected delivery failure".into());
            }
            log.shown.push(toast.tag.clone());
            log.titles.insert(toast.tag.clone(), toast.title.clone());
            Ok(())
        }
    }

    #[derive(Default)]
    struct Daemon {
        desk: Vec<Value>,
        passed: Vec<Value>,
        notices: Option<Vec<Value>>,
    }

    struct Tick {
        dir: tempfile::TempDir,
        rooms: Option<BTreeMap<String, String>>,
        daemons: BTreeMap<String, Daemon>,
        unanswered: BTreeSet<String>,
    }

    impl Tick {
        fn new() -> Self {
            let mut t = Tick {
                dir: tempfile::tempdir().unwrap(),
                rooms: Some(BTreeMap::new()),
                daemons: BTreeMap::new(),
                unanswered: BTreeSet::new(),
            };
            t.add_room("tsar", 8787, vec![], vec![]);
            t
        }
        fn poller(&self, seen: Option<&[&str]>, named: &str) -> (Poller<FakeToaster>, FakeToaster) {
            if let Some(seen) = seen {
                let mut keys: Vec<&str> = seen.to_vec();
                keys.sort();
                std::fs::write(
                    self.dir.path().join("toasted.json"),
                    serde_json::to_string(&keys).unwrap(),
                )
                .unwrap();
            }
            let toaster = FakeToaster::default();
            (
                Poller::new(self.dir.path(), toaster.clone(), named),
                toaster,
            )
        }
        fn tick(&self, p: &mut Poller<FakeToaster>) -> bool {
            let fetch = |url: &str| -> Result<Value, String> {
                for (room_id, origin) in self.rooms.iter().flatten() {
                    if url.starts_with(origin.trim_end_matches('/')) {
                        if self.unanswered.contains(room_id) {
                            return Err("refused".into());
                        }
                        let d = &self.daemons[room_id];
                        return if url.ends_with("/api/state") {
                            Ok(json!({"desk": d.desk}))
                        } else if url.ends_with("/api/phases") {
                            Ok(json!({"passed": d.passed}))
                        } else {
                            d.notices
                                .as_ref()
                                .map(|n| json!({"notices": n}))
                                .ok_or_else(|| "old daemon".into())
                        };
                    }
                }
                Err("unknown room".into())
            };
            p.tick(self.rooms.clone(), &fetch)
        }
        fn persisted(&self) -> BTreeSet<String> {
            let text = std::fs::read_to_string(self.dir.path().join("toasted.json")).unwrap();
            serde_json::from_str::<Vec<String>>(&text)
                .unwrap()
                .into_iter()
                .collect()
        }
        fn add_room(&mut self, room_id: &str, port: u16, desk: Vec<Value>, passed: Vec<Value>) {
            self.rooms
                .get_or_insert_with(BTreeMap::new)
                .insert(room_id.into(), format!("http://127.0.0.1:{port}/"));
            self.daemons.insert(
                room_id.into(),
                Daemon {
                    desk,
                    passed,
                    notices: Some(vec![]),
                },
            );
        }
    }

    #[test]
    fn toasts_a_failed_delivery_is_not_recorded_and_is_retried_next_tick() {
        let mut t = Tick::new();
        let (mut p, toaster) = t.poller(Some(&["tsar/seeded"]), "tsar");
        t.daemons.get_mut("tsar").unwrap().desk = vec![ask(99)];
        toaster
            .0
            .borrow_mut()
            .fail
            .insert("tsar/desk:room:99".into());
        assert!(t.tick(&mut p));
        assert!(!p.seen.contains("tsar/desk:room:99"));
        assert!(!t.persisted().contains("tsar/desk:room:99"));
        assert_eq!(p.shown, 0);
        toaster.0.borrow_mut().fail.clear();
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["tsar/desk:room:99"]);
        assert!(t.persisted().contains("tsar/desk:room:99"));
    }

    #[test]
    fn toasts_a_failed_summary_leaves_every_ask_it_stood_for_unseen() {
        let mut t = Tick::new();
        let (mut p, toaster) = t.poller(Some(&["tsar/seeded", "tsar/desk:room:1"]), "tsar");
        t.daemons.get_mut("tsar").unwrap().desk = vec![ask(1), ask(2), ask(3)];
        toaster
            .0
            .borrow_mut()
            .fail
            .insert("tsar/desk:summary".into());
        t.tick(&mut p);
        assert!(t
            .persisted()
            .is_disjoint(&set(&["tsar/desk:room:2", "tsar/desk:room:3"])));
        toaster.0.borrow_mut().fail.clear();
        t.tick(&mut p);
        let mut shown = toaster.0.borrow().shown.clone();
        shown.sort();
        assert_eq!(shown, ["tsar/desk:room:2", "tsar/desk:room:3"]);
        assert!(set(&["tsar/desk:room:2", "tsar/desk:room:3"]).is_subset(&t.persisted()));
    }

    #[test]
    fn toasts_first_ever_run_still_seeds_the_baseline_rooms_silently() {
        let mut t = Tick::new();
        let (mut p, toaster) = t.poller(None, "tsar");
        let d = t.daemons.get_mut("tsar").unwrap();
        (d.desk, d.passed) = (vec![ask(1)], vec![phase(1)]);
        t.tick(&mut p);
        assert!(toaster.0.borrow().shown.is_empty());
        assert_eq!(
            t.persisted(),
            set(&["tsar/desk:room:1", "tsar/phase:1", "tsar/seeded"])
        );
    }

    /// The cold-start twin: a first poll with empty state over a busy room seeds everything and toasts nothing, and the
    /// next poll (same rows) is still silent: no toast storm on a fresh install.
    #[test]
    fn toasts_cold_start_twin_seeds_without_a_storm() {
        let mut t = Tick::new();
        t.add_room(
            "kestrel",
            8790,
            (1..=20).map(ask).collect(),
            (1..=9).map(phase).collect(),
        );
        t.daemons.get_mut("tsar").unwrap().desk = (1..=15).map(ask).collect();
        assert!(!t.dir.path().join("toasted.json").exists());
        let (mut p, toaster) = t.poller(None, "tsar");
        assert!(t.tick(&mut p));
        assert!(
            toaster.0.borrow().shown.is_empty(),
            "{:?}",
            toaster.0.borrow().shown
        );
        let persisted = t.persisted();
        assert!(persisted.contains("tsar/seeded") && persisted.contains("kestrel/seeded"));
        assert!(
            persisted.contains("kestrel/desk:room:20") && persisted.contains("kestrel/phase:9")
        );
        t.tick(&mut p);
        assert!(toaster.0.borrow().shown.is_empty());
        // A real new ask after the seed is one toast, not twenty.
        t.daemons.get_mut("kestrel").unwrap().desk.push(ask(21));
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["kestrel/desk:room:21"]);
        // And a restart of the frame (state now on disk) with nothing new toasts nothing.
        let (mut q, again) = t.poller(None, "tsar");
        t.tick(&mut q);
        assert!(again.0.borrow().shown.is_empty());
    }

    #[test]
    fn toasts_a_room_list_that_does_not_answer_changes_nothing_and_keeps_the_baseline_open() {
        let mut t = Tick::new();
        let (mut p, _) = t.poller(Some(&["tsar/seeded"]), "tsar");
        let rooms = t.rooms.take();
        assert!(!t.tick(&mut p));
        assert_eq!(
            (t.persisted(), p.baseline.clone()),
            (set(&["tsar/seeded"]), None)
        );
        t.rooms = rooms;
        assert!(t.tick(&mut p));
        assert_eq!(p.baseline, Some(set(&["tsar"])));
    }

    #[test]
    fn toasts_a_room_that_does_not_answer_its_own_gets_is_skipped_untouched() {
        let mut t = Tick::new();
        let (mut p, toaster) = t.poller(Some(&["tsar/seeded"]), "tsar");
        t.daemons.get_mut("tsar").unwrap().desk = vec![ask(1)];
        t.unanswered.insert("tsar".into());
        assert!(t.tick(&mut p));
        assert!(toaster.0.borrow().shown.is_empty());
        assert_eq!(t.persisted(), set(&["tsar/seeded"]));
    }

    #[test]
    fn toasts_the_same_ask_id_in_two_rooms_toasts_twice_under_each_rooms_keys_and_title() {
        let mut t = Tick::new();
        t.add_room("kestrel", 8790, vec![ask(5)], vec![]);
        t.daemons.get_mut("tsar").unwrap().desk = vec![ask(5)];
        let (mut p, toaster) = t.poller(Some(&["tsar/seeded", "kestrel/seeded"]), "tsar");
        t.tick(&mut p);
        let mut shown = toaster.0.borrow().shown.clone();
        shown.sort();
        assert_eq!(shown, ["kestrel/desk:room:5", "tsar/desk:room:5"]);
        assert_eq!(
            toaster.0.borrow().titles["kestrel/desk:room:5"],
            "kestrel: oc asks · 1 item"
        );
        assert_eq!(
            toaster.0.borrow().titles["tsar/desk:room:5"],
            "tsar: oc asks · 1 item"
        );
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown.len(), 2);
    }

    #[test]
    fn toasts_a_down_room_is_skipped_and_does_not_toast_again_when_it_returns() {
        let mut t = Tick::new();
        t.add_room("kestrel", 8790, vec![ask(7)], vec![]);
        let (mut p, toaster) = t.poller(Some(&["tsar/seeded", "kestrel/seeded"]), "tsar");
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["kestrel/desk:room:7"]);
        let gone = t.rooms.as_mut().unwrap().remove("kestrel").unwrap();
        t.tick(&mut p);
        t.rooms.as_mut().unwrap().insert("kestrel".into(), gone);
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["kestrel/desk:room:7"]);
    }

    #[test]
    fn toasts_a_room_first_seen_after_the_baseline_toasts_its_asks_and_records_its_phases_silently()
    {
        let mut t = Tick::new();
        t.daemons.get_mut("tsar").unwrap().desk = vec![ask(1)];
        let (mut p, toaster) = t.poller(None, "tsar");
        t.tick(&mut p);
        assert!(toaster.0.borrow().shown.is_empty());
        t.add_room("kestrel", 8790, vec![ask(1), ask(2)], vec![phase(1)]);
        t.tick(&mut p);
        assert_eq!(
            toaster.0.borrow().shown,
            ["kestrel/desk:room:1", "kestrel/desk:room:2"]
        );
        assert!(set(&["kestrel/phase:1", "kestrel/seeded"]).is_subset(&t.persisted()));
    }

    #[test]
    fn toasts_a_late_room_with_more_than_the_cap_is_one_summary() {
        let mut t = Tick::new();
        let (mut p, toaster) = t.poller(None, "tsar");
        t.tick(&mut p);
        t.add_room("kestrel", 8790, (1..5).map(ask).collect(), vec![]);
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["kestrel/desk:summary"]);
        assert_eq!(
            toaster.0.borrow().titles["kestrel/desk:summary"],
            "kestrel: 4 waiting"
        );
    }

    #[test]
    fn toasts_a_baseline_room_whose_fetch_failed_is_never_seeded_silently_later() {
        let mut t = Tick::new();
        t.daemons.get_mut("tsar").unwrap().desk = vec![ask(1)];
        t.unanswered.insert("tsar".into());
        let (mut p, toaster) = t.poller(None, "tsar");
        t.tick(&mut p);
        assert!(t.persisted().is_empty());
        t.unanswered.clear();
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["tsar/desk:room:1"]);
    }

    #[test]
    fn toasts_the_baseline_is_not_re_established_for_a_room_that_comes_up_after_an_empty_first_list(
    ) {
        let mut t = Tick::new();
        t.rooms = Some(BTreeMap::new());
        t.daemons.clear();
        let (mut p, toaster) = t.poller(None, "tsar");
        assert!(t.tick(&mut p));
        t.add_room("tsar", 8787, vec![ask(3)], vec![]);
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["tsar/desk:room:3"]);
    }

    #[test]
    fn toasts_a_late_rooms_failed_toast_leaves_it_unmarked_and_retryable() {
        let mut t = Tick::new();
        let (mut p, toaster) = t.poller(None, "tsar");
        t.tick(&mut p);
        t.add_room("kestrel", 8790, vec![ask(1)], vec![]);
        toaster
            .0
            .borrow_mut()
            .fail
            .insert("kestrel/desk:room:1".into());
        t.tick(&mut p);
        assert!(t
            .persisted()
            .is_disjoint(&set(&["kestrel/seeded", "kestrel/desk:room:1"])));
        toaster.0.borrow_mut().fail.clear();
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["kestrel/desk:room:1"]);
        assert!(set(&["kestrel/seeded", "kestrel/desk:room:1"]).is_subset(&t.persisted()));
    }

    #[test]
    fn toasts_keys_from_before_rooms_became_the_named_rooms_and_mark_it() {
        let t = Tick::new();
        let (p, _) = t.poller(
            Some(&["desk:room:1", "phase:2", "kestrel/desk:room:9"]),
            "tsar",
        );
        assert_eq!(
            p.seen,
            set(&[
                "tsar/desk:room:1",
                "tsar/phase:2",
                "tsar/seeded",
                "kestrel/desk:room:9"
            ])
        );
        let (q, _) = t.poller(Some(&["desk:room:1"]), "kestrel");
        assert_eq!(q.seen, set(&["kestrel/desk:room:1", "kestrel/seeded"]));
        let (r, _) = t.poller(Some(&["tsar/desk:room:1"]), "tsar");
        assert_eq!(r.seen, set(&["tsar/desk:room:1"]));
    }

    // ---- Subject ----

    fn target(room: Option<&str>, kind: &'static str, ident: Ident) -> Target {
        Target {
            room: room.map(str::to_string),
            kind,
            ident,
        }
    }

    #[test]
    fn toasts_a_tag_names_its_subject() {
        assert_eq!(subject("phase:7"), Some(("phase", Ident::Phase(7))));
        assert_eq!(subject("desk:summary"), Some(("desk", Ident::Summary)));
        assert_eq!(
            subject("desk:room:123"),
            Some(("desk", Ident::Ask("room:123".into())))
        );
    }

    #[test]
    fn toasts_every_tag_the_plan_makes_has_a_subject() {
        let (toasts, _) = plan(&set(&[]), &[ask(4)], &[phase(2)], false, true);
        let subjects: Vec<_> = toasts.iter().map(|t| subject(&t.tag)).collect();
        assert_eq!(
            subjects,
            [
                Some(("phase", Ident::Phase(2))),
                Some(("desk", Ident::Ask("room:4".into())))
            ]
        );
        let (summary, _) = plan(&set(&[]), &[ask(1), ask(2)], &[], true, true);
        assert_eq!(subject(&summary[0].tag), Some(("desk", Ident::Summary)));
    }

    #[test]
    fn toasts_anything_else_has_no_subject() {
        for tag in [
            "",
            "chair:cc1",
            "phase:",
            "phase:x",
            "phase:1:2",
            "desk:",
            "board:row",
        ] {
            assert_eq!(subject(tag), None, "{tag}");
        }
    }

    #[test]
    fn toasts_a_room_keyed_tag_routes_to_its_room() {
        assert_eq!(
            route("kestrel/desk:room:5"),
            Some(target(Some("kestrel"), "desk", Ident::Ask("room:5".into())))
        );
        assert_eq!(
            route("tsar/phase:3"),
            Some(target(Some("tsar"), "phase", Ident::Phase(3)))
        );
        assert_eq!(
            route("kestrel/desk:summary"),
            Some(target(Some("kestrel"), "desk", Ident::Summary))
        );
        assert_eq!(
            route("phase:7"),
            Some(target(None, "phase", Ident::Phase(7)))
        );
        for tag in ["", "tsar/", "tsar/chair:cc1", "tsar/phase:x", "chair:cc1"] {
            assert_eq!(route(tag), None, "{tag}");
        }
    }

    #[test]
    fn toasts_a_tag_splits_on_the_first_slash() {
        assert_eq!(split_tag("a_b1/desk:room:2"), (Some("a_b1"), "desk:room:2"));
        assert_eq!(split_tag("desk:room:2"), (None, "desk:room:2"));
    }

    #[test]
    fn toasts_every_tag_the_poller_makes_has_a_room_and_a_subject() {
        let mut t = Tick::new();
        t.rooms = Some(BTreeMap::new());
        t.daemons.clear();
        t.add_room("kestrel", 8790, vec![ask(4)], vec![]);
        let (mut p, toaster) = t.poller(Some(&[]), "tsar");
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["kestrel/desk:room:4"]);
        assert_eq!(
            route("kestrel/desk:room:4"),
            Some(target(Some("kestrel"), "desk", Ident::Ask("room:4".into())))
        );
    }

    // ---- Opens ----

    type Sent = Arc<Mutex<Vec<Target>>>;

    fn opens(ok: Arc<Mutex<bool>>) -> (Arc<Opens>, Sent) {
        let sent: Sent = Arc::default();
        let s = sent.clone();
        (
            Arc::new(Opens::new(move |t| {
                s.lock().unwrap().push(t.clone());
                Ok(*ok.lock().unwrap())
            })),
            sent,
        )
    }

    #[test]
    fn toasts_a_click_before_the_page_is_ready_waits_and_is_delivered_after_load() {
        let (o, sent) = opens(Arc::new(Mutex::new(true)));
        assert_eq!(
            o.click("tsar/phase:3"),
            Some(target(Some("tsar"), "phase", Ident::Phase(3)))
        );
        o.flush();
        assert!(sent.lock().unwrap().is_empty());
        o.ready();
        assert_eq!(
            *sent.lock().unwrap(),
            [target(Some("tsar"), "phase", Ident::Phase(3))]
        );
    }

    #[test]
    fn toasts_clicks_after_load_are_delivered_in_order_once() {
        let (o, sent) = opens(Arc::new(Mutex::new(true)));
        o.ready();
        o.click("tsar/desk:room:1");
        o.click("kestrel/desk:summary");
        o.flush();
        o.flush();
        assert_eq!(
            *sent.lock().unwrap(),
            [
                target(Some("tsar"), "desk", Ident::Ask("room:1".into())),
                target(Some("kestrel"), "desk", Ident::Summary)
            ]
        );
    }

    #[test]
    fn toasts_a_click_the_page_did_not_take_stays_pending_for_the_next_flush() {
        let ok = Arc::new(Mutex::new(true));
        let (o, sent) = opens(ok.clone());
        o.ready();
        *ok.lock().unwrap() = false;
        o.click("tsar/phase:3");
        o.flush();
        *ok.lock().unwrap() = true;
        o.flush();
        assert_eq!(
            *sent.lock().unwrap(),
            vec![target(Some("tsar"), "phase", Ident::Phase(3)); 2]
        );
    }

    #[test]
    fn toasts_a_send_that_errs_keeps_the_click() {
        let calls: Sent = Arc::default();
        let c = calls.clone();
        let o = Opens::new(move |t| {
            c.lock().unwrap().push(t.clone());
            Err("mid-navigation".into())
        });
        o.ready();
        o.click("tsar/phase:3");
        o.flush();
        o.flush();
        assert_eq!(
            *calls.lock().unwrap(),
            vec![target(Some("tsar"), "phase", Ident::Phase(3)); 2]
        );
    }

    #[test]
    fn toasts_a_tag_with_no_subject_is_ignored() {
        let (o, sent) = opens(Arc::new(Mutex::new(true)));
        o.ready();
        assert_eq!(o.click("chair:cc1"), None);
        o.flush();
        assert!(sent.lock().unwrap().is_empty());
    }

    #[test]
    fn toasts_a_hold_for_a_navigation_stops_every_flush_until_the_target_loads_then_delivers_once()
    {
        let sent: Sent = Arc::default();
        let navigations = Arc::new(Mutex::new(0));
        let slot: Arc<Mutex<Option<std::sync::Weak<Opens>>>> = Arc::default();
        let (s, n, sl) = (sent.clone(), navigations.clone(), slot.clone());
        let o = Arc::new(Opens::new(move |t| {
            s.lock().unwrap().push(t.clone());
            let mut n = n.lock().unwrap();
            if *n == 0 {
                *n += 1;
                if let Some(o) = sl
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(std::sync::Weak::upgrade)
                {
                    o.hold();
                }
                return Ok(false);
            }
            Ok(true)
        }));
        *slot.lock().unwrap() = Some(Arc::downgrade(&o));
        o.ready();
        o.click("kestrel/desk:room:5");
        o.flush();
        o.flush();
        o.flush();
        let one = target(Some("kestrel"), "desk", Ident::Ask("room:5".into()));
        assert_eq!(*sent.lock().unwrap(), std::slice::from_ref(&one));
        o.ready();
        assert_eq!(*sent.lock().unwrap(), [one.clone(), one]);
        o.flush();
        assert_eq!(sent.lock().unwrap().len(), 2);
    }

    #[test]
    fn toasts_a_release_after_a_navigation_that_did_not_start_lets_the_queue_flow_again() {
        let (o, sent) = opens(Arc::new(Mutex::new(true)));
        o.ready();
        o.hold();
        o.click("tsar/phase:1");
        o.flush();
        assert!(sent.lock().unwrap().is_empty());
        o.release();
        o.flush();
        assert_eq!(
            *sent.lock().unwrap(),
            [target(Some("tsar"), "phase", Ident::Phase(1))]
        );
    }

    // ---- Notes ----

    fn note(n: u32, body: &str) -> Value {
        json!({"id": format!("room:{n}"), "seq": n, "from": "orch", "body": body})
    }

    #[test]
    fn toasts_a_new_note_is_one_toast_titled_by_sender_with_a_capped_preview() {
        let toasts = plan_notes(&set(&[]), &[note(5, &"x".repeat(500))]);
        assert_eq!(toasts.len(), 1);
        let toast = &toasts[0];
        assert_eq!(
            (
                toast.tag.as_str(),
                toast.group.as_str(),
                toast.title.as_str()
            ),
            ("note:room:5", "note", "orch says")
        );
        assert_eq!(toast.body.chars().count(), NOTE_MAX);
        assert_eq!(toast.covers, set(&["note:room:5"]));
    }

    #[test]
    fn toasts_a_seen_note_never_toasts_again() {
        assert!(plan_notes(&set(&["note:room:5"]), &[note(5, "hello")]).is_empty());
    }

    #[test]
    fn toasts_a_note_has_no_click_subject() {
        assert_eq!(route("tsar/note:room:5"), None);
    }

    #[test]
    fn toasts_a_note_toasts_once_under_its_room_key_even_on_a_first_ever_run() {
        let mut t = Tick::new();
        t.daemons.get_mut("tsar").unwrap().notices = Some(vec![note(5, "hello")]);
        let (mut p, toaster) = t.poller(None, "tsar");
        t.tick(&mut p);
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["tsar/note:room:5"]);
        assert!(t.persisted().contains("tsar/note:room:5"));
    }

    #[test]
    fn toasts_a_failed_note_toast_is_retried_next_tick() {
        let mut t = Tick::new();
        t.daemons.get_mut("tsar").unwrap().notices = Some(vec![note(5, "hello")]);
        let (mut p, toaster) = t.poller(None, "tsar");
        toaster
            .0
            .borrow_mut()
            .fail
            .insert("tsar/note:room:5".into());
        t.tick(&mut p);
        assert!(toaster.0.borrow().shown.is_empty());
        toaster.0.borrow_mut().fail.clear();
        t.tick(&mut p);
        assert_eq!(toaster.0.borrow().shown, ["tsar/note:room:5"]);
    }

    #[test]
    fn toasts_a_daemon_without_the_route_changes_nothing() {
        let mut t = Tick::new();
        t.daemons.get_mut("tsar").unwrap().notices = None;
        let (mut p, toaster) = t.poller(None, "tsar");
        t.tick(&mut p);
        assert!(toaster.0.borrow().shown.is_empty());
    }
}
