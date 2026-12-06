// Shot scenarios of U21: what a vault asks of an app that cannot watch while
// closed (the desktop app, the web page): the banner during a forced close,
// the close confirmation, the card's "Open Licash before", and the line on
// the sheet opening a vault; and Android's own view of the same, which has
// none of it. Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { caps?: Scenario["caps"]; tauri?: boolean; answers?: () => Record<string, unknown>; script?: (page: Page) => Promise<void> }): Scenario => ({
  get state() {
    return scenarios[name]!.state;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  caps: change.caps,
  tauri: change.tauri,
  script: change.script ?? scenarios[name]!.script,
});

const toVaults = async (page: Page) => {
  const phone = page.getByTestId("to-money");
  await phone.click();
  await page.getByTestId("to-vaults").click();
  await page.getByTestId("vaults").waitFor();
};

// The deadline of the vault's request near, within its margin: the plan's request_by a few blocks past the tip of "scanned".
const near = () => ({
  contract_safety: { request_by: 899_400, assert_height: 899_600, response_window: 50, exit_margin: 2_016, timeout_slack: 10, challenge_window: 144, exit_blocks: 300 },
});

export const scenariosU21: Record<string, Scenario> = {
  // A forced close asked, the hub to answer: Home keeps the person told.
  "keep-open-home": from("vault-recovery", { script: async (page) => void (await page.getByTestId("keep-open").waitFor()) }),
  "keep-open-vaults": from("vault-recovery", {
    script: async (page) => {
      await toVaults(page);
      await page.getByTestId("keep-open").waitFor();
    },
  }),
  // Closing the desktop window while it goes on: held back, the view asks.
  "keep-open-close-asked": from("vault-recovery", {
    tauri: true,
    script: async (page) => {
      await page.getByTestId("keep-open").waitFor();
      await page.waitForFunction(() => (window as unknown as { __invoked: { command: string; args: { on: boolean } }[] }).__invoked.some((i) => i.command === "keep_open" && i.args.on));
      await page.evaluate(() => (window as unknown as { __fire: (e: string) => void }).__fire("close-asked"));
      await page.getByTestId("close-anyway").waitFor();
    },
  }),
  // Android watches in the background: none of this there.
  "keep-open-android": from("vault-recovery", {
    caps: "android",
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(200);
      if (await page.getByTestId("keep-open").count()) throw new Error("a banner asks Android to be kept open");
    },
  }),
  // A vault whose request should confirm soon, with no consent to exit: when to open the app.
  "vault-open-before": from("vaults-page", {
    answers: near,
    script: async (page) => {
      await toVaults(page);
      await page.getByTestId("open-before").waitFor();
    },
  }),
  "vault-open-before-android": from("vaults-page", {
    caps: "android",
    answers: near,
    script: async (page) => {
      await toVaults(page);
      await page.waitForTimeout(200);
      if (await page.getByTestId("open-before").count()) throw new Error("Android is asked to be opened before the deadline");
    },
  }),
  // The sheet choosing a vault: the line on an app nobody watches closed; Android's, where it is watched.
  "vault-quote-unwatched": from("vault-quote", {
    script: async (page) => {
      await scenarios["vault-quote"]!.script!(page);
      await page.getByTestId("contract-unwatched").waitFor();
    },
  }),
  "vault-quote-android": from("vault-quote", {
    caps: "android",
    script: async (page) => {
      await scenarios["vault-quote"]!.script!(page);
      await page.getByTestId("contract-duty").waitFor();
      if (await page.getByTestId("contract-unwatched").count()) throw new Error("Android is told it does not watch");
    },
  }),
};
