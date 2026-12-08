// Shot scenarios of U19: each picture of the first run's tour (Android's
// drawn ones), and the networks as chips on its last page. Built on the
// scenario "welcome" of scenarios.ts, read when asked (a getter): that file
// loads this one, through scenarios-u17.

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const toSlide = (n: number) => async (page: Page) => {
  for (let i = 0; i < n; i++) await page.getByTestId("tour-next").click();
  await page.getByTestId("tour-art").waitFor();
  await page.waitForTimeout(100);
};

const slide = (n: number): Scenario => ({
  get state() {
    return scenarios["welcome"]!.state;
  },
  get answers() {
    return scenarios["welcome"]!.answers;
  },
  script: toSlide(n),
});

export const scenariosU19: Record<string, Scenario> = {
  "tour-1": slide(0),
  "tour-2": slide(1),
  "tour-3": slide(2),
  "tour-4": slide(3),
  "tour-5": slide(4),
  // The networks chosen from: the test networks only, mainnet being "Use mainnet", not to be used; one chosen is the wallet's for good.
  "welcome-networks": {
    get state() {
      return scenarios["welcome"]!.state;
    },
    get answers() {
      return scenarios["welcome"]!.answers;
    },
    script: async (page) => {
      await toSlide(4)(page);
      await page.getByTestId("network-signet").dispatchEvent("click");
      if ((await page.getByTestId("network-bitcoin").count()) > 0) throw new Error("mainnet is a chip");
      if (await page.getByTestId("use-mainnet").isEnabled()) throw new Error("Use mainnet is enabled");
    },
  },
};
