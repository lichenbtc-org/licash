// The view with a made-up wallet, for the screenshot harness (test/shots):
// `mock/index.html?scenario=home-funded&caps=desktop|web`. Not shipped.

import { render } from "preact";
import { App } from "./app";
import { Watchers, type Capabilities, type Core } from "./core";
import { scenarios } from "../test/shots/scenarios";

const query = new URLSearchParams(location.search);
const scenario = scenarios[query.get("scenario") ?? "home-funded"];
if (!scenario) throw new Error(`no scenario ${query.get("scenario")}`);
const kind = query.get("caps") ?? scenario.caps ?? "desktop";

const caps: Capabilities =
  kind === "web"
    ? { tor: false, onchain: false, persistent: false, lock: true, providers: true, vaults: false, bridges: false, cold: false, backupFiles: false, stateBundle: false, advanced: false, details: false, stats: false, contacts: false, holdings: false, receiveWays: false }
    : { tor: true, onchain: true, persistent: true, lock: false, providers: false, vaults: true, bridges: true, cold: true, backupFiles: true, stateBundle: true, advanced: true, details: true, stats: true, contacts: true, holdings: true, receiveWays: true };

const watchers = new Watchers();
const core: Core = {
  kind: kind === "web" ? "web" : "desktop",
  caps,
  call: async <T,>(method: string, args: Record<string, unknown> = {}) => {
    if (method === "state") return scenario.state as T;
    const answer = scenario.answers[method];
    if (answer === undefined) throw { kind: "unavailable", message: `the mock has no answer for ${method}` };
    return (typeof answer === "function" ? answer(args) : answer) as T;
  },
  watch: (listener) => watchers.watch(listener),
};
watchers.tell(scenario.state);

render(<App core={core} />, document.getElementById("app")!);
