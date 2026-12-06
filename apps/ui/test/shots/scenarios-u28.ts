// Shot scenarios of U28: screens compared with Android's (tmp/ref/android/u28-*.png):
// the page after a wallet is made. Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { state?: Partial<HostState>; answers?: () => Record<string, unknown>; script?: (page: Page) => Promise<void> }): Scenario => ({
  get state() {
    return { ...scenarios[name]!.state, ...change.state } as HostState;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  get script() {
    return change.script ?? scenarios[name]!.script;
  },
});

const made = { create: {}, words: "abandon ".repeat(23) + "art", discover_hubs: [] };

export const scenariosU28: Record<string, Scenario> = {
  // A wallet just made: what the page says of backing it up.
  "setup-words": from("welcome", {
    answers: () => made,
    state: { network: "regtest" } as Partial<HostState>,
    script: async (page) => {
      await page.getByTestId("tour-skip").click();
      await page.getByTestId("create").click();
      await page.getByTestId("wrote-them").waitFor();
    },
  }),
};
