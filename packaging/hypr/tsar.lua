-- The Situation Room: an OPT-IN Hyprland snippet for Omarchy.
--
-- Nothing installs this. No build step, no package and no `tsar setup` writes it into ~/.config/hypr.
-- It is offered at the end of the walk and added only on the member's yes, by adding to
-- ~/.config/hypr/hyprland.lua (after the Omarchy defaults are loaded) the line:
--   dofile("/path/to/situation-room-rs/packaging/hypr/tsar.lua")
-- or by copying the two blocks below into ~/.config/hypr/bindings.lua and hyprland.lua.
-- Then check it with `hyprctl reload` and `hyprctl configerrors`.
--
-- It uses Omarchy's helpers (`o.bind`, `o.window`), which `require("default.hypr.omarchy")` defines.

-- SUPER + SHIFT + ALT + S brings the running frame forward (a bare second launch does the same).
-- The key was free in Omarchy's defaults when this was written; check with
-- `omarchy menu keybindings --print` and pick another if it is taken.
o.bind("SUPER + SHIFT + ALT + S", "The Situation Room", "tsar-frame --raise")

-- Pop-out windows (Tauri labels `popout-*`) float, centred, at the frame's own size.
-- Hyprland cannot see Tauri labels: every frame window has the class `tsar-frame` (GTK's program name,
-- since Tauri sets no GTK app id). The rule therefore keys on the initial title a pop-out is opened with.
-- tsar-frame opens pop-outs with the initial title "The Situation Room (pop-out)" (seen live with hyprctl clients).
o.window({ class = "^tsar-frame$", initial_title = "^The Situation Room \\(pop-out\\)$" }, {
  float = true,
  center = true,
  size = { 1280, 820 },
})
