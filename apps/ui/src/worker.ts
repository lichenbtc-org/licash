import init, { call, round, state, storage } from "./licash_web.js";
import * as core from "./licash_web.js";
import { configURL } from "./config-url";
import { failureOf } from "./core";
import type { Failure, HostState } from "./types";

export type Request = { id: number; method: string; args: Record<string, unknown> };
export type Reply =
  | { storage: "opfs" | "memory"; state: HostState; vaults?: boolean }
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
      const { hubs, providers, relays, chain } = await response.json();
      const strings = (value: unknown) =>
        Array.isArray(value) ? value.filter((x): x is string => typeof x === "string") : [];
      return {
        hubs: strings(hubs),
        providers: strings(providers),
        relays: strings(relays),
        chain: typeof chain === "string" ? chain : null,
      };
    }
  } catch {
    // The deploy's defaults are optional.
  }
  return { hubs: [], providers: [], relays: [], chain: null };
}

async function catchUp() {
  try {
    // The page hears of each slice of a long chain scan, not only the round's end.
    await round(() => post({ state: state() }));
  } finally {
    post({ state: state() });
  }
}

async function answer({ id, method, args }: Request) {
  try {
    post({ id, ok: await call(method, args) });
  } catch (e) {
    post({ id, error: failureOf(e) });
  } finally {
    post({ state: state() });
  }
  if (method === "wake" || method === "refresh") await catchUp();
}

async function start() {
  await init({ module_or_path: new URL("licash_web_bg.wasm", import.meta.url) });
  const mode = await storage();
  // A build with the vaults has this call, and a page opened for a test ("?vaults=test") says yes: no other build or page opens one.
  const exported = (core as { vault_enabled?: (search: string) => boolean }).vault_enabled;
  const vaults = typeof exported === "function" && exported(self.location.search) === true;
  await call("configure", await config());
  worker.onmessage = (event: MessageEvent<Request>) => void answer(event.data).catch(fatal);
  worker.onmessageerror = () => fatal(new Error("Couldn't read a wallet request"));
  setInterval(() => void catchUp().catch(fatal), 20_000);
  post({ storage: mode, state: state(), vaults });
}

void start().catch(fatal);
