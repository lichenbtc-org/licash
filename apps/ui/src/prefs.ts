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
