// What the person prefers of the view itself, kept in this browser or
// webview (not in the wallet): advanced mode, which shows what is for
// those testing or running a node (Android's "Advanced mode").

import { useEffect, useState } from "preact/hooks";

export const ADVANCED_KEY = "licash.advanced";

/** The part of `localStorage` used, so a test can give its own. */
export interface Store {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

/** Whether advanced mode is on: off unless it was switched on (anything else, or no storage, is off). */
export function readAdvanced(store: Store | null): boolean {
  try {
    return store?.getItem(ADVANCED_KEY) === "1";
  } catch {
    return false;
  }
}

export function writeAdvanced(store: Store | null, on: boolean): void {
  try {
    store?.setItem(ADVANCED_KEY, on ? "1" : "0");
  } catch {
    // No storage (a private window): it holds until the page is closed.
  }
}

const listeners = new Set<(on: boolean) => void>();
let current: boolean | null = null;

function storage(): Store | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

/** Advanced mode and how to set it, every screen using it told at once. */
export function useAdvanced(): [boolean, (on: boolean) => void] {
  const [on, setOn] = useState(() => (current ??= readAdvanced(storage())));
  useEffect(() => {
    listeners.add(setOn);
    // Set between rendering and this effect running: not missed.
    if (current !== null) setOn(current);
    return () => void listeners.delete(setOn);
  }, []);
  return [
    on,
    (next) => {
      current = next;
      writeAdvanced(storage(), next);
      for (const listener of listeners) listener(next);
    },
  ];
}

/** The key of how much was not protected at `hub` when it was last dismissed (Prefs.kt `unprotectedDismissed`). */
const dismissedKey = (hub: string) => `licash.unprotected-dismissed:${hub.replace(/\/+$/, "")}`;

/** How much, in sat, was not protected at `hub` when the owner last said "Not now"; none if never. */
export function readUnprotectedDismissed(store: Store | null, hub: string): number | null {
  try {
    const kept = Number(store?.getItem(dismissedKey(hub)));
    return Number.isFinite(kept) && store?.getItem(dismissedKey(hub)) ? kept : null;
  } catch {
    return null;
  }
}

export function writeUnprotectedDismissed(store: Store | null, hub: string, amount: number): void {
  try {
    store?.setItem(dismissedKey(hub), String(amount));
  } catch {
    // No storage (a private window): it holds until the page is closed, not after.
  }
}

/** The page's own store, if it has one. */
export function pageStore(): Store | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

// ---- The exit margin (Prefs.kt `exitMarginDays`) ----

export const EXIT_MARGIN_DAYS = 14;
const EXIT_MARGIN_KEY = "licash.exit-margin-days";
const BLOCKS_PER_DAY = 144;

/** The days a forced close is planned to take, 1 to 30: about 14 until set. */
export function exitMarginDays(store: Store | null): number {
  try {
    const kept = Number(store?.getItem(EXIT_MARGIN_KEY));
    return Number.isInteger(kept) && kept >= 1 && kept <= 30 ? kept : EXIT_MARGIN_DAYS;
  } catch {
    return EXIT_MARGIN_DAYS;
  }
}

export function writeExitMarginDays(store: Store | null, days: number): void {
  try {
    store?.setItem(EXIT_MARGIN_KEY, String(days));
  } catch {
    // No storage (a private window): it holds until the page is closed, not after.
  }
}

/** `days` as blocks: Bitcoin's 144 a day on every network, counted in blocks like the vaults' own (Safety.kt `exitMarginBlocks`). */
export const exitMarginBlocks = (days: number): number => days * BLOCKS_PER_DAY;

// ---- The block explorer (Prefs.kt `explorer`) ----

const EXPLORER_KEY = "licash.explorer";

/** What was chosen: "default" (the network's own), a web address, or "" for none. */
export function explorerChoice(store: Store | null): string {
  try {
    return store?.getItem(EXPLORER_KEY)?.trim() ?? "default";
  } catch {
    return "default";
  }
}

export function writeExplorerChoice(store: Store | null, choice: string): void {
  try {
    store?.setItem(EXPLORER_KEY, choice.trim());
  } catch {
    // No storage (a private window): it holds until the page is closed, not after.
  }
}

/** Why `choice` is no explorer to link to, or null: "default" and none (empty) are, and an address of http or https; nothing else, as a link is opened from the page. */
export function explorerProblem(choice: string): string | null {
  const c = choice.trim();
  if (c === "" || c === "default") return null;
  try {
    const url = new URL(c);
    if ((url.protocol === "https:" || url.protocol === "http:") && url.host) return null;
  } catch {
    // Not an address.
  }
  return "Type default, an address starting with https://, or nothing for no links.";
}

// ---- What was told of what finished (settled.ts) ----

const TOLD_KEY = "licash.told";
/** The most keys kept: the newest, which is all a reload needs not to tell the same twice. */
export const TOLD_MOST = 300;

function readKeys(store: Store | null, key: string): Set<string> {
  try {
    const kept: unknown = JSON.parse(store?.getItem(key) ?? "[]");
    return new Set(Array.isArray(kept) ? kept.filter((k): k is string => typeof k === "string") : []);
  } catch {
    return new Set();
  }
}

function writeKeys(store: Store | null, key: string, told: ReadonlySet<string>): void {
  try {
    store?.setItem(key, JSON.stringify([...told].slice(-TOLD_MOST)));
  } catch {
    // No storage (a private window): told again only after a reload.
  }
}

/** The keys told of before, kept across a reload. */
export const readTold = (store: Store | null): Set<string> => readKeys(store, TOLD_KEY);
export const writeTold = (store: Store | null, told: ReadonlySet<string>): void => writeKeys(store, TOLD_KEY, told);

// ---- The payouts warned of as their deadline neared (payout-warnings-view.tsx; Prefs.kt `warned`) ----

const WARNED_KEY = "licash.warned";

/** The payouts warned of, by activity key, kept across launches: told once each. */
export const readWarned = (store: Store | null): Set<string> => readKeys(store, WARNED_KEY);
export const writeWarned = (store: Store | null, warned: ReadonlySet<string>): void => writeKeys(store, WARNED_KEY, warned);

// ---- What was told of the vaults' exits and forced closes (keep-open.tsx; Prefs.kt `exitsTold`) ----

const EXITS_TOLD_KEY = "licash.exits-told";

/** The exits and disputes told of before, by notice key, kept across launches: told once, not once a launch. */
export const readExitsTold = (store: Store | null): Set<string> => readKeys(store, EXITS_TOLD_KEY);
export const writeExitsTold = (store: Store | null, told: ReadonlySet<string>): void => writeKeys(store, EXITS_TOLD_KEY, told);

// ---- Asked to tell of payments (notify-ask.tsx) ----

const NOTIFY_ASKED_KEY = "licash.notify-asked";

/** Whether the person was asked, once, whether to be told of payments out of sight: never asked again. */
export function readNotifyAsked(store: Store | null): boolean {
  try {
    return store?.getItem(NOTIFY_ASKED_KEY) === "1";
  } catch {
    return false;
  }
}

export function writeNotifyAsked(store: Store | null): void {
  try {
    store?.setItem(NOTIFY_ASKED_KEY, "1");
  } catch {
    // No storage (a private window): asked again next time.
  }
}
