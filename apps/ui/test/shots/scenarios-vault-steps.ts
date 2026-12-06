// Shot scenarios of a vault forced closed, its steps as a timeline: answered,
// contested, proved, its payout under way. Built on "vault-recovery" of
// scenarios.ts, read when asked (a getter). The script fails if a copied id
// does not put its whole value on the clipboard.

import type { Page } from "playwright";
import type { Recovery, RecoveryStep } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const HEIGHT = 899_000;
const tx = (n: string) => n.repeat(32);
const step = (kind: RecoveryStep["kind"], mark: RecoveryStep["mark"], over: Partial<RecoveryStep> = {}): RecoveryStep => ({ kind, mark, txid: null, height: null, by: null, amount: null, ...over });

const steps: RecoveryStep[] = [
  step("claimed", "done", { amount: 80_000 }),
  step("request", "done", { txid: tx("ab"), height: HEIGHT - 300 }),
  step("publication", "done", { txid: tx("cd"), height: HEIGHT - 296 }),
  step("answer", "done", { txid: tx("ef"), height: HEIGHT - 150, amount: 70_000 }),
  step("contest", "done", { txid: tx("12"), height: HEIGHT - 140 }),
  step("proof", "done", { txid: tx("34"), height: HEIGHT - 20 }),
  step("payout", "now", { txid: tx("56"), by: HEIGHT + 100 }),
  step("sweep", "next", { amount: 68_500 }),
];

const recovery = (): Recovery => ({
  ...(scenarios["vault-recovery"]!.answers.recoveries as Recovery[])[0]!,
  stage: "answered",
  corrected: 70_000,
  proved: true,
  request: tx("ab"),
  publication: tx("cd"),
  response: tx("ef"),
  assertion: tx("34"),
  payout: tx("56"),
  deadline: HEIGHT + 100,
  next_at: HEIGHT + 100,
  steps,
});

export const scenariosVaultSteps: Record<string, Scenario> = {
  "vault-recovery-steps": {
    get state() {
      return scenarios["vault-recovery"]!.state;
    },
    get answers() {
      return { ...scenarios["vault-recovery"]!.answers, recoveries: [recovery()] };
    },
    script: async (page: Page) => {
      await scenarios["vault-recovery"]!.script!(page);
      await page.getByTestId("recovery-steps").waitFor();
      const count = await page.getByTestId("recovery-steps").locator(".step").count();
      if (count !== steps.length) throw new Error(`${count} steps shown of ${steps.length}`);
      if ((await page.getByTestId("recovery-step-txid").count()) !== 6) throw new Error("a step's transaction is not copyable");
      // The whole id is what is copied, the display is shortened.
      await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
      const id = page.getByTestId("contract-id").first().locator("xpath=ancestor::div[contains(@class,'copy')][1]");
      await id.getByRole("button").click();
      const copied = await page.evaluate(() => navigator.clipboard.readText());
      if (copied !== "c1") throw new Error(`copied ${copied} for the vault id`);
      await page.getByTestId("recovery-step-txid").first().locator("xpath=ancestor::div[contains(@class,'copy')][1]").getByRole("button").click();
      const txid = await page.evaluate(() => navigator.clipboard.readText());
      if (txid !== tx("ab")) throw new Error(`copied ${txid} for the request`);
      await page.getByTestId("recovery-steps").scrollIntoViewIfNeeded();
    },
  },
};
