//! `units`: the systemd user units `tsar setup` renders (decisions.md 3) and the per-room drop-in `tsar room` writes.
//!
//! - `tsar-switchboard.service`: `ExecStart=<abs tsar> launch run-switchboard <data_root>/switchboard/switchboard.log`
//!   (upstream's `switchboard_task.ps1` log).
//! - `tsar-room@.service`: `ExecStart=<abs tsar> launch run-room %i <log>`. A template cannot know a room's log, which
//!   upstream takes from rooms.json (`room_tasks.ps1` RoomLog: the tsar room logs to `<project_dir>/_scratch/room.log`,
//!   every other room to `<room_home>/room.log`), so `tsar room` writes `tsar-room@<id>.service.d/tsar.conf` replacing
//!   ExecStart with the room's own log. That drop-in is the counterpart of upstream's EnsureTask; the template's own
//!   ExecStart (`<data_root>/rooms/%i/room.log`, the registry's default home) is only a fallback.
//!
//! Both: `Type=simple`, `Restart=on-failure`, `TimeoutStartSec=infinity`, `UMask=0077`, `KillMode=mixed`.
//!
//! Every file written here starts with `# tsar-managed`; a file at the same path without that line is someone else's
//! and is refused, never overwritten.
//!
//! Chair scopes (crates/tsar/DECISIONS.md D1): a pane host started through `chair_scope_argv` runs in its own transient
//! scope, `tsar-chair-<room>-<seat>-g<generation>.scope`, outside the room unit's cgroup, so a room restart does not end it.

use std::path::{Path, PathBuf};

use crate::paths::Roots;

pub const MARKER: &str = "# tsar-managed";
pub const SWITCHBOARD_UNIT: &str = "tsar-switchboard.service";
pub const ROOM_TEMPLATE: &str = "tsar-room@.service";
pub const DROPIN_NAME: &str = "tsar.conf";

const SWITCHBOARD_TEXT: &str = include_str!("../units/tsar-switchboard.service");
const ROOM_TEXT: &str = include_str!("../units/tsar-room@.service");

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum UnitError {
    #[error("{0} cannot go in a unit file: it holds a quote, a line break or a control character")]
    Unquotable(String),
    #[error("{0} exists and is not tsar's (no `{MARKER}` first line); tsar never overwrites it")]
    Foreign(PathBuf),
    #[error("{0}")]
    Bad(String),
    #[error("{0}: {1}")]
    Io(PathBuf, String),
}

/// One argument for an ExecStart line: double-quoted, with `%`, `$` and `\` escaped so systemd passes it verbatim.
pub fn quote_arg(s: &str) -> Result<String, UnitError> {
    if s.chars().any(|c| c == '"' || c.is_control()) {
        return Err(UnitError::Unquotable(s.to_string()));
    }
    Ok(format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('%', "%%")
            .replace('$', "$$")
    ))
}

fn fill(template: &str, tsar: &Path, log: &str) -> Result<String, UnitError> {
    let tsar = quote_arg(&tsar.display().to_string())?;
    Ok(template.replace("@TSAR@", &tsar).replace("@LOG@", log))
}

/// The switchboard's log, as `switchboard_task.ps1` names it under the data root.
pub fn switchboard_log(roots: &Roots) -> PathBuf {
    roots.data_root.join("switchboard").join("switchboard.log")
}

pub fn render_switchboard(tsar: &Path, roots: &Roots) -> Result<String, UnitError> {
    fill(
        SWITCHBOARD_TEXT,
        tsar,
        &quote_arg(&switchboard_log(roots).display().to_string())?,
    )
}

pub fn render_room_template(tsar: &Path, roots: &Roots) -> Result<String, UnitError> {
    let rooms = quote_arg(&roots.data_root.join("rooms").display().to_string())?;
    // `%i` must stay a specifier, so it is spliced inside the quotes after escaping.
    let log = format!("{}/%i/room.log\"", rooms.trim_end_matches('"'));
    fill(ROOM_TEXT, tsar, &log)
}

/// A room's log from its registry row, as upstream's RoomLog.
pub fn room_log(id: &str, room_home: &Path, project_dir: &Path) -> PathBuf {
    if id == "tsar" {
        project_dir.join("_scratch").join("room.log")
    } else {
        room_home.join("room.log")
    }
}

pub fn room_unit(id: &str) -> String {
    format!("tsar-room@{id}.service")
}

pub fn dropin_path(units_dir: &Path, id: &str) -> PathBuf {
    units_dir
        .join(format!("{}.d", room_unit(id)))
        .join(DROPIN_NAME)
}

