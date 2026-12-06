// The view in the desktop app: the host's calls over Tauri's IPC, its
// state as the `state` event says it.

import { render } from "preact";
import { App } from "./app";
import { Watchers, type Core } from "./core";
import type { HostState } from "./types";

interface Tauri {
  core: { invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> };
  event: {
    listen<T>(event: string, handler: (event: { payload: T }) => void): Promise<() => void>;
  };
}

const tauri = (window as unknown as { __TAURI__: Tauri }).__TAURI__;
const watchers = new Watchers();

const core: Core = {
  kind: "desktop",
  caps: {
    tor: true,
    onchain: true,
    persistent: true,
    lock: false,
    providers: false,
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
    watchesClosed: false,
    backupFolder: true,
  },
  call: (method, args) => tauri.core.invoke("call", { method, args: args ?? {} }),
  watch: (listener) => watchers.watch(listener),
};

void tauri.event.listen<HostState>("state", (event) => watchers.tell(event.payload));
void core.call<HostState>("state").then((state) => watchers.tell(state));

render(<App core={core} />, document.getElementById("app")!);
