//! `popout`: where a frame window may open, and the table of open pop-outs (upstream `frame/host.py` `popout_target`,
//! `Frame.allowed`/`titled`/`room_origins`/`rooms_up`/`room_of`/`popout`, `MAX_POPOUTS`).
//!
//! The rule is upstream's: a frame window opens only on the start page's origin, the Steward's, or a registered room's
//! (scheme, host and port all equal, http(s), no credentials). This list says where a window may open, never who may
//! write to the machine: that is the switchboard's own check (frame pid + Origin, `room/peer.py`).
//!
//! Two lists are kept. `live` (fail closed: empty when /api/rooms does not answer) decides a pop-out and a title, as
//! upstream's did. `known` (every room origin seen this session) decides only whether a window may stay on a page it
//! navigates to, so a switchboard restart never throws a room page the window already shows out to the browser.
//!
//! The IPC grant follows `known` too, because Tauri cannot remove a capability once added: `capability_for` makes one per
//! exact `http://127.0.0.1:<port>`, never a wildcard. It grants only `popout` and `set_title`, and both re-check `live`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde_json::Value;
use tauri::Url;

use crate::home;

pub const MAX_POPOUTS: usize = 12;
/// How long the registered-room origins are reused before /api/rooms is asked again.
pub const ROOMS_TTL: Duration = Duration::from_secs(5);
pub const MAIN: &str = "main";
pub const POPOUT_PREFIX: &str = "popout-";
/// The windows the IPC capabilities name: the main window and every pop-out.
pub const WINDOWS: [&str; 2] = [MAIN, "popout-*"];
/// The two custom commands, as Tauri's generated permissions spell them.
pub const PERMISSIONS: [&str; 2] = ["allow-popout", "allow-set-title"];

/// `url` if a pop-out may open it: `room_url`'s origin or one of the exact origins in `also`, http(s), no credentials.
pub fn popout_target(room_url: &str, url: &str, also: &[String]) -> Option<String> {
    let b = Url::parse(url).ok()?;
    let mine = home::origin_triple(url)?;
    let same = std::iter::once(room_url)
        .chain(also.iter().map(String::as_str))
        .any(|a| home::origin_triple(a).as_ref() == Some(&mine));
    let http = matches!(b.scheme(), "http" | "https");
    let creds = !b.username().is_empty() || b.password().is_some_and(|p| !p.is_empty());
    (same && http && !creds).then(|| url.to_string())
}

/// The loopback port of an exact room origin (`http://127.0.0.1:<port>/`), or None. The only shape an IPC grant takes.
pub fn loopback_port(origin: &str) -> Option<u16> {
    let u = Url::parse(origin).ok()?;
    (u.scheme() == "http"
        && u.host_str() == Some("127.0.0.1")
        && u.username().is_empty()
        && u.password().is_none()
        && u.path() == "/"
        && u.query().is_none()
        && u.fragment().is_none())
    .then(|| u.port())
    .flatten()
}

/// (identifier, remote URL pattern) of the runtime capability for one room port. Exact host and port; only the path is open.
pub fn capability_for(port: u16) -> (String, String) {
    (format!("room-{port}"), format!("http://127.0.0.1:{port}/*"))
}

/// What the origins are, at one moment.
#[derive(Debug, Default)]
pub struct Origins {
    /// The window's start page (upstream `Frame.url`).
    pub home: String,
    /// The switchboard's origin (upstream `Frame.steward`): a valid page, never titled. Empty under a test frame.
    pub steward: Vec<String>,
    /// The last /api/rooms rows; None while it does not answer.
    rows: Option<Vec<Value>>,
    /// Every registered room's origin plus the builtin Steward's while up (fail closed: empty without an answer).
    live: Vec<String>,
    read_at: Option<Instant>,
    /// Every origin ever live this session (navigation and IPC grants).
    known: BTreeSet<String>,
}

impl Origins {
    pub fn new(home: &str, steward: Vec<String>) -> Self {
        let mut known: BTreeSet<String> = steward.iter().cloned().collect();
        if let Some(origin) = origin_of(home) {
            known.insert(origin);
        }
        Origins {
            home: home.to_string(),
            steward,
            known,
            ..Default::default()
        }
    }

