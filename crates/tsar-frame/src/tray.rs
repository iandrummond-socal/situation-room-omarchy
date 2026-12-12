//! `tray`: the tray icon (Open, Quit) and what the window's close button does.
//!
//! Closing hides the window to the tray **only if** a StatusNotifierItem host is on the session bus
//! (`org.kde.StatusNotifierWatcher`; on Omarchy quickshell provides it). Without one there is no tray to come back from,
//! so closing quits. The choice is made once at start and logged.
//!
//! The bus is asked with `busctl --user` (systemd's own client, always present where the user units run), so this crate
//! carries no D-Bus library of its own. Any failure to ask reads as "no watcher": close quits, which never strands a
//! hidden window.

use std::process::Command;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Runtime};

pub const WATCHER: &str = "org.kde.StatusNotifierWatcher";
pub const OPEN: &str = "open";
pub const QUIT: &str = "quit";

/// What the main window's close button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    HideToTray,
    Quit,
}

pub fn close_action(watcher_on_bus: bool) -> CloseAction {
    if watcher_on_bus {
        CloseAction::HideToTray
    } else {
        CloseAction::Quit
    }
}

/// `busctl`'s answer to NameHasOwner ("b true" / "b false"); anything else is None.
pub fn parse_has_owner(stdout: &str) -> Option<bool> {
    match stdout.trim() {
        "b true" => Some(true),
        "b false" => Some(false),
        _ => None,
    }
}

/// Whether `name` has an owner on the user's session bus; None when the bus could not be asked.
pub fn name_has_owner(name: &str) -> Option<bool> {
    let out = Command::new("busctl")
        .args([
            "--user",
            "--no-pager",
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            "s",
            name,
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_has_owner(&String::from_utf8_lossy(&out.stdout))
}

/// The close choice for this session, logged.
pub fn choose_close() -> CloseAction {
    let seen = name_has_owner(WATCHER);
    let action = close_action(seen == Some(true));
    match seen {
        Some(true) => tracing::info!("{WATCHER} is on the session bus: closing hides to the tray"),
        Some(false) => tracing::warn!(
            "no {WATCHER} on the session bus: closing quits (no tray to come back from)"
        ),
        None => tracing::warn!("the session bus could not be asked for {WATCHER}: closing quits"),
    }
    action
}

/// The tray icon with its menu; `on_menu` gets OPEN or QUIT.
pub fn build<R: Runtime>(
    app: &AppHandle<R>,
    title: &str,
    on_menu: impl Fn(&AppHandle<R>, &str) + Send + Sync + 'static,
) -> tauri::Result<TrayIcon<R>> {
    let open = MenuItem::with_id(app, OPEN, "Open", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT, "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let mut builder = TrayIconBuilder::with_id("tsar-frame")
        .tooltip(title)
        .title(title)
        .menu(&menu)
        .on_menu_event(move |app, event| on_menu(app, event.id().as_ref()));
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_close_hides_only_with_a_watcher() {
        assert_eq!(close_action(true), CloseAction::HideToTray);
        assert_eq!(close_action(false), CloseAction::Quit);
    }

    #[test]
    fn tray_has_owner_reads_busctl_and_nothing_else() {
        assert_eq!(parse_has_owner("b true\n"), Some(true));
        assert_eq!(parse_has_owner("b false"), Some(false));
        for junk in ["", "true", "s \"x\"", "b maybe"] {
            assert_eq!(parse_has_owner(junk), None, "{junk}");
        }
    }
}
