// The view in the desktop app: the host's calls over Tauri's IPC, its
// state as the `state` event says it.

import { render } from "preact";
import { App } from "./app";
import { onBackground, readBackground } from "./background";
import { Watchers, type Capabilities, type Core } from "./core";
import type { HostState } from "./types";

interface Tauri {
  core: {
    invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
    Channel: new (listener: (label: string) => void) => unknown;
  };
  event: {
    listen<T>(event: string, handler: (event: { payload: T }) => void): Promise<() => void>;
  };
}

const tauri = (window as unknown as { __TAURI__: Tauri }).__TAURI__;
const watchers = new Watchers();

/** What the app can do. It watches closed only while the app says so (`background`): chosen in Settings, and there is a tray icon. */
const caps: Capabilities = {
  tor: true,
  onchain: true,
  persistent: true,
  lock: false,
  vaults: true,
  bridges: true,
  cold: true,
  backupFiles: true,
  stateBundle: true,
  recoveryDevice: true,
  advanced: true,
  details: true,
  stats: true,
  contacts: true,
  holdings: true,
  receiveWays: true,
  receipts: true,
  watchesClosed: false,
  backupFolder: true,
  restartPreparing: false,
};

const coreWatching = (watchesClosed: boolean): Core => ({
  kind: "desktop",
  caps: { ...caps, watchesClosed },
  call: (method, args, progress) => tauri.core.invoke("call", {
    method, args: args ?? {}, progress: progress ? new tauri.core.Channel(progress) : null,
  }),
  watch: (listener) => watchers.watch(listener),
});

const root = document.getElementById("app")!;
/** The view drawn again with the capabilities as they now are: what it shows is kept, as the core is all that changes. */
let shown: boolean | null = null;
const show = (watchesClosed: boolean) => {
  if (watchesClosed === shown) return;
  shown = watchesClosed;
  render(<App core={coreWatching(watchesClosed)} />, root);
};

void tauri.event.listen<HostState>("state", (event) => watchers.tell(event.payload));
void tauri.core.invoke<HostState>("call", { method: "state", args: {} }).then((state) => watchers.tell(state));

void readBackground().then((status) => {
  show(status?.watches_closed ?? false);
  onBackground((told) => show(told.watches_closed));
});
