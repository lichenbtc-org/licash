// Shot scenarios of U36: a swipe up on Home opens Activity (Home.kt), and does
// not when it is short, sideways, a pull down first, or a drag on a sheet. Built
// on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { tauri?: boolean; state?: Partial<HostState>; answers?: () => Record<string, unknown>; script: (page: Page) => Promise<void> }): Scenario => ({
  tauri: change.tauri,
  get state() {
    return { ...scenarios[name]!.state, ...change.state } as HostState;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  script: change.script,
});

/** A one-finger drag through `points` (x, y), on the balance, the page's own touch events. */
const drag = (page: Page, points: [number, number][]) =>
  page.evaluate((path) => {
    const target = document.querySelector('[data-testid="balance"]')!;
    const touch = (x: number, y: number) => new Touch({ identifier: 1, target, clientX: x, clientY: y });
    const send = (kind: string, p: [number, number] | null, last?: [number, number]) => {
      const t = p ? [touch(p[0], p[1])] : [];
      target.dispatchEvent(new TouchEvent(kind, { bubbles: true, touches: t, changedTouches: [touch(...(p ?? last!))] }));
    };
    send("touchstart", path[0]!);
    for (const p of path.slice(1)) send("touchmove", p);
    send("touchend", null, path[path.length - 1]);
  }, points);

const phone = async (page: Page) => (page.viewportSize()?.width ?? 0) < 960;
/** Home as it stays: its page in (the transition over) and the wallet's first answers drawn, so a drag lands on the page that is kept. */
const settled = async (page: Page) => {
  await page.getByTestId("balance").waitFor();
  await page.waitForFunction(() => document.getAnimations().every((a) => a.effect?.getComputedTiming().endTime === Infinity || a.playState !== "running"));
  await page.waitForTimeout(300);
};
const wait = (page: Page) => page.waitForTimeout(300);

export const scenariosU36: Record<string, Scenario> = {
  // Up from the middle of Home, far enough: Activity.
  "home-swipe-up": from("home-funded", {
    script: async (page) => {
      await settled(page);
      if (!(await phone(page))) return;
      await drag(page, [[200, 600], [200, 520], [200, 440]]);
      await page.getByTestId("activity-page").waitFor();
    },
  }),
  // Not far enough, sideways, or a pull down first: Home stays.
  "home-swipe-not": from("home-funded", {
    script: async (page) => {
      await settled(page);
      if (!(await phone(page))) return;
      for (const path of [
        [[200, 600], [200, 570]],
        [[100, 600], [300, 520]],
        [[200, 500], [200, 560], [200, 400]],
      ] as [number, number][][]) {
        await drag(page, path);
        await wait(page);
        if (!(await page.getByTestId("home").count())) throw new Error(`a drag of ${JSON.stringify(path)} left Home`);
      }
    },
  }),
  // A vault's exit that needs her, told out of sight once: not again when the app is opened again.
  "exit-notice-once": from("home-funded", {
    tauri: true,
    state: { exits: [{ id: "c1", hub: "https://hub.example.org", step: "needs_consent", cash_at: 0, force_at: 0, uncovered: 42_000, error: null, owed: 0 }] },
    script: async (page) => {
      const told = () => page.evaluate(() => (window as unknown as { __invoked: { command: string }[] }).__invoked.filter((c) => c.command === "notify").length);
      await page.getByTestId("balance").waitFor();
      await page.waitForFunction(() => localStorage.getItem("licash.exits-told") !== null);
      if ((await told()) !== 1) throw new Error(`told ${await told()} times at the first launch`);
      const kept = await page.evaluate(() => localStorage.getItem("licash.exits-told"));
      if (!kept?.includes("exit c1 needs_consent")) throw new Error(`kept ${kept}`);
      // Opened again: the notice was told, so it is not told again.
      await page.reload();
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(500);
      if ((await told()) !== 0) throw new Error("told again at the next launch");
    },
  }),
  // A payout whose provider sent its coin, its deadline near: told out of sight once, not again at the next launch.
  "payout-warned-once": from("home-funded", {
    tauri: true,
    answers: () => ({
      history: (scenarios["home-funded"]!.answers.history as Record<string, unknown>[]).map((a, i) => (i === 0 ? { ...a, kind: "payout", id: "p1", state: "pending" } : a)),
      details: {
        type: "payout",
        hub: "https://hub.example.org",
        provider: "https://provider.example.org",
        address: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh",
        coin: "ab".repeat(32),
        claim: null,
        failure: null,
        provider_fee_msat: 1_000_000,
        claim_fee: 100,
        lock_fee_msat: 100_000,
        progress: { lock: "locked", lock_expiry: 2_500_300, timeout: null, claim_by: 2_500_100, coin: "ab".repeat(32), coin_height: 2_500_090, claim: null, claim_height: null, depth: 1, tip: 2_500_095 },
      },
    }),
    script: async (page) => {
      const said = () => page.evaluate(() => (window as unknown as { __invoked: { command: string; args: { body?: string } }[] }).__invoked.filter((c) => c.command === "notify"));
      await page.getByTestId("balance").waitFor();
      await page.waitForFunction(() => localStorage.getItem("licash.warned") !== null);
      const first = await said();
      if (first.length !== 1 || !JSON.stringify(first[0]).includes("must be claimed by block 2,500,100")) throw new Error(`told ${JSON.stringify(first)}`);
      await page.reload();
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(600);
      if ((await said()).length !== 0) throw new Error("told again at the next launch");
    },
  }),
  // Receive's text buttons are centered under the code, as Android's are (a text button starts at the left on its own).
  "receive-text-buttons-centered": from("receive-licash", {
    script: async (page) => {
      await scenarios["receive-licash"]!.script!(page);
      await page.getByTestId("other-ways").waitFor();
      const off = await page.evaluate(() => {
        const mid = (e: Element) => e.getBoundingClientRect().x + e.getBoundingClientRect().width / 2;
        const code = mid(document.querySelector("main.receive")!);
        return ["other-ways", "open-file"].map((id) => Math.round(Math.abs(mid(document.querySelector(`[data-testid=${id}]`)!) - code)));
      });
      if (off.some((d) => d > 2)) throw new Error(`text buttons off the center by ${off.join(", ")} px`);
    },
  }),
};
