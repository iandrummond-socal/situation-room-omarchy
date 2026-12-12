// links.js — the chat's link pass (oc#184). Pure text in, escaped HTML out, no DOM, so a node test can run it.
// A web address becomes a new-tab link; a Windows drive path becomes a link the cockpit's one click handler sends to
// POST /api/file/open. Nothing else matches: javascript:, file:, data: and every other scheme stay plain text, and no path
// or token is ever placed in a URL. The path pattern takes no spaces, so a path with one is not linked.
export const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}[c]));

const LINK = /(https?:\/\/[^\s<>"'`*]+)|((?<![\w\/\\.:])[A-Za-z]:[\\\/][^\s<>"'`*|?:]+)/gi;
// POSIX (the Linux port): an absolute path under one of the usual roots is a file link too, beside every drive path. Only under
// a known root, so "/api/x" or "and/or" in a sentence stays text; the daemon's fence (room/files.py) decides what opens.
const POSIX_ROOTS = "home|tmp|mnt|media|opt|srv|var|usr|etc|root|run";
const LINK_POSIX = new RegExp(LINK.source + `|((?<![\\w\\/\\\\.:~-])\\/(?:${POSIX_ROOTS})\\/[^\\s<>"'\`*|?:]+)`, "gi");
// Which paths this page links: a page served on Linux (the cockpit runs on the daemon's own machine) adds POSIX paths; Windows,
// and a page with no browser (a node test), keeps drive paths only. setPathStyle("posix"|"windows") overrides, for tests.
let posix = typeof document !== "undefined" && typeof navigator !== "undefined"
  && /Linux|X11|BSD/.test(navigator.userAgent || "") && !/Windows|Android/.test(navigator.userAgent || "");
export function setPathStyle(style) { posix = style === "posix"; }
export const posixPaths = () => posix;
const TAIL = /[.,;!?)\]}]+$/;

// `mode` is the literal "list" or nothing: inside a Lists card (oc#277) every local path carries data-open-via="list", so the
// one click handler asks the daemon for the Lists policy. Chat keeps the default.
export function linkify(raw, mode) {
  const s = String(raw ?? "");
  const via = mode === "list" ? ` data-open-via="list"` : "";
  let out = "", last = 0;
  for (const m of s.matchAll(posix ? LINK_POSIX : LINK)) {
    const found = m[0], tail = (found.match(TAIL) || [""])[0], token = found.slice(0, found.length - tail.length);
    out += esc(s.slice(last, m.index));
    out += m[1]
      ? `<a href="${esc(token)}" target="_blank" rel="noopener noreferrer">${esc(token)}</a>`
      : `<a href="#" class="file-link" data-open-file="${esc(token)}"${via}>${esc(token)}</a>`;
    out += esc(tail);
    last = m.index + found.length;
  }
  return out + esc(s.slice(last));
}