pub fn render_room_dropin(tsar: &Path, id: &str, log: &Path) -> Result<String, UnitError> {
    if !crate::launch::is_room_id(id) {
        return Err(UnitError::Bad(format!("{id:?} is not a room id")));
    }
    Ok(format!(
        "{MARKER}: written by `tsar room` from rooms.json; removed by `tsar uninstall`.\n[Service]\nExecStart=\nExecStart={} launch run-room {id} {}\n",
        quote_arg(&tsar.display().to_string())?,
        quote_arg(&log.display().to_string())?
    ))
}

/// Whether `path` is tsar's own file (its first line starts with the marker).
pub fn is_managed(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .map(|t| t.starts_with(MARKER))
        .unwrap_or(false)
}

/// Write `content` to `path` unless it already holds exactly that. -> whether it changed. A file there that is not
/// tsar's is refused. Parent folders are made as needed; the write is a rename over the old file.
pub fn write_managed(path: &Path, content: &str) -> Result<bool, UnitError> {
    let io = |e: std::io::Error| UnitError::Io(path.to_path_buf(), e.to_string());
    match std::fs::read_to_string(path) {
        Ok(old) if old == content => return Ok(false),
        Ok(old) if !old.starts_with(MARKER) => return Err(UnitError::Foreign(path.to_path_buf())),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if path.symlink_metadata().is_ok() {
                return Err(UnitError::Foreign(path.to_path_buf()));
            }
        }
        Err(e) => return Err(io(e)),
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    let tmp = path.with_extension(format!("tsar-tmp-{}", std::process::id()));
    std::fs::write(&tmp, content).map_err(io)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(e)
    })?;
    Ok(true)
}

/// Render both units into `dir`. -> the paths that changed.
pub fn render_all(dir: &Path, tsar: &Path, roots: &Roots) -> Result<Vec<PathBuf>, UnitError> {
    let mut changed = Vec::new();
    for (name, text) in [
        (SWITCHBOARD_UNIT, render_switchboard(tsar, roots)?),
        (ROOM_TEMPLATE, render_room_template(tsar, roots)?),
    ] {
        let path = dir.join(name);
        if write_managed(&path, &text)? {
            changed.push(path);
        }
    }
    Ok(changed)
}

