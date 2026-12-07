// What the web wallet's vault test needs of the stack and of Chromium beyond
// what the other tests do (stack.ts, esplora.ts).

import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import type { Browser, BrowserContext, Page } from "@playwright/test";

/** Hub 1, which opens vaults on the regtest stack. */
export const HUB = "http://127.0.0.1:38338";

/** The origin of the vaults' page under test (the `vaults` project of playwright.config.ts), as the browser keeps its storage by. */
export const ORIGIN = "http://127.0.0.1:38380";

/**
 * Run the stack's helper test `name` of apps/e2e/tests/web_vaults.rs, which
 * takes the silent payment address `code` of a web wallet: it fails if the
 * helper does.
 */
export function vaultHelper(name: string, code: string): void {
  const root = fileURLToPath(new URL("../../..", import.meta.url));
  execFileSync(
    "cargo",
    ["test", "--locked", "--manifest-path", "apps/Cargo.toml", "-p", "licash-e2e", "--test", "web_vaults",
      "--", "--ignored", "--exact", name, "--nocapture"],
    { cwd: root, env: { ...process.env, LICASH_WEB_PAYEE: code }, encoding: "utf8", stdio: "inherit", timeout: 10 * 60_000 },
  );
}

/**
 * A browser context whose origin Chromium keeps the storage of: a vault is
 * refused otherwise, and headless Chromium answers `navigator.storage.persist()`
 * with no, whatever the notifications permission (measured). Granted by the
 * browser's own protocol, as a person would by agreeing to it.
 */
export async function persistentContext(browser: Browser): Promise<BrowserContext> {
  const session = await browser.newBrowserCDPSession();
  const known = ((await session.send("Target.getBrowserContexts")) as { browserContextIds: string[] }).browserContextIds;
  const context = await browser.newContext();
  const now = ((await session.send("Target.getBrowserContexts")) as { browserContextIds: string[] }).browserContextIds;
  const id = now.find((candidate) => !known.includes(candidate));
  if (!id) throw new Error("the new browser context was not found");
  await session.send("Browser.grantPermissions", { origin: ORIGIN, permissions: ["durableStorage"], browserContextId: id });
  // Not detached: the grant lasts as long as the session that made it (measured:
  // detaching takes it back), which ends with the browser.
  return context;
}

/**
 * Whether hub 1 lends a vault's part now: its wallet knows its coins (it
 * learns them once a minute), or says nothing of it, as apps/e2e/tests
 * wait for before they open one.
 */
export async function hubLends(): Promise<boolean> {
  const info = (await (await fetch(`${HUB}/v1/info`)).json()) as { contracts?: { funds?: number; range: { min_cap: number } } };
  const contracts = info.contracts;
  if (!contracts) throw new Error("hub 1 opens no vaults");
  return contracts.funds === undefined || contracts.funds >= contracts.range.min_cap;
}

/** The whole sats of an amount as the page writes it ("60,000 sat onchain"): NaN if it has none. */
export function sats(text: string): number {
  const found = /([\d,]+(?:\.\d+)?)\s*sat/.exec(text);
  return found?.[1] ? Math.round(Number(found[1].replace(/,/g, ""))) : Number.NaN;
}

/** What a probe of the wallet's worker found: the longest waits, in ms, and how many looks it took. */
export interface Responsiveness {
  /** The longest the worker took to run anything at all: its event loop's longest block. */
  gap: number;
  /** The longest a cheap call of the wallet (`balance`) took to answer, its lock waited for included. */
  call: number;
  /** The longest the vaults' list (`contracts`, which the progress screen polls) took to answer: it runs without the wallet's lock. */
  contracts: number;
  samples: number;
  /** Each wait over a second: when (ms since the probe began), how long, and what the vault's card said once it was over. */
  long: { at: number; ms: number; what: string; step: string }[];
}

/**
 * Look at the wallet's worker once a second, until stopped: how long it takes
 * to run a trivial script (its event loop blocked by synchronous work shows
 * as a long wait) and to answer a cheap call of the wallet and the vaults'
 * list. The worker is
 * found again each look, as a reload makes another; a look that finds none, or
 * a wallet locked, is skipped.
 */
/** The wallet worker's call `method` of `args`, as the page's script makes it: its answer, or the failure it was refused with. */
export async function workerCall(page: Page, method: string, args: object = {}): Promise<unknown> {
  const worker = page.workers().find((w) => new URL(w.url()).pathname === "/worker.js");
  if (!worker) throw new Error("no wallet worker");
  return worker.evaluate(
    async ([method, args]) => {
      const wallet: { call(method: string, args: object): Promise<unknown> } = await import(new URL("/licash_web.js", self.location.origin).href);
      try {
        return { ok: await wallet.call(method, args as object) };
      } catch (e) {
        return { failed: e };
      }
    },
    [method, args] as [string, object],
  );
}

export function probeWorker(page: Page): { stop: () => Promise<Responsiveness> } {
  let running = true;
  const found: Responsiveness = { gap: 0, call: 0, contracts: 0, samples: 0, long: [] };
  const began = Date.now();
  const stepOf = async () => {
    const step = page.getByTestId("contract-step");
    return (await step.count().catch(() => 0)) ? ((await step.first().textContent().catch(() => "")) ?? "") : "";
  };
  const looking = (async () => {
    while (running) {
      const worker = page.workers().find((w) => new URL(w.url()).pathname === "/worker.js");
      if (worker) {
        try {
          let start = Date.now();
          await worker.evaluate(() => 0);
          const gap = Date.now() - start;
          found.gap = Math.max(found.gap, gap);
          if (gap > 1_000) found.long.push({ at: start - began, ms: gap, what: "event loop", step: await stepOf() });
          start = Date.now();
          await worker.evaluate(async () => {
            const wallet: { call(method: string, args: object): Promise<unknown> } = await import(
              new URL("/licash_web.js", self.location.origin).href
            );
            await wallet.call("balance", {});
          });
          const call = Date.now() - start;
          found.call = Math.max(found.call, call);
          if (call > 1_000) found.long.push({ at: start - began, ms: call, what: "balance", step: await stepOf() });
          start = Date.now();
          await worker.evaluate(async () => {
            const wallet: { call(method: string, args: object): Promise<unknown> } = await import(
              new URL("/licash_web.js", self.location.origin).href
            );
            await wallet.call("contracts", {});
          });
          const contracts = Date.now() - start;
          found.contracts = Math.max(found.contracts, contracts);
          if (contracts > 1_000) found.long.push({ at: start - began, ms: contracts, what: "contracts", step: await stepOf() });
          found.samples++;
        } catch {
          // A worker ended by a reload, or a wallet not open: looked at again.
        }
      }
      await new Promise((resolve) => setTimeout(resolve, 1000));
    }
  })();
  return {
    stop: async () => {
      running = false;
      await looking;
      return found;
    },
  };
}
