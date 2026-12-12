//! `tsar paths`: the one path mapping, mirrored from `room/platform.py` (drift-tested by
//! `room/tests/test_tsar_paths_drift.py`, CP4 Task 4.7).
//!
//! ```text
//! %LOCALAPPDATA%\TSaR\            -> $XDG_DATA_HOME/tsar/        (data_root)
//! the product clone               -> $XDG_DATA_HOME/tsar/src     (product_root)
//! %LOCALAPPDATA%\TSaR\cache\      -> $XDG_CACHE_HOME/tsar/       (cache_root)
//! %LOCALAPPDATA%\tsar\            -> $XDG_STATE_HOME/tsar/       (state_root)
//! %LOCALAPPDATA%\tsar\frame\      -> $XDG_STATE_HOME/tsar/frame/ (frame_state_root)
//! named pipes                     -> $XDG_RUNTIME_DIR/tsar/      (runtime_dir)
//! ```
//!
//! Three roots only this crate needs: `app_root` (`data_root/app`, what `room.install` stages and `tsar launch`
//! reads), `config_root` (`$XDG_CONFIG_HOME`, default `~/.config`) and `units_dir` (`config_root/systemd/user`, where
//! `tsar setup` renders the units; decisions.md 3).
//!
//! An XDG variable that is empty or not absolute is ignored (the XDG Base Directory spec). Every root except
//! `runtime_dir` must resolve (`realpath`, as Python's `os.path.realpath`) under the real `$HOME`, or the computation
//! refuses by name. `runtime_dir` is fenced by ownership (this uid) and mode (no group or other bits) instead, and falls
//! back to `state_root/run` when `XDG_RUNTIME_DIR` is unset, empty or relative.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// A root that cannot be computed safely: a required variable unset, or a result outside the fence.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("{0}")]
pub struct PathRefused(pub String);

/// Where the environment comes from: the process, or a map in a test.
pub trait EnvSource {
    fn var(&self, name: &str) -> Option<String>;
}

/// The real process environment.
pub struct ProcessEnv;

impl EnvSource for ProcessEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
    }
}

impl EnvSource for BTreeMap<String, String> {
    fn var(&self, name: &str) -> Option<String> {
        self.get(name).cloned()
    }
}

/// Every root the room and `tsar` place files under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    pub home: PathBuf,
    pub data_root: PathBuf,
    pub product_root: PathBuf,
    pub cache_root: PathBuf,
    pub state_root: PathBuf,
    pub frame_state_root: PathBuf,
    pub runtime_dir: PathBuf,
    pub app_root: PathBuf,
    pub config_root: PathBuf,
    pub units_dir: PathBuf,
}

impl Roots {
    /// Compute every root from `env`, fenced. The uid is this process's own.
    pub fn compute(env: &dyn EnvSource) -> Result<Roots, PathRefused> {
        Self::compute_for(env, nix::unistd::getuid().as_raw())
    }

    /// As `compute`, with the uid the runtime base must belong to given (a test can name another).
    pub fn compute_for(env: &dyn EnvSource, uid: u32) -> Result<Roots, PathRefused> {
        let home = home(env)?;
        let data_root = fence(
            &xdg(env, &home, "XDG_DATA_HOME", &[".local", "share"]).join("tsar"),
            &home,
            "data_root",
        )?;
        let cache_root = fence(
            &xdg(env, &home, "XDG_CACHE_HOME", &[".cache"]).join("tsar"),
            &home,
            "cache_root",
        )?;
        let state_root = fence(
            &xdg(env, &home, "XDG_STATE_HOME", &[".local", "state"]).join("tsar"),
            &home,
            "state_root",
        )?;
        let config_root = fence(
            &xdg(env, &home, "XDG_CONFIG_HOME", &[".config"]),
            &home,
            "config_root",
        )?;
        let runtime_dir = runtime_dir(env, &state_root, uid)?;
        Ok(Roots {
            product_root: data_root.join("src"),
            app_root: data_root.join("app"),
            frame_state_root: state_root.join("frame"),
            units_dir: config_root.join("systemd").join("user"),
            home,
            data_root,
            cache_root,
            state_root,
            runtime_dir,
            config_root,
        })
    }

    /// The roots by name, in the order `tsar paths` prints them. The first six are `room.platform`'s own names.
    pub fn named(&self) -> Vec<(&'static str, &Path)> {
        vec![
            ("data_root", &self.data_root),
            ("product_root", &self.product_root),
            ("cache_root", &self.cache_root),
            ("state_root", &self.state_root),
            ("frame_state_root", &self.frame_state_root),
            ("runtime_dir", &self.runtime_dir),
            ("app_root", &self.app_root),
            ("config_root", &self.config_root),
            ("units_dir", &self.units_dir),
        ]
    }

