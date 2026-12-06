// Shot scenarios of U22: the small parity of Android's screens: the tour's
// guide offer, "Not now" on a hub's unprotected notes, and pulling down on a
// phone to look. Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, answers: () => Record<string, unknown>, script: (page: Page) => Promise<void>): Scenario => ({
  get state() {
    return scenarios[name]!.state;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...answers() };
  },
  script,
});

export const scenariosU22: Record<string, Scenario> = {
  // Settings' replay of the tour, to its end: a wallet with a hub and no vault is offered the guide to one.
  "tour-guide": from("settings-how-licash-works", () => ({ contracts: [] }), async (page) => {
    await scenarios["settings-how-licash-works"]!.script!(page);
    for (let i = 0; i < 2; i++) await page.getByTestId("tour-next").click();
    await page.getByTestId("guide-start").waitFor();
  }),
  // With a vault already, none is offered.
  "tour-no-guide": from("settings-how-licash-works", () => ({ contracts: scenarios["vaults-page"]!.answers.contracts }), async (page) => {
    await scenarios["settings-how-licash-works"]!.script!(page);
    for (let i = 0; i < 2; i++) await page.getByTestId("tour-next").click();
    await page.getByTestId("tour-done").waitFor();
    await page.waitForTimeout(200);
    if (await page.getByTestId("guide-start").count()) throw new Error("a guide is offered with a vault");
  }),
  // A hub whose notes are not all protected: "Not now" puts the suggestion away until more is missing.
  "money-hub-not-now": from("money-hub-unprotected", () => ({}), async (page) => {
    await scenarios["money-hub-unprotected"]!.script!(page);
    await page.getByTestId("suggest-dismiss").click();
    await page.getByTestId("unprotected").waitFor({ state: "detached" });
  }),
  // Pulled down from the top of Home on a touch screen: it looks, spinning meanwhile. A desktop window has no such gesture.
  "home-pull-to-look": from("home-funded", () => ({ refresh: {} }), async (page) => {
    if ((page.viewportSize()?.width ?? 0) >= 960) return;
    const touch = (type: string, y: number | null) =>
      page.evaluate(
        ([kind, at]) => {
          const target = document.querySelector('[data-testid="balance"]')!;
          const one = (y: number) => new Touch({ identifier: 1, target, clientX: 200, clientY: y });
          target.dispatchEvent(new TouchEvent(kind as string, { bubbles: true, touches: at === null ? [] : [one(at as number)], changedTouches: [one((at as number | null) ?? 0)] }));
        },
        [type, y] as const,
      );
    await touch("touchstart", 100);
    await touch("touchmove", 400);
    await page.getByTestId("pull-mark").waitFor();
    await page.waitForTimeout(100);
    // Held, not yet let go: the mark follows the finger; let go, it looks.
    await page.screenshot({ path: "/tmp/opencode/pull-held.png" });
    await touch("touchend", null);
    await page.waitForTimeout(100);
    if (!(await page.getByTestId("pull-mark").count())) throw new Error("it did not look");
  }),
};