/// systemd's unit-name escaping for one name part (`systemd-escape`): `[A-Za-z0-9:_.]` kept (a leading `.` escaped),
/// `/` to `-`, every other byte `\xNN`.
pub fn escape_part(s: &str) -> String {
    let mut out = String::new();
    for (i, b) in s.bytes().enumerate() {
        match b {
            b'/' => out.push('-'),
            b'.' if i == 0 => out.push_str("\\x2e"),
            b if b.is_ascii_alphanumeric() || b == b':' || b == b'_' || b == b'.' => {
                out.push(b as char)
            }
            b => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    out
}

/// The transient scope one pane host of one chair generation runs in.
pub fn chair_scope_unit(room: &str, seat: &str, generation: u64) -> Result<String, UnitError> {
    if !crate::launch::is_room_id(room) {
        return Err(UnitError::Bad(format!("{room:?} is not a room id")));
    }
    if seat.is_empty() {
        return Err(UnitError::Bad("a chair scope needs a seat name".into()));
    }
    Ok(format!(
        "tsar-chair-{room}-{}-g{generation}.scope",
        escape_part(seat)
    ))
}

/// `systemd-run --user --scope --collect --quiet --unit=<scope> -- <argv…>`: start `argv` in its own scope, outside the
/// calling room unit's cgroup. `--collect` lets a failed scope be garbage-collected so its name is free again.
pub fn chair_scope_argv(
    room: &str,
    seat: &str,
    generation: u64,
    argv: &[String],
) -> Result<Vec<String>, UnitError> {
    if argv.is_empty() {
        return Err(UnitError::Bad("a chair scope needs a command".into()));
    }
    let mut out: Vec<String> = ["systemd-run", "--user", "--scope", "--collect", "--quiet"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    out.push(format!(
        "--unit={}",
        chair_scope_unit(room, seat, generation)?
    ));
    out.push("--".into());
    out.extend(argv.iter().cloned());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn roots(home: &Path) -> Roots {
        let env: BTreeMap<String, String> =
            [("HOME".to_string(), home.display().to_string())].into();
        Roots::compute_for(&env, nix::unistd::getuid().as_raw()).unwrap()
    }

    #[test]
    fn units_render_both_with_the_required_settings() {
        let t = tempfile::tempdir().unwrap();
        let r = roots(t.path());
        let tsar = Path::new("/usr/bin/tsar");
        let sb = render_switchboard(tsar, &r).unwrap();
        assert!(sb.contains(&format!(
            "ExecStart=\"/usr/bin/tsar\" launch run-switchboard \"{}/.local/share/tsar/switchboard/switchboard.log\"",
            t.path().display()
        )));
        let room = render_room_template(tsar, &r).unwrap();
        assert!(room.contains(&format!(
            "ExecStart=\"/usr/bin/tsar\" launch run-room %i \"{}/.local/share/tsar/rooms/%i/room.log\"",
            t.path().display()
        )));
        for text in [&sb, &room] {
            assert!(text.starts_with(MARKER));
            for line in [
                "Type=simple",
                "Restart=on-failure",
                "TimeoutStartSec=infinity",
                "UMask=0077",
                "KillMode=mixed",
            ] {
                assert!(text.lines().any(|l| l == line), "{line}");
            }
            assert!(
                !text.contains('@') || text.contains("tsar-room@"),
                "no placeholder left"
            );
            assert!(!text.contains("@TSAR@") && !text.contains("@LOG@"));
        }
    }

    #[test]
    fn units_quote_escapes_specifiers_and_refuses_quotes() {
        assert_eq!(quote_arg("/a b/%h$x\\y").unwrap(), "\"/a b/%%h$$x\\\\y\"");
        assert!(quote_arg("/a\"b").is_err());
        assert!(quote_arg("/a\nb").is_err());
    }

    #[test]
    fn units_room_log_follows_room_tasks_ps1() {
        let p = room_log("tsar", Path::new("/h/rooms/tsar"), Path::new("/p/clone"));
        assert_eq!(p, Path::new("/p/clone/_scratch/room.log"));
        assert_eq!(
            room_log("demo", Path::new("/h/rooms/demo"), Path::new("/p")),
            Path::new("/h/rooms/demo/room.log")
        );
    }

    #[test]
    fn units_dropin_replaces_execstart() {
        let d = render_room_dropin(
            Path::new("/usr/bin/tsar"),
            "demo",
            Path::new("/h/r/room.log"),
        )
        .unwrap();
        assert!(d.starts_with(MARKER));
        assert!(d.contains(
            "ExecStart=\nExecStart=\"/usr/bin/tsar\" launch run-room demo \"/h/r/room.log\"\n"
        ));
        assert!(render_room_dropin(Path::new("/t"), "Bad-id", Path::new("/l")).is_err());
    }

    #[test]
    fn units_write_is_idempotent_and_never_overwrites_a_foreign_file() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("sub/x.service");
        assert!(write_managed(&p, "# tsar-managed\nA\n").unwrap());
        assert!(!write_managed(&p, "# tsar-managed\nA\n").unwrap());
        assert!(write_managed(&p, "# tsar-managed\nB\n").unwrap());
        std::fs::write(&p, "[Unit]\nmine\n").unwrap();
        assert!(matches!(
            write_managed(&p, "# tsar-managed\nC\n"),
            Err(UnitError::Foreign(_))
        ));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "[Unit]\nmine\n");
        let link = t.path().join("dangling.service");
        std::os::unix::fs::symlink("/nonexistent/target", &link).unwrap();
        assert!(matches!(
            write_managed(&link, "# tsar-managed\n"),
            Err(UnitError::Foreign(_))
        ));
    }

    #[test]
    fn units_render_all_reports_only_changes() {
        let t = tempfile::tempdir().unwrap();
        let r = roots(t.path());
        let changed = render_all(&r.units_dir, Path::new("/usr/bin/tsar"), &r).unwrap();
        assert_eq!(changed.len(), 2);
        assert!(render_all(&r.units_dir, Path::new("/usr/bin/tsar"), &r)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn units_chair_scope_is_outside_the_room_unit() {
        let argv = chair_scope_argv(
            "demo",
            "orch",
            3,
            &["/usr/bin/tsar-pty".into(), "pane".into()],
        )
        .unwrap();
        assert_eq!(
            argv,
            [
                "systemd-run",
                "--user",
                "--scope",
                "--collect",
                "--quiet",
                "--unit=tsar-chair-demo-orch-g3.scope",
                "--",
                "/usr/bin/tsar-pty",
                "pane"
            ]
        );
        // Never inside the room's own unit name space: a room restart stops tsar-room@demo.service's cgroup only.
        assert!(!argv[5].contains("tsar-room@"));
        assert_eq!(
            chair_scope_unit("demo", "a-b.c", 1).unwrap(),
            "tsar-chair-demo-a\\x2db.c-g1.scope"
        );
        assert_eq!(escape_part(".x/y z"), "\\x2ex-y\\x20z");
        assert!(chair_scope_unit("Demo", "orch", 1).is_err());
        assert!(chair_scope_argv("demo", "orch", 1, &[]).is_err());
    }
}