    /// Refuse `path` unless its real location sits under the real `$HOME` (for removals and writes outside the roots).
    pub fn fenced(&self, path: &Path, what: &str) -> Result<PathBuf, PathRefused> {
        fence(path, &self.home, what)
    }
}

fn home(env: &dyn EnvSource) -> Result<PathBuf, PathRefused> {
    let value = env.var("HOME").unwrap_or_default();
    if value.is_empty() || !Path::new(&value).is_absolute() {
        return Err(PathRefused(format!(
            "HOME is {value:?}: it must be set to an absolute path before the room can place its files"
        )));
    }
    Ok(PathBuf::from(value))
}

/// `$<name>` when set, non-empty and absolute; otherwise `$HOME/<fallback>`.
fn xdg(env: &dyn EnvSource, home: &Path, name: &str, fallback: &[&str]) -> PathBuf {
    match env.var(name) {
        Some(v) if !v.is_empty() && Path::new(&v).is_absolute() => PathBuf::from(v),
        _ => fallback
            .iter()
            .fold(home.to_path_buf(), |p, part| p.join(part)),
    }
}

/// `path` unchanged when `realpath(path)` sits under `realpath(home)`; otherwise refused naming `what`.
pub fn fence(path: &Path, home: &Path, what: &str) -> Result<PathBuf, PathRefused> {
    let real_home = realpath(home);
    let real = realpath(path);
    if !real.starts_with(&real_home) {
        return Err(PathRefused(format!(
            "{what} resolves to {}, which is outside HOME ({}); the room refuses to write there",
            real.display(),
            real_home.display()
        )));
    }
    Ok(path.to_path_buf())
}

/// Python's non-strict `os.path.realpath`: links resolved as far as the path exists, the rest normalised lexically
/// (`..` pops a component, `.` is dropped).
pub fn realpath(path: &Path) -> PathBuf {
    enum Part {
        Up,
        Name(std::ffi::OsString),
    }
    fn push_rev(stack: &mut Vec<Part>, p: &Path) {
        for c in p.components().rev() {
            match c {
                Component::ParentDir => stack.push(Part::Up),
                Component::Normal(n) => stack.push(Part::Name(n.to_os_string())),
                _ => {}
            }
        }
    }
    let mut out = PathBuf::from("/");
    let mut stack = Vec::new();
    push_rev(&mut stack, path);
    let mut hops = 0;
    while let Some(part) = stack.pop() {
        match part {
            Part::Up => {
                out.pop();
            }
            Part::Name(name) => {
                let next = out.join(&name);
                match std::fs::read_link(&next) {
                    Ok(target) if hops < 40 => {
                        hops += 1;
                        if target.is_absolute() {
                            out = PathBuf::from("/");
                        }
                        push_rev(&mut stack, &target);
                    }
                    _ => out = next,
                }
            }
        }
    }
    out
}

/// `$XDG_RUNTIME_DIR/tsar` when the base is set, absolute, owned by `uid` and private; `state_root/run` when unset.
fn runtime_dir(env: &dyn EnvSource, state_root: &Path, uid: u32) -> Result<PathBuf, PathRefused> {
    let base = env.var("XDG_RUNTIME_DIR").unwrap_or_default();
    if base.is_empty() || !Path::new(&base).is_absolute() {
        return Ok(state_root.join("run"));
    }
    let meta = std::fs::metadata(&base)
        .map_err(|_| PathRefused(format!("XDG_RUNTIME_DIR is {base}, which does not exist")))?;
    if meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(PathRefused(format!(
            "XDG_RUNTIME_DIR {base} is not private to this user (owner uid {}, mode {:o}); the room will not put its \
             sockets there",
            meta.uid(),
            meta.mode() & 0o777
        )));
    }
    Ok(PathBuf::from(base).join("tsar"))
}

