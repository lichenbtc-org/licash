// Shot scenarios of U13: moving notes between hubs (Android's Move.kt), the
// backup reminder and a new wallet's first catching up on Home, what a hub's
// page in Settings says of its vaults. Built on the scenarios of scenarios.ts,
// read when asked (a getter): that file loads this one, through scenarios-u12.
// Calls are kept by the answers below, so a script can say what the host was asked.

import type { Page } from "playwright";
import { history as lines, moveQuote } from "../fixtures";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";
import { scenariosU14 } from "./scenarios-u14";

const HUB = "https://hub.mutinynet.example.org";
const HUB2 = "https://hub2.mutinynet.example.org";

const base = (name: string) => scenarios[name]!;
const over = (from: string, answers: Record<string, unknown>, script?: (page: Page) => Promise<void>, state?: Partial<HostState>): Scenario => ({
  get state() {
    return { ...base(from).state, ...state } as HostState;
  },
  get answers() {
    return { ...base(from).answers, ...answers };
  },
  script,
});

const click = async (page: Page, id: string) => {
  await page.getByTestId(id).first().click();
  await page.waitForTimeout(60);
};
/** Advanced mode, as the person sets it in Settings: kept in the page's storage, read on load. */
const advanced = async (page: Page) => {
  await page.evaluate(() => localStorage.setItem("licash.advanced", "1"));
  await page.reload();
  await page.locator("#app > *").first().waitFor();
};

type Call = { name: string; args: Record<string, unknown> };
const record = (name: string, result: unknown) => (args: Record<string, unknown>) => {
  const g = globalThis as unknown as { __calls?: Call[] };
  (g.__calls ??= []).push({ name, args });
  return typeof result === "function" ? (result as (a: Record<string, unknown>) => unknown)(args) : result;
};
const calls = (page: Page) => page.evaluate(() => (globalThis as unknown as { __calls?: Call[] }).__calls ?? []);

const holdings = [
  { hub: HUB, available_msat: 80_000_000, pending_msat: 0 },
  { hub: HUB2, available_msat: 25_000_000, pending_msat: 0 },
];
const offers = [
  { ...moveQuote[0]!, from: HUB, to: HUB2, amount_msat: 79_950_000, fee_msat: 50_000, lock_fee_msat: 20_000, provider_name: "Swaps" },
  { ...moveQuote[0]!, from: HUB, to: HUB2, amount_msat: 79_900_000, fee_msat: 100_000, lock_fee_msat: 20_000, provider: "https://other.swaps.example", provider_name: null },
];
const line = { ...lines[0]!, id: "m1", kind: "swap" as const, state: "pending" as const };

/** The page of what is held at the first hub, in advanced mode. */
const toHub = async (page: Page) => {
  await advanced(page);
  await click(page, "to-money");
  await page.getByTestId("holding").filter({ hasText: "hub.mutinynet" }).first().click();
  await page.getByTestId("money-hub").waitFor();
};
const toMove = async (page: Page) => {
  await toHub(page);
  await click(page, "move");
  await page.getByTestId("move-go").waitFor();
};

const common = { holdings, move_offers: record("move_offers", offers) };

// A wallet made here, its words never shown, holding something: the card, and its sheet.
const due = { words_due: true, words: "abandon ".repeat(11) + "about", birthday: 899_000 };

const catching = (scan: unknown, connections: unknown[], extra: Partial<HostState> = {}) => ({ scan, connections, ...extra }) as Partial<HostState>;
const bitcoin = (over: Record<string, unknown>) => ({ kind: "bitcoin", name: "Bitcoin", state: "trying", detail: "Catching up: block 898,950 of 899,000", ms: null, url: null, ...over });

