//! `tsar-frame`: the native window around the Situation Room cockpit (Tauri 2 on WebKitGTK), replacing upstream's
//! `frame/` (pywebview on WebView2).
//!
//! Behaviour kept from upstream: one instance (a second launch raises the first, or opens `--open <url>` in it); closing
//! hides to the tray when there is one, and Quit is on the tray menu; the waiting page shows until a daemon answers, then
//! the cockpit loads, and it recovers when the daemon restarts; same-origin pop-outs open as frame windows (max 12) and
//! other links go to the default browser; F5 and Ctrl+R reload, Shift+wheel zooms, the native title follows the page;
//! notifications when the room waits on the member; the startup record; and `instance.json` for `room/peer.py`.
//!
//! Not ported (by the plan): geometry (Hyprland tiles windows), the CDP profiler and trace modes, the input broker
//! (Wayland forbids synthetic input), the global hotkey (a Hyprland bind runs `tsar-frame --raise`), `--smoke`, `--walk`.
//!
//! The IPC surface, the security rule of this crate:
//! - `capabilities/frame.json` names windows `main` and `popout-*` only, and grants only `popout` and `set_title`.
//! - Room origins get those same two commands at runtime, one capability per exact `http://127.0.0.1:<port>` from the
//!   switchboard's /api/rooms (`popout::capability_for`); never `127.0.0.1:*`.
//! - The opener plugin is not registered at all, so no page can reach `plugin:opener|*`; external links are opened by
//!   Rust (`tauri_plugin_opener::open_url`) after the navigation rule (`popout::navigation`) said External.

