//! `home`: where the window starts and how it stays on a live page (upstream `frame/host.py` 219-366, 958-1024).
//!
//! Pure functions over an injected HTTP getter (`Http`), so every one is tested without a daemon:
//! `daemon_up`, `fetch_room_rows`, `room_origin`, `fetch_steward_origin`, `probe_room`, `read_last_room`,
//! `registered_room`, `pick_home`, `clean_title`. `popout_target` lives in `popout`, beside the rest of the origin rules.
//!
//! The two page watches (`watch_first_render`, `watch_recovery`) run over a `Page` (look / reload / load) and a
//! `Stop`, and read the page through `inject::PAGE_MARK_JS`.
//!
//! Contract drift: `pick_home`, `registered_room`, `room_origin` and `read_last_room` are pinned to upstream's Python by
//! `tests/fixtures/pick_home.json`, which both this module's tests and `room/tests/test_pick_home_drift.py` run.
//!
//! Deliberate differences, all stricter: a port is an integer or a decimal string (Python's `int()` also takes floats
//! and booleans); `pick_home` passes over a row whose port does not parse (Python raises).

use std::path::Path;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use tauri::Url;

/// `#conn`'s markup text before the cockpit's first render (web/index.html).
pub const UNRENDERED: &str = "connecting…";
pub const RENDER_WAIT: Duration = Duration::from_secs(15);
pub const RENDER_TRIES: u32 = 3;
pub const RECOVER_POLL: Duration = Duration::from_secs(2);
pub const RECOVER_MISSING: Duration = Duration::from_secs(4);
/// The switchboard's /api/rooms waits ~1 s on each down room, so 1 s never covered it.
pub const ROOMS_FETCH: Duration = Duration::from_secs(5);
pub const PROBE: Duration = Duration::from_secs(1);
pub const TITLE_MAX: usize = 200;

/// The one HTTP verb the frame uses. `Ok((status, body))` means the server answered, whatever the status;
/// `Err` means nothing answered (refused, timed out, unreadable).
pub trait Http: Send + Sync {
    fn get(&self, url: &str, timeout: Duration) -> Result<(u16, String), String>;
}

/// The real getter: ureq, no proxy (every URL here is loopback), HTTP statuses returned rather than raised.
pub struct UreqHttp;

impl Http for UreqHttp {
    fn get(&self, url: &str, timeout: Duration) -> Result<(u16, String), String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .proxy(None)
            .build()
            .into();
        let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| e.to_string())?;
        Ok((status, body))
    }
}

/// True when anything answers at `url` (an HTTP error status counts: the page will say what is wrong).
pub fn daemon_up(http: &dyn Http, url: &str) -> bool {
    http.get(url, PROBE).is_ok()
}

/// GET `url` and parse a 2xx answer as JSON; None for anything else (Python's urlopen raises on >= 400).
pub fn get_json(http: &dyn Http, url: &str, timeout: Duration) -> Option<Value> {
    match http.get(url, timeout) {
        Ok((status, body)) if (200..300).contains(&status) => serde_json::from_str(&body).ok(),
        _ => None,
    }
}

/// `urljoin(base, path)` for an absolute path.
pub fn join(base: &str, path: &str) -> Option<String> {
    Url::parse(base).ok()?.join(path).ok().map(String::from)
}

/// Python's `int(x)` for a port, restricted to an integer or a decimal string (surrounding whitespace allowed).
pub fn py_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => {
            let t = s.trim();
            let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            t.parse().ok()
        }
        _ => None,
    }
}

/// `row["port"]` as an int, or None.
fn row_port(row: &Value) -> Option<i64> {
    py_int(row.get("port")?)
}

/// A registered room's origin, built from its port only. None when the port does not parse.
pub fn room_origin(row: &Value) -> Option<String> {
    Some(format!("http://127.0.0.1:{}/", row_port(row)?))
}

/// The registered rooms' rows (`{id, port, up, error, ...}`) from the home page's own GET /api/rooms, every port checked;
/// None when it does not answer within `timeout` or answers something else.
pub fn fetch_room_rows(http: &dyn Http, home: &str, timeout: Duration) -> Option<Vec<Value>> {
    let answer = get_json(http, &join(home, "/api/rooms")?, timeout)?;
    let rows = answer.get("rooms")?.as_array()?.clone();
    rows.iter()
        .all(|row| row_port(row).is_some())
        .then_some(rows)
}

