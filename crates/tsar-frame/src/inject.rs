//! `inject`: the page scripts every frame window gets (upstream `frame/host.py` lines 33-73), ported verbatim.
//!
//! The only change is the bridge: upstream called `window.pywebview.api.popout(...)` and `api.title(...)`; here the
//! same calls go through `window.__TAURI__.core.invoke("popout"|"set_title", ...)` (`withGlobalTauri`). Each script
//! keeps its upstream guard (`__frameReload`, `__framePopout`, `__frameZoom`, `__frameTitle`), so running it twice on
//! one page is a no-op.
//!
//! Upstream ran them with `run_js` after each load. Tauri registers them with `initialization_script`, which runs at
//! document start, before `<head>` or even `documentElement` may exist; `on_ready` wraps a script so its body runs once
//! the DOM is parsed, which is the moment upstream's `loaded` event ran it. The bodies themselves are unchanged.
//!
//! TITLE_SYNC is installed on every page, where upstream installed it only on a room page: the native side
//! (`set_title`) refuses a page that is not a room's, so the Steward's own page never titles its window, as before.

/// F5 and Ctrl+R reload the page (oc _836). Capture phase, so the page cannot swallow them.
pub const RELOAD_KEYS: &str = r#"if (!window.__frameReload) { window.__frameReload = true; addEventListener("keydown", (e) => {
  if (e.key === "F5" || ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "r")) {
    e.preventDefault(); location.reload(); } }, true); }"#;

/// A same-origin `<a target="_blank">` opens as a frame window (oc#30 (3)); any other link, or a page with no bridge,
/// keeps the default. The origin is judged again in Rust (`popout::Origins::allowed`): this is only the click.
pub const POPOUT: &str = r#"if (!window.__framePopout) { window.__framePopout = true; addEventListener("click", (e) => {
  const a = e.target.closest && e.target.closest('a[target="_blank"]');
  if (!a || a.origin !== location.origin || !(window.__TAURI__ && window.__TAURI__.core)) return;
  e.preventDefault(); e.stopPropagation(); window.__TAURI__.core.invoke("popout", {url: a.href}); }, true); }"#;

/// Shift+wheel zooms the page (P38-11): CSS zoom on the root, 10% a notch, 50%-200%, kept per page in localStorage.
pub const ZOOM_WHEEL: &str = r#"if (!window.__frameZoom) { window.__frameZoom = true; const KEY = "tsar.zoom:" + location.origin + location.pathname;
  const root = document.documentElement, clamp = (z) => Math.min(2, Math.max(0.5, z));
  try { const saved = parseFloat(localStorage.getItem(KEY)); if (saved) root.style.zoom = clamp(saved); } catch (err) {}
  addEventListener("wheel", (e) => {
    const d = e.deltaY || e.deltaX;
    if (!e.shiftKey || e.ctrlKey || e.altKey || e.defaultPrevented || !d) return;
    e.preventDefault();
    const z = clamp(Math.round((parseFloat(root.style.zoom) || 1) * (d < 0 ? 1.1 : 1 / 1.1) * 100) / 100);
    root.style.zoom = z;
    try { localStorage.setItem(KEY, String(z)); } catch (err) {} }, {passive: false}); }"#;

/// The native title follows the page's (G2). The whole `<head>` is watched, so a replaced `<title>` still reports.
pub const TITLE_SYNC: &str = r#"if (!window.__frameTitle) { window.__frameTitle = true; const api = window.__TAURI__ && window.__TAURI__.core;
  if (api && api.invoke) { let last = null; const send = () => { if (document.title !== last) { last = document.title;
    api.invoke("set_title", {text: last}); } }; send(); new MutationObserver(send).observe(document.head || document.documentElement,
    {subtree: true, childList: true, characterData: true}); } }"#;

/// The one positive marker both home pages carry (P21-62): the cockpit's `#conn` text, or "steward" once the Steward
/// page's module set `body[data-steward-ready]`. A native error page has neither and reads null.
pub const PAGE_MARK_JS: &str = "document.getElementById('conn')?.textContent ?? (document.body?.dataset?.stewardReady ? 'steward' : null)";

