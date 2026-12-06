// What the web wallet's vault test needs of the stack and of Chromium beyond
// what the other tests do (stack.ts, esplora.ts).

import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import type { Browser, BrowserContext } from "@playwright/test";

/** Hub 1, which opens vaults on the regtest stack. */
export const HUB = "http://127.0.0.1:38338";

/** The origin of the vaults' page under test (the `vaults` project of playwright.config.ts), as the browser keeps its storage by. */
export const ORIGIN = "http://127.0.0.1:38381";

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