mod home;
mod inject;
mod popout;
mod startup;
mod toasts;
mod tray;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use clap::Parser;
use serde_json::{json, Value};
use tauri::ipc::CapabilityBuilder;
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{
    AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

use home::{Http, Page, Stop, StopEvent, UreqHttp};
use popout::{Decision, Nav, Origins};
use toasts::{Opens, Target};

const TITLE: &str = "The Situation Room";
/// The switchboard (the Steward's list and console); `room/switchboard_port.py`.
const SWITCHBOARD: &str = "http://127.0.0.1:8780/";
/// The builtin Steward room; `room/service.py`.
const STEWARD_PORT: u16 = 8781;
const LOOK_TIMEOUT: Duration = Duration::from_secs(5);
const FETCH_TOAST: Duration = Duration::from_secs(3);

#[derive(Parser, Debug, Clone)]
#[command(name = "tsar-frame", about = "The Situation Room's native window")]
struct Args {
    /// The room whose toasts toasted.json recorded before keys carried a room id; also names the state folder.
    #[arg(long, default_value = "tsar")]
    room: String,
    /// The switchboard home: where the registered rooms (/api/rooms) and the Steward's health are read.
    #[arg(long, default_value = SWITCHBOARD)]
    home: String,
    /// Start on this page instead of picking one (tests).
    #[arg(long)]
    url: Option<String>,
    /// Bring the running frame forward (also what a bare second launch does).
    #[arg(long)]
    raise: bool,
    /// Open this page as a frame window in the running frame (pop-out rules apply).
    #[arg(long)]
    open: Option<String>,
    /// The frame's state folder (tests); default $XDG_STATE_HOME/tsar/frame.
    #[arg(long)]
    state_dir: Option<PathBuf>,
}

/// The frame: shared by the window callbacks, the commands and the worker threads.
struct Frame {
    http: Arc<dyn Http>,
    state: PathBuf,
    switchboard: String,
    named_room: String,
    origins: Mutex<Origins>,
    table: Mutex<popout::Table>,
    stop: StopEvent,
    rendered: AtomicBool,
    waiting: AtomicBool,
    quitting: AtomicBool,
    hide_on_close: AtomicBool,
    /// The main window's last validated page (what a recovery reloads) and the room lastroom.json holds.
    page: Mutex<Option<String>>,
    last_room: Mutex<Option<String>>,
    /// A toast click being navigated to: (its target, the page it left).
    nav: Mutex<Option<(Target, String)>>,
    opens: OnceLock<Arc<Opens>>,
    app: OnceLock<AppHandle>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Frame {
    fn app(&self) -> Option<&AppHandle> {
        self.app.get()
    }

    fn main_window(&self) -> Option<WebviewWindow> {
        self.app()?.get_webview_window(popout::MAIN)
    }

    /// One read of /api/rooms and the Steward's health; new room origins get their IPC grant.
    fn refresh(&self) {
        let rows = home::fetch_room_rows(self.http.as_ref(), &self.switchboard, home::ROOMS_FETCH);
        let builtin =
            home::fetch_steward_origin(self.http.as_ref(), &self.switchboard, STEWARD_PORT);
        let fresh = lock(&self.origins).set_read(rows, builtin, Instant::now());
        for origin in fresh {
            self.grant(&origin);
        }
    }

    /// The cached lists, re-read when older than ROOMS_TTL. Never call on the GUI thread (it may wait on HTTP).
    fn ensure_fresh(&self) {
        if lock(&self.origins).stale(Instant::now()) {
            self.refresh();
        }
    }

    /// The runtime capability for one exact room origin. Anything that is not `http://127.0.0.1:<port>/` gets none.
    fn grant(&self, origin: &str) {
        let (Some(app), Some(port)) = (self.app(), popout::loopback_port(origin)) else {
            return;
        };
        let (id, pattern) = popout::capability_for(port);
        let mut cap = CapabilityBuilder::new(id)
            .remote(pattern.clone())
            .local(false)
            .windows(popout::WINDOWS);
        for permission in popout::PERMISSIONS {
            cap = cap.permission(permission);
        }
        match app.add_capability(cap) {
            Ok(()) => tracing::info!("ipc: popout and set_title granted to {pattern}"),
            Err(e) => tracing::error!("ipc grant for {pattern} failed: {e}"),
        }
    }

    fn raise(&self) {
        if let Some(w) = self.main_window() {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
    }

    /// The tray's raise, a second launch, a toast click: the window comes forward, then any toast subject waiting for the
    /// page is delivered. Off the GUI thread (delivery waits on the page).
    fn raise_and_open(self: &Arc<Self>) {
        self.raise();
        let me = self.clone();
        spawn("frame-opens", move || {
            if let Some(opens) = me.opens.get() {
                opens.flush();
            }
        });
    }

    /// A page's ↗, a new-window request, or a second launch's `--open`. -> true when a window opened or came forward.
    fn popout(self: &Arc<Self>, url: &str) -> bool {
        self.ensure_fresh();
        let decision = {
            let origins = lock(&self.origins);
            lock(&self.table).decide(&origins, url)
        };
        match decision {
            Decision::Refused(why) => {
                tracing::warn!("{why}");
                false
            }
            Decision::RaiseMain => {
                self.raise();
                true
            }
            Decision::Focus(label) => {
                if let Some(w) = self.app().and_then(|a| a.get_webview_window(&label)) {
                    let _ = w.unminimize();
                    let _ = w.show();
                    let _ = w.set_focus();
                }
                true
            }
            Decision::Open { label, target } => match self.build_window(&label, &target) {
                Ok(_) => {
                    tracing::info!("pop-out: {target}");
                    true
                }
                Err(e) => {
                    lock(&self.table).forget(&label);
                    tracing::error!("pop-out {target} not opened: {e}");
                    false
                }
            },
        }
    }

    /// A frame window (the main one or a pop-out): the page scripts, the navigation rule, the new-window rule.
    fn build_window(self: &Arc<Self>, label: &str, url: &str) -> anyhow::Result<WebviewWindow> {
        let app = self
            .app()
            .ok_or_else(|| anyhow::anyhow!("no app yet"))?
            .clone();
        let target = if label == popout::MAIN && url.is_empty() {
            WebviewUrl::App("waiting.html".into())
        } else {
            WebviewUrl::External(Url::parse(url)?)
        };
        let (nav, new) = (self.clone(), self.clone());
        // A pop-out opens with its own initial title so a Hyprland rule can float it (every frame window shares
        // the class `tsar-frame`; the title then follows the page).
        let initial_title = if label == popout::MAIN {
            TITLE.to_string()
        } else {
            format!("{TITLE} (pop-out)")
        };
        let mut builder = WebviewWindowBuilder::new(&app, label, target)
            .title(initial_title)
            .inner_size(1280.0, 820.0)
            .visible(true)
            .on_navigation(move |u| nav.navigation(u))
            .on_new_window(move |u, _features| {
                new.new_window(u.as_str());
                NewWindowResponse::Deny
            });
        if label == popout::MAIN {
            let waiting_for =
                serde_json::to_string(&self.home_url()).unwrap_or_else(|_| "\"\"".into());
            builder =
                builder.initialization_script(format!("window.__frameWaitingFor = {waiting_for};"));
            let loaded = self.clone();
            builder = builder.on_page_load(move |w, payload| {
                if payload.event() == PageLoadEvent::Finished {
                    loaded.main_loaded(&w, payload.url().as_str());
                }
            });
        }
        for script in inject::initialization_scripts() {
            builder = builder.initialization_script(script);
        }
        let window = builder.build()?;
        let me = self.clone();
        let label = label.to_string();
        window.on_window_event(move |event| me.window_event(&label, event));
        Ok(window)
    }

    fn home_url(&self) -> String {
        lock(&self.origins).home.clone()
    }

    /// `on_navigation`: stay on a frame page; send any other web page to the default browser; refuse the rest.
    fn navigation(&self, url: &Url) -> bool {
        let fate = lock(&self.origins).navigation(url.as_str());
        match fate {
            Nav::Stay => true,
            Nav::External => {
                open_external(url.as_str());
                false
            }
            Nav::Refuse => {
                tracing::warn!("navigation refused: {url}");
                false
            }
        }
    }

    /// `window.open` or a `target=_blank` the page script did not take: a frame page pops out, the rest is external.
    fn new_window(self: &Arc<Self>, url: &str) {
        let fate = lock(&self.origins).navigation(url);
        match fate {
            Nav::Stay => {
                let (me, url) = (self.clone(), url.to_string());
                spawn("frame-popout", move || {
                    me.popout(&url);
                });
            }
            Nav::External => open_external(url),
            Nav::Refuse => tracing::warn!("new window refused: {url}"),
        }
    }

    fn window_event(&self, label: &str, event: &WindowEvent) {
        match event {
            WindowEvent::CloseRequested { api, .. } if label == popout::MAIN => {
                if self.quitting.load(Ordering::SeqCst)
                    || !self.hide_on_close.load(Ordering::SeqCst)
                {
                    self.quit();
                } else {
                    api.prevent_close();
                    if let Some(w) = self.main_window() {
                        let _ = w.hide();
                    }
                }
            }
            WindowEvent::Destroyed if label != popout::MAIN => lock(&self.table).forget(label),
            _ => {}
        }
    }

    fn quit(&self) {
        self.quitting.store(true, Ordering::SeqCst);
        self.stop.set();
        let labels = {
            let mut table = lock(&self.table);
            table.quitting = true;
            table.labels()
        };
        if let Some(app) = self.app() {
            for label in labels {
                if let Some(w) = app.get_webview_window(&label) {
                    let _ = w.destroy();
                }
            }
            app.exit(0);
        }
    }

    /// Every main-window load (the waiting page and each reload included).
    fn main_loaded(self: &Arc<Self>, _window: &WebviewWindow, url: &str) {
        startup::record(
            "page_loaded",
            json!({"waiting": self.waiting.load(Ordering::SeqCst)}),
        );
        self.remember_page(url);
        let me = self.clone();
        spawn("frame-opens", move || {
            if let Some(opens) = me.opens.get() {
                opens.ready();
            }
        });
    }

    /// The window's last VALIDATED page (an allowed origin, never an error page), and lastroom.json for a room's page.
    fn remember_page(&self, url: &str) {
        let room_id = {
            let origins = lock(&self.origins);
            if origins.allowed(url).is_none() {
                return;
            }
            home::registered_room(Some(url), &origins.rows_by_id())
        };
        *lock(&self.page) = Some(url.to_string());
        let mut last = lock(&self.last_room);
        if let Some(room_id) = room_id.filter(|r| last.as_ref() != Some(r)) {
            match std::fs::write(
                self.state.join("lastroom.json"),
                json!({"room": room_id}).to_string(),
            ) {
                Ok(()) => *last = Some(room_id),
                Err(e) => tracing::warn!("last room not remembered: {e}"),
            }
        }
    }

    /// A toast's subject into the main window (upstream `Frame.open_in_page`). Ok(true) once taken or dropped;
    /// Ok(false) while the page cannot take it yet. Never on the GUI thread.
    fn open_in_page(&self, target: &Target) -> Result<bool, String> {
        self.ensure_fresh();
        let window = self.main_window().ok_or("no main window")?;
        let here = window.url().map(String::from).map_err(|e| e.to_string())?;
        let room_here = lock(&self.origins).room_of(&here);
        if target.room.is_none() || room_here == target.room {
            *lock(&self.nav) = None;
            let js = format!(
                "window.roomOpen ? (window.roomOpen({}, {}), true) : false",
                json!(target.kind),
                target.ident.to_json()
            );
            return Ok(TauriPage(window).eval(&js)? == Some(Value::Bool(true)));
        }
        {
            let mut nav = lock(&self.nav);
            if let Some((t, from)) = nav.as_ref().filter(|(t, _)| t == target) {
                if here == *from {
                    return Ok(false);
                }
                tracing::warn!(
                    "toast click dropped: room {:?} was not the page loaded for it ({here}); {t:?}",
                    target.room
                );
                *nav = None;
                return Ok(true);
            }
        }
        let room = target.room.clone().unwrap_or_default();
        let origin = {
            let origins = lock(&self.origins);
            origins
                .rooms_up()
                .and_then(|up| up.get(&room).cloned())
                .filter(|o| origins.allowed(o).is_some())
        };
        let Some(origin) = origin else {
            tracing::warn!("toast click dropped: room {room} is not up");
            return Ok(true);
        };
        *lock(&self.nav) = Some((target.clone(), here));
        let opens = self.opens.get().cloned();
        if let Some(o) = &opens {
            o.hold();
        }
        let navigated = Url::parse(&origin)
            .map_err(|e| e.to_string())
            .and_then(|u| window.navigate(u).map_err(|e| e.to_string()));
        if let Err(e) = navigated {
            tracing::warn!("toast click dropped: room {room} did not load: {e}");
            if let Some(o) = &opens {
                o.release();
            }
            *lock(&self.nav) = None;
            return Ok(true);
        }
        Ok(false)
    }
}

/// A window as the page watches see it.
struct TauriPage(WebviewWindow);

impl TauriPage {
    /// Evaluate `js` in the page and wait for its JSON answer. Err when the page could not answer (mid-navigation).
    fn eval(&self, js: &str) -> Result<Option<Value>, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        self.0
            .eval_with_callback(js, move |out| {
                let _ = lock(&tx).send(out);
            })
            .map_err(|e| e.to_string())?;
        let out = rx.recv_timeout(LOOK_TIMEOUT).map_err(|e| e.to_string())?;
        if out.is_empty() {
            return Err("the page did not answer".into());
        }
        serde_json::from_str(&out)
            .map(Some)
            .map_err(|e| e.to_string())
    }
}

impl Page for TauriPage {
    fn look(&self) -> Result<Option<String>, String> {
        Ok(self
            .eval(inject::PAGE_MARK_JS)?
            .and_then(|v| v.as_str().map(str::to_string)))
    }
    fn reload(&self) {
        let _ = self.0.eval("location.reload()");
    }
    fn load(&self, url: &str) -> Result<(), String> {
        let url = Url::parse(url).map_err(|e| e.to_string())?;
        self.0.navigate(url).map_err(|e| e.to_string())
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        tracing::error!("thread {name} not started: {e}");
    }
}

/// An external page in the default browser, from Rust (no page holds an opener permission).
fn open_external(url: &str) {
    let url = url.to_string();
    spawn(
        "frame-external",
        move || match tauri_plugin_opener::open_url(&url, None::<&str>) {
            Ok(()) => tracing::info!("opened in the browser: {url}"),
            Err(e) => tracing::warn!("could not open {url} in the browser: {e}"),
        },
    );
}

// ---- instance.json (room/peer.py's frame proof) ------------------------------------------------------------------

/// `/proc/self/stat` field 22 (start time in clock ticks): the text after the last ')' starts at field 3.
fn stat_start_time(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(22 - 3)?.parse().ok()
}

/// `{pid, start_time, exe}` exactly as `room/peer.py` `_posix_marker` reads it.
fn instance_record() -> std::io::Result<Value> {
    let stat = std::fs::read_to_string("/proc/self/stat")?;
    let start = stat_start_time(&stat)
        .ok_or_else(|| std::io::Error::other("/proc/self/stat has no start time"))?;
    let exe = std::fs::canonicalize("/proc/self/exe")?;
    Ok(json!({"pid": std::process::id(), "start_time": start, "exe": exe.to_string_lossy()}))
}

/// Written atomically (tmp + rename), 0600, in the state folder.
fn write_instance(state: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let record = instance_record()?;
    let tmp = state.join("instance.json.tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    std::io::Write::write_all(&mut f, record.to_string().as_bytes())?;
    f.sync_all()?;
    std::fs::rename(tmp, state.join("instance.json"))
}

/// Removed at exit, only if it is still this process's.
fn remove_instance(state: &Path) {
    let path = state.join("instance.json");
    let mine = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v["pid"] == json!(std::process::id()));
    if mine {
        let _ = std::fs::remove_file(path);
    }
}

// ---- start-up -----------------------------------------------------------------------------------------------------

/// FNV-1a of the state folder, 12 hex digits: keys the single-instance bus name, as upstream keyed its mutex.
fn state_key(state: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in state.to_string_lossy().to_lowercase().bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:012x}", h & 0xffff_ffff_ffff)
}

fn dbus_id(state: &Path) -> String {
    format!("dev.tsar.frame.k{}", state_key(state))
}

/// NVIDIA + Wayland: WebKitGTK's DMA-BUF renderer draws a blank (or crashing) window on the proprietary driver
/// (tauri-apps/tauri#9394). Turned off only on an NVIDIA machine, only when the member has not set it either way, and
/// before any thread or GTK exists (`set_var` is only sound single-threaded).
fn nvidia_dmabuf_guard() {
    const VAR: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
    if std::env::var_os(VAR).is_none() && Path::new("/proc/driver/nvidia/version").exists() {
        std::env::set_var(VAR, "1");
    }
}

fn init_logging() {
    let file = startup::state_root().ok().and_then(|root| {
        startup::make_private_dir(&root).ok()?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("tsar-frame.log"))
            .ok()
    });
    let filter = tracing_subscriber::EnvFilter::try_from_env("TSAR_FRAME_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false);
    match file {
        Some(f) => builder.with_writer(Mutex::new(f)).init(),
        None => builder.with_writer(std::io::stderr).init(),
    }
}

/// The start page: `--url`, else the last-used room that answers, else the first, else the switchboard's console.
fn pick_start(http: &dyn Http, args: &Args, state: &Path) -> String {
    if let Some(url) = &args.url {
        return url.clone();
    }
    let rows = home::fetch_room_rows(http, &args.home, home::ROOMS_FETCH).unwrap_or_else(|| {
        tracing::warn!("the switchboard's room list did not answer; starting on its console");
        Vec::new()
    });
    let port = Url::parse(&args.home)
        .ok()
        .and_then(|u| u.port_or_known_default())
        .unwrap_or(8780);
    let last = home::read_last_room(state);
    home::pick_home(
        &home::rows_by_id(&rows),
        last.as_deref(),
        port,
        |id, origin| home::probe_room(http, id, origin),
    )
}

fn second_launch(frame: &Arc<Frame>, argv: Vec<String>) {
    let args = Args::try_parse_from(&argv);
    tracing::info!("second launch: {argv:?}");
    match args.ok().and_then(|a| a.open) {
        Some(url) => {
            let me = frame.clone();
            spawn("frame-open", move || {
                if !me.popout(&url) {
                    tracing::warn!("second launch's --open refused: {url}");
                }
            });
        }
        None => frame.raise_and_open(),
    }
}

/// The waiting page, then the cockpit, then the watches and the toasts.
fn run_session(frame: Arc<Frame>) {
    let home = frame.home_url();
    if frame.waiting.load(Ordering::SeqCst) {
        startup::finish("waiting_page", json!({"url": home}));
    }
    while frame.waiting.load(Ordering::SeqCst) && !frame.quitting.load(Ordering::SeqCst) {
        if home::daemon_up(frame.http.as_ref(), &home) {
            if let (Some(w), Ok(u)) = (frame.main_window(), Url::parse(&home)) {
                let _ = w.navigate(u);
            }
            frame.waiting.store(false, Ordering::SeqCst);
            tracing::info!("the room answered; loaded {home}");
        } else if frame.stop.wait(Duration::from_secs(2)) {
            return;
        }
    }
    let Some(window) = frame.main_window() else {
        return;
    };
    let (f1, w1) = (frame.clone(), window.clone());
    spawn("frame-render", move || {
        home::watch_first_render(&TauriPage(w1), &f1.stop, home::RENDER_WAIT, &mut |mark| {
            f1.rendered.store(true, Ordering::SeqCst);
            startup::finish(
                "rendered",
                json!({"mark": mark.chars().take(40).collect::<String>()}),
            );
        });
    });
    let f2 = frame.clone();
    spawn("frame-recovery", move || {
        let fallback = f2.home_url();
        home::watch_recovery(
            &TauriPage(window),
            &f2.stop,
            home::RECOVER_POLL,
            home::RECOVER_MISSING,
            &|| f2.rendered.load(Ordering::SeqCst),
            &|| lock(&f2.page).clone().unwrap_or_else(|| fallback.clone()),
            &|u| home::daemon_up(f2.http.as_ref(), u),
        );
    });
}

fn start_toasts(frame: Arc<Frame>) {
    let icon = frame.state.join("icon.png");
    let icon = std::fs::write(&icon, include_bytes!("../icons/128x128.png"))
        .ok()
        .map(|()| icon);
    let clicker = frame.clone();
    let on_click: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |tag: String| {
        if let Some(opens) = clicker.opens.get() {
            opens.click(&tag);
        }
        clicker.raise_and_open();
    });
    let notifier = toasts::DesktopNotifier::new(icon, on_click);
    spawn("frame-toasts", move || {
        let mut poller = toasts::Poller::new(&frame.state, notifier, &frame.named_room);
        let http = frame.http.clone();
        let fetch = move |url: &str| {
            home::get_json(http.as_ref(), url, FETCH_TOAST)
                .ok_or_else(|| format!("{url} did not answer"))
        };
        loop {
            frame.ensure_fresh();
            let rooms = lock(&frame.origins).rooms_up();
            poller.tick(rooms, &fetch);
            if frame.stop.wait(toasts::POLL) {
                return;
            }
        }
    });
}

