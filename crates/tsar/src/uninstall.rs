//! `tsar uninstall [--yes]`: stop and disable the units, then remove the rendered units, `app/` and the frame's state.
//!
//! It keeps everything that is the member's: projects (the product clone at `src/` is the bundled room's project
//! folder), rooms data (`rooms/`), keys (`keys/`), the machine config and registry (`machine/`), the switchboard's
//! secrets, the Steward's home, sign-ins (`~/.claude*`, `~/.codex`), caches and logs.
//!
//! A dry run is the default: it prints every act it would take and changes nothing. `--yes` acts. Every path is
//! fenced under `$HOME` before it is touched, and a unit file is removed only when it is tsar's (`# tsar-managed`). A
//! unit is stopped only when the user manager loads it from tsar's own units dir.

use std::path::{Path, PathBuf};

use crate::paths::Roots;
use crate::room::Systemd;
use crate::units;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// `systemctl --user disable --now <unit>`.
    StopUnit(String),
    /// A file, or a folder with everything in it.
    Remove(PathBuf),
    /// `systemctl --user daemon-reload`.
    Reload,
}

impl std::fmt::Display for Act {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Act::StopUnit(u) => write!(f, "stop and disable {u}"),
            Act::Remove(p) => write!(f, "remove {}", p.display()),
            Act::Reload => write!(f, "systemctl --user daemon-reload"),
        }
    }
}

/// The plan, from what is on disk and what the user manager reports. Refuses a path outside HOME.
pub fn plan(roots: &Roots, sd: &dyn Systemd) -> Result<(Vec<Act>, Vec<String>), String> {
    let mut acts = Vec::new();
    let mut notes = Vec::new();
    let dir = &roots.units_dir;
    let mut rooms: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(id) = name
                .strip_prefix("tsar-room@")
                .and_then(|n| n.strip_suffix(".service.d"))
            {
                if crate::launch::is_room_id(id) {
                    rooms.push(id.to_string());
                }
            }
        }
    }
    rooms.sort();
    let mut units_to_stop: Vec<(String, PathBuf)> = rooms
        .iter()
        .map(|id| (units::room_unit(id), dir.join(units::ROOM_TEMPLATE)))
        .collect();
    units_to_stop.insert(
        0,
        (
            units::SWITCHBOARD_UNIT.to_string(),
            dir.join(units::SWITCHBOARD_UNIT),
        ),
    );
    for (unit, expected) in &units_to_stop {
        match sd.show(unit) {
            Ok(info)
                if info.load_state != "not-found" && Path::new(&info.fragment_path) == expected =>
            {
                if info.active() || info.unit_file_state == "enabled" {
                    acts.push(Act::StopUnit(unit.clone()));
                }
            }
            Ok(info) if info.load_state != "not-found" => notes.push(format!(
                "{unit} is loaded from {:?}, not tsar's units dir; left alone",
                info.fragment_path
            )),
            Ok(_) => {}
            Err(e) => notes.push(format!(
                "{unit}: the user manager could not be asked ({e}); not stopped"
            )),
        }
    }
    let mut files = Vec::new();
    for id in &rooms {
        let dropin = units::dropin_path(dir, id);
        if units::is_managed(&dropin) {
            files.push(dropin.clone());
            if let Some(d) = dropin.parent() {
                let only_ours = std::fs::read_dir(d)
                    .map(|rd| rd.flatten().count() == 1)
                    .unwrap_or(false);
                if only_ours {
                    files.pop();
                    files.push(d.to_path_buf());
                }
            }
        }
    }
    for name in [units::SWITCHBOARD_UNIT, units::ROOM_TEMPLATE] {
        let p = dir.join(name);
        if p.exists() {
            if units::is_managed(&p) {
                files.push(p);
            } else {
                notes.push(format!("{} is not tsar's; left alone", p.display()));
            }
        }
    }
    let unit_files_removed = !files.is_empty();
    for p in [&roots.app_root, &roots.frame_state_root] {
        if p.symlink_metadata().is_ok() {
            files.push(p.clone());
        }
    }
    for f in files {
        let fenced = roots
            .fenced(&f, "an uninstall target")
            .map_err(|e| e.to_string())?;
        acts.push(Act::Remove(fenced));
    }
    if unit_files_removed {
        acts.push(Act::Reload);
    }
    Ok((acts, notes))
}

