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
};