/// The scripts, in upstream's install order (`install`: keys, pop-outs, zoom, then the title).
pub const PAGE_SCRIPTS: [&str; 4] = [RELOAD_KEYS, POPOUT, ZOOM_WHEEL, TITLE_SYNC];

/// `body` run once the DOM is parsed (immediately if it already is). Wrapping only: the body is unchanged.
pub fn on_ready(body: &str) -> String {
    format!(
        "(function () {{ const run = function () {{ {body} }};\n  if (document.readyState === \"loading\") \
         document.addEventListener(\"DOMContentLoaded\", run, {{once: true}}); else run(); }})();"
    )
}

/// Every initialization script a frame window is built with.
pub fn initialization_scripts() -> Vec<String> {
    PAGE_SCRIPTS.iter().map(|s| on_ready(s)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inject_each_script_keeps_its_upstream_guard() {
        for (script, guard) in [
            (RELOAD_KEYS, "__frameReload"),
            (POPOUT, "__framePopout"),
            (ZOOM_WHEEL, "__frameZoom"),
            (TITLE_SYNC, "__frameTitle"),
        ] {
            assert!(
                script.starts_with(&format!("if (!window.{guard}) {{ window.{guard} = true;")),
                "{guard} guard missing"
            );
        }
    }

    #[test]
    fn inject_no_script_mentions_pywebview() {
        for script in PAGE_SCRIPTS.iter().chain([&PAGE_MARK_JS]) {
            assert!(!script.contains("pywebview"), "{script}");
        }
        for script in initialization_scripts() {
            assert!(!script.contains("pywebview"));
        }
    }

    #[test]
    fn inject_the_bridge_calls_only_the_two_granted_commands() {
        assert!(POPOUT.contains(r#"invoke("popout", {url: a.href})"#));
        assert!(TITLE_SYNC.contains(r#"invoke("set_title", {text: last})"#));
        let all = PAGE_SCRIPTS.concat();
        assert_eq!(all.matches("invoke(").count(), 2);
        assert!(!all.contains("plugin:"));
    }

    #[test]
    fn inject_popout_takes_only_a_same_origin_blank_link_in_the_capture_phase() {
        assert!(POPOUT.contains(r#"closest('a[target="_blank"]')"#));
        assert!(POPOUT.contains("a.origin !== location.origin"));
        assert!(POPOUT.ends_with("}, true); }"));
    }

    #[test]
    fn inject_reload_keys_are_f5_and_ctrl_r_in_the_capture_phase() {
        assert!(RELOAD_KEYS.contains(r#"e.key === "F5""#));
        assert!(RELOAD_KEYS.contains(r#"e.key.toLowerCase() === "r""#));
        assert!(RELOAD_KEYS.contains("location.reload()"));
        assert!(RELOAD_KEYS.ends_with("}, true); }"));
    }

    #[test]
    fn inject_zoom_is_shift_wheel_clamped_half_to_double() {
        assert!(ZOOM_WHEEL.contains("Math.min(2, Math.max(0.5, z))"));
        assert!(ZOOM_WHEEL.contains("!e.shiftKey || e.ctrlKey || e.altKey || e.defaultPrevented"));
        assert!(ZOOM_WHEEL.contains("{passive: false}"));
    }

    #[test]
    fn inject_page_mark_reads_conn_or_the_steward_flag_never_static_markup() {
        for part in [
            "getElementById('conn')?.textContent",
            "dataset?.stewardReady",
            "'steward'",
            "null",
        ] {
            assert!(PAGE_MARK_JS.contains(part));
        }
        assert!(!PAGE_MARK_JS.contains("'rows'"));
    }

    #[test]
    fn inject_on_ready_wraps_the_body_unchanged_and_waits_for_the_dom() {
        let wrapped = on_ready(RELOAD_KEYS);
        assert!(wrapped.contains(RELOAD_KEYS));
        assert!(wrapped.contains("DOMContentLoaded"));
        assert_eq!(initialization_scripts().len(), 4);
    }
}