fn apply(act: &Act, sd: &dyn Systemd) -> Result<(), String> {
    match act {
        Act::StopUnit(u) => sd.ctl(&["disable", "--now", u]),
        Act::Reload => sd.ctl(&["daemon-reload"]),
        Act::Remove(p) => {
            let meta = p
                .symlink_metadata()
                .map_err(|e| format!("{}: {e}", p.display()))?;
            let r = if meta.is_dir() {
                std::fs::remove_dir_all(p)
            } else {
                std::fs::remove_file(p)
            };
            r.map_err(|e| format!("{}: {e}", p.display()))
        }
    }
}

/// Print the plan, and with `yes` carry it out. -> exit code (0, or 1 on any refusal or failed act).
pub fn execute(roots: &Roots, sd: &dyn Systemd, yes: bool) -> u8 {
    let (acts, notes) = match plan(roots, sd) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("uninstall: {e}; nothing removed");
            return 1;
        }
    };
    for n in &notes {
        println!("note     {n}");
    }
    if acts.is_empty() {
        println!("uninstall: nothing of tsar's is installed here");
        return 0;
    }
    let mut code = 0;
    for a in &acts {
        if !yes {
            println!("would    {a}");
            continue;
        }
        match apply(a, sd) {
            Ok(()) => println!("done     {a}"),
            Err(e) => {
                println!("FAILED   {a}: {e}");
                code = 1;
            }
        }
    }
    println!(
        "kept     {} (projects, the product clone, rooms, keys, machine config, secrets, Steward), sign-ins, caches and logs",
        roots.data_root.display()
    );
    if !yes {
        println!("uninstall: dry run, nothing changed; run `tsar uninstall --yes` to do it");
    }
    code
}