/// The builtin Steward's origin (P23-2), only while the switchboard at `home` reports `components.steward` up on
/// `port`; empty otherwise, so a pop-out to that port is refused while the Steward is not serving.
pub fn fetch_steward_origin(http: &dyn Http, home: &str, port: u16) -> Vec<String> {
    let Some(url) = join(home, "/api/health") else {
        return Vec::new();
    };
    let Some(answer) = get_json(http, &url, PROBE) else {
        return Vec::new();
    };
    let steward = answer.get("components").and_then(|c| c.get("steward"));
    let up = steward.is_some_and(|s| {
        s.get("state").and_then(Value::as_str) == Some("up")
            && s.get("port").and_then(Value::as_i64) == Some(i64::from(port))
    });
    if up {
        vec![format!("http://127.0.0.1:{port}/")]
    } else {
        Vec::new()
    }
}

/// True when `origin`'s GET /api/identity answers AS `room_id`. The boot id is logged as evidence only.
pub fn probe_room(http: &dyn Http, room_id: &str, origin: &str) -> bool {
    let Some(answer) = join(origin, "/api/identity").and_then(|u| get_json(http, &u, PROBE)) else {
        return false;
    };
    let up = answer.get("room_id").and_then(Value::as_str) == Some(room_id);
    if up {
        let boot = answer.get("boot_id").cloned().unwrap_or_default();
        tracing::info!("start: {origin} answers as {room_id}, boot {boot}");
    }
    up
}

/// The room id the main window last showed (`lastroom.json`), or None. A bad file is ignored loudly, never raised.
pub fn read_last_room(state: &Path) -> Option<String> {
    let text = match std::fs::read_to_string(state.join("lastroom.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            tracing::warn!("lastroom.json ignored: {e}");
            return None;
        }
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => match map.get("room") {
            Some(Value::String(room)) => Some(room.clone()),
            Some(_) => {
                tracing::warn!("lastroom.json ignored: room is not a string");
                None
            }
            None => {
                tracing::warn!("lastroom.json ignored: no room");
                None
            }
        },
        Ok(_) => {
            tracing::warn!("lastroom.json ignored: not an object");
            None
        }
        Err(e) => {
            tracing::warn!("lastroom.json ignored: {e}");
            None
        }
    }
}

/// (scheme, host, port) of a URL, as Python's urlsplit compares them; None when it does not parse.
pub fn origin_triple(url: &str) -> Option<(String, Option<String>, Option<u16>)> {
    let u = Url::parse(url).ok()?;
    Some((
        u.scheme().to_string(),
        u.host_str().map(str::to_ascii_lowercase),
        u.port_or_known_default(),
    ))
}

/// The id of the registered room whose origin (http, 127.0.0.1, its port) is `url`'s, else None. `rows` is
/// `{id: row}` in the registry's order; a row whose port does not parse ends the look with None, as upstream's does.
pub fn registered_room(url: Option<&str>, rows: &Map<String, Value>) -> Option<String> {
    let (scheme, host, port) = origin_triple(url?)?;
    for (room_id, row) in rows {
        let row_port = row_port(row)?;
        if scheme == "http"
            && host.as_deref() == Some("127.0.0.1")
            && port.map(i64::from) == Some(row_port)
        {
            return Some(room_id.clone());
        }
    }
    None
}

/// The window's start page (P21-67 A): the last-used room if it answers, else the first that does (tsar first), else
/// the empty console on `steward_port`. The url is built only from a registered port.
pub fn pick_home(
    rows: &Map<String, Value>,
    last: Option<&str>,
    steward_port: u16,
    mut probe: impl FnMut(&str, &str) -> bool,
) -> String {
    let mut order: Vec<&str> = Vec::new();
    let mut sorted: Vec<&str> = rows.keys().map(String::as_str).collect();
    sorted.sort_unstable();
    for room_id in last.into_iter().chain(["tsar"]).chain(sorted) {
        if !order.contains(&room_id) {
            order.push(room_id);
        }
    }
    for room_id in order {
        if let Some(origin) = rows.get(room_id).and_then(room_origin) {
            if probe(room_id, &origin) {
                return origin;
            }
        }
    }
    format!("http://127.0.0.1:{steward_port}/console")
}

