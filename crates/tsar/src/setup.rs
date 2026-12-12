//! `tsar setup [--claude | --codex | --both] [--dry-run] …`: the Linux counterpart of upstream's Setup.exe
//! (`distro/preview/installer.iss`) and its bootstrap (`distro/preview/bootstrap.py`), as one run of probe-then-act stages.
//!
//! Every stage first PROBES what is there and skips when it is already right, acts when it is absent, and refuses by
//! name, changing nothing, when something else is there. The seeding is the engine's own (one implementation, not
//! two): `room.init`, `room.bundled_room widen`, `room.pin_codex`, `room.preflight`, `room.codeboard_runtime_cache
//! verify`, `room.install`, `room.vendor_mcp`. Stages, in order:
//!
//! ```text
//! clone     $XDG_DATA_HOME/tsar/src: cloned from the workspace repo (a local path), or fetched and fast-forwarded
//! venv      src/.venv with requirements.txt, through uv OFFLINE and with Python downloads off
//! seed      room.init --preview (fresh) | room.bundled_room widen (a widening) | done; a narrowing or swap is refused
//! zone      the machine's zone (/etc/localtime) goes to room.init on a fresh machine; later it is only reported
//! pin       Codex only: room.pin_codex on the REAL codex (the mise-resolved target, never the wrapper)
//! preflight room.preflight.require()
//! cache     room.codeboard_runtime_cache verify; a missing download is refused with the prepare line to run yourself
//! install   room.install <main sha> (skipped when that sha is already selected)
//! path      app/path.txt: install's folders plus the command-wrapper folders of claude/codex, ~/.local/bin and tsar's own
//!           folder (units under linger start before Hyprland exports PATH)
//! units     tsar-switchboard.service and tsar-room@.service rendered into $XDG_CONFIG_HOME/systemd/user
//! mcp       room.vendor_mcp, only with --signed-in (the person's word that they signed in, as upstream's flag)
//! secrets   switchboard_secret/ and keys/ narrowed to 0700 folders and 0600 files where they are wider
//! start     daemon-reload, then the switchboard started (or restarted when this run changed something it reads), and
//!           a running bundled room restarted when this run changed something; skipped with --no-start
//! ```
//!
//! It never downloads anything: the clone source must be a local repository, uv runs offline with Python downloads off,
//! and the Code Map runtime is only verified. `--dry-run` probes and prints what each stage would do; it writes nothing.
//! A re-run repairs and never overwrites member data. Exit codes, as the bootstrap: 0 done, 1 refused, 2 failed.

use std::path::{Path, PathBuf};

use crate::doctor;
use crate::paths::Roots;
use crate::room;
use crate::units;

pub const UNIVERSAL_DOCS: [&str; 2] = ["Team_Working_Rules.md", "Stop_And_Ask.md"];
/// The sample room's own files in the clone, kept out of git status (bootstrap.exclude_room_files).
pub const ROOM_FILES: [&str; 5] = [
    "/CLAUDE.md",
    "/AGENTS.md",
    "/canon/BOOT.md",
    "/canon/changelog/",
    "/canon/foundation/",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pref {
    Claude,
    Codex,
    Both,
}

impl Pref {
    pub fn word(self) -> &'static str {
        match self {
            Pref::Claude => "claude",
            Pref::Codex => "codex",
            Pref::Both => "both",
        }
    }
    pub fn from_word(w: &str) -> Option<Pref> {
        match w {
            "claude" => Some(Pref::Claude),
            "codex" => Some(Pref::Codex),
            "both" => Some(Pref::Both),
            _ => None,
        }
    }
    pub fn providers(self) -> &'static [&'static str] {
        match self {
            Pref::Claude => &["claude"],
            Pref::Codex => &["codex"],
            Pref::Both => &["claude", "codex"],
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub pref: Option<Pref>,
    pub dry_run: bool,
    pub source: Option<PathBuf>,
    pub runtime_cache: Option<PathBuf>,
    pub signed_in: bool,
    pub no_start: bool,
}

/// One stage's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Skipped(String),
    Done(String),
    Would(String),
    Refused(String, String),
    Failed(String, String),
}

impl Outcome {
    fn word(&self) -> &'static str {
        match self {
            Outcome::Skipped(_) => "ok",
            Outcome::Done(_) => "done",
            Outcome::Would(_) => "would",
            Outcome::Refused(..) => "REFUSED",
            Outcome::Failed(..) => "FAILED",
        }
    }
    fn stops(&self) -> bool {
        matches!(self, Outcome::Refused(..) | Outcome::Failed(..))
    }
}

fn refused(m: impl Into<String>, hint: impl Into<String>) -> Outcome {
    Outcome::Refused(m.into(), hint.into())
}

fn failed(m: impl Into<String>, hint: impl Into<String>) -> Outcome {
    Outcome::Failed(m.into(), hint.into())
}

/// The one door to child processes; a test replaces it.
pub trait Runner {
    /// Run `argv` in `cwd` with `env` added: (exit code, stdout and stderr together). 127 when it cannot start.
    fn run(&self, argv: &[String], cwd: Option<&Path>, env: &[(String, String)]) -> (i32, String);
}

pub struct RealRunner;

impl Runner for RealRunner {
    fn run(&self, argv: &[String], cwd: Option<&Path>, env: &[(String, String)]) -> (i32, String) {
        let mut cmd = std::process::Command::new(&argv[0]);
        cmd.args(&argv[1..]).stdin(std::process::Stdio::null());
        if let Some(d) = cwd {
            cmd.current_dir(d);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        match cmd.output() {
            Ok(o) => {
                let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&o.stderr));
                (o.status.code().unwrap_or(-1), text)
            }
            Err(e) => (127, format!("{} could not start: {e}", argv[0])),
        }
    }
}

pub struct Setup<'a> {
    pub roots: Roots,
    pub opts: Options,
    pub tsar: PathBuf,
    pub runner: &'a dyn Runner,
    pub machine: &'a dyn doctor::Machine,
    /// The systemd and machine doors for the start stage; None means the stage is skipped.
    pub lifecycle: Option<(&'a dyn room::Systemd, &'a dyn room::World)>,
    /// The PATH children inherit, before tsar's own folder is put in front.
    pub path: String,
    pub localtime_zone: Option<String>,
    pub default_source: Option<PathBuf>,
    changed: Vec<&'static str>,
}

fn s(v: &str) -> String {
    v.to_string()
}

fn tail(text: &str) -> String {
    let t = text.trim();
    let start = t.char_indices().rev().nth(299).map(|(i, _)| i).unwrap_or(0);
    t[start..].to_string()
}

