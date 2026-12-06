// Payment links that open the wallet (Android's manifest: `bitcoin:`,
// `lightning:` and `licash:` VIEW intents, each opening Send with the link read
// as if pasted, MainActivity.kt `linkOf`). Here:
//   - the web page registers itself as the browser's handler for them, on
//     the person's asking (Settings): `bitcoin` is on the browsers' list of
//     schemes a page may handle; the others only as `web+lightning` and
//     `web+licash`, the handler URL taking the link as `?link=%s`;
//   - the desktop app is the system's handler (Tauri's deep-link plugin) and
//     hands each link to the view (`link` event, `take_link` command).
// Either way a link arrives here, waits until the wallet is open (a locked
// one is unlocked first), then opens Send.

/** The schemes of a link the wallet opens, as Android's. */
export const LINK_SCHEMES = ["bitcoin", "lightning", "licash"] as const;

/** The link `text` is, as Send reads it, or null if it is none of ours: its scheme one of ours, with or without the `web+` a browser's handler is named with. */
export function linkOf(text: string | null | undefined): string | null {
  const trimmed = (text ?? "").trim();
  if (!trimmed || trimmed.length > 4096 || /[\u0000-\u001f\u007f]/.test(trimmed)) return null;
  const match = /^(?:web\+)?([a-z]+):(.+)$/i.exec(trimmed);
  if (!match) return null;
  const scheme = match[1]!.toLowerCase();
  if (!(LINK_SCHEMES as readonly string[]).includes(scheme)) return null;
  // A scheme's slashes (`bitcoin://addr`) are the browser's own doing: dropped, as the text after them is the link.
  const rest = match[2]!.replace(/^\/\//, "");
  return rest ? `${scheme}:${rest}` : null;
}

/** The link in a page's address (`?link=…`, what a browser's handler opens), if one of ours. */
export function linkInQuery(search: string): string | null {
  return linkOf(new URLSearchParams(search).get("link"));
}

/** The address a browser is told to open for `scheme`'s links on the page at `href`: its own, with the link as `?link=%s`. */
export function handlerURL(href: string): string {
  const url = new URL(href);
  url.search = "";
  url.hash = "";
  return `${url.origin}${url.pathname}?link=%s`;
}

/** The names a page registers: `bitcoin` as it is, the others with `web+`, the only way a page may name its own. */
export const HANDLED: { scheme: string; name: string }[] = [
  { scheme: "bitcoin", name: "bitcoin" },
  { scheme: "lightning", name: "web+lightning" },
  { scheme: "licash", name: "web+licash" },
];

// ---- What waits ----

let pending: string | null = null;
const listeners = new Set<() => void>();

/** A link arrived: kept until the wallet is open and takes it. The newest only. */
export function arrived(link: string | null): void {
  if (!link) return;
  pending = link;
  for (const listener of listeners) listener();
}

/** A line to say once the wallet is open, of a file it was opened with that holds no payment (handed.ts). */
export interface Notice {
  text: string;
  failed: boolean;
}

let notice: Notice | null = null;

/** A file opened says `text`, once the wallet is open to say it. */
export function noticed(text: string, failed: boolean): void {
  notice = { text, failed };
  for (const listener of listeners) listener();
}

/** The line that waits, taken. */
export function takeNotice(): Notice | null {
  const said = notice;
  notice = null;
  return said;
}

/** The link that waits, taken. */
export function takeLink(): string | null {
  const link = pending;
  pending = null;
  return link;
}

/** Be told when a link arrives. */
export function onLink(listener: () => void): () => void {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

/**
 * What a share to the page carries (the manifest's `share_target`, a GET):
 * its text, or else its address, as Android's SEND takes EXTRA_TEXT. What it
 * is, Send says as it does of a paste; none if empty or beyond what a payment is.
 */
export function sharedIn(search: string): string | null {
  const params = new URLSearchParams(search);
  for (const name of ["text", "url"]) {
    const text = (params.get(name) ?? "").trim();
    if (text && text.length <= SHARED_MOST && !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/.test(text)) return text;
  }
  return null;
}

/** The most characters of a shared text: as much as a payment file is read (handed.ts `MOST_READ`). */
const SHARED_MOST = 1 << 20;

/** What the page was opened with, if a link or a share: read once, and out of the address so a reload does not open it again. */
export function captureLaunchLink(location: Pick<Location, "search" | "href" | "pathname">, history: Pick<History, "replaceState" | "state">): void {
  const params = new URLSearchParams(location.search);
  const shared = ["link", "text", "url", "title"].some((name) => params.has(name));
  const link = linkInQuery(location.search) ?? (params.has("link") ? null : sharedIn(location.search));
  if (shared) {
    for (const name of ["link", "text", "url", "title"]) params.delete(name);
    const rest = params.toString();
    history.replaceState(history.state, "", `${location.pathname}${rest ? `?${rest}` : ""}`);
  }
  arrived(link);
}

// ---- The browser's side ----

const ASKED_KEY = "licash.links-asked";

/** Whether this browser lets a page be a handler. */
export const canRegister = (): boolean => typeof navigator !== "undefined" && typeof navigator.registerProtocolHandler === "function";

/** Ask the browser to open these links here: each named, a refusal of one not a refusal of the rest. Says which it asked of. */
export function registerHandlers(nav: Pick<Navigator, "registerProtocolHandler">, href: string): string[] {
  const url = handlerURL(href);
  const asked: string[] = [];
  for (const { name } of HANDLED) {
    try {
      nav.registerProtocolHandler(name, url);
      asked.push(name);
    } catch {
      // A browser may refuse one scheme (it names it unsafe) and take another.
    }
  }
  return asked;
}

export const linksAsked = (store: { getItem(key: string): string | null } | null): boolean => {
  try {
    return store?.getItem(ASKED_KEY) === "1";
  } catch {
    return false;
  }
};

export function writeLinksAsked(store: { setItem(key: string, value: string): void } | null): void {
  try {
    store?.setItem(ASKED_KEY, "1");
  } catch {
    // No storage: asked again next time.
  }
}