    /// True when the cached list is older than ROOMS_TTL (or was never read).
    pub fn stale(&self, now: Instant) -> bool {
        self.read_at
            .is_none_or(|at| now.duration_since(at) >= ROOMS_TTL)
    }

    /// Take one read: the /api/rooms rows (None: no answer) and the builtin Steward's origin while it is up.
    /// -> the origins that are new to `known` (their IPC grant is still to be added).
    pub fn set_read(
        &mut self,
        rows: Option<Vec<Value>>,
        builtin: Vec<String>,
        now: Instant,
    ) -> Vec<String> {
        self.live = rows
            .iter()
            .flatten()
            .filter_map(home::room_origin)
            .chain(builtin)
            .collect();
        self.rows = rows;
        self.read_at = Some(now);
        let fresh: Vec<String> = self
            .live
            .iter()
            .filter(|o| !self.known.contains(*o))
            .cloned()
            .collect();
        self.known.extend(fresh.iter().cloned());
        fresh
    }

    /// Every origin a grant was ever due for, the start page's and the Steward's included.
    pub fn known(&self) -> impl Iterator<Item = &String> {
        self.known.iter()
    }

    /// `url` if it may be a frame window: the start page's, the Steward's or a live room's origin.
    pub fn allowed(&self, url: &str) -> Option<String> {
        let also: Vec<String> = self.steward.iter().chain(&self.live).cloned().collect();
        popout_target(&self.home, url, &also)
    }

    /// True if a window showing `url` keeps its page title: allowed, and never the Steward's own page.
    pub fn titled(&self, url: &str) -> bool {
        if self.allowed(url).is_none() {
            return false;
        }
        self.steward
            .first()
            .is_none_or(|s| popout_target(s, url, &[]).is_none())
    }

    /// `{room_id: origin}` of the rooms the switchboard reports up and error free; None while the list does not answer.
    pub fn rooms_up(&self) -> Option<BTreeMap<String, String>> {
        let rows = self.rows.as_ref()?;
        Some(
            rows.iter()
                .filter(|r| {
                    r.get("up") == Some(&Value::Bool(true))
                        && r.get("error").is_none_or(Value::is_null)
                })
                .filter_map(|r| Some((r.get("id")?.as_str()?.to_string(), home::room_origin(r)?)))
                .collect(),
        )
    }

    /// The registered room whose origin `url` is on, else None.
    pub fn room_of(&self, url: &str) -> Option<String> {
        let rows = home::rows_by_id(self.rows.as_deref().unwrap_or_default());
        home::registered_room(Some(url), &rows)
    }

    /// The registry as `{id: row}`, as last read.
    pub fn rows_by_id(&self) -> serde_json::Map<String, Value> {
        home::rows_by_id(self.rows.as_deref().unwrap_or_default())
    }

    /// Where a navigation in a frame window goes (`on_navigation`).
    pub fn navigation(&self, url: &str) -> Nav {
        navigation(url, &self.known)
    }
}

/// `http://127.0.0.1:<port>/` for a URL's origin, when it is one.
pub fn origin_of(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    let host = u.host_str()?;
    Some(format!(
        "{}://{}:{}/",
        u.scheme(),
        host,
        u.port_or_known_default()?
    ))
}

/// A navigation's fate.
#[derive(Debug, PartialEq, Eq)]
pub enum Nav {
    /// The window (or its frame) may load it.
    Stay,
    /// Not a frame page: open it in the default browser, from Rust, and keep the window where it is.
    External,
    /// Neither: refused (a file, script, data URL, or one carrying credentials).
    Refuse,
}

/// The pure navigation rule over the origins ever known. WebKitGTK asks it for every frame, so the room's own iframes
/// (the terminal on `localhost:<room port>`, the Steward's Projects page) must stay too.
pub fn navigation(url: &str, known: &BTreeSet<String>) -> Nav {
    if matches!(url, "about:blank" | "about:srcdoc") {
        return Nav::Stay;
    }
    let Ok(u) = Url::parse(url) else {
        return Nav::Refuse;
    };
    // The bundled waiting page (Tauri's own app origin on Linux).
    if u.scheme() == "tauri" && u.host_str() == Some("localhost") {
        return Nav::Stay;
    }
    if !matches!(u.scheme(), "http" | "https") || !u.username().is_empty() || u.password().is_some()
    {
        return Nav::Refuse;
    }
    let host = u.host_str().unwrap_or_default();
    let loopback = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
    let port = u.port_or_known_default();
    let known_port = known
        .iter()
        .filter_map(|o| Url::parse(o).ok())
        .any(|o| o.port_or_known_default() == port && o.scheme() == u.scheme());
    if u.scheme() == "http" && loopback && known_port {
        Nav::Stay
    } else {
        Nav::External
    }
}