/// The refresher: the room list (and so the IPC grants and the navigation rule) is kept current off the GUI thread.
fn start_refresher(frame: Arc<Frame>) {
    spawn("frame-rooms", move || loop {
        frame.ensure_fresh();
        if frame.stop.wait(popout::ROOMS_TTL) {
            return;
        }
    });
}

#[tauri::command]
async fn popout(app: AppHandle, url: String) -> bool {
    let frame = app.state::<Arc<Frame>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || frame.popout(&url))
        .await
        .unwrap_or(false)
}

#[tauri::command]
async fn set_title(app: AppHandle, window: WebviewWindow, text: String) -> bool {
    let frame = app.state::<Arc<Frame>>().inner().clone();
    let Ok(url) = window.url() else {
        return false;
    };
    let titled = tauri::async_runtime::spawn_blocking(move || {
        frame.ensure_fresh();
        let titled = lock(&frame.origins).titled(url.as_str());
        titled
    })
    .await
    .unwrap_or(false);
    if !titled {
        return false;
    }
    window.set_title(&home::clean_title(&text)).is_ok()
}

fn run(args: Args, argv: Vec<String>, st: &Arc<startup::Startup>) -> anyhow::Result<i32> {
    let state = startup::state_dir(args.state_dir.as_deref(), &args.room)?;
    st.begin(&state, &argv, startup::bound_from_env());
    startup::record("main_begin", json!({"state": state.display().to_string()}));
    let id = dbus_id(&state);
    if tray::name_has_owner(&format!("{id}.SingleInstance")) == Some(true) {
        // The plugin forwards the arguments to the running frame and exits this process.
        startup::finish("second_instance", json!({}));
    }
    let http: Arc<dyn Http> = Arc::new(UreqHttp);
    let home = pick_start(http.as_ref(), &args, &state);
    startup::record("home_picked", json!({"url": home}));
    let frame = Arc::new(Frame {
        http: http.clone(),
        state: state.clone(),
        switchboard: args.home.clone(),
        named_room: args.room.clone(),
        origins: Mutex::new(Origins::new(
            &home,
            vec![popout::origin_of(&args.home).unwrap_or_else(|| args.home.clone())],
        )),
        table: Mutex::default(),
        stop: StopEvent::default(),
        rendered: AtomicBool::new(false),
        waiting: AtomicBool::new(!home::daemon_up(http.as_ref(), &home)),
        quitting: AtomicBool::new(false),
        hide_on_close: AtomicBool::new(false),
        page: Mutex::new(None),
        last_room: Mutex::new(None),
        nav: Mutex::new(None),
        opens: OnceLock::new(),
        app: OnceLock::new(),
    });
    let sender = frame.clone();
    let _ = frame
        .opens
        .set(Arc::new(Opens::new(move |t| sender.open_in_page(t))));

    let (on_second, on_setup) = (frame.clone(), frame.clone());
    let app = tauri::Builder::default()
        .plugin(
            tauri_plugin_single_instance::Builder::new()
                .dbus_id(id)
                .callback(move |_app, argv, _cwd| second_launch(&on_second, argv))
                .build(),
        )
        .invoke_handler(tauri::generate_handler![popout, set_title])
        .setup(move |app| {
            let frame = on_setup;
            startup::record("mutex_claimed", json!({}));
            let _ = frame.app.set(app.handle().clone());
            app.manage(frame.clone());
            let known: Vec<String> = lock(&frame.origins).known().cloned().collect();
            for origin in known {
                frame.grant(&origin);
            }
            let waiting = frame.waiting.load(Ordering::SeqCst);
            let start = if waiting {
                String::new()
            } else {
                frame.home_url()
            };
            frame.build_window(popout::MAIN, &start)?;
            startup::record("window_created", json!({"waiting": waiting}));
            write_instance(&frame.state)?;
            startup::record("instance_written", json!({}));
            let hide = tray::choose_close() == tray::CloseAction::HideToTray;
            let tray_frame = frame.clone();
            match tray::build(app.handle(), TITLE, move |_app, id| match id {
                tray::OPEN => tray_frame.raise_and_open(),
                tray::QUIT => tray_frame.quit(),
                _ => {}
            }) {
                Ok(icon) => {
                    app.manage(icon);
                    frame.hide_on_close.store(hide, Ordering::SeqCst);
                    startup::record("tray_up", json!({"hide_on_close": hide}));
                }
                Err(e) => tracing::error!("tray unavailable, closing quits: {e}"),
            }
            start_refresher(frame.clone());
            start_toasts(frame.clone());
            let session = frame.clone();
            spawn("frame-session", move || run_session(session));
            tracing::info!("up: {}", frame.home_url());
            Ok(())
        })
        .build(tauri::generate_context!())?;
    startup::record("gui_starting", json!({}));
    let exit_frame = frame.clone();
    app.run(move |_app, event| {
        if let RunEvent::Exit = event {
            exit_frame.stop.set();
            remove_instance(&exit_frame.state);
            tracing::info!("down: quit");
        }
    });
    Ok(0)
}