export const scenariosU13: Record<string, Scenario> = {
  // Moving: the hub and the amount, then the offers, then under way.
  "move-sheet": over("vault-next-protect", common, toMove),
  "move-offers": over("vault-next-protect", common, async (page) => {
    await toMove(page);
    await page.getByTestId("move-amount").fill("500");
    await click(page, "move-go");
    await page.getByTestId("move-offer").first().waitFor();
    const asked = (await calls(page)).at(-1);
    if (JSON.stringify(asked) !== JSON.stringify({ name: "move_offers", args: { from: HUB, to: HUB2, amount_msat: 500_000 } })) throw new Error(`the host was asked ${JSON.stringify(asked)}`);
  }),
  "move-done": over("vault-next-protect", { ...common, move_notes: record("move_notes", line), details: { type: "swap", hub: HUB, from: HUB, to: HUB2, fee_msat: 50_000 } }, async (page) => {
    await toMove(page);
    await click(page, "move-go");
    await page.getByTestId("move-offer").first().waitFor();
    // The second offer chosen: tried first, the other after it.
    await page.getByTestId("move-offer").nth(1).dispatchEvent("click");
    await click(page, "move-go");
    await page.waitForTimeout(200);
    const done = (await calls(page)).at(-1);
    const order = (done?.args.offers as { provider: string }[] | undefined)?.map((o) => o.provider);
    if (done?.name !== "move_notes" || JSON.stringify(order) !== JSON.stringify([offers[1]!.provider, offers[0]!.provider])) throw new Error(`the host was asked ${JSON.stringify(done)}`);
  }),
  // Its fee rose: nothing was paid, offered again at the new price.
  "move-fee-rose": over(
    "vault-next-protect",
    {
      ...common,
      move_notes: () => {
        throw { kind: "fee_rose", who: HUB, agreed_msat: 50_000, asked_msat: 90_000, message: "fee rose" };
      },
    },
    async (page) => {
      await toMove(page);
      await click(page, "move-go");
      await page.getByTestId("move-offer").first().waitFor();
      await click(page, "move-go");
      await page.getByTestId("problem").waitFor();
    },
  ),
  // One hub only, or not in advanced mode: no way to move.
  "move-none": over("vault-next-protect", { holdings: [holdings[0]] }, async (page) => {
    await advanced(page);
    await click(page, "to-money");
    await page.getByTestId("holding").filter({ hasText: "hub.mutinynet" }).first().click();
    await page.getByTestId("money-hub").waitFor();
    if (await page.getByTestId("move").count()) throw new Error("a move is offered with one hub");
  }),
  // The backup reminder: a card before a vault to protect, its sheet on a tap.
  "home-backup-due": over("vault-next-protect", due),
  // One made when the words were 24: no words to save, a new wallet to move to, and why.
  "home-wordless": over("vault-next-protect", { has_words: false }),
  "home-wordless-why": over("vault-next-protect", { has_words: false }, async (page) => {
    await click(page, "next-step-go");
    await page.getByTestId("no-words-done").waitFor();
  }),
  "home-backup-words": over("vault-next-protect", due, async (page) => {
    await click(page, "next-step-go");
    await click(page, "show-words");
    await page.getByTestId("words").waitFor();
  }),
  // A new wallet's first catching up: the step under way, how far; every step in advanced mode.
  "home-catching-up": over("vault-next-fund", { history: [] }, undefined, catching({ from: 1, next: 899_100, height: 899_000, tweaks: true, found: 0, found_value: 0 }, [bitcoin({ state: "ok", detail: "Reached" })])),
  "home-catching-up-bitcoin": over("vault-next-fund", { history: [] }, undefined, catching(null, [bitcoin({})])),
  "home-catching-up-advanced": over("vault-next-fund", { history: [] }, async (page) => {
    await advanced(page);
    await page.getByTestId("sync-stages").waitFor();
  }, catching({ from: 1, next: 440_000, height: 899_000, tweaks: true, found: 0, found_value: 0 }, [bitcoin({ state: "ok", detail: "Reached" })], { tor: true })),
  // Caught up: nothing of it on Home.
  "home-caught-up": over("vault-next-fund", { history: [] }, async (page) => {
    await page.waitForTimeout(150);
    if (await page.getByTestId("catching-up").count()) throw new Error("catching up is shown once caught up");
  }, catching({ from: 1, next: 899_001, height: 899_000, tweaks: true, found: 0, found_value: 0 }, [bitcoin({ state: "ok", detail: "Reached" })])),
  // What a hub's vaults cost and cover, in Settings (Hubs.kt).
  "settings-hub-vaults": over("vault-next-protect", {}, async (page) => {
    const phone = page.getByTestId("to-settings");
    if (await phone.count()) await phone.click();
    else await page.getByTestId("rail-settings").click();
    await click(page, "to-hubs");
    await page.getByTestId("hub").nth(1).click();
    await page.getByTestId("protection-reserve").waitFor();
  }),
};

Object.assign(scenariosU13, scenariosU14);
