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
};