/// What `popout(url)` does.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// Not an allowed origin, or MAX_POPOUTS already open, or quitting: nothing opens.
    Refused(String),
    /// The start page itself: the main window comes forward.
    RaiseMain,
    /// Already open: bring that window forward.
    Focus(String),
    /// Open a new window with this label on the target.
    Open { label: String, target: String },
}

/// The open pop-outs, target url -> window label.
#[derive(Debug, Default)]
pub struct Table {
    open: BTreeMap<String, String>,
    next: u64,
    pub quitting: bool,
}

impl Table {
    /// Decide a pop-out of `url`; on `Open` the window is counted at once, so a burst can never pass MAX_POPOUTS.
    pub fn decide(&mut self, origins: &Origins, url: &str) -> Decision {
        let Some(target) = origins.allowed(url) else {
            return Decision::Refused(format!(
                "pop-out refused, not the room's or the Steward's origin: {url:?}"
            ));
        };
        if target == origins.home {
            return Decision::RaiseMain;
        }
        if self.quitting {
            return Decision::Refused("quitting".into());
        }
        if let Some(label) = self.open.get(&target) {
            return Decision::Focus(label.clone());
        }
        if self.open.len() >= MAX_POPOUTS {
            return Decision::Refused(format!(
                "pop-out refused, {MAX_POPOUTS} already open: {target}"
            ));
        }
        self.next += 1;
        let label = format!("{POPOUT_PREFIX}{}", self.next);
        self.open.insert(target.clone(), label.clone());
        Decision::Open { label, target }
    }

    /// A pop-out window closed (or failed to build): forget it.
    pub fn forget(&mut self, label: &str) {
        self.open.retain(|_, l| l != label);
    }

