import init, { call, round, state, storage } from "./licash_web.js";
import { configURL } from "./config-url";
import { failureOf } from "./core";
import { oneAtATime } from "./one-at-a-time";
import type { Failure, HostState } from "./types";

export type Request = { id: number; method: string; args: Record<string, unknown> };
export type Reply =
  | { storage: "opfs" | "memory"; state: HostState }
  | { state: HostState }
  | { id: number; ok: unknown }
  | { id: number; error: Failure }
  | { fatal: string };

const worker = self as unknown as DedicatedWorkerGlobalScope;
const post = (message: Reply) => worker.postMessage(message);
const fatal = (e: unknown) => post({ fatal: failureOf(e).message });

async function config() {
  try {
    const response = await fetch(configURL(import.meta.url), { mode: "same-origin", credentials: "omit" });
    if (response.ok) {
      const { hubs, providers, relays, chain, cdn } = await response.json();
      const strings = (value: unknown) =>
        Array.isArray(value) ? value.filter((x): x is string => typeof x === "string") : [];
      return {
        hubs: strings(hubs),
        providers: strings(providers),
        relays: strings(relays),
        chain: typeof chain === "string" ? chain : null,
        // "" is none, named by the deploy; absent, the network's own.
        cdn: typeof cdn === "string" ? cdn : null,
      };
    }
  } catch {
    // The deploy's defaults are optional.
  }
  return { hubs: [], providers: [], relays: [], chain: null, cdn: null };
}

// One round at a time: a round asks the hubs, the relays and the chain source
// afresh, so rounds queued behind one another would ask them all again.
const catchUp = oneAtATime(async () => {
  try {
    // The page hears of each slice of a long chain scan, not only the round's end.
    await round(() => post({ state: state() }));
  } finally {
    post({ state: state() });
  }
});

async function answer({ id, method, args }: Request) {
  try {
    post({ id, ok: await call(method, args) });
  } catch (e) {
    post({ id, error: failureOf(e) });
  } finally {
    post({ state: state() });
  }
  if (method === "wake" || method === "refresh") await catchUp(true);
}

async function start() {
  await init({ module_or_path: new URL("licash_web_bg.wasm", import.meta.url) });
  const mode = await storage();
  await call("configure", await config());
  worker.onmessage = (event: MessageEvent<Request>) => void answer(event.data).catch(fatal);
  worker.onmessageerror = () => fatal(new Error("Couldn't read a wallet request"));
  setInterval(() => void catchUp(false).catch(fatal), 20_000);
  post({ storage: mode, state: state() });
}

void start().catch(fatal);
