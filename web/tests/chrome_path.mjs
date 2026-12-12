// chrome_path.mjs — where the test Chrome is, and how its whole tree ends, on each system (the Linux port, plan Task 2.8).
// Windows keeps upstream's fixed install path and `taskkill /T /F`. POSIX finds the browser on PATH, the way `command -v` does
// (TSAR_CHROME, when set to an absolute executable, wins), starts it as the leader of its own process group, and ends that
// whole group. Used by run_page.mjs and tools/walk.mjs.
import {execFileSync} from "node:child_process";
import {accessSync, constants, statSync} from "node:fs";
import path from "node:path";

export const IS_WINDOWS = process.platform === "win32";
export const WINDOWS_CHROME = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";
export const POSIX_NAMES = ["google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "chrome"];

const executable = (p) => {
  try { accessSync(p, constants.X_OK); return statSync(p).isFile(); } catch { return false; }
};

// -> the first of `names` found as an executable file on `envPath` (PATH order, then name order), or null.
export function which(names, envPath = process.env.PATH || "") {
  for (const dir of envPath.split(path.delimiter).filter((d) => path.isAbsolute(d))) {
    for (const name of names) if (executable(path.join(dir, name))) return path.join(dir, name);
  }
  return null;
}

// -> the Chrome to start. Throws, naming what was looked for, when POSIX has none.
export function findChrome(env = process.env) {
  if (IS_WINDOWS) return WINDOWS_CHROME;
  const forced = env.TSAR_CHROME;
  if (forced && path.isAbsolute(forced) && executable(forced)) return forced;
  const found = which(POSIX_NAMES, env.PATH || "");
  if (!found) throw new Error(`no Chrome or Chromium on PATH (looked for ${POSIX_NAMES.join(", ")}); install one or set TSAR_CHROME`);
  return found;
}

// spawn options that make the child killable as a tree: its own process group on POSIX, a hidden window on Windows.
export const treeSpawnOptions = () => (IS_WINDOWS ? {windowsHide: true} : {detached: true});

// End `pid` and everything it started. POSIX: the child was spawned with treeSpawnOptions(), so its pid is its group id.
export function killTree(pid, kill = process.kill) {
  if (IS_WINDOWS) {
    try { execFileSync("taskkill", ["/PID", String(pid), "/T", "/F"], {stdio: "ignore"}); } catch { /* already gone */ }
    return;
  }
  try { kill(-pid, "SIGKILL"); } catch { /* the group is already gone */ }
}
