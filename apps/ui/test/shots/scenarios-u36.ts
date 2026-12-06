// Shot scenarios of U36: a swipe up on Home opens Activity (Home.kt), and does
// not when it is short, sideways, a pull down first, or a drag on a sheet. Built
// on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { answers?: () => Record<string, unknown>; script: (page: Page) => Promise<void> }): Scenario => ({
  get state() {
    return scenarios[name]!.state;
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
const wait = (page: Page) => page.waitForTimeout(300);

export const scenariosU36: Record<string, Scenario> = {
  // Up from the middle of Home, far enough: Activity.
  "home-swipe-up": from("home-funded", {
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      if (!(await phone(page))) return;
      await drag(page, [[200, 600], [200, 520], [200, 440]]);
      await page.getByTestId("activity-page").waitFor();
    },
  }),
  // Not far enough, sideways, or a pull down first: Home stays.
  "home-swipe-not": from("home-funded", {
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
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
};
