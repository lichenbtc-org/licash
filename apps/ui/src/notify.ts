// System notifications of money in while the window is out of sight. The
// text is the amount only (no names, no notes): a notification is seen on a
// locked screen. On the desktop the app's `notify` command shows it, only if
// its window has no focus; on the web the Notification API does, only while
// the page is hidden and the person allowed it, asked from a click.

import { useState } from "preact/hooks";
import type { Store } from "./prefs";

export const NOTIFY_KEY = "licash.notify";

/** What the page can do of notifying, as the platform says: a test gives its own. */
export interface Env {
  /** The desktop app's `notify` command. */
  desktop: ((title: string, body: string) => Promise<unknown>) | null;
  /** The browser's Notification API, if it has one. */
  web: { permission: string; show: (title: string, body: string) => void; ask: () => Promise<string> } | null;
  hidden: boolean;
}

interface TauriCore {
  core?: { invoke?: (command: string, args?: Record<string, unknown>) => Promise<unknown> };
}

function browserEnv(): Env {
  const tauri = (globalThis as { __TAURI__?: TauriCore }).__TAURI__;
  const invoke = tauri?.core?.invoke;
  const web = typeof Notification === "undefined" ? null : Notification;
  return {
    desktop: invoke ? (title, body) => invoke("notify", { title, body }) : null,
    web: web && {
      get permission() {
        return web.permission;
      },
      show: (title, body) => void new Notification(title, { body, tag: "licash-notice" }),
      ask: () => web.requestPermission(),
    },
    hidden: typeof document !== "undefined" && document.hidden,
  };
}

/** Whether notifying is on: kept as 1 and 0; if never chosen, on in the desktop app, off on the web. */
export function readNotify(store: Store | null, env: Env = browserEnv()): boolean {
  try {
    const kept = store?.getItem(NOTIFY_KEY);
    if (kept === "1") return true;
    if (kept === "0") return false;
  } catch {
    // No storage: the default.
  }
  return env.desktop !== null;
}

export function writeNotify(store: Store | null, on: boolean): void {
  try {
    store?.setItem(NOTIFY_KEY, on ? "1" : "0");
  } catch {
    // No storage (a private window): not kept.
  }
}

function storage(): Store | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

/** Whether this platform can notify at all. */
export function canNotify(env: Env = browserEnv()): boolean {
  return env.desktop !== null || env.web !== null;
}

/**
 * Switch notifying on or off; true if it is on after. On the web, on
 * asks for the browser's permission, so call it from a click: refused, it stays off.
 */
export async function setNotify(on: boolean, store: Store | null = storage(), env: Env = browserEnv()): Promise<boolean> {
  let now = on && canNotify(env);
  if (now && env.desktop === null && env.web) {
    const permission = env.web.permission === "default" ? await env.web.ask() : env.web.permission;
    now = permission === "granted";
  }
  writeNotify(store, now);
  return now;
}

/** Tell `body` as a notification, if on and the person is not looking: never throws. */
export async function notifyPayment(body: string, store: Store | null = storage(), env: Env = browserEnv()): Promise<void> {
  return tell(body, store, env);
}

/** Tell what needs her (a vault's deadline, a forced close to keep the app open for) as a notification, as a payment is told. */
export const notifyDeadline = (body: string, store: Store | null = storage(), env: Env = browserEnv()): Promise<void> => tell(body, store, env);

async function tell(body: string, store: Store | null, env: Env): Promise<void> {
  try {
    if (!readNotify(store, env)) return;
    if (env.desktop) return void (await env.desktop("Licash", body));
    if (env.web && env.hidden && env.web.permission === "granted") env.web.show("Licash", body);
  } catch {
    // A notification missed is not worth a problem.
  }
}

/** The switch of Settings: on or off, and how to set it (null where nothing can notify). */
export function useNotify(): [boolean, (on: boolean) => Promise<void>] | null {
  const [on, setOn] = useState(() => readNotify(storage()));
  if (!canNotify()) return null;
  return [on, async (next) => setOn(await setNotify(next))];
}