/// Rows as `{id: row}` (the registry's shape) from /api/rooms' list.
pub fn rows_by_id(rows: &[Value]) -> Map<String, Value> {
    rows.iter()
        .filter_map(|row| Some((row.get("id")?.as_str()?.to_string(), row.clone())))
        .collect()
}

/// Unicode format characters (category Cf) a title may carry; Python's `unicodedata.category(c)[0] == "C"` also drops these.
fn is_format(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB
        | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
}

/// Private use (Co) and noncharacters, also category C in Python.
fn is_private_or_nonchar(c: char) -> bool {
    let n = c as u32;
    matches!(n, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD | 0xFDD0..=0xFDEF)
        || (n & 0xFFFE) == 0xFFFE
}

/// A page's `document.title` as a window title: no control, format or private-use characters (NUL included), capped.
/// (Unassigned code points, Python's Cn, are not tracked here: there is no Unicode table in this crate.)
pub fn clean_title(text: &str) -> String {
    text.chars()
        .filter(|&c| !(c.is_control() || is_format(c) || is_private_or_nonchar(c)))
        .take(TITLE_MAX)
        .collect()
}

// ---- the page watches -------------------------------------------------------------------------------------------

/// What a watch may do to a window.
pub trait Page {
    /// `PAGE_MARK_JS`'s answer: Ok(Some(text)), Ok(None) (null or not a string), or Err (the look failed mid-navigation).
    fn look(&self) -> Result<Option<String>, String>;
    /// `location.reload()` from inside the page.
    fn reload(&self);
    /// Navigate to `url`.
    fn load(&self, url: &str) -> Result<(), String>;
}

/// A stop the watches wait on: `wait` returns true once stopped.
pub trait Stop {
    fn wait(&self, timeout: Duration) -> bool;
}

/// The frame's stop event (upstream's `threading.Event`).
#[derive(Default)]
pub struct StopEvent {
    stopped: Mutex<bool>,
    cv: Condvar,
}

impl StopEvent {
    pub fn set(&self) {
        *self.stopped.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cv.notify_all();
    }
}

impl Stop for StopEvent {
    fn wait(&self, timeout: Duration) -> bool {
        let guard = self.stopped.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = self
            .cv
            .wait_timeout_while(guard, timeout, |stopped| !*stopped)
            .unwrap_or_else(|e| e.into_inner());
        *guard
    }
}

/// If `#conn` still reads exactly "connecting…" `wait` after load, reload, at most RENDER_TRIES times. Any other text,
/// or no `#conn` at all, is left alone. Failed looks are counted apart and never spend a reload. `on_rendered` gets the
/// first real mark (it arms recovery). -> the number of reloads.
pub fn watch_first_render(
    page: &dyn Page,
    stop: &dyn Stop,
    wait: Duration,
    on_rendered: &mut dyn FnMut(&str),
) -> u32 {
    let (mut reloads, mut failed_looks) = (0, 0);
    while !stop.wait(wait) {
        let text = match page.look() {
            Ok(text) => text,
            Err(e) => {
                failed_looks += 1;
                if failed_looks > RENDER_TRIES {
                    tracing::error!(
                        "could not read the page {failed_looks} times ({e}); leaving it"
                    );
                    return reloads;
                }
                continue;
            }
        };
        if text.as_deref() != Some(UNRENDERED) {
            if let Some(mark) = text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                tracing::info!("cockpit rendered; recovery armed");
                on_rendered(mark);
            }
            if reloads > 0 {
                tracing::info!("page rendered after {reloads} reload(s)");
            }
            return reloads;
        }
        if reloads >= RENDER_TRIES {
            tracing::error!("page still unrendered after {reloads} reloads; leaving it");
            return reloads;
        }
        reloads += 1;
        tracing::warn!(
            "page unrendered {}s after load (#conn {text:?}): reload {reloads} of {RENDER_TRIES}",
            wait.as_secs()
        );
        page.reload();
    }
    reloads
}

/// `url` with `_frame_recover=<stamp>` appended to its query, so the navigation is to a different URL.
pub fn recover_url(home: &str, stamp: u128) -> String {
    match Url::parse(home) {
        Ok(mut u) => {
            let query = match u.query() {
                Some(q) if !q.is_empty() => format!("{q}&_frame_recover={stamp}"),
                _ => format!("_frame_recover={stamp}"),
            };
            u.set_query(Some(&query));
            u.into()
        }
        Err(_) => home.to_string(),
    }
}

