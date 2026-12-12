//! `tsar doctor [--json]`: check the machine and say, for each thing, ok or missing plus the exact line that fixes it.
//!
//! It never downloads, installs or changes anything: every check is a read (a file, PATH, `mise which`, `busctl`,
//! `loginctl`). Claude and Codex are reported at their real paths: on Omarchy `claude`/`codex` on PATH are mise
//! command wrappers (symlinks to mise itself), so the wrapper is resolved with `mise which` and never reported as the
//! tool. Exit 0 when every check is ok, 1 otherwise.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::paths::{EnvSource, ProcessEnv, Roots};

/// The doors to the machine; a test replaces them.
pub trait Machine {
    fn env(&self) -> &dyn EnvSource;
    /// The first `name` on PATH, not resolved.
    fn which(&self, name: &str) -> Option<PathBuf>;
    /// `argv` run to completion: (exit code, stdout). None when it cannot start.
    fn run(&self, argv: &[&str]) -> Option<(i32, String)>;
    fn exists(&self, p: &Path) -> bool;
    fn canonical(&self, p: &Path) -> Option<PathBuf>;
    /// The folder holding the running tsar binary.
    fn own_dir(&self) -> Option<PathBuf>;
}

pub struct RealMachine;

impl Machine for RealMachine {
    fn env(&self) -> &dyn EnvSource {
        &ProcessEnv
    }

    fn which(&self, name: &str) -> Option<PathBuf> {
        which_in(&std::env::var("PATH").unwrap_or_default(), name)
    }

