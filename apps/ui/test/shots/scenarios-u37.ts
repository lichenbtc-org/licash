// Shot scenarios of U37: what Android has that the view had not, and Home on a wide window.
// Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { caps?: Scenario["caps"]; state?: () => Partial<HostState>; answers?: () => Record<string, unknown>; script?: (page: Page) => Promise<void> }): Scenario => ({
  caps: change.caps,
  get state() {
    return { ...scenarios[name]!.state, ...change.state?.() } as HostState;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  get script() {
    return change.script ?? scenarios[name]!.script;
  },
});

export const scenariosU37: Record<string, Scenario> = {
  // The first funding guided, bitcoin on its way: the setup card says so (Funding.kt `setupWords`).
  "vault-next-fund-coming": from("vault-next-fund", {
    state: () => ({ incoming: scenarios["vault-fund-seen"]!.state.incoming }),
    script: async (page) => {
      await page.getByText("Your bitcoin is on its way.").waitFor();
      if (await page.getByText("Send bitcoin to open it.").count()) throw new Error("the card still asks for bitcoin");
    },
  }),
  // A payout's steps name the hub, and the coin says by which block it is the person's to claim (Details.kt `PayoutTimeline`).
  "details-payout-steps-named": from("details-payout-failed", {
    answers: () => ({
      details: (args: Record<string, unknown>) => {
        const base = (scenarios["details-payout-failed"]!.answers.details as (a: Record<string, unknown>) => Record<string, unknown> & { progress: Record<string, unknown> })(args);
        return { ...base, progress: { ...base.progress, lock: "locked", lock_expiry: 2_500_300, timeout: 2_500_150 } };
      },
    }),
    script: async (page) => {
      await scenarios["details-payout-failed"]!.script!(page);
      await page.locator("summary", { hasText: /^Steps$/ }).click();
      await page.getByText(/^At .+\. The provider gets them only once you claim its coin/).waitFor();
      await page.getByText(/, yours to claim before block 2500150$/).waitFor();
    },
  }),
  // Restore from the words: the birthday asked in Android's words, a block number or nothing (Backup.kt).
  "restore-birthday-bad": from("restore-file", {
    script: async (page) => {
      await page.getByTestId("tour-skip").first().click();
      await page.getByTestId("to-restore").first().click();
      await page.locator("summary", { hasText: /^Advanced$/ }).click();
      await page.getByText("The block written with the words. Empty: looks through all of Bitcoin.").waitFor();
      await page.getByTestId("words-input").fill(Array.from({ length: 24 }, () => "abandon").join(" "));
      await page.getByTestId("restore-from").fill("12x0");
      if ((await page.getByTestId("restore-from").inputValue()) !== "120") throw new Error("a birthday takes digits only");
      await page.getByTestId("restore-from").fill("0");
      await page.getByText("A block number").waitFor();
      if (!(await page.getByTestId("restore-button").isDisabled())) throw new Error("Restore is on with a birthday of 0");
    },
  }),
  // A swap's technical lines say when its lock expires and that the notes come back (Details.kt, Details.Swap).
  "details-swap-advanced": from("details-payout-failed", {
    answers: () => ({
      details: (args: Record<string, unknown>) => {
        const base = (scenarios["details-payout-failed"]!.answers.details as (a: Record<string, unknown>) => Record<string, unknown>)(args);
        return base.type === "swap" ? { ...base, lock: "ab".repeat(32), theirs: "cd".repeat(32), expiry: 2_500_300 } : base;
      },
    }),
    script: async (page) => {
      await page.evaluate(() => localStorage.setItem("licash.advanced", "1"));
      await page.reload();
      await page.getByTestId("balance").waitFor();
      await page.getByTestId("to-activity").or(page.getByTestId("rail-activity")).first().click();
      await page.getByTestId("activity").nth(7).click();
      await page.getByTestId("details").waitFor();
      await page.getByText("Advanced", { exact: true }).click();
      await page.getByText("Your lock expires, your notes back if it fails").waitFor();
    },
  }),
  // Home on a wide window: the balance's protection under the buttons, the vaults under the recent activity. A phone's Home is Android's, with neither.
  "home-wide-vaults": from("vault-protected", {
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      const wide = (page.viewportSize()?.width ?? 0) >= 960;
      if (!wide) {
        await page.waitForTimeout(300);
        if (await page.getByTestId("home-to-vaults").count()) throw new Error("a phone's Home shows the vaults card");
        if (await page.getByText("Where your money is").count()) throw new Error("a phone's Home shows the protection card");
        return;
      }
      await page.getByText("Where your money is").waitFor();
      await page.getByTestId("protected").waitFor();
      await page.getByText("Your contracts", { exact: true }).waitFor();
      await page.getByTestId("contract").first().waitFor();
    },
  }),
  // Its buttons go to the pages the cards stand for.
  "home-wide-links": from("vault-protected", {
    script: async (page) => {
      if ((page.viewportSize()?.width ?? 0) < 960) return;
      await page.getByTestId("home-to-balance").click();
      await page.getByTestId("money").waitFor();
      await page.getByTestId("rail-home").click();
      await page.getByTestId("home-to-vaults").click();
      await page.getByTestId("vaults").waitFor();
    },
  }),
  // The same with no vault yet: the card says so, and the protection still shows what is held.
  "home-wide-no-vault": from("vault-next-protect", {
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      if ((page.viewportSize()?.width ?? 0) < 960) return;
      await page.getByText("Where your money is").waitFor();
      await page.getByText("No contracts yet").waitFor();
    },
  }),
};
