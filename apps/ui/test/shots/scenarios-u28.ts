// Shot scenarios of U28: screens compared with Android's (tmp/ref/android/u28-*.png):
// the page after a wallet is made. Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { state?: Partial<HostState>; caps?: Scenario["caps"]; answers?: () => Record<string, unknown>; script?: (page: Page) => Promise<void> }): Scenario => ({
  caps: change.caps,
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

/** The web's welcome: the tour skipped, a password typed twice, a wallet made. */
const makeWebWallet = async (page: Page) => {
  await page.getByTestId("tour-skip").click();
  await page.getByTestId("password").fill("correct horse battery");
  await page.getByTestId("password-repeat").fill("correct horse battery");
  await page.getByTestId("create").click();
};

const made = { create: {}, words: "abandon ".repeat(11) + "about", discover_hubs: [] };

export const scenariosU28: Record<string, Scenario> = {
  // A wallet just made where it stays (the desktop's): Android's page, the words and the backup to choose, or later.
  "setup-backup-page": from("welcome", {
    answers: () => made,
    state: { network: "regtest" } as Partial<HostState>,
    script: async (page) => {
      await page.getByTestId("tour-skip").click();
      await page.getByTestId("create").click();
      await page.getByTestId("setup-backup").waitFor();
    },
  }),
  // In a tab's memory (the web's without storage): the words first, and required.
  "setup-words": from("welcome", {
    answers: () => made,
    state: { network: "regtest" } as Partial<HostState>,
    caps: "web",
    script: async (page) => {
      await makeWebWallet(page);
      await page.getByTestId("words-first").waitFor();
      if (await page.getByTestId("setup-backup").count()) throw new Error("the backup page is shown where nothing is kept");
      if (!(await page.getByTestId("words-continue").isDisabled())) throw new Error("the words are passed before they are shown");
      await page.getByTestId("setup-words").click();
      await page.getByTestId("show-words").click();
      await page.getByTestId("words").waitFor();
      await page.getByTestId("words-done").click();
      if (await page.getByTestId("words-continue").isDisabled()) throw new Error("the words are shown and still required");
    },
  }),
  // The web's wallet kept in the browser, where it can write to a folder (Chromium's): the page, the words and the backup to choose.
  "setup-backup-page-web": from("welcome", {
    answers: () => made,
    state: { network: "regtest" } as Partial<HostState>,
    caps: "web-vaults",
    script: async (page) => {
      await makeWebWallet(page);
      await page.getByTestId("setup-backup").waitFor();
      await page.getByTestId("setup-auto").waitFor();
    },
  }),
};
