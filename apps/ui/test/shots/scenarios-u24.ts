// Shot scenarios of U24: Settings, Advanced, Recovery safety (Android's margin
// and "Allow exits" / "Revoke"): none to allow before a vault protects, the
// address asked once one does, and the consent given. Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, answers: () => Record<string, unknown>, script: (page: Page) => Promise<void>, caps?: Scenario["caps"]): Scenario => ({
  get state() {
    return scenarios[name]!.state;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...answers() };
  },
  caps,
  script,
});

/** Settings, Advanced mode on, its Advanced page, scrolled to Recovery safety. */
const safety = async (page: Page) => {
  await scenarios["settings-advanced"]!.script!(page);
  await page.getByTestId("exit-margin").waitFor();
  // The delete button and the rest of the page below it are not what is shown: down to where Recovery safety ends.
  await page.evaluate(() => {
    const margin = document.querySelector('[data-testid="exit-margin"]')!;
    const group = margin.closest(".group, section, div.stack")?.parentElement ?? margin;
    group.scrollIntoView({ block: "end" });
  });
};

export const scenariosU24: Record<string, Scenario> = {
  // No vault yet: exits are asked once one protects.
  "recovery-safety-none": from("settings-advanced", () => ({ contracts: [], exit_consent: null }), safety),
  // A vault protects: the address its notes are paid out to, asked for.
  "recovery-safety-ask": from("settings-advanced", () => ({ contracts: scenarios["vaults-page"]!.answers.contracts, exit_consent: null }), async (page) => {
    await safety(page);
    await page.getByTestId("consent-address").fill("not an address");
    await page.getByTestId("consent-problem").waitFor();
  }),
  "recovery-safety-given": from(
    "settings-advanced",
    () => ({ contracts: scenarios["vaults-page"]!.answers.contracts, exit_consent: scenarios["vault-consent-given"]!.answers.exit_consent }),
    async (page) => {
      await safety(page);
      await page.getByTestId("revoke-exits").waitFor();
    },
  ),
};