pub fn run(yes: bool) -> anyhow::Result<u8> {
    let roots = Roots::compute(&crate::paths::ProcessEnv)?;
    Ok(execute(&roots, &crate::room::RealSystemd, yes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::UnitInfo;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    struct Sd {
        units_dir: PathBuf,
        calls: RefCell<Vec<String>>,
        foreign: bool,
    }
    impl Systemd for Sd {
        fn show(&self, unit: &str) -> Result<UnitInfo, String> {
            let file = if unit.starts_with("tsar-room@") {
                units::ROOM_TEMPLATE
            } else {
                unit
            };
            Ok(UnitInfo {
                load_state: "loaded".into(),
                active_state: "active".into(),
                unit_file_state: "enabled".into(),
                fragment_path: if self.foreign {
                    "/etc/systemd/user/x".into()
                } else {
                    self.units_dir.join(file).display().to_string()
                },
            })
        }
        fn ctl(&self, args: &[&str]) -> Result<(), String> {
            self.calls.borrow_mut().push(args.join(" "));
            Ok(())
        }
    }

    fn installed(home: &Path) -> Roots {
        let env: BTreeMap<String, String> =
            [("HOME".to_string(), home.display().to_string())].into();
        let r = Roots::compute_for(&env, nix::unistd::getuid().as_raw()).unwrap();
        units::render_all(&r.units_dir, Path::new("/usr/bin/tsar"), &r).unwrap();
        let d =
            units::render_room_dropin(Path::new("/usr/bin/tsar"), "demo", Path::new("/l")).unwrap();
        units::write_managed(&units::dropin_path(&r.units_dir, "demo"), &d).unwrap();
        for keep in [
            "machine",
            "rooms/demo",
            "keys",
            "switchboard_secret",
            "src",
            "app/0123",
        ] {
            std::fs::create_dir_all(r.data_root.join(keep)).unwrap();
        }
        std::fs::create_dir_all(&r.frame_state_root).unwrap();
        std::fs::write(r.units_dir.join("someone-else.service"), "[Unit]\n").unwrap();
        r
    }

    #[test]
    fn uninstall_dry_run_lists_only_units_and_program_files() {
        let t = tempfile::tempdir().unwrap();
        let r = installed(t.path());
        let sd = Sd {
            units_dir: r.units_dir.clone(),
            calls: RefCell::new(vec![]),
            foreign: false,
        };
        let (acts, notes) = plan(&r, &sd).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let want = vec![
            Act::StopUnit("tsar-switchboard.service".into()),
            Act::StopUnit("tsar-room@demo.service".into()),
            Act::Remove(r.units_dir.join("tsar-room@demo.service.d")),
            Act::Remove(r.units_dir.join("tsar-switchboard.service")),
            Act::Remove(r.units_dir.join("tsar-room@.service")),
            Act::Remove(r.app_root.clone()),
            Act::Remove(r.frame_state_root.clone()),
            Act::Reload,
        ];
        assert_eq!(acts, want);
        assert_eq!(execute(&r, &sd, false), 0);
        assert!(sd.calls.borrow().is_empty(), "a dry run calls nothing");
        assert!(r.app_root.exists() && r.units_dir.join("tsar-room@.service").exists());
    }

    #[test]
    fn uninstall_yes_removes_ours_and_keeps_the_members() {
        let t = tempfile::tempdir().unwrap();
        let r = installed(t.path());
        let sd = Sd {
            units_dir: r.units_dir.clone(),
            calls: RefCell::new(vec![]),
            foreign: false,
        };
        assert_eq!(execute(&r, &sd, true), 0);
        assert_eq!(
            *sd.calls.borrow(),
            [
                "disable --now tsar-switchboard.service",
                "disable --now tsar-room@demo.service",
                "daemon-reload"
            ]
        );
        assert!(!r.app_root.exists() && !r.frame_state_root.exists());
        assert!(!r.units_dir.join("tsar-room@.service").exists());
        assert!(r.units_dir.join("someone-else.service").exists());
        for keep in ["machine", "rooms/demo", "keys", "switchboard_secret", "src"] {
            assert!(r.data_root.join(keep).exists(), "{keep} kept");
        }
        let (acts, _) = plan(&r, &sd).unwrap();
        assert!(
            acts.iter().all(|a| matches!(a, Act::StopUnit(_))) || acts.is_empty(),
            "{acts:?}"
        );
    }

    #[test]
    fn uninstall_never_touches_a_unit_loaded_from_elsewhere_or_a_foreign_file() {
        let t = tempfile::tempdir().unwrap();
        let r = installed(t.path());
        std::fs::write(
            r.units_dir.join("tsar-switchboard.service"),
            "[Unit]\nmine\n",
        )
        .unwrap();
        let sd = Sd {
            units_dir: r.units_dir.clone(),
            calls: RefCell::new(vec![]),
            foreign: true,
        };
        let (acts, notes) = plan(&r, &sd).unwrap();
        assert!(acts.iter().all(|a| !matches!(a, Act::StopUnit(_))));
        assert!(!acts.contains(&Act::Remove(r.units_dir.join("tsar-switchboard.service"))));
        assert!(notes.iter().any(|n| n.contains("not tsar's")));
    }

    #[test]
    fn uninstall_refuses_a_target_outside_home() {
        let t = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let r = installed(t.path());
        std::fs::remove_dir_all(&r.frame_state_root).unwrap();
        std::os::unix::fs::symlink(other.path(), &r.frame_state_root).unwrap();
        let sd = Sd {
            units_dir: r.units_dir.clone(),
            calls: RefCell::new(vec![]),
            foreign: false,
        };
        let e = plan(&r, &sd).unwrap_err();
        assert!(e.contains("outside HOME"), "{e}");
        assert_eq!(execute(&r, &sd, true), 1);
        assert!(other.path().exists());
    }
}