fn main() -> std::process::ExitCode {
    nvidia_dmabuf_guard();
    let argv: Vec<String> = std::env::args().collect();
    let args = Args::parse();
    init_logging();
    let st = startup::Startup::new(
        Box::new(|code| std::process::exit(code)),
        Box::new(|text| toasts::notify_once(TITLE, text)),
    );
    startup::install(st.clone());
    startup::install_panic_hook();
    let code = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(args, argv[1..].to_vec(), &st)
    })) {
        Ok(Ok(code)) => {
            st.finish("exit", json!({"code": code}));
            code
        }
        Ok(Err(e)) => st.failed(&format!("{e:#}"), None),
        Err(_) => st.failed("a panic", Some("see the panic record above")),
    };
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_stat_start_time_is_field_22_even_with_spaces_in_the_name() {
        let stat = "4242 (tsar frame) S 1 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 3 0 987654 123 456";
        assert_eq!(stat_start_time(stat), Some(987_654));
        assert_eq!(stat_start_time("garbage"), None);
    }

    #[test]
    fn main_instance_record_has_exactly_the_fields_peer_reads() {
        let record = instance_record().unwrap();
        let own: Value = serde_json::from_str(
            &std::fs::read_to_string("/proc/self/stat")
                .map(|s| json!({"start": stat_start_time(&s)}).to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(record["pid"], json!(std::process::id()));
        assert_eq!(record["start_time"], own["start"]);
        assert!(record["start_time"].as_u64().unwrap() > 0);
        let exe = record["exe"].as_str().unwrap();
        assert!(Path::new(exe).is_absolute());
        assert_eq!(
            Path::new(exe),
            std::fs::canonicalize("/proc/self/exe").unwrap()
        );
        assert_eq!(record.as_object().unwrap().len(), 3);
    }

    #[test]
    fn main_instance_json_is_private_and_removed_only_when_ours() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        write_instance(dir.path()).unwrap();
        let path = dir.path().join("instance.json");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::write(
            &path,
            r#"{"pid": 1, "start_time": 1, "exe": "/x/tsar-frame"}"#,
        )
        .unwrap();
        remove_instance(dir.path());
        assert!(path.exists(), "another process's marker is left alone");
        write_instance(dir.path()).unwrap();
        remove_instance(dir.path());
        assert!(!path.exists());
    }

    #[test]
    fn main_the_bus_name_is_keyed_by_the_state_folder() {
        let a = dbus_id(Path::new("/home/x/.local/state/tsar/frame"));
        let b = dbus_id(Path::new("/tmp/test-state"));
        assert_ne!(a, b);
        assert!(a.starts_with("dev.tsar.frame.k") && a.len() == "dev.tsar.frame.k".len() + 12);
        assert!(a
            .split('.')
            .all(|part| !part.is_empty() && !part.starts_with(|c: char| c.is_ascii_digit())));
    }

    #[test]
    fn main_flags_parse_as_the_plan_names_them() {
        let a = Args::try_parse_from(["tsar-frame"]).unwrap();
        assert_eq!(
            (a.room.as_str(), a.home.as_str(), a.raise),
            ("tsar", SWITCHBOARD, false)
        );
        let b = Args::try_parse_from([
            "tsar-frame",
            "--raise",
            "--open",
            "http://127.0.0.1:8787/x",
            "--state-dir",
            "/tmp/s",
            "--room",
            "k",
        ])
        .unwrap();
        assert!(b.raise);
        assert_eq!(b.open.as_deref(), Some("http://127.0.0.1:8787/x"));
        assert_eq!(b.state_dir.as_deref(), Some(Path::new("/tmp/s")));
    }
}