/// `tsar paths [--json]`: print every root, or the refusal.
pub fn run(json: bool) -> anyhow::Result<()> {
    let roots = Roots::compute(&ProcessEnv)?;
    if json {
        let map: BTreeMap<&str, String> = roots
            .named()
            .into_iter()
            .map(|(k, v)| (k, v.display().to_string()))
            .collect();
        println!("{}", serde_json::to_string(&map)?);
    } else {
        for (name, path) in roots.named() {
            println!("{name:<17} {}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn me() -> u32 {
        nix::unistd::getuid().as_raw()
    }

    #[test]
    fn paths_defaults_with_xdg_unset() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path().to_str().unwrap();
        let r = Roots::compute_for(&env(&[("HOME", h)]), me()).unwrap();
        assert_eq!(r.data_root, t.path().join(".local/share/tsar"));
        assert_eq!(r.product_root, t.path().join(".local/share/tsar/src"));
        assert_eq!(r.app_root, t.path().join(".local/share/tsar/app"));
        assert_eq!(r.cache_root, t.path().join(".cache/tsar"));
        assert_eq!(r.state_root, t.path().join(".local/state/tsar"));
        assert_eq!(r.frame_state_root, t.path().join(".local/state/tsar/frame"));
        assert_eq!(r.runtime_dir, t.path().join(".local/state/tsar/run"));
        assert_eq!(r.units_dir, t.path().join(".config/systemd/user"));
    }

    #[test]
    fn paths_empty_or_relative_xdg_is_ignored() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path().to_str().unwrap();
        let r = Roots::compute_for(
            &env(&[
                ("HOME", h),
                ("XDG_DATA_HOME", ""),
                ("XDG_CACHE_HOME", "rel/cache"),
                ("XDG_RUNTIME_DIR", "run"),
            ]),
            me(),
        )
        .unwrap();
        assert_eq!(r.data_root, t.path().join(".local/share/tsar"));
        assert_eq!(r.cache_root, t.path().join(".cache/tsar"));
        assert_eq!(r.runtime_dir, t.path().join(".local/state/tsar/run"));
    }

    #[test]
    fn paths_absolute_xdg_under_home_is_used() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path().to_str().unwrap();
        let data = t.path().join("d");
        let r = Roots::compute_for(
            &env(&[("HOME", h), ("XDG_DATA_HOME", data.to_str().unwrap())]),
            me(),
        )
        .unwrap();
        assert_eq!(r.data_root, data.join("tsar"));
    }

    #[test]
    fn paths_refuse_unset_or_relative_home() {
        assert!(Roots::compute_for(&env(&[]), me())
            .unwrap_err()
            .0
            .contains("HOME is"));
        assert!(Roots::compute_for(&env(&[("HOME", "rel")]), me()).is_err());
        assert!(Roots::compute_for(&env(&[("HOME", "")]), me()).is_err());
    }

    #[test]
    fn paths_refuse_xdg_outside_home() {
        let t = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let h = t.path().to_str().unwrap();
        for var in [
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
            "XDG_CONFIG_HOME",
        ] {
            let e = Roots::compute_for(
                &env(&[("HOME", h), (var, other.path().to_str().unwrap())]),
                me(),
            )
            .unwrap_err();
            assert!(e.0.contains("outside HOME"), "{var}: {e}");
        }
    }

    #[test]
    fn paths_refuse_a_link_out_of_home() {
        let t = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join(".local")).unwrap();
        std::os::unix::fs::symlink(other.path(), t.path().join(".local/share")).unwrap();
        let e =
            Roots::compute_for(&env(&[("HOME", t.path().to_str().unwrap())]), me()).unwrap_err();
        assert!(e.0.starts_with("data_root resolves to"), "{e}");
    }

    #[test]
    fn paths_refuse_dotdot_out_of_home() {
        let t = tempfile::tempdir().unwrap();
        let sneaky = format!("{}/../elsewhere", t.path().display());
        let e = Roots::compute_for(
            &env(&[
                ("HOME", t.path().to_str().unwrap()),
                ("XDG_STATE_HOME", &sneaky),
            ]),
            me(),
        )
        .unwrap_err();
        assert!(e.0.starts_with("state_root"), "{e}");
    }

    #[test]
    fn paths_runtime_dir_private_base_is_used() {
        let t = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        std::fs::set_permissions(run.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let r = Roots::compute_for(
            &env(&[
                ("HOME", t.path().to_str().unwrap()),
                ("XDG_RUNTIME_DIR", run.path().to_str().unwrap()),
            ]),
            me(),
        )
        .unwrap();
        assert_eq!(r.runtime_dir, run.path().join("tsar"));
    }

    #[test]
    fn paths_runtime_dir_refuses_open_mode_wrong_owner_or_missing() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path().to_str().unwrap();
        let run = tempfile::tempdir().unwrap();
        std::fs::set_permissions(run.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let r = run.path().to_str().unwrap();
        assert!(
            Roots::compute_for(&env(&[("HOME", h), ("XDG_RUNTIME_DIR", r)]), me())
                .unwrap_err()
                .0
                .contains("not private")
        );
        std::fs::set_permissions(run.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            Roots::compute_for(&env(&[("HOME", h), ("XDG_RUNTIME_DIR", r)]), me() + 1)
                .unwrap_err()
                .0
                .contains("not private")
        );
        let gone = format!("{r}/nope");
        assert!(
            Roots::compute_for(&env(&[("HOME", h), ("XDG_RUNTIME_DIR", &gone)]), me())
                .unwrap_err()
                .0
                .contains("does not exist")
        );
    }

    #[test]
    fn paths_realpath_matches_python_semantics() {
        let t = tempfile::tempdir().unwrap();
        let base = realpath(t.path());
        assert_eq!(realpath(&t.path().join("a/./b/../c")), base.join("a/c"));
        std::fs::create_dir(t.path().join("real")).unwrap();
        std::os::unix::fs::symlink("real", t.path().join("link")).unwrap();
        assert_eq!(realpath(&t.path().join("link/x/y")), base.join("real/x/y"));
    }
}