/// The zone name /etc/localtime links to (`…/zoneinfo/America/Los_Angeles` -> `America/Los_Angeles`).
pub fn zone_from_link(target: &Path) -> Option<String> {
    let t = target.to_str()?;
    let (_, zone) = t.split_once("zoneinfo/")?;
    let zone = zone.strip_prefix("posix/").unwrap_or(zone);
    (!zone.is_empty() && zone.split('/').all(|p| !p.is_empty() && p != ".."))
        .then(|| zone.to_string())
}

/// Read a JSON file: None when absent, Err when present and unreadable.
fn json_file(path: &Path) -> Result<Option<serde_json::Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => serde_json::from_str(&t)
            .map(Some)
            .map_err(|e| format!("{} will not read ({e})", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} will not read ({e})", path.display())),
    }
}

/// What the seed stage must do, from the two seeded files (bootstrap.seed_probe, ported).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeedPlan {
    Init(Pref),
    Widen(Pref),
    Done(Pref),
    Refuse(String, String),
}

pub fn seed_plan(
    config: Option<&serde_json::Value>,
    trigger: Option<&serde_json::Value>,
    product_root: &Path,
    wanted: Option<Pref>,
) -> SeedPlan {
    let show = "do not delete or edit anything; run `tsar doctor` and raise it";
    match (config, trigger) {
        (None, None) => match wanted {
            Some(p) => SeedPlan::Init(p),
            None => SeedPlan::Refuse(
                s("this machine is not seeded yet"),
                s("choose: tsar setup --claude | --codex | --both"),
            ),
        },
        (Some(_), None) | (None, Some(_)) => {
            SeedPlan::Refuse(s("the machine is partly seeded"), s(show))
        }
        (Some(config), Some(trigger)) => {
            let held_root = config
                .get("product_root")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let same_root = crate::paths::realpath(Path::new(held_root))
                == crate::paths::realpath(product_root);
            let roster_empty = trigger
                .get("roster")
                .and_then(|r| r.as_array())
                .map(|a| a.is_empty())
                .unwrap_or(false);
            if !same_root || !roster_empty {
                return SeedPlan::Refuse(
                    s("this machine was seeded for something else"),
                    s("setup never overwrites it"),
                );
            }
            let held = trigger
                .get("preference")
                .and_then(|v| v.as_str())
                .and_then(Pref::from_word);
            let vendors = config.get("vendors").and_then(|v| v.as_str());
            let Some(held) = held else {
                return SeedPlan::Refuse(
                    s("bundled_room.json names no preference this setup knows"),
                    s(show),
                );
            };
            let wanted = wanted.unwrap_or(held);
            if let Some(v) = vendors {
                if v != held.word() && !(v == "both" && wanted == Pref::Both) {
                    return SeedPlan::Refuse(
                        format!(
                            "this machine's vendors setting ({v}) does not match its seed ({})",
                            held.word()
                        ),
                        s(show),
                    );
                }
            }
            if held == wanted && vendors == Some(wanted.word()) {
                SeedPlan::Done(held)
            } else {
                SeedPlan::Widen(wanted)
            }
        }
    }
}

/// path.txt's line: the folders already there (install's python and git), then `extra`, each once, each existing,
/// absolute and free of the characters the launcher refuses. -> the line, and the folders left out with why.
pub fn merge_path_line(existing: &str, extra: &[PathBuf]) -> (String, Vec<String>) {
    let mut out: Vec<String> = Vec::new();
    let mut skipped = Vec::new();
    let candidates = existing
        .trim()
        .split(';')
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .chain(extra.iter().cloned());
    for dir in candidates {
        let d = dir.display().to_string();
        if out.contains(&d) {
            continue;
        }
        if !dir.is_absolute()
            || d.contains([
                ';', ':', '"', '%', '<', '>', '{', '}', '|', '*', '?', '\n', '\r',
            ])
        {
            skipped.push(format!("{d}: a character path.txt cannot carry"));
        } else if !dir.is_dir() {
            skipped.push(format!("{d}: not a folder"));
        } else {
            out.push(d);
        }
    }
    (out.join(";"), skipped)
}

/// The info/exclude lines still missing (bootstrap.exclude_room_files).
pub fn missing_excludes(held: &str) -> Vec<&'static str> {
    ROOM_FILES
        .iter()
        .copied()
        .filter(|l| !held.lines().any(|h| h == *l))
        .collect()
}