    pub fn labels(&self) -> Vec<String> {
        self.open.values().cloned().collect()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.open.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ROOM: &str = "http://127.0.0.1:8787/";
    const STEWARD: &str = "http://127.0.0.1:8780/";

    #[test]
    fn popout_only_the_rooms_own_origin() {
        for url in [
            "http://127.0.0.1:8787/web/chair.html?chair=cc6",
            "http://127.0.0.1:8787/",
            "http://127.0.0.1:8787/web/board.html#x",
        ] {
            assert_eq!(popout_target(ROOM, url, &[]).as_deref(), Some(url), "{url}");
        }
        for url in [
            "https://example.com/",
            "http://127.0.0.1:8788/web/chair.html",
            "https://127.0.0.1:8787/",
            "http://localhost:8787/",
            "http://user:pw@127.0.0.1:8787/",
            "file:///C:/x.html",
            "file:///home/x.html",
            "javascript:alert(1)",
            "http://127.0.0.1:99999999/",
            "",
        ] {
            assert_eq!(popout_target(ROOM, url, &[]), None, "{url}");
        }
    }

    #[test]
    fn popout_the_steward_origin_opens_only_when_named_and_exactly() {
        let also = vec![STEWARD.to_string()];
        assert_eq!(
            popout_target(ROOM, STEWARD, &also).as_deref(),
            Some(STEWARD)
        );
        assert!(popout_target(ROOM, "http://127.0.0.1:8787/web/board.html", &also).is_some());
        assert_eq!(popout_target(ROOM, STEWARD, &[]), None);
        for url in [
            "http://127.0.0.1:8781/",
            "https://127.0.0.1:8780/",
            "http://localhost:8780/",
            "http://u:p@127.0.0.1:8780/",
            "file:///C:/x.html",
            "javascript:alert(1)",
            "http://127.0.0.1:99999999/",
            "",
        ] {
            assert_eq!(popout_target(ROOM, url, &also), None, "{url}");
        }
    }

    /// The origin allow/refuse table, through the frame's own lists (registered rooms off /api/rooms).
    #[test]
    fn popout_origin_table_through_the_registered_rooms() {
        let mut o = Origins::new(STEWARD, vec![STEWARD.into()]);
        o.set_read(
            Some(vec![json!({"id": "kestrel", "port": 8790, "up": true})]),
            vec![],
            Instant::now(),
        );
        let page = "http://127.0.0.1:8790/web/chair.html?chair=oc";
        assert_eq!(o.allowed(page).as_deref(), Some(page));
        assert!(o.titled(page));
        assert_eq!(o.allowed(STEWARD).as_deref(), Some(STEWARD));
        assert!(!o.titled(STEWARD), "layout finds room windows by title");
        for (url, ok) in [
            ("http://127.0.0.1:8791/", false),
            ("http://localhost:8790/", false),
            ("https://127.0.0.1:8790/", false),
            ("file:///tmp/x.html", false),
            ("http://127.0.0.1:8790/", true),
            ("http://127.0.0.1:8780/console", true),
        ] {
            assert_eq!(o.allowed(url).is_some(), ok, "{url}");
        }
    }

    #[test]
    fn popout_no_answer_from_the_list_refuses_every_room() {
        let mut o = Origins::new(STEWARD, vec![STEWARD.into()]);
        let now = Instant::now();
        assert!(o.stale(now));
        o.set_read(Some(vec![json!({"id": "a", "port": 8790})]), vec![], now);
        assert!(o.allowed("http://127.0.0.1:8790/").is_some());
        assert!(!o.stale(now));
        assert!(o.stale(now + ROOMS_TTL));
        o.set_read(None, vec![], now);
        assert!(o.allowed("http://127.0.0.1:8790/").is_none(), "fail closed");
        assert_eq!(o.rooms_up(), None);
        // ... but a page the window already shows may stay.
        assert_eq!(o.navigation("http://127.0.0.1:8790/"), Nav::Stay);
    }

    #[test]
    fn popout_the_builtin_steward_is_allowed_while_reported() {
        let mut o = Origins::new(STEWARD, vec![STEWARD.into()]);
        o.set_read(
            Some(vec![]),
            vec!["http://127.0.0.1:8781/".into()],
            Instant::now(),
        );
        assert!(o.allowed("http://127.0.0.1:8781/").is_some());
        o.set_read(Some(vec![]), vec![], Instant::now());
        assert!(o.allowed("http://127.0.0.1:8781/").is_none());
    }

    #[test]
    fn popout_rooms_up_lists_only_up_and_error_free_rows() {
        let mut o = Origins::new(STEWARD, vec![]);
        o.set_read(
            Some(vec![
                json!({"id": "tsar", "port": 8787, "up": true, "error": null}),
                json!({"id": "down", "port": 8788, "up": false}),
                json!({"id": "bad", "port": 8789, "up": true, "error": "boom"}),
                json!({"id": "truthy", "port": 8790, "up": 1}),
                json!({"port": 8791, "up": true}),
            ]),
            vec![],
            Instant::now(),
        );
        let up = o.rooms_up().unwrap();
        assert_eq!(
            up.into_iter().collect::<Vec<_>>(),
            [("tsar".to_string(), "http://127.0.0.1:8787/".to_string())]
        );
        assert_eq!(
            o.room_of("http://127.0.0.1:8788/x").as_deref(),
            Some("down")
        );
        assert_eq!(o.room_of("http://127.0.0.1:9/"), None);
    }

    fn origins() -> Origins {
        let mut o = Origins::new(ROOM, vec![STEWARD.into()]);
        o.set_read(
            Some(vec![json!({"id": "tsar", "port": 8787})]),
            vec![],
            Instant::now(),
        );
        o
    }

    #[test]
    fn popout_the_thirteenth_is_refused_and_nothing_opens() {
        let o = origins();
        let mut t = Table::default();
        for n in 1..=MAX_POPOUTS {
            let d = t.decide(
                &o,
                &format!("http://127.0.0.1:8787/web/chair.html?chair=c{n}"),
            );
            assert!(matches!(d, Decision::Open { .. }), "{n}: {d:?}");
        }
        let d = t.decide(&o, "http://127.0.0.1:8787/web/chair.html?chair=c13");
        assert!(
            matches!(d, Decision::Refused(ref why) if why.contains("12 already open")),
            "{d:?}"
        );
        assert_eq!(t.len(), MAX_POPOUTS);
        // An open one still comes forward, and closing one makes room.
        let d = t.decide(&o, "http://127.0.0.1:8787/web/chair.html?chair=c1");
        assert_eq!(d, Decision::Focus("popout-1".into()));
        t.forget("popout-1");
        assert!(matches!(
            t.decide(&o, "http://127.0.0.1:8787/web/chair.html?chair=c13"),
            Decision::Open { ref label, .. } if label == "popout-13"
        ));
    }

    #[test]
    fn popout_a_file_or_other_port_url_is_never_opened_as_a_frame() {
        let o = origins();
        let mut t = Table::default();
        for url in [
            "file:///etc/passwd",
            "file:///home/x.html",
            "http://127.0.0.1:8788/",
            "http://127.0.0.1:22/",
            "https://example.com/",
            "javascript:alert(1)",
            "data:text/html,hi",
            "http://localhost:8787/",
        ] {
            assert!(matches!(t.decide(&o, url), Decision::Refused(_)), "{url}");
        }
        assert_eq!(t.len(), 0);
    }

    #[test]
    fn popout_the_start_page_raises_the_main_window_and_quitting_opens_nothing() {
        let o = origins();
        let mut t = Table::default();
        assert_eq!(t.decide(&o, ROOM), Decision::RaiseMain);
        t.quitting = true;
        assert!(matches!(
            t.decide(&o, "http://127.0.0.1:8787/web/x.html"),
            Decision::Refused(_)
        ));
    }

    #[test]
    fn popout_navigation_keeps_windows_on_known_loopback_ports() {
        let o = origins();
        for (url, want) in [
            ("http://127.0.0.1:8787/web/chair.html", Nav::Stay),
            ("http://localhost:8787/terminal", Nav::Stay),
            ("http://127.0.0.1:8780/console", Nav::Stay),
            ("tauri://localhost/waiting.html", Nav::Stay),
            ("about:blank", Nav::Stay),
            ("http://127.0.0.1:8788/", Nav::External),
            ("https://github.com/x", Nav::External),
            ("https://127.0.0.1:8787/", Nav::External),
            ("file:///etc/passwd", Nav::Refuse),
            ("javascript:alert(1)", Nav::Refuse),
            ("data:text/html,x", Nav::Refuse),
            ("http://u:p@127.0.0.1:8787/", Nav::Refuse),
            ("not a url", Nav::Refuse),
        ] {
            assert_eq!(o.navigation(url), want, "{url}");
        }
    }

    #[test]
    fn popout_grants_are_exact_loopback_ports_never_a_wildcard() {
        assert_eq!(loopback_port("http://127.0.0.1:8787/"), Some(8787));
        for bad in [
            "http://127.0.0.1/",
            "http://localhost:8787/",
            "https://127.0.0.1:8787/",
            "http://127.0.0.1:8787/x",
            "http://u@127.0.0.1:8787/",
            "http://127.0.0.1:*/",
        ] {
            assert_eq!(loopback_port(bad), None, "{bad}");
        }
        let (id, pattern) = capability_for(8787);
        assert_eq!(id, "room-8787");
        assert_eq!(pattern, "http://127.0.0.1:8787/*");
        assert!(!pattern.contains(":*"));
        assert!(PERMISSIONS.iter().all(|p| !p.contains("opener")));
        assert_eq!(WINDOWS, ["main", "popout-*"]);
    }

    #[test]
    fn popout_new_origins_are_reported_once_for_their_grant() {
        let mut o = Origins::new(STEWARD, vec![STEWARD.into()]);
        let rows = || Some(vec![json!({"id": "a", "port": 8790})]);
        assert_eq!(
            o.set_read(rows(), vec![], Instant::now()),
            ["http://127.0.0.1:8790/"]
        );
        assert!(o.set_read(rows(), vec![], Instant::now()).is_empty());
        assert!(o.known().any(|k| k == STEWARD));
    }

    /// The static capability file: windows main and popout-* only, the two custom commands only, nothing remote.
    #[test]
    fn popout_the_static_capability_grants_only_the_two_commands() {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/capabilities/frame.json"
        ))
        .unwrap();
        let cap: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(cap["windows"], json!(WINDOWS));
        assert_eq!(cap["permissions"], json!(PERMISSIONS));
        assert!(cap.get("remote").is_none());
    }
}