    fn run(&self, argv: &[&str]) -> Option<(i32, String)> {
        let out = std::process::Command::new(argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        Some((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        ))
    }

    fn exists(&self, p: &Path) -> bool {
        p.exists()
    }

    fn canonical(&self, p: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(p).ok()
    }

    fn own_dir(&self) -> Option<PathBuf> {
        std::env::current_exe()
            .ok()
            .and_then(|p| std::fs::canonicalize(p).ok())
            .and_then(|p| p.parent().map(Into::into))
    }
}

/// The first executable `name` in the `:`-separated `path`.
pub fn which_in(path: &str, name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    path.split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(name))
        .find(|p| {
            std::fs::metadata(p)
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

fn ok(name: &str, detail: impl Into<String>) -> Check {
    Check {
        name: name.into(),
        ok: true,
        detail: detail.into(),
        fix: None,
    }
}

fn missing(name: &str, detail: impl Into<String>, fix: impl Into<String>) -> Check {
    Check {
        name: name.into(),
        ok: false,
        detail: detail.into(),
        fix: Some(fix.into()),
    }
}

/// A vendor CLI's real path: the PATH hit, or, when that hit is a mise command wrapper, what `mise which` resolves.
pub fn real_vendor(m: &dyn Machine, name: &str, home: &Path) -> Result<PathBuf, (String, String)> {
    let Some(hit) = m.which(name) else {
        return Err((
            format!("{name} is not on PATH"),
            format!("mise use -g {name}"),
        ));
    };
    let real = m.canonical(&hit).unwrap_or_else(|| hit.clone());
    if real.file_name().map(|n| n == "mise").unwrap_or(false) {
        let home = home.display().to_string();
        return match m.run(&["mise", "which", "-C", &home, name]) {
            Some((0, out)) if out.trim().starts_with('/') => Ok(PathBuf::from(out.trim())),
            _ => Err((
                format!(
                    "{} is a mise command wrapper with no active {name} install",
                    hit.display()
                ),
                format!("mise use -g {name}"),
            )),
        };
    }
    Ok(real)
}

fn tool(m: &dyn Machine, name: &str, fix: &str) -> Check {
    match m.which(name) {
        Some(p) => ok(name, p.display().to_string()),
        None => missing(name, format!("{name} is not on PATH"), fix),
    }
}

fn dbus_name(m: &dyn Machine, check: &str, bus_name: &str, fix: &str) -> Check {
    let argv = [
        "busctl",
        "--user",
        "call",
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        "s",
        bus_name,
    ];
    match m.run(&argv) {
        Some((0, out)) if out.trim() == "b true" => ok(check, format!("{bus_name} has an owner")),
        Some((0, _)) => missing(
            check,
            format!("nothing owns {bus_name} on the session bus"),
            fix,
        ),
        _ => missing(
            check,
            "the session bus could not be asked (busctl --user failed)",
            fix,
        ),
    }
}

const WEBKIT: &[&str] = &[
    "/usr/lib/libwebkit2gtk-4.1.so.0",
    "/usr/lib64/libwebkit2gtk-4.1.so.0",
    "/usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0",
];

/// Every check, in the order it prints.
pub fn checks(m: &dyn Machine) -> Vec<Check> {
    let mut out = Vec::new();
    let roots = match Roots::compute(m.env()) {
        Ok(r) => {
            out.push(ok("paths", format!("data {}", r.data_root.display())));
            Some(r)
        }
        Err(e) => {
            out.push(missing(
                "paths",
                e.to_string(),
                "export HOME, and any XDG_*_HOME, as absolute folders under it",
            ));
            None
        }
    };
    if let Some(r) = &roots {
        let py = r.product_root.join(".venv").join("bin").join("python");
        let py_s = py.display().to_string();
        match m.run(&[&py_s, "--version"]) {
            Some((0, v)) if m.exists(&py) => out.push(ok("venv", format!("{py_s} ({})", v.trim()))),
            _ => out.push(missing(
                "venv",
                format!("{py_s} is missing or does not run"),
                "tsar setup --claude",
            )),
        }
    }
    out.push(tool(m, "git", "sudo pacman -S --needed git"));
    out.push(tool(m, "uv", "mise use -g uv"));
    out.push(tool(m, "node", "mise use -g node"));
    let home = roots
        .as_ref()
        .map(|r| r.home.clone())
        .unwrap_or_else(|| PathBuf::from("/"));
    for vendor in ["claude", "codex"] {
        match real_vendor(m, vendor, &home) {
            Ok(p) => out.push(ok(vendor, p.display().to_string())),
            Err((detail, fix)) => out.push(missing(vendor, detail, fix)),
        }
    }
    match WEBKIT.iter().find(|p| m.exists(Path::new(p))) {
        Some(p) => out.push(ok("webkit2gtk", *p)),
        None => out.push(missing(
            "webkit2gtk",
            "libwebkit2gtk-4.1 is not installed",
            "sudo pacman -S --needed webkit2gtk-4.1",
        )),
    }
    for frame in ["tsar-frame", "tsar-pty"] {
        let beside = m.own_dir().map(|d| d.join(frame)).filter(|p| m.exists(p));
        match m.which(frame).or(beside) {
            Some(p) => out.push(ok(frame, p.display().to_string())),
            None => out.push(missing(
                frame,
                format!("{frame} is neither on PATH nor beside tsar"),
                "install the tsar package (it ships tsar, tsar-frame and tsar-pty together)",
            )),
        }
    }
    let rt = m.env().var("XDG_RUNTIME_DIR").unwrap_or_default();
    match &roots {
        Some(r) if !rt.is_empty() && r.runtime_dir.starts_with(&rt) => {
            out.push(ok("XDG_RUNTIME_DIR", format!("{rt} (private)")))
        }
        _ => out.push(missing(
            "XDG_RUNTIME_DIR",
            if rt.is_empty() {
                "XDG_RUNTIME_DIR is not set".to_string()
            } else {
                format!("{rt} is not usable")
            },
            "log in through a systemd session (pam_systemd sets XDG_RUNTIME_DIR to /run/user/$UID)",
        )),
    }
    out.push(dbus_name(
        m,
        "notifications",
        "org.freedesktop.Notifications",
        "start the desktop's notification server (on Omarchy the shell owns it: omarchy-restart-shell)",
    ));
    out.push(dbus_name(
        m,
        "tray",
        "org.kde.StatusNotifierWatcher",
        "start a tray host (on Omarchy the shell owns it: omarchy-restart-shell)",
    ));
    let user = m.env().var("USER").unwrap_or_default();
    match m.run(&["loginctl", "show-user", &user, "-p", "Linger"]) {
        Some((0, o)) if o.trim() == "Linger=yes" => {
            out.push(ok("linger", "the user manager runs without a login"))
        }
        _ => out.push(missing(
            "linger",
            "lingering is off: the switchboard stops when you log out and starts only at login",
            format!("loginctl enable-linger {user}"),
        )),
    }
    out
}

/// `tsar doctor [--json]` -> exit code 0 (all ok) or 1.
pub fn run(json: bool) -> anyhow::Result<u8> {
    let list = checks(&RealMachine);
    if json {
        println!("{}", serde_json::to_string(&list)?);
    } else {
        for c in &list {
            println!(
                "{:<8} {:<16} {}",
                if c.ok { "ok" } else { "MISSING" },
                c.name,
                c.detail
            );
            if let Some(fix) = &c.fix {
                println!("{:<8} {:<16} fix: {fix}", "", "");
            }
        }
    }
    Ok(if list.iter().all(|c| c.ok) { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    struct Fake {
        env: BTreeMap<String, String>,
        path: BTreeMap<&'static str, PathBuf>,
        links: BTreeMap<PathBuf, PathBuf>,
        files: BTreeSet<PathBuf>,
        runs: BTreeMap<String, (i32, String)>,
    }

    impl Machine for Fake {
        fn env(&self) -> &dyn EnvSource {
            &self.env
        }
        fn which(&self, name: &str) -> Option<PathBuf> {
            self.path.get(name).cloned()
        }
        fn run(&self, argv: &[&str]) -> Option<(i32, String)> {
            self.runs.get(&argv.join(" ")).cloned()
        }
        fn exists(&self, p: &Path) -> bool {
            self.files.contains(p)
        }
        fn canonical(&self, p: &Path) -> Option<PathBuf> {
            Some(
                self.links
                    .get(p)
                    .cloned()
                    .unwrap_or_else(|| p.to_path_buf()),
            )
        }
        fn own_dir(&self) -> Option<PathBuf> {
            Some("/opt/tsar".into())
        }
    }

    fn healthy(home: &Path) -> Fake {
        let h = home.display().to_string();
        let wrappers = home.join(".local/share/mise/command-wrappers/bin");
        let py = home.join(".local/share/tsar/src/.venv/bin/python");
        let bus = "busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s";
        Fake {
            env: [
                ("HOME", h.as_str()),
                ("USER", "me"),
                ("XDG_RUNTIME_DIR", &h),
            ]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
            path: [
                ("git", PathBuf::from("/usr/bin/git")),
                ("uv", PathBuf::from("/u/uv")),
                ("node", PathBuf::from("/u/node")),
                ("claude", wrappers.join("claude")),
                ("codex", PathBuf::from("/opt/codex/bin/codex")),
                ("tsar-frame", PathBuf::from("/usr/bin/tsar-frame")),
            ]
            .into(),
            links: [(wrappers.join("claude"), PathBuf::from("/usr/bin/mise"))].into(),
            files: [
                py.clone(),
                PathBuf::from(WEBKIT[0]),
                PathBuf::from("/opt/tsar/tsar-pty"),
            ]
            .into(),
            runs: [
                (
                    format!("{} --version", py.display()),
                    (0, "Python 3.13.18\n".into()),
                ),
                (
                    format!("mise which -C {h} claude"),
                    (0, "/m/installs/claude/latest/claude\n".into()),
                ),
                (
                    format!("{bus} org.freedesktop.Notifications"),
                    (0, "b true\n".into()),
                ),
                (
                    format!("{bus} org.kde.StatusNotifierWatcher"),
                    (0, "b true\n".into()),
                ),
                (
                    "loginctl show-user me -p Linger".into(),
                    (0, "Linger=yes\n".into()),
                ),
            ]
            .into(),
        }
    }

    fn by_name(list: &[Check], name: &str) -> Check {
        list.iter().find(|c| c.name == name).cloned().unwrap()
    }

    #[test]
    fn doctor_all_ok_and_vendor_is_the_real_target_not_the_wrapper() {
        let t = tempfile::tempdir().unwrap();
        std::fs::set_permissions(
            t.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let list = checks(&healthy(t.path()));
        assert!(list.iter().all(|c| c.ok), "{list:#?}");
        assert_eq!(
            by_name(&list, "claude").detail,
            "/m/installs/claude/latest/claude"
        );
        assert_eq!(by_name(&list, "codex").detail, "/opt/codex/bin/codex");
        assert_eq!(
            by_name(&list, "tsar-pty").detail,
            "/opt/tsar/tsar-pty",
            "found beside tsar"
        );
    }

    #[test]
    fn doctor_names_each_missing_thing_with_its_fix() {
        let t = tempfile::tempdir().unwrap();
        let mut f = healthy(t.path());
        f.path.remove("git");
        f.path.remove("tsar-frame");
        f.files.clear();
        f.runs.retain(|k, _| {
            !k.starts_with("mise which")
                && !k.contains("Notifications")
                && !k.starts_with("loginctl")
        });
        f.env.remove("XDG_RUNTIME_DIR");
        let list = checks(&f);
        let expect = [
            ("git", "sudo pacman -S --needed git"),
            ("claude", "mise use -g claude"),
            ("venv", "tsar setup --claude"),
            ("webkit2gtk", "sudo pacman -S --needed webkit2gtk-4.1"),
            ("linger", "loginctl enable-linger me"),
        ];
        for (name, fix) in expect {
            let c = by_name(&list, name);
            assert!(!c.ok, "{name}");
            assert_eq!(c.fix.as_deref(), Some(fix), "{name}");
        }
        assert!(by_name(&list, "claude")
            .detail
            .contains("mise command wrapper"));
        for name in ["tsar-frame", "tsar-pty", "notifications", "XDG_RUNTIME_DIR"] {
            assert!(!by_name(&list, name).ok, "{name}");
        }
        assert!(by_name(&list, "tray").ok);
    }

    #[test]
    fn doctor_refused_paths_is_a_missing_check_not_a_crash() {
        let t = tempfile::tempdir().unwrap();
        let mut f = healthy(t.path());
        f.env.remove("HOME");
        let list = checks(&f);
        assert!(!by_name(&list, "paths").ok);
        assert!(list.iter().all(|c| c.name != "venv"));
    }

    #[test]
    fn doctor_which_in_finds_executables_only() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        let b = t.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("x"), "").unwrap();
        std::fs::write(b.join("x"), "").unwrap();
        std::fs::set_permissions(b.join("x"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", a.display(), b.display());
        assert_eq!(which_in(&path, "x"), Some(b.join("x")));
        assert_eq!(which_in(&path, "y"), None);
    }
}