impl<'a> Setup<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        roots: Roots,
        opts: Options,
        tsar: PathBuf,
        runner: &'a dyn Runner,
        machine: &'a dyn doctor::Machine,
        lifecycle: Option<(&'a dyn room::Systemd, &'a dyn room::World)>,
        path: String,
        localtime_zone: Option<String>,
        default_source: Option<PathBuf>,
    ) -> Setup<'a> {
        Setup {
            roots,
            opts,
            tsar,
            runner,
            machine,
            lifecycle,
            path,
            localtime_zone,
            default_source,
            changed: vec![],
        }
    }

    fn src(&self) -> &Path {
        &self.roots.product_root
    }

    fn py(&self) -> PathBuf {
        self.src().join(".venv").join("bin").join("python")
    }

    fn cache(&self) -> PathBuf {
        self.opts
            .runtime_cache
            .clone()
            .unwrap_or_else(|| self.roots.cache_root.join("codeboard-runtime"))
    }

    fn machine_file(&self, name: &str) -> PathBuf {
        self.roots.data_root.join("machine").join(name)
    }

    fn env(&self) -> Vec<(String, String)> {
        let own = self
            .tsar
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        vec![
            (s("PATH"), format!("{own}:{}", self.path)),
            (s("UV_OFFLINE"), s("1")),
            (s("UV_PYTHON_DOWNLOADS"), s("never")),
        ]
    }

    fn run(&self, argv: &[String], cwd: Option<&Path>) -> (i32, String) {
        tracing::info!(argv = ?argv, "setup runs");
        self.runner.run(argv, cwd, &self.env())
    }

    fn git(&self, args: &[&str]) -> (i32, String) {
        let mut argv = vec![s("git"), s("-C"), self.src().display().to_string()];
        argv.extend(args.iter().map(|a| s(a)));
        self.run(&argv, None)
    }

    fn engine(&self, args: &[&str]) -> (i32, String) {
        let mut argv = vec![self.py().display().to_string()];
        argv.extend(args.iter().map(|a| s(a)));
        self.run(&argv, Some(self.src()))
    }

    fn mark(&mut self, stage: &'static str) {
        self.changed.push(stage);
    }

    // ---------------------------------------------------------------------------------------------------- stages

    fn source(&self) -> Result<PathBuf, Outcome> {
        let src = self
            .opts
            .source
            .clone()
            .or_else(|| self.default_source.clone())
            .ok_or_else(|| {
                refused(
                    "no source repository is known",
                    "name it: tsar setup --source /path/to/situation-room-rs",
                )
            })?;
        if !src.is_absolute() || !(src.join(".git").exists() || src.join("HEAD").is_file()) {
            return Err(refused(
                format!("{} is not a local git repository; setup never downloads, so the source must be one", src.display()),
                "clone it yourself, then: tsar setup --source <that folder>",
            ));
        }
        Ok(src)
    }

    fn stage_clone(&mut self) -> Outcome {
        let src = self.src().to_path_buf();
        if !src.exists() {
            let source = match self.source() {
                Ok(s) => s,
                Err(o) => return o,
            };
            let line = format!(
                "git clone --branch main {} {}",
                source.display(),
                src.display()
            );
            if self.opts.dry_run {
                return Outcome::Would(line);
            }
            let (code, out) = self.run(
                &[
                    s("git"),
                    s("clone"),
                    s("--quiet"),
                    s("--branch"),
                    s("main"),
                    source.display().to_string(),
                    src.display().to_string(),
                ],
                None,
            );
            if code != 0 {
                return failed(
                    format!("git clone failed: {}", tail(&out)),
                    "run tsar setup again",
                );
            }
            if let Some(o) = self.exclude_room_files() {
                return o;
            }
            self.mark("clone");
            return Outcome::Done(format!("cloned {} (main)", source.display()));
        }
        let (code, top) = self.git(&["rev-parse", "--show-toplevel"]);
        if code != 0
            || crate::paths::realpath(Path::new(top.trim())) != crate::paths::realpath(&src)
        {
            return refused(
                format!("{} exists and is not a git clone", src.display()),
                "setup never replaces it; move it aside yourself",
            );
        }
        if let Some(want) = self.opts.source.as_ref() {
            let (_, origin) = self.git(&["remote", "get-url", "origin"]);
            if crate::paths::realpath(Path::new(origin.trim())) != crate::paths::realpath(want) {
                return refused(
                    format!(
                        "{} is a clone of {}, not {}",
                        src.display(),
                        origin.trim(),
                        want.display()
                    ),
                    "setup never re-points a clone",
                );
            }
        }
        let (_, branch) = self.git(&["symbolic-ref", "--short", "HEAD"]);
        if branch.trim() != "main" {
            return refused(
                format!("{} is on {:?}, not main", src.display(), branch.trim()),
                "git -C <src> switch main",
            );
        }
        let (_, dirty) = self.git(&["status", "--porcelain", "--untracked-files=no"]);
        if !dirty.trim().is_empty() {
            return refused(
                format!(
                    "{} has changes of its own; setup never overwrites them",
                    src.display()
                ),
                "commit or stash them in that clone, then run setup again",
            );
        }
        if self.opts.dry_run {
            return Outcome::Would(s("git fetch origin main, then fast-forward if it moved"));
        }
        let ex = self.exclude_room_files();
        let (code, out) = self.git(&["fetch", "--quiet", "origin", "main"]);
        if code != 0 {
            return failed(
                format!("git fetch failed: {}", tail(&out)),
                "run tsar setup again",
            );
        }
        let (_, head) = self.git(&["rev-parse", "HEAD"]);
        let (_, theirs) = self.git(&["rev-parse", "origin/main"]);
        if head.trim() == theirs.trim() {
            return ex.unwrap_or_else(|| {
                Outcome::Skipped(format!(
                    "up to date at {}",
                    &head.trim()[..head.trim().len().min(12)]
                ))
            });
        }
        if self
            .git(&["merge-base", "--is-ancestor", "HEAD", "origin/main"])
            .0
            != 0
        {
            return refused(
                "the clone's main has diverged from the source's main",
                "setup never rewrites history; resolve it in the clone",
            );
        }
        let (code, out) = self.git(&["merge", "--ff-only", "--quiet", "origin/main"]);
        if code != 0 {
            return failed(
                format!("fast-forward failed: {}", tail(&out)),
                "run tsar setup again",
            );
        }
        self.mark("clone");
        Outcome::Done(format!(
            "fast-forwarded to {}",
            &theirs.trim()[..theirs.trim().len().min(12)]
        ))
    }

    /// Add the sample room's file names to the clone's own info/exclude, only the missing lines. -> a failure, or None.
    fn exclude_room_files(&mut self) -> Option<Outcome> {
        let (code, rel) = self.git(&["rev-parse", "--git-path", "info/exclude"]);
        if code != 0 || rel.trim().is_empty() {
            return Some(failed(
                "git did not name the clone's exclude file",
                "run tsar setup again",
            ));
        }
        let path = self.src().join(rel.trim());
        let held = std::fs::read_to_string(&path).unwrap_or_default();
        let missing = missing_excludes(&held);
        if missing.is_empty() {
            return None;
        }
        let mut text = held.clone();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        for l in missing {
            text.push_str(l);
            text.push('\n');
        }
        if let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        if let Err(e) = std::fs::write(&path, text) {
            return Some(failed(
                format!("{} could not be updated ({e})", path.display()),
                "run tsar setup again",
            ));
        }
        None
    }

    fn stage_venv(&mut self) -> Outcome {
        let py = self.py();
        let venv = self.src().join(".venv");
        let req = self.src().join("requirements.txt");
        if self.opts.dry_run {
            return if py.exists() {
                Outcome::Would(s("uv pip install --offline -r requirements.txt (a no-op when it is already satisfied)"))
            } else {
                Outcome::Would(format!(
                    "uv venv --python 3.13 --no-python-downloads {}, then uv pip install --offline",
                    venv.display()
                ))
            };
        }
        let mut made = false;
        if !py.exists() {
            let (code, out) = self.run(
                &[
                    s("uv"),
                    s("venv"),
                    s("--quiet"),
                    s("--python"),
                    s("3.13"),
                    s("--no-python-downloads"),
                    venv.display().to_string(),
                ],
                Some(self.src()),
            );
            if code != 0 {
                return refused(
                    format!("uv could not make the venv without a download: {}", tail(&out)),
                    "install Python 3.13 yourself (uv python install 3.13), then run tsar setup again",
                );
            }
            made = true;
        }
        let (code, out) = self.run(
            &[
                s("uv"),
                s("pip"),
                s("install"),
                s("--offline"),
                s("--python"),
                py.display().to_string(),
                s("-r"),
                req.display().to_string(),
            ],
            Some(self.src()),
        );
        if code != 0 {
            return refused(
                format!(
                    "the room's packages are not in uv's cache and setup never downloads: {}",
                    tail(&out)
                ),
                format!(
                    "fetch them yourself: uv pip install --python {} -r {}",
                    py.display(),
                    req.display()
                ),
            );
        }
        // uv names what it changed ("Installed N", "Uninstalled N"); a satisfied venv reads "Checked"/"Audited".
        if made || out.contains("Installed ") || out.contains("Uninstalled ") {
            self.mark("venv");
            Outcome::Done(s("venv ready"))
        } else {
            Outcome::Skipped(s("venv satisfied"))
        }
    }

    fn stage_seed(&mut self) -> Outcome {
        let config = match json_file(&self.machine_file("config.json")) {
            Ok(v) => v,
            Err(e) => return refused(e, "do not delete it; run `tsar doctor` and raise it"),
        };
        let trigger = match json_file(&self.machine_file("bundled_room.json")) {
            Ok(v) => v,
            Err(e) => return refused(e, "do not delete it; run `tsar doctor` and raise it"),
        };
        match seed_plan(
            config.as_ref(),
            trigger.as_ref(),
            self.src(),
            self.opts.pref,
        ) {
            SeedPlan::Refuse(m, h) => refused(m, h),
            SeedPlan::Done(p) => Outcome::Skipped(format!("seeded for {}", p.word())),
            SeedPlan::Widen(p) => {
                if self.opts.dry_run {
                    return Outcome::Would(format!(
                        "python -m room.bundled_room widen {}",
                        p.word()
                    ));
                }
                let (code, out) = self.engine(&["-m", "room.bundled_room", "widen", p.word()]);
                if code != 0 {
                    return refused(
                        format!("room.bundled_room widen refused: {}", tail(&out)),
                        "nothing else was changed",
                    );
                }
                self.mark("seed");
                Outcome::Done(format!("widened to {}", p.word()))
            }
            SeedPlan::Init(p) => {
                let docs = self
                    .src()
                    .join("distro")
                    .join("preview")
                    .join("starter_docs");
                let mut args: Vec<String> = vec![
                    s("-m"),
                    s("room.init"),
                    s("--universal"),
                    docs.display().to_string(),
                    s("--universal-docs"),
                ];
                args.extend(UNIVERSAL_DOCS.iter().map(|d| s(d)));
                args.extend([
                    s("--product-root"),
                    self.src().display().to_string(),
                    s("--preview"),
                    s("--provider"),
                    s(p.word()),
                ]);
                if let Some(z) = &self.localtime_zone {
                    args.extend([s("--time-zone"), z.clone()]);
                }
                if self.opts.dry_run {
                    return Outcome::Would(format!("python {}", args.join(" ")));
                }
                let frame_path = format!(
                    "{}:{}",
                    self.tsar
                        .parent()
                        .map(|d| d.display().to_string())
                        .unwrap_or_default(),
                    self.path
                );
                if doctor::which_in(&frame_path, "tsar-frame").is_none() {
                    return refused(
                        "tsar-frame is neither beside tsar nor on PATH; room.init requires the cockpit frame",
                        "install the tsar package (it ships tsar-frame), then run tsar setup again",
                    );
                }
                let argv: Vec<&str> = args.iter().map(String::as_str).collect();
                let (code, out) = self.engine(&argv);
                if code != 0 {
                    return refused(
                        format!("room.init refused: {}", tail(&out)),
                        "setup stopped before changing anything else",
                    );
                }
                self.mark("seed");
                Outcome::Done(format!("seeded for {}", p.word()))
            }
        }
    }

    fn stage_zone(&self) -> Outcome {
        let Some(zone) = &self.localtime_zone else {
            return Outcome::Skipped(s("/etc/localtime names no zone; the engine reads UTC"));
        };
        match json_file(&self.machine_file("config.json")) {
            Ok(Some(c)) => {
                let held = c.get("time_zone").and_then(|v| v.as_str()).unwrap_or("UTC");
                if held == zone {
                    Outcome::Skipped(format!("time_zone {zone}"))
                } else {
                    Outcome::Skipped(format!(
                        "time_zone is {held}, this machine is {zone}; setup leaves it. To follow the machine: env -C {} {} -m room.set_zone {zone}",
                        self.src().display(),
                        self.py().display()
                    ))
                }
            }
            _ => Outcome::Skipped(format!("{zone} goes to room.init")),
        }
    }

    fn wants_codex(&self, config: Option<&serde_json::Value>) -> bool {
        let held = config
            .and_then(|c| c.get("vendors"))
            .and_then(|v| v.as_str())
            .and_then(Pref::from_word);
        self.opts
            .pref
            .or(held)
            .map(|p| p.providers().contains(&"codex"))
            .unwrap_or(false)
    }

    fn stage_pin(&mut self) -> Outcome {
        let config = json_file(&self.machine_file("config.json")).ok().flatten();
        if !self.wants_codex(config.as_ref()) {
            return Outcome::Skipped(s("Codex not selected"));
        }
        let real = match doctor::real_vendor(self.machine, "codex", &self.roots.home) {
            Ok(p) => p,
            Err((why, fix)) => return refused(format!("codex cannot be pinned: {why}"), fix),
        };
        let pin = config.as_ref().and_then(|c| c.get("codex_pin"));
        if let Some(pin) = pin {
            let held = pin.get("exe").and_then(|v| v.as_str()).unwrap_or_default();
            return if crate::paths::realpath(Path::new(held)) == crate::paths::realpath(&real) {
                Outcome::Skipped(format!("codex pinned at {held}"))
            } else {
                refused(
                    format!("codex is already pinned to a different build ({held})"),
                    "setup never replaces a pin",
                )
            };
        }
        let exe = real.display().to_string();
        if self.opts.dry_run {
            return Outcome::Would(format!("python -m room.pin_codex --exe {exe}"));
        }
        let (code, out) = self.engine(&["-m", "room.pin_codex", "--exe", &exe]);
        if code != 0 {
            return failed(
                format!("room.pin_codex did not pin codex: {}", tail(&out)),
                "run tsar setup again",
            );
        }
        self.mark("pin");
        Outcome::Done(format!("codex pinned at {exe}"))
    }

    fn stage_preflight(&self) -> Outcome {
        if self.opts.dry_run {
            return Outcome::Would(s("room.preflight.require()"));
        }
        let (code, out) = self.engine(&["-c", "from room import preflight; preflight.require()"]);
        if code != 0 {
            return refused(
                format!("preflight: {}", tail(&out)),
                "follow the line above, then run tsar setup again",
            );
        }
        Outcome::Skipped(s("the launch prerequisites hold"))
    }

    fn prepare_line(&self) -> String {
        format!(
            "env -C {} {} -m room.codeboard_runtime_cache prepare --cache {}",
            self.src().display(),
            self.py().display(),
            self.cache().display()
        )
    }

    fn stage_cache(&self) -> Outcome {
        let cache = self.cache().display().to_string();
        if self.opts.dry_run {
            return Outcome::Would(format!(
                "room.codeboard_runtime_cache verify --cache {cache}"
            ));
        }
        let (code, out) = self.engine(&[
            "-m",
            "room.codeboard_runtime_cache",
            "verify",
            "--cache",
            &cache,
        ]);
        if code != 0 {
            return refused(
                format!(
                    "the Code Map runtime is not in {cache} and setup never downloads it: {}",
                    tail(&out)
                ),
                format!(
                    "fetch it yourself (the one step that uses the network): {}",
                    self.prepare_line()
                ),
            );
        }
        Outcome::Skipped(format!("verified {cache}"))
    }

    fn stage_install(&mut self) -> Outcome {
        if self.opts.dry_run {
            return Outcome::Would(format!(
                "python -m room.install <main sha> --runtime-cache {}",
                self.cache().display()
            ));
        }
        let (code, wanted) = self.git(&["rev-parse", "--verify", "main^{commit}"]);
        let wanted = wanted.trim().to_string();
        if code != 0 || wanted.len() != 40 {
            return refused(
                "main does not resolve to a commit in the clone",
                "the clone is incomplete; run tsar setup again",
            );
        }
        let (code, out) = self.engine(&["-m", "room.install", "--status"]);
        let current = out
            .lines()
            .last()
            .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .and_then(|v| v.get("current").cloned());
        let Some(current) = current.filter(|_| code == 0) else {
            return failed(
                format!(
                    "room.install --status gave no readable answer: {}",
                    tail(&out)
                ),
                "run tsar setup again",
            );
        };
        if let Some(e) = current.get("error").and_then(|e| e.as_str()) {
            return refused(
                format!("the installed version is unusable: {e}"),
                "do not change it; run `tsar doctor` and raise it",
            );
        }
        let held = current
            .get("ref")
            .and_then(|r| r.as_str())
            .map(str::to_string);
        if held.as_deref() == Some(wanted.as_str()) {
            return Outcome::Skipped(format!("{} already selected", &wanted[..12]));
        }
        if let Some(h) = &held {
            if self.git(&["merge-base", "--is-ancestor", h, &wanted]).0 != 0 {
                return refused(
                    format!(
                        "the installed version ({}) is not an earlier version of this clone ({})",
                        &h[..8.min(h.len())],
                        &wanted[..8]
                    ),
                    "setup does not replace it",
                );
            }
        }
        let cache = self.cache().display().to_string();
        let (code, out) = self.engine(&["-m", "room.install", &wanted, "--runtime-cache", &cache]);
        if code != 0 {
            return failed(
                format!("room.install failed: {}", tail(&out)),
                "run tsar setup again, which finishes or repairs it",
            );
        }
        self.mark("install");
        Outcome::Done(format!("installed and selected {}", &wanted[..12]))
    }

    /// The folders that hold the vendor command wrappers (not their targets), ~/.local/bin, and tsar's own folder.
    fn extra_path(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for v in ["claude", "codex"] {
            if let Some(dir) = self
                .machine
                .which(v)
                .and_then(|p| p.parent().map(Path::to_path_buf))
            {
                out.push(dir);
            }
        }
        out.push(self.roots.home.join(".local").join("bin"));
        if let Some(d) = self.tsar.parent() {
            out.push(d.to_path_buf());
        }
        out
    }

    fn stage_path(&mut self) -> Outcome {
        let file = self.roots.app_root.join("path.txt");
        let held = std::fs::read_to_string(&file).unwrap_or_default();
        let (line, skipped) = merge_path_line(&held, &self.extra_path());
        let note = if skipped.is_empty() {
            String::new()
        } else {
            format!(" (left out: {})", skipped.join("; "))
        };
        if held.trim() == line {
            return Outcome::Skipped(format!("{line}{note}"));
        }
        if self.opts.dry_run {
            return Outcome::Would(format!("{} := {line}{note}", file.display()));
        }
        if !self.roots.app_root.is_dir() {
            return failed(
                format!(
                    "{} does not exist; room.install makes it",
                    self.roots.app_root.display()
                ),
                "run tsar setup again",
            );
        }
        let tmp = self
            .roots
            .app_root
            .join(format!(".path.txt.{}", std::process::id()));
        if let Err(e) =
            std::fs::write(&tmp, format!("{line}\n")).and_then(|_| std::fs::rename(&tmp, &file))
        {
            let _ = std::fs::remove_file(&tmp);
            return failed(
                format!("{} could not be written ({e})", file.display()),
                "run tsar setup again",
            );
        }
        self.mark("path");
        Outcome::Done(format!("{line}{note}"))
    }

    fn stage_units(&mut self) -> Outcome {
        let dir = self.roots.units_dir.clone();
        if self.opts.dry_run {
            let mut would = Vec::new();
            for (name, text) in [
                (
                    units::SWITCHBOARD_UNIT,
                    units::render_switchboard(&self.tsar, &self.roots),
                ),
                (
                    units::ROOM_TEMPLATE,
                    units::render_room_template(&self.tsar, &self.roots),
                ),
            ] {
                let text = match text {
                    Ok(t) => t,
                    Err(e) => {
                        return refused(e.to_string(), "install tsar at a path without quotes")
                    }
                };
                let path = dir.join(name);
                match std::fs::read_to_string(&path) {
                    Ok(old) if old == text => {}
                    Ok(old) if !old.starts_with(units::MARKER) => {
                        return refused(
                            units::UnitError::Foreign(path).to_string(),
                            "move it aside yourself",
                        )
                    }
                    _ => would.push(path.display().to_string()),
                }
            }
            return if would.is_empty() {
                Outcome::Skipped(s("units current"))
            } else {
                Outcome::Would(format!("write {}", would.join(", ")))
            };
        }
        match units::render_all(&dir, &self.tsar, &self.roots) {
            Ok(changed) if changed.is_empty() => {
                Outcome::Skipped(format!("units current in {}", dir.display()))
            }
            Ok(changed) => {
                self.mark("units");
                Outcome::Done(format!(
                    "wrote {}",
                    changed
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }
            Err(e) => refused(
                e.to_string(),
                "move the other file aside yourself, then run tsar setup again",
            ),
        }
    }

    fn stage_mcp(&mut self) -> Outcome {
        let config = json_file(&self.machine_file("config.json")).ok().flatten();
        let held = config
            .as_ref()
            .and_then(|c| c.get("vendors"))
            .and_then(|v| v.as_str())
            .and_then(Pref::from_word);
        let Some(pref) = self.opts.pref.or(held) else {
            return Outcome::Skipped(s("no provider selected yet"));
        };
        if !self.opts.signed_in {
            return Outcome::Skipped(format!(
                "the canon MCP entry is written after you sign in to {}: then run tsar setup --signed-in",
                pref.providers().join(" and ")
            ));
        }
        let mut wrote = Vec::new();
        for p in pref.providers() {
            if self.opts.dry_run {
                wrote.push(format!("room.vendor_mcp --{p} --signed-in"));
                continue;
            }
            let flag = format!("--{p}");
            let (code, out) = self.engine(&["-m", "room.vendor_mcp", &flag, "--signed-in"]);
            let outcome = out
                .lines()
                .last()
                .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .and_then(|v| v.get(*p).and_then(|o| o.as_str()).map(str::to_string));
            match outcome {
                Some(o) if o.starts_with("refused") => {
                    return refused(format!("{p}: {o}"), "nothing was overwritten")
                }
                Some(o) if code == 0 => {
                    if o != "unchanged" {
                        wrote.push(format!("{p}: {o}"));
                    }
                }
                _ => {
                    return failed(
                        format!("room.vendor_mcp gave no readable answer: {}", tail(&out)),
                        "run tsar setup again",
                    )
                }
            }
        }
        if self.opts.dry_run {
            return Outcome::Would(wrote.join(", "));
        }
        if wrote.is_empty() {
            Outcome::Skipped(s("the tsar MCP entry is already there"))
        } else {
            self.mark("mcp");
            Outcome::Done(wrote.join(", "))
        }
    }

    fn stage_secrets(&mut self) -> Outcome {
        use std::os::unix::fs::PermissionsExt;
        let mut fixed = Vec::new();
        for name in ["switchboard_secret", "keys"] {
            let dir = self.roots.data_root.join(name);
            let Ok(meta) = std::fs::symlink_metadata(&dir) else {
                continue;
            };
            if !meta.is_dir() {
                return refused(
                    format!("{} is not a folder", dir.display()),
                    "run `tsar doctor` and raise it",
                );
            }
            let mut targets = vec![(dir.clone(), 0o700)];
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                        targets.push((e.path(), 0o600));
                    }
                }
            }
            for (p, mode) in targets {
                let Ok(m) = std::fs::metadata(&p) else {
                    continue;
                };
                if m.permissions().mode() & 0o077 != 0 {
                    if !self.opts.dry_run {
                        if let Err(e) =
                            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode))
                        {
                            return failed(
                                format!("{} could not be narrowed ({e})", p.display()),
                                "run tsar setup again",
                            );
                        }
                    }
                    fixed.push(format!("{} -> {mode:o}", p.display()));
                }
            }
        }
        match (fixed.is_empty(), self.opts.dry_run) {
            (true, _) => Outcome::Skipped(s("secret folders are private")),
            (false, true) => Outcome::Would(fixed.join(", ")),
            (false, false) => {
                self.mark("secrets");
                Outcome::Done(fixed.join(", "))
            }
        }
    }

    fn stage_start(&mut self) -> Outcome {
        if self.opts.dry_run {
            return Outcome::Would(format!(
                "systemctl --user daemon-reload; enable and start {}",
                units::SWITCHBOARD_UNIT
            ));
        }
        if self.opts.no_start {
            return Outcome::Skipped(s("--no-start: start it with `tsar switchboard start`"));
        }
        let Some((sd, w)) = self.lifecycle else {
            return Outcome::Skipped(s("no user manager to start it with"));
        };
        if let Err(e) = sd.ctl(&["daemon-reload"]) {
            return failed(
                format!("the user manager did not reload: {e}"),
                "is this a systemd login session? see `tsar doctor`",
            );
        }
        let c = room::Ctx {
            sd,
            w,
            units_dir: self.roots.units_dir.clone(),
            tsar: self.tsar.clone(),
            roots: self.roots.clone(),
        };
        let changed = !self.changed.is_empty();
        let before = room::switchboard_op(&c, room::SWITCHBOARD_PORT, room::Op::Status, true);
        let op = match &before {
            Ok((s, _)) if s.up && changed => room::Op::Restart,
            _ => room::Op::Start,
        };
        let sb = match room::switchboard_op(&c, room::SWITCHBOARD_PORT, op, true) {
            Ok((s, note)) => (s, note),
            Err(e) => {
                return failed(
                    format!("the switchboard did not come up: {e}"),
                    "see its log, then run tsar setup again",
                )
            }
        };
        let mut said = match (op, &sb.1) {
            (_, room::Note::AlreadyRunning) => s("switchboard already running"),
            (room::Op::Restart, _) => s("switchboard restarted on the new selection"),
            _ => s("switchboard started"),
        };
        if changed {
            if let Some(id) = self.bundled_room_id() {
                if let Ok(row) = room::registry_row(&self.roots, &id) {
                    if let Ok((st, _)) = room::room_op(&c, &row, room::Op::Status, true) {
                        if st.up {
                            match room::room_op(&c, &row, room::Op::Restart, true) {
                                Ok(_) => said.push_str(&format!("; room {id} restarted")),
                                Err(e) => {
                                    return failed(
                                        format!("restarting room {id} failed: {e}; the room may now be stopped"),
                                        format!("start it with: tsar room start {id}"),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
        Outcome::Done(said)
    }

    /// The registry id of the room on the product clone (bootstrap.bundled_room_id).
    fn bundled_room_id(&self) -> Option<String> {
        let data = json_file(&self.machine_file("rooms.json")).ok().flatten()?;
        let here = crate::paths::realpath(self.src());
        data.get("rooms")?
            .as_object()?
            .iter()
            .find_map(|(id, row)| {
                let p = row.get("project_dir")?.as_str()?;
                (crate::paths::realpath(Path::new(p)) == here).then(|| id.clone())
            })
    }

    /// Run every stage in order, stopping at the first that refuses or fails. -> (stage, outcome) rows.
    pub fn run_all(&mut self) -> Vec<(&'static str, Outcome)> {
        let mut rows = Vec::new();
        type Stage<'b> = fn(&mut Setup<'b>) -> Outcome;
        let fresh = !self.src().exists();
        let stages: Vec<(&'static str, Stage)> = vec![
            ("clone", Setup::stage_clone),
            ("venv", Setup::stage_venv),
            ("seed", Setup::stage_seed),
            ("zone", |s| s.stage_zone()),
            ("pin", Setup::stage_pin),
            ("preflight", |s| s.stage_preflight()),
            ("cache", |s| s.stage_cache()),
            ("install", Setup::stage_install),
            ("path", Setup::stage_path),
            ("units", Setup::stage_units),
            ("mcp", Setup::stage_mcp),
            ("secrets", Setup::stage_secrets),
            ("start", Setup::stage_start),
        ];
        for (name, stage) in stages {
            // A dry run on a fresh machine has no clone to probe: the engine stages can only say what they would do.
            let out = if self.opts.dry_run && fresh && matches!(name, "seed" | "pin") {
                match name {
                    "seed" => match self.opts.pref {
                        Some(p) => Outcome::Would(format!(
                            "python -m room.init --preview --provider {} (after the clone)",
                            p.word()
                        )),
                        None => refused(
                            "this machine is not seeded yet",
                            "choose: tsar setup --claude | --codex | --both",
                        ),
                    },
                    _ => Setup::stage_pin(self),
                }
            } else {
                stage(self)
            };
            tracing::info!(stage = name, outcome = ?out, "setup stage");
            let stop = out.stops();
            rows.push((name, out));
            if stop {
                break;
            }
        }
        rows
    }
}

/// Exit code for the rows: 0 done, 1 refused, 2 failed.
pub fn exit_code(rows: &[(&str, Outcome)]) -> u8 {
    match rows.last().map(|(_, o)| o) {
        Some(Outcome::Refused(..)) => 1,
        Some(Outcome::Failed(..)) => 2,
        _ => 0,
    }
}

pub fn print_rows(rows: &[(&str, Outcome)]) {
    for (name, o) in rows {
        match o {
            Outcome::Skipped(t) | Outcome::Done(t) | Outcome::Would(t) => {
                println!("{:<8} {name:<10} {t}", o.word())
            }
            Outcome::Refused(m, h) | Outcome::Failed(m, h) => {
                println!("{:<8} {name:<10} {m}", o.word());
                println!("{:<8} {:<10} next: {h}", "", "");
            }
        }
    }
}

/// The repository this binary was built from, when it is still there: the default clone source. A packaged build is
/// made in makepkg's own scratch clone, which goes away on a clean, so the PKGBUILD names the checkout it came from in
/// `TSAR_SOURCE_REPO` at build time and that wins; a plain `cargo build` falls back to the workspace it was built in.
pub fn built_from() -> Option<PathBuf> {
    pick_source(
        option_env!("TSAR_SOURCE_REPO").map(PathBuf::from),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."),
    )
}

/// The first of the named checkout and the manifest workspace that still is a git repository (pure over the disk).
fn pick_source(named: Option<PathBuf>, manifest: PathBuf) -> Option<PathBuf> {
    named
        .into_iter()
        .chain(std::iter::once(manifest))
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .find(|root| root.join(".git").exists())
}

/// `tsar setup …` -> exit code.
pub fn run(opts: Options) -> anyhow::Result<u8> {
    let roots = Roots::compute(&crate::paths::ProcessEnv)?;
    let tsar = room::own_exe()?;
    let zone = std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|t| zone_from_link(&t));
    let (sd, w) = (
        room::RealSystemd,
        room::RealWorld {
            start: std::time::Instant::now(),
        },
    );
    let lifecycle: Option<(&dyn room::Systemd, &dyn room::World)> = Some((&sd, &w));
    let dry = opts.dry_run;
    let mut setup = Setup::new(
        roots,
        opts,
        tsar,
        &RealRunner,
        &doctor::RealMachine,
        lifecycle,
        std::env::var("PATH").unwrap_or_default(),
        zone,
        built_from(),
    );
    let rows = setup.run_all();
    print_rows(&rows);
    let code = exit_code(&rows);
    let changed = &setup.changed;
    match (code, dry) {
        (0, true) => println!("setup: dry run, nothing written"),
        (0, false) if changed.is_empty() => println!("setup: done, no change"),
        (0, false) => println!("setup: done, changed {}", changed.join(", ")),
        (1, _) => println!("setup: refused (nothing past that stage ran)"),
        _ => println!("setup: failed part-way; run it again, it continues from where it stopped"),
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    #[test]
    fn setup_zone_from_localtime_link() {
        assert_eq!(
            zone_from_link(Path::new("/usr/share/zoneinfo/America/Los_Angeles")).as_deref(),
            Some("America/Los_Angeles")
        );
        assert_eq!(
            zone_from_link(Path::new("../usr/share/zoneinfo/UTC")).as_deref(),
            Some("UTC")
        );
        assert_eq!(
            zone_from_link(Path::new("/usr/share/zoneinfo/posix/Europe/London")).as_deref(),
            Some("Europe/London")
        );
        assert_eq!(zone_from_link(Path::new("/etc/other")), None);
    }

    #[test]
    fn setup_seed_plan_ports_bootstrap_seed_probe() {
        let root = Path::new("/h/.local/share/tsar/src");
        let cfg = |v: &str| json!({"product_root": "/h/.local/share/tsar/src", "vendors": v});
        let trig = |p: &str| json!({"preference": p, "roster": []});
        assert_eq!(
            seed_plan(None, None, root, Some(Pref::Claude)),
            SeedPlan::Init(Pref::Claude)
        );
        assert!(matches!(
            seed_plan(None, None, root, None),
            SeedPlan::Refuse(..)
        ));
        assert!(
            matches!(seed_plan(Some(&cfg("claude")), None, root, None), SeedPlan::Refuse(m, _) if m.contains("partly"))
        );
        assert_eq!(
            seed_plan(Some(&cfg("claude")), Some(&trig("claude")), root, None),
            SeedPlan::Done(Pref::Claude)
        );
        assert_eq!(
            seed_plan(
                Some(&cfg("claude")),
                Some(&trig("claude")),
                root,
                Some(Pref::Claude)
            ),
            SeedPlan::Done(Pref::Claude)
        );
        assert_eq!(
            seed_plan(
                Some(&cfg("claude")),
                Some(&trig("claude")),
                root,
                Some(Pref::Both)
            ),
            SeedPlan::Widen(Pref::Both)
        );
        // a widen the last run left half done: config already says both, the seed still claude
        assert_eq!(
            seed_plan(
                Some(&cfg("both")),
                Some(&trig("claude")),
                root,
                Some(Pref::Both)
            ),
            SeedPlan::Widen(Pref::Both)
        );
        // a narrowing or a swap is handed to the one writer, which refuses it by name
        assert_eq!(
            seed_plan(
                Some(&cfg("both")),
                Some(&trig("both")),
                root,
                Some(Pref::Claude)
            ),
            SeedPlan::Widen(Pref::Claude)
        );
        assert!(
            matches!(seed_plan(Some(&cfg("codex")), Some(&trig("claude")), root, None), SeedPlan::Refuse(m, _) if m.contains("does not match"))
        );
        let other = json!({"product_root": "/elsewhere", "vendors": "claude"});
        assert!(
            matches!(seed_plan(Some(&other), Some(&trig("claude")), root, None), SeedPlan::Refuse(m, _) if m.contains("something else"))
        );
        let roster = json!({"preference": "claude", "roster": ["x"]});
        assert!(matches!(
            seed_plan(Some(&cfg("claude")), Some(&roster), root, None),
            SeedPlan::Refuse(..)
        ));
    }

    #[test]
    fn setup_path_line_keeps_install_first_and_drops_bad_folders() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("py");
        let b = t.path().join("wrappers");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let (line, skipped) = merge_path_line(
            &format!("{};/usr/bin\n", a.display()),
            &[
                b.clone(),
                a.clone(),
                t.path().join("missing"),
                PathBuf::from("rel"),
            ],
        );
        assert_eq!(line, format!("{};/usr/bin;{}", a.display(), b.display()));
        assert_eq!(skipped.len(), 2);
        assert_eq!(merge_path_line(&line, &[b]).0, line, "idempotent");
    }

    #[test]
    fn setup_excludes_only_missing_lines() {
        assert_eq!(missing_excludes("").len(), 5);
        assert_eq!(
            missing_excludes("/CLAUDE.md\n/AGENTS.md\n"),
            vec!["/canon/BOOT.md", "/canon/changelog/", "/canon/foundation/"]
        );
        assert!(missing_excludes(&ROOM_FILES.join("\n")).is_empty());
    }

    struct Rec(RefCell<Vec<String>>);
    impl Runner for Rec {
        fn run(
            &self,
            argv: &[String],
            _c: Option<&Path>,
            _e: &[(String, String)],
        ) -> (i32, String) {
            self.0.borrow_mut().push(argv.join(" "));
            (0, String::new())
        }
    }

    fn roots(home: &Path) -> Roots {
        let env: BTreeMap<String, String> =
            [("HOME".to_string(), home.display().to_string())].into();
        Roots::compute_for(&env, nix::unistd::getuid().as_raw()).unwrap()
    }

    #[test]
    fn setup_dry_run_on_a_cold_home_writes_nothing_and_runs_nothing() {
        let t = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        std::fs::create_dir(source.path().join(".git")).unwrap();
        let rec = Rec(RefCell::new(vec![]));
        let opts = Options {
            pref: Some(Pref::Claude),
            dry_run: true,
            source: Some(source.path().into()),
            ..Options::default()
        };
        let mut s = Setup::new(
            roots(t.path()),
            opts,
            "/usr/bin/tsar".into(),
            &rec,
            &doctor::RealMachine,
            None,
            String::new(),
            Some("UTC".into()),
            None,
        );
        let rows = s.run_all();
        assert_eq!(exit_code(&rows), 0, "{rows:#?}");
        assert_eq!(rows.len(), 13);
        assert!(
            rec.0.borrow().is_empty(),
            "a dry run starts no child: {:?}",
            rec.0.borrow()
        );
        assert_eq!(
            std::fs::read_dir(t.path()).unwrap().count(),
            0,
            "a dry run writes nothing"
        );
        assert!(
            matches!(&rows[0].1, Outcome::Would(l) if l.starts_with("git clone --branch main"))
        );
    }

    #[test]
    fn the_named_checkout_wins_over_a_vanished_build_folder() {
        let named = tempfile::tempdir().unwrap();
        std::fs::create_dir(named.path().join(".git")).unwrap();
        let gone = tempfile::tempdir().unwrap();
        let gone_path = gone.path().to_path_buf();
        drop(gone);
        let got = pick_source(Some(named.path().into()), gone_path.clone());
        assert_eq!(got, Some(std::fs::canonicalize(named.path()).unwrap()));
        // the named checkout was cleaned away too: nothing is guessed
        let named_gone = named.path().to_path_buf();
        drop(named);
        assert_eq!(pick_source(Some(named_gone), gone_path), None);
    }

    #[test]
    fn setup_refuses_a_remote_source_and_an_unchosen_provider() {
        let t = tempfile::tempdir().unwrap();
        let rec = Rec(RefCell::new(vec![]));
        let opts = Options {
            pref: Some(Pref::Claude),
            dry_run: true,
            source: Some("https://example.invalid/x.git".into()),
            ..Options::default()
        };
        let mut s = Setup::new(
            roots(t.path()),
            opts,
            "/usr/bin/tsar".into(),
            &rec,
            &doctor::RealMachine,
            None,
            String::new(),
            None,
            None,
        );
        let rows = s.run_all();
        assert_eq!(exit_code(&rows), 1);
        assert!(
            matches!(&rows[0].1, Outcome::Refused(m, _) if m.contains("not a local git repository"))
        );
        let source = tempfile::tempdir().unwrap();
        std::fs::create_dir(source.path().join(".git")).unwrap();
        let opts = Options {
            dry_run: true,
            source: Some(source.path().into()),
            ..Options::default()
        };
        let mut s = Setup::new(
            roots(t.path()),
            opts,
            "/usr/bin/tsar".into(),
            &rec,
            &doctor::RealMachine,
            None,
            String::new(),
            None,
            None,
        );
        let rows = s.run_all();
        assert_eq!(rows.last().unwrap().0, "seed");
        assert_eq!(exit_code(&rows), 1);
    }

    #[test]
    fn setup_secrets_are_narrowed_never_widened() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let r = roots(t.path());
        let dir = r.data_root.join("switchboard_secret");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("flags.json"), "{}").unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(
            dir.join("flags.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let rec = Rec(RefCell::new(vec![]));
        let mut s = Setup::new(
            r,
            Options::default(),
            "/usr/bin/tsar".into(),
            &rec,
            &doctor::RealMachine,
            None,
            String::new(),
            None,
            None,
        );
        assert!(matches!(s.stage_secrets(), Outcome::Done(_)));
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(dir.join("flags.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(
            matches!(s.stage_secrets(), Outcome::Skipped(_)),
            "a re-run changes nothing"
        );
    }
}