/// After the main cockpit rendered once, rescue a native error page when the daemon answers again. A missing mark must
/// persist `missing`; one navigation per missing-document episode, to the last validated page (`home()`).
pub fn watch_recovery(
    page: &dyn Page,
    stop: &dyn Stop,
    poll: Duration,
    missing: Duration,
    rendered: &dyn Fn() -> bool,
    home: &dyn Fn() -> String,
    daemon_up: &dyn Fn(&str) -> bool,
) {
    while !stop.wait(poll) && !rendered() {}
    let mut missing_since: Option<Instant> = None;
    let mut attempted = false;
    while rendered() && !stop.wait(poll) {
        let text = page.look().ok().flatten();
        if text
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty() && t != UNRENDERED)
        {
            if attempted {
                tracing::info!("cockpit recovered after navigation");
            }
            (missing_since, attempted) = (None, false);
            continue;
        }
        let since = *missing_since.get_or_insert_with(|| {
            tracing::info!("cockpit document missing after render; waiting for the room");
            Instant::now()
        });
        let target = home();
        if attempted || since.elapsed() < missing || !daemon_up(&target) {
            continue;
        }
        attempted = true;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let url = recover_url(&target, stamp);
        match page.load(&url) {
            Ok(()) => tracing::warn!("cockpit document missing after render; loaded {url}"),
            Err(e) => tracing::warn!("cockpit recovery navigation failed: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    /// A getter answering from a table; anything else is "refused".
    struct FakeHttp(HashMap<String, (u16, String)>, Mutex<Vec<String>>);

    impl FakeHttp {
        fn new(answers: &[(&str, u16, &str)]) -> Self {
            FakeHttp(
                answers
                    .iter()
                    .map(|(u, s, b)| (u.to_string(), (*s, b.to_string())))
                    .collect(),
                Mutex::new(Vec::new()),
            )
        }
    }

    impl Http for FakeHttp {
        fn get(&self, url: &str, _timeout: Duration) -> Result<(u16, String), String> {
            self.1.lock().unwrap().push(url.to_string());
            self.0.get(url).cloned().ok_or_else(|| "refused".into())
        }
    }

    fn rows(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    /// The fixture both sides run (room/tests/test_pick_home_drift.py is the Python half).
    #[test]
    fn home_fixture_table_matches_upstream() {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/pick_home.json"
        ))
        .unwrap();
        let table: Value = serde_json::from_str(&text).unwrap();
        let mut n = 0;
        for case in table["pick_home"].as_array().unwrap() {
            let up: Vec<String> = serde_json::from_value(case["up"].clone()).unwrap();
            let mut asked = Vec::new();
            let got = pick_home(
                &rows(case["rows"].clone()),
                case["last"].as_str(),
                case["steward_port"].as_u64().unwrap() as u16,
                |id, origin| {
                    asked.push(vec![id.to_string(), origin.to_string()]);
                    up.iter().any(|u| u == id)
                },
            );
            assert_eq!(got, case["expect"].as_str().unwrap(), "{}", case["name"]);
            if let Some(want) = case.get("asked") {
                let want: Vec<Vec<String>> = serde_json::from_value(want.clone()).unwrap();
                assert_eq!(asked, want, "{}", case["name"]);
            }
            if let Some(never) = case.get("never_asked").and_then(Value::as_str) {
                assert!(!asked.iter().any(|a| a[0] == never), "{}", case["name"]);
            }
            n += 1;
        }
        for case in table["registered_room"].as_array().unwrap() {
            let got = registered_room(case["url"].as_str(), &rows(case["rows"].clone()));
            assert_eq!(got.as_deref(), case["expect"].as_str(), "{}", case["url"]);
            n += 1;
        }
        for case in table["room_origin"].as_array().unwrap() {
            let got = room_origin(&case["row"]);
            assert_eq!(got.as_deref(), case["expect"].as_str(), "{}", case["row"]);
            n += 1;
        }
        for case in table["read_last_room"].as_array().unwrap() {
            let dir = tempfile::tempdir().unwrap();
            if let Some(text) = case["file"].as_str() {
                std::fs::write(dir.path().join("lastroom.json"), text).unwrap();
            }
            assert_eq!(
                read_last_room(dir.path()).as_deref(),
                case["expect"].as_str(),
                "{}",
                case["file"]
            );
            n += 1;
        }
        assert!(n >= 30, "the fixture table shrank to {n} cases");
    }

    #[test]
    fn home_daemon_up_counts_any_answer_and_nothing_else() {
        let http = FakeHttp::new(&[("http://127.0.0.1:8787/", 500, "boom")]);
        assert!(daemon_up(&http, "http://127.0.0.1:8787/"));
        assert!(!daemon_up(&http, "http://127.0.0.1:8788/"));
    }

    #[test]
    fn home_room_rows_come_off_the_home_pages_api_rooms_and_any_failure_is_none() {
        let body =
            r#"{"installed": {}, "rooms": [{"id": "a", "port": 8790}, {"id": "b", "port": 8791}]}"#;
        let http = FakeHttp::new(&[("http://127.0.0.1:8780/api/rooms", 200, body)]);
        let got = fetch_room_rows(&http, "http://127.0.0.1:8780/console", ROOMS_FETCH).unwrap();
        let origins: Vec<_> = got.iter().filter_map(room_origin).collect();
        assert_eq!(
            origins,
            ["http://127.0.0.1:8790/", "http://127.0.0.1:8791/"]
        );
        assert_eq!(http.1.lock().unwrap()[0], "http://127.0.0.1:8780/api/rooms");
        for (status, body) in [
            (200, r#"{"rooms": [{"port": "x"}]}"#),
            (200, "<html>"),
            (200, r#"{"no": 1}"#),
            (500, r#"{"rooms": []}"#),
        ] {
            let http = FakeHttp::new(&[("http://127.0.0.1:8780/api/rooms", status, body)]);
            assert!(
                fetch_room_rows(&http, "http://127.0.0.1:8780/", ROOMS_FETCH).is_none(),
                "{body}"
            );
        }
        let down = FakeHttp::new(&[]);
        assert!(fetch_room_rows(&down, "http://127.0.0.1:8780/", ROOMS_FETCH).is_none());
    }

    #[test]
    fn home_the_builtin_steward_opens_only_while_reported_up_on_its_fixed_port() {
        let health = |body: Value| {
            let text = body.to_string();
            FakeHttp::new(&[("http://127.0.0.1:8780/api/health", 200, text.as_str())])
        };
        let up = serde_json::json!({"components": {"steward": {"state": "up", "port": 8781}}});
        assert_eq!(
            fetch_steward_origin(&health(up), "http://127.0.0.1:8780/", 8781),
            ["http://127.0.0.1:8781/"]
        );
        let mut refused: Vec<Value> = ["starting", "blocked", "failed", "stopping", "not launched"]
            .iter()
            .map(|s| serde_json::json!({"components": {"steward": {"state": s, "port": 8781}}}))
            .collect();
        refused.push(serde_json::json!({"components": {"steward": {"state": "up", "port": 8790}}}));
        refused
            .push(serde_json::json!({"components": {"steward": {"state": "up", "port": "8781"}}}));
        refused.push(serde_json::json!({"service": "tsar-switchboard"}));
        refused.push(serde_json::json!({"components": {}}));
        refused.push(serde_json::json!([]));
        for body in refused {
            assert!(
                fetch_steward_origin(&health(body.clone()), "http://127.0.0.1:8780/", 8781)
                    .is_empty(),
                "{body}"
            );
        }
        assert!(
            fetch_steward_origin(&FakeHttp::new(&[]), "http://127.0.0.1:8780/", 8781).is_empty()
        );
    }

    #[test]
    fn home_only_an_identity_answered_as_the_registered_id_counts() {
        let url = "http://127.0.0.1:8790/api/identity";
        let yes = FakeHttp::new(&[(url, 200, r#"{"room_id": "kestrel", "boot_id": "b1"}"#)]);
        assert!(probe_room(&yes, "kestrel", "http://127.0.0.1:8790/"));
        let other = FakeHttp::new(&[(url, 200, r#"{"room_id": "website"}"#)]);
        assert!(!probe_room(&other, "kestrel", "http://127.0.0.1:8790/"));
        for body in ["not json", "{}", "[]"] {
            let http = FakeHttp::new(&[(url, 200, body)]);
            assert!(
                !probe_room(&http, "kestrel", "http://127.0.0.1:8790/"),
                "{body}"
            );
        }
        assert!(!probe_room(
            &FakeHttp::new(&[]),
            "kestrel",
            "http://127.0.0.1:8790/"
        ));
    }

    #[test]
    fn home_clean_title_drops_control_and_format_characters_and_caps() {
        assert_eq!(clean_title("a\u{0}b\tc\u{200b}d\u{202e}e\u{feff}"), "abcde");
        assert_eq!(clean_title("Desk · Shoulder-surf"), "Desk · Shoulder-surf");
        assert_eq!(clean_title(&"x".repeat(500)).chars().count(), TITLE_MAX);
        assert_eq!(clean_title("\u{e000}ok"), "ok");
    }

    #[test]
    fn home_recover_url_appends_its_marker_to_the_query() {
        assert_eq!(
            recover_url("http://127.0.0.1:8791/web/chair.html", 7),
            "http://127.0.0.1:8791/web/chair.html?_frame_recover=7"
        );
        assert_eq!(
            recover_url("http://127.0.0.1:8791/?a=1", 7),
            "http://127.0.0.1:8791/?a=1&_frame_recover=7"
        );
    }

    // ---- the watches (upstream frame/tests/test_render.py, ported 1:1) ----

    enum Look {
        Text(&'static str),
        Null,
        Fail,
    }

    struct FakePage {
        looks: RefCell<Vec<Look>>,
        reloads: Cell<u32>,
        urls: RefCell<Vec<String>>,
    }

    impl FakePage {
        fn new(looks: Vec<Look>) -> Self {
            FakePage {
                looks: RefCell::new(looks),
                reloads: Cell::new(0),
                urls: RefCell::new(Vec::new()),
            }
        }
    }

    impl Page for FakePage {
        fn look(&self) -> Result<Option<String>, String> {
            let mut looks = self.looks.borrow_mut();
            let look = if looks.len() == 1 {
                &looks[0]
            } else {
                &looks.remove(0)
            };
            match look {
                Look::Text(t) => Ok(Some(t.to_string())),
                Look::Null => Ok(None),
                Look::Fail => Err("navigating".into()),
            }
        }
        fn reload(&self) {
            self.reloads.set(self.reloads.get() + 1);
        }
        fn load(&self, url: &str) -> Result<(), String> {
            self.urls.borrow_mut().push(url.to_string());
            Ok(())
        }
    }

    /// Waits `n` times without stopping, then stops (upstream's StopAfter).
    struct StopAfter(Cell<i32>);

    impl Stop for StopAfter {
        fn wait(&self, _timeout: Duration) -> bool {
            self.0.set(self.0.get() - 1);
            self.0.get() < 0
        }
    }

    struct Never;
    impl Stop for Never {
        fn wait(&self, _timeout: Duration) -> bool {
            false
        }
    }

    fn run_with(looks: Vec<Look>) -> (u32, Vec<String>) {
        let page = FakePage::new(looks);
        let mut marks = Vec::new();
        let n = watch_first_render(&page, &Never, Duration::ZERO, &mut |m| {
            marks.push(m.to_string())
        });
        assert_eq!(n, page.reloads.get());
        (n, marks)
    }

    #[test]
    fn home_a_rendered_page_is_never_reloaded() {
        assert_eq!(run_with(vec![Look::Text("live")]), (0, vec!["live".into()]));
    }

    #[test]
    fn home_an_unrendered_page_is_reloaded_until_it_renders() {
        let looks = vec![
            Look::Text(UNRENDERED),
            Look::Text(UNRENDERED),
            Look::Text("live"),
        ];
        assert_eq!(run_with(looks).0, 2);
    }

    #[test]
    fn home_it_gives_up_after_render_tries() {
        assert_eq!(run_with(vec![Look::Text(UNRENDERED)]).0, RENDER_TRIES);
    }

    #[test]
    fn home_no_conn_element_is_left_alone_and_never_arms_recovery() {
        assert_eq!(run_with(vec![Look::Null]), (0, vec![]));
        assert_eq!(run_with(vec![Look::Text("  ")]), (0, vec![]));
    }

    #[test]
    fn home_a_failed_look_is_looked_at_again_not_reloaded() {
        assert_eq!(run_with(vec![Look::Fail, Look::Text("live")]).0, 0);
    }

    #[test]
    fn home_failed_looks_do_not_spend_the_reload_budget() {
        let mut looks: Vec<Look> = (0..RENDER_TRIES).map(|_| Look::Fail).collect();
        looks.push(Look::Text(UNRENDERED));
        assert_eq!(run_with(looks).0, RENDER_TRIES);
    }

    #[test]
    fn home_a_page_that_cannot_be_read_at_all_is_left_alone() {
        assert_eq!(run_with(vec![Look::Fail]).0, 0);
    }

    #[test]
    fn home_the_count_is_real_reloads() {
        let looks = vec![Look::Text(UNRENDERED), Look::Fail, Look::Text("live")];
        assert_eq!(run_with(looks).0, 1);
    }

    #[test]
    fn home_quitting_stops_the_first_render_watch() {
        let page = FakePage::new(vec![Look::Text(UNRENDERED)]);
        let stop = StopEvent::default();
        stop.set();
        assert_eq!(
            watch_first_render(&page, &stop, Duration::ZERO, &mut |_| ()),
            0
        );
    }

    fn recover(
        looks: Vec<Look>,
        waits: i32,
        rendered: bool,
        missing: Duration,
        page_url: &str,
    ) -> Vec<String> {
        let page = FakePage::new(looks);
        let asked = RefCell::new(Vec::new());
        watch_recovery(
            &page,
            &StopAfter(Cell::new(waits)),
            Duration::ZERO,
            missing,
            &|| rendered,
            &|| page_url.to_string(),
            &|u| {
                asked.borrow_mut().push(u.to_string());
                true
            },
        );
        assert!(asked.borrow().iter().all(|u| u == page_url));
        page.urls.into_inner()
    }

    #[test]
    fn home_recovery_never_arms_without_a_confirmed_first_render() {
        assert!(recover(
            vec![Look::Null],
            3,
            false,
            Duration::ZERO,
            "http://127.0.0.1:1/"
        )
        .is_empty());
    }

    #[test]
    fn home_recovery_waits_out_a_transient_missing_conn() {
        let looks = vec![
            Look::Null,
            Look::Text("live"),
            Look::Null,
            Look::Text("live"),
        ];
        assert!(recover(
            looks,
            4,
            true,
            Duration::from_secs(999),
            "http://127.0.0.1:1/"
        )
        .is_empty());
    }

    #[test]
    fn home_recovery_navigates_once_per_missing_document() {
        let looks = vec![
            Look::Null,
            Look::Null,
            Look::Text("live"),
            Look::Null,
            Look::Null,
        ];
        let urls = recover(looks, 5, true, Duration::ZERO, "http://127.0.0.1:1/");
        assert_eq!(urls.len(), 2);
        assert!(urls
            .iter()
            .all(|u| u.contains("_frame_recover=") && u != "http://127.0.0.1:1/"));
    }

    #[test]
    fn home_recovery_reloads_the_last_validated_page_not_the_start_room() {
        let page = "http://127.0.0.1:8791/web/chair.html";
        let urls = recover(vec![Look::Null, Look::Null], 3, true, Duration::ZERO, page);
        assert_eq!(urls.len(), 1);
        assert!(urls[0].starts_with("http://127.0.0.1:8791/web/chair.html?_frame_recover="));
    }

    #[test]
    fn home_rows_by_id_keeps_rows_with_a_string_id() {
        let got = rows_by_id(&[
            serde_json::json!({"id": "tsar", "port": 8787}),
            serde_json::json!({"port": 1}),
            serde_json::json!({"id": 3, "port": 2}),
        ]);
        assert_eq!(got.keys().collect::<Vec<_>>(), ["tsar"]);
    }

    #[test]
    fn home_py_int_takes_an_int_or_a_decimal_string() {
        assert_eq!(py_int(&serde_json::json!(8787)), Some(8787));
        assert_eq!(py_int(&serde_json::json!(" 8787 ")), Some(8787));
        assert_eq!(py_int(&serde_json::json!("x")), None);
        assert_eq!(py_int(&serde_json::json!("")), None);
        assert_eq!(py_int(&serde_json::json!(null)), None);
    }
}
