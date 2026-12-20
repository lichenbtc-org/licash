// The view with a made-up wallet, for the screenshot harness (test/shots):
// `mock/index.html?scenario=home-funded&caps=desktop|web`. Not shipped.

import { render } from "preact";
import { App } from "./app";
import { Watchers, type Capabilities, type Core } from "./core";
import { arrived, linkOf } from "./payment-link";
import { scenarios } from "../test/shots/scenarios";

const query = new URLSearchParams(location.search);
const scenario = scenarios[query.get("scenario") ?? "home-funded"];
if (!scenario) throw new Error(`no scenario ${query.get("scenario")}`);
const kind = query.get("caps") ?? scenario.caps ?? "desktop";

const webCaps: Capabilities = { tor: false, onchain: false, persistent: false, lock: true, vaults: false, bridges: false, cold: false, backupFiles: false, stateBundle: false, recoveryDevice: false, advanced: false, details: false, stats: false, contacts: false, holdings: false, receiveWays: false, receipts: false, watchesClosed: false, backupFolder: false, restartPreparing: false };

const base: Capabilities =
  kind === "web"
    ? webCaps
    : kind === "web-vaults"
      ? // The web page where its wallet is kept (Chromium's: a folder to back up to too), with vaults, and a closed tab watching nothing.
        { tor: false, onchain: true, persistent: true, lock: true, vaults: true, bridges: true, cold: true, backupFiles: true, stateBundle: true, recoveryDevice: true, advanced: true, details: true, stats: true, contacts: true, holdings: true, receiveWays: true, receipts: false, watchesClosed: false, backupFolder: true, restartPreparing: true }
      : { tor: true, onchain: true, persistent: true, lock: false, vaults: true, bridges: true, cold: true, backupFiles: true, stateBundle: true, recoveryDevice: true, advanced: true, details: true, stats: true, contacts: true, holdings: true, receiveWays: true, receipts: false, watchesClosed: kind === "android", backupFolder: kind !== "android", restartPreparing: false };

// The desktop app with its tray icon (the scenario's `tray`): it watches closed. The switch of Settings does not change these, as the real app redraws the view with new ones.
const trayCaps: Capabilities = scenario.tray === true && kind === "desktop" ? { ...base, watchesClosed: true } : base;
// The signed receipts, for the scenarios that show them (`receipts` on the scenario): off otherwise, as no other mock has them.
const caps: Capabilities = scenario.receipts ? { ...trayCaps, receipts: scenario.receipts } : trayCaps;

// A stand-in for the desktop app's bridge, for a scenario that needs it: what the view invokes is kept, and an event it listens for fired by `__fire`.
if (scenario.tauri) {
  const w = window as unknown as Record<string, unknown>;
  const heard: Record<string, (payload?: unknown) => void> = {};
  let status = { keep_watching: true, tray: scenario.tray === true, watches_closed: scenario.tray === true, autostart: false };
  w.__invoked = [];
  w.__fire = (event: string) => heard[event]?.();
  // A link the app is opened with, or a second launch hands it (`take_link` gives it once; the `link` event says it came).
  let waiting: string | null = null;
  w.__open = (link: string) => {
    waiting = link;
    heard["link"]?.();
  };
  // A file the app is opened with (`take_file` gives its bytes once; the `file` event says it came).
  let waitingFile: number[] | null = null;
  w.__openFile = (base64: string) => {
    waitingFile = Array.from(atob(base64), (c) => c.charCodeAt(0));
    heard["file"]?.();
  };
  w.__TAURI__ = {
    core: {
      invoke: async (command: string, args?: unknown) => {
        (w.__invoked as unknown[]).push({ command, args });
        if (command === "take_link") {
          const link = waiting;
          waiting = null;
          return link;
        }
        if (command === "take_file") {
          const file = waitingFile;
          waitingFile = null;
          return file;
        }
        if (command === "links_state") return "not";
        // How the app stands (a tray only where the scenario says, starting at login offered); a switch answers with the event.
        if (command === "background") return status;
        if (command === "set_keep_watching" || command === "set_autostart") {
          const on = (args as { on: boolean }).on;
          if (command === "set_keep_watching") status = { ...status, keep_watching: on, watches_closed: status.tray && on };
          else status = { ...status, autostart: on };
          heard["background"]?.(status);
          return undefined;
        }
        return command === "choose_folder" ? "/home/you/Sync" : undefined;
      },
    },
    event: { listen: async (event: string, handler: (event: { payload: unknown }) => void) => ((heard[event] = (payload) => handler({ payload })), () => delete heard[event]) },
  };
}

// What the browser says of notifications, for a scenario that asks (notify-ask.tsx): a stand-in with a permission, and an answer to the click that asks.
if (scenario.notification === "none") {
  // A browser with none (iOS Safari outside an installed web app).
  delete (window as unknown as Record<string, unknown>).Notification;
} else if (scenario.notification !== undefined) {
  const w = window as unknown as Record<string, unknown>;
  const stand: { permission: string; requestPermission: () => Promise<string> } = {
    permission: scenario.notification,
    requestPermission: async () => ((w.__asked = true), (stand.permission = "granted")),
  };
  w.Notification = stand;
}

// A web page opened by a link (the browser's protocol handler): kept until the wallet is open.
if (scenario.link) arrived(linkOf(scenario.link));

const watchers = new Watchers();
const core: Core = {
  kind: kind === "web" || kind === "web-vaults" ? "web" : "desktop",
  caps,
  call: async <T,>(method: string, args: Record<string, unknown> = {}, progress?: (label: string) => void) => {
    if (method === "state") return scenario.state as T;
    const answer = scenario.answers[method];
    if (answer === undefined) throw { kind: "unavailable", message: `the mock has no answer for ${method}` };
    return (typeof answer === "function" ? await answer(args, progress) : answer) as T;
  },
  watch: (listener) => watchers.watch(listener),
  storageRisk: scenario.storage
    ? async () => ({ atRisk: scenario.storage !== "kept", safariTab: scenario.storage === "safari", standalone: false })
    : undefined,
};
watchers.tell(scenario.state);
// For a script: the wallet changed (a payment finished, a vault came to something): the state's revision up, as the host's does, so every answer is asked again.
let revision = scenario.state.revision;
(window as unknown as Record<string, unknown>).__revise = () => watchers.tell({ ...scenario.state, revision: ++revision });

render(<App core={core} />, document.getElementById("app")!);
