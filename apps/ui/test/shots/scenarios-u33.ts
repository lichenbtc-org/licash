// Shot scenarios of U33: what finished is said over the screen as money in is
// (settled.ts), once; a vault signed or not; a vault closed; a screen coming
// in; what is felt. The mock's `__revise` is the wallet changing: its answers
// asked again. Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { Activity } from "../../src/types";
import { history } from "../fixtures";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

type Phased = { __phase?: number; __reads?: number };
/** The phase of the wallet's story, and that an answer was asked in it: a script goes on only once the page has looked, as its first look finds all old. */
const phase = () => {
  const g = globalThis as unknown as Phased;
  g.__reads = (g.__reads ?? 0) + 1;
  return g.__phase ?? 0;
};

const line = (over: Partial<Activity> & Pick<Activity, "id" | "kind" | "amount_msat">): Activity => ({ ...history[0]!, memo: null, at: 1_700_000_000, ...over });

const from = (name: string, change: { answers?: () => Record<string, unknown>; script?: (page: Page) => Promise<void> }): Scenario => ({
  get state() {
    return scenarios[name]!.state;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  get script() {
    return change.script ?? scenarios[name]!.script;
  },
});

/** The page's next step: the wallet changed. */
const next = async (page: Page) => {
  await page.waitForFunction(() => ((globalThis as unknown as Phased).__reads ?? 0) > 0);
  // The look at what it found, made.
  await page.waitForTimeout(150);
  await page.evaluate(() => {
    const g = globalThis as unknown as Phased & { __revise: () => void };
    g.__phase = (g.__phase ?? 0) + 1;
    g.__revise();
  });
};

/** What the page was buzzed with, kept: a stand-in for `navigator.vibrate`. */
const buzzes = async (page: Page) => {
  await page.evaluate(() => {
    const g = globalThis as unknown as { __buzz: number[][] };
    g.__buzz = [];
    (navigator as unknown as { vibrate: (p: number[]) => boolean }).vibrate = (p) => (g.__buzz.push(p), true);
  });
};
const buzzed = (page: Page) => page.evaluate(() => (globalThis as unknown as { __buzz: number[][] }).__buzz);
const banner = (page: Page) => page.getByTestId("banner");

/** A payment under way, then `then`: the history as the phase says. */
const under = (id: string, kind: Activity["kind"], then: Activity["state"]) => () => ({
  history: [line({ id, kind, amount_msat: 12_345_000, state: phase() === 0 ? "pending" : then })],
});

export const scenariosU33: Record<string, Scenario> = {
  // A payment sent, under way, then done: said as Android's, felt as done.
  "settled-sent": from("home-funded", {
    answers: under("s1", "sent", "done"),
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await buzzes(page);
      if (await banner(page).count()) throw new Error("a banner for what was under way at the first look");
      await next(page);
      await banner(page).waitFor();
      if (!(await banner(page).innerText()).includes("Sent 12,345 sat")) throw new Error(`it says: ${await banner(page).innerText()}`);
      if (JSON.stringify((await buzzed(page))[0]) !== "[12,40,24]") throw new Error(`felt as ${JSON.stringify(await buzzed(page))}`);
    },
  }),
  // A payment that failed: said so, where to read why, felt as failed, and a tap opens its line.
  "settled-failed": from("home-funded", {
    answers: under("l1", "lightning", "failed"),
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await buzzes(page);
      await next(page);
      await banner(page).waitFor();
      const says = await banner(page).innerText();
      if (!says.includes("Paying 12,345 sat over Lightning failed: see History for why")) throw new Error(`it says: ${says}`);
      if (!(await page.locator(".banner.failed").count())) throw new Error("a failure is not said as one");
      if (JSON.stringify((await buzzed(page))[0]) !== "[30,50,30]") throw new Error(`felt as ${JSON.stringify(await buzzed(page))}`);
    },
  }),
  // The same line again, the history asked again: told once.
  "settled-once": from("home-funded", {
    answers: under("s2", "payout", "done"),
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await next(page);
      await banner(page).waitFor();
      if (!(await banner(page).innerText()).includes("Sent 12,345 sat onchain")) throw new Error(`it says: ${await banner(page).innerText()}`);
      await banner(page).waitFor({ state: "detached", timeout: 8000 });
      await next(page);
      await page.waitForTimeout(500);
      if (await banner(page).count()) throw new Error("told twice");
    },
  }),
  // What is already done at the first look is old: nothing said.
  "settled-old-is-silent": from("home-funded", {
    answers: () => ({ history: [line({ id: "old", kind: "sent", amount_msat: 1_000_000 }), line({ id: "old2", kind: "lightning", amount_msat: 2_000_000, state: "failed" })] }),
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(500);
      if (await banner(page).count()) throw new Error("old lines were told as new");
    },
  }),
  // A vault being opened, signed: waiting for its funding to confirm.
  "vault-signed-said": from("vault-opening", {
    answers: () => ({
      contracts: [{ ...(scenarios["vault-opening"]!.answers.contracts as Record<string, unknown>[])[0], state: phase() === 0 ? { type: "opening" } : { type: "confirming" } }],
    }),
    script: async (page) => {
      await scenarios["vault-opening"]!.script!(page);
      await page.getByTestId("contract-toggle").first().waitFor();
      await next(page);
      await banner(page).waitFor();
      if (!(await banner(page).innerText()).includes("Contract opened at hub.mutinynet.example.org: on once confirmed")) throw new Error(`it says: ${await banner(page).innerText()}`);
    },
  }),
  // A vault that did not open: said, with the hub's no-room refusal in plain words.
  "vault-not-opened-said": from("vault-opening", {
    answers: () => ({
      contracts: [
        {
          ...(scenarios["vault-opening"]!.answers.contracts as Record<string, unknown>[])[0],
          state: phase() === 0 ? { type: "opening" } : { type: "failed", reason: "the hub's wallet funds 5,000 sat of a contract at most now" },
        },
      ],
    }),
    script: async (page) => {
      await scenarios["vault-opening"]!.script!(page);
      await page.getByTestId("contract-toggle").first().waitFor();
      await next(page);
      await banner(page).waitFor();
      const says = await banner(page).innerText();
      if (!says.includes("Contract not opened. This hub can't open new contracts right now. Try later, or use another hub.")) throw new Error(`it says: ${says}`);
    },
  }),
  // A vault closed with its hub: said, as Android's notice is.
  "vault-closed-said": from("vault-close", {
    answers: () => ({ close_contract: {} }),
    script: async (page) => {
      await scenarios["vault-close"]!.script!(page);
      await page.getByTestId("end-close").click();
      await banner(page).waitFor();
      if (!(await banner(page).innerText()).includes("Closed with the hub: your notes and reserve come back onchain once its transaction confirms")) throw new Error(`it says: ${await banner(page).innerText()}`);
    },
  }),
  // A screen coming in: the stage says which way for a moment, and nothing makes the window scroll sideways.
  "motion-deeper": from("home-funded", {
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      const clean = await page.evaluate(() => !document.querySelector(".stage[data-moving]"));
      if (!clean) throw new Error("moving at the first look");
      await page.getByTestId("to-settings").or(page.getByTestId("rail-settings")).first().click();
      await page.waitForSelector('.stage[data-moving="deeper"]');
      const sideways = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth);
      if (sideways) throw new Error("the window scrolls sideways while a screen comes in");
      await page.waitForSelector(".stage:not([data-moving])", { timeout: 2000 });
      await page.getByTestId("back").first().or(page.getByTestId("rail-home")).first().click();
      await page.waitForSelector('.stage[data-moving="back"]');
    },
  }),
  // No motion wanted: none.
  "motion-reduced": from("home-funded", {
    script: async (page) => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await page.getByTestId("balance").waitFor();
      await page.getByTestId("to-settings").or(page.getByTestId("rail-settings")).first().click();
      await page.getByTestId("settings").waitFor();
      await page.waitForTimeout(300);
      if (await page.locator(".stage[data-moving]").count()) throw new Error("a screen moved where no motion is wanted");
    },
  }),
  // A switch ticks; nothing is felt on a plain tap.
  "feel-toggle": from("settings", {
    script: async (page) => {
      await buzzes(page);
      await scenarios["settings"]!.script!(page);
      await page.getByTestId("advanced-mode").dispatchEvent("click");
      await page.waitForTimeout(100);
      const felt = JSON.stringify(await buzzed(page));
      if (felt !== "[[10]]") throw new Error(`felt as ${felt}`);
    },
  }),
};
