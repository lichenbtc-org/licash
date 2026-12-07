// The desktop app's watching with its window closed (apps/desktop/app,
// `background.rs`): the app keeps running from a tray icon, so the vaults are
// watched as on Android. Chosen in Settings; the app says how it stands by the
// `background` command and event, and the view's `watchesClosed` follows it
// (desktop.tsx). Nothing here where there is no such app (the web page).

import { useEffect, useState } from "preact/hooks";
import { Group, Toggle } from "./parts";

/** How the app stands, as its `background` command says. */
export interface BackgroundStatus {
  /** "Keep watching when closed": hide the window to the tray instead of quitting. */
  keep_watching: boolean;
  /** Whether the system gave the app a tray icon: without one, closing the window quits whatever is chosen. */
  tray: boolean;
  /** Whether the app watches closed: chosen, and there is a tray. */
  watches_closed: boolean;
  /** Starting at login (hidden, in the tray); null where it is not offered. */
  autostart: boolean | null;
}

interface Tauri {
  core: { invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> };
  event: { listen<T>(event: string, handler: (event: { payload: T }) => void): Promise<() => void> };
}

const tauri = (): Tauri | null => (globalThis as { __TAURI__?: Tauri }).__TAURI__ ?? null;

/** How the app stands now: null where there is no such app, or it does not say. */
export async function readBackground(): Promise<BackgroundStatus | null> {
  const app = tauri();
  if (!app) return null;
  try {
    const status = await app.core.invoke<BackgroundStatus | null>("background");
    return status && typeof status.keep_watching === "boolean" ? status : null;
  } catch {
    return null;
  }
}

/** Be told when it changes (a switch, from here or elsewhere); returns how to stop. */
export function onBackground(told: (status: BackgroundStatus) => void): () => void {
  const app = tauri();
  if (!app) return () => {};
  let live = true;
  let off: (() => void) | null = null;
  void app.event.listen<BackgroundStatus>("background", (event) => told(event.payload)).then((stop) => (live ? (off = stop) : stop()));
  return () => {
    live = false;
    off?.();
  };
}

/** How the app stands, kept up to date: null until known, or where there is no such app. */
export function useBackground(): BackgroundStatus | null {
  const [status, setStatus] = useState<BackgroundStatus | null>(null);
  useEffect(() => {
    let live = true;
    void readBackground().then((read) => live && setStatus(read));
    const stop = onBackground((told) => live && setStatus(told));
    return () => {
      live = false;
      stop();
    };
  }, []);
  return status;
}

/** What Settings says under "Keep watching when closed". */
export function keepWatchingSub(status: BackgroundStatus): string {
  if (!status.tray) return "This system gave no tray icon, so closing the window quits";
  return status.keep_watching ? "Closing the window hides it to the tray icon" : "Closing the window quits";
}

/** The two rows of Settings: watching with the window closed, and starting at login. */
export function BackgroundRows(props: { status: BackgroundStatus }) {
  const { status } = props;
  const set = (command: string) => (on: boolean) => void tauri()?.core.invoke(command, { on }).catch(() => {});
  return (
    <Group>
      <Toggle
        title="Keep watching when closed"
        sub={keepWatchingSub(status)}
        icon="shield"
        on={status.keep_watching}
        set={set("set_keep_watching")}
        means="Closing the window hides it and Licash goes on from its tray icon (the menu bar icon on a Mac): it keeps looking for payments and watches your contracts, as the Android app does in the background. Quit it from that icon. Off, closing the window quits Licash, and nothing is watched until it is opened again."
        testid="keep-watching"
      />
      {status.autostart !== null ? (
        <Toggle
          title="Start at login"
          sub="Starts hidden in the tray icon"
          icon="refresh"
          on={status.autostart}
          set={set("set_autostart")}
          means="Starts Licash when you log in to this computer, with its window hidden. It starts hidden only if there is a tray icon to open it from."
          testid="start-at-login"
        />
      ) : null}
    </Group>
  );
}
