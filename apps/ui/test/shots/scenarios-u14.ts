// Shot scenarios of U14: a hub that fixes its vault's terms (the host's
// `ContractTerms` with no range), what a hub's page holds of its vaults, a
// vault's blocks said as Android says them in advanced mode, a forced close
// in advanced mode, and the notes imported of a bridge. Built on the scenarios
// of scenarios.ts, read when asked (a getter): that file loads this one,
// through scenarios-u13.

import type { Page } from "playwright";
import type { Hub, Recovery } from "../../src/types";
import { hubWithFixedVault, importSources, importedNotes } from "../fixtures";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";
import { scenariosU15 } from "./scenarios-u15";

const HUB = "https://hub.mutinynet.example.org";

const base = (name: string) => scenarios[name]!;
const over = (from: string, answers: () => Record<string, unknown>, script?: (page: Page) => Promise<void>): Scenario => ({
  get state() {
    return base(from).state;
  },
  get answers() {
    return { ...base(from).answers, ...answers() };
  },
  script,
});

const click = async (page: Page, id: string) => {
  await page.getByTestId(id).first().click();
  await page.waitForTimeout(60);
};
const advanced = async (page: Page) => {
  await page.evaluate(() => localStorage.setItem("licash.advanced", "1"));
  await page.reload();
  await page.locator("#app > *").first().waitFor();
};
const toSettings = async (page: Page) => {
  const phone = page.getByTestId("to-settings");
  if (await phone.count()) await phone.click();
  else await page.getByTestId("rail-settings").click();
};
const toVaults = async (page: Page) => {
  await click(page, "to-money");
  await click(page, "to-vaults");
  await page.getByTestId("vaults").waitFor();
};

/** The hubs of the scenario, the one that opens vaults fixing its terms. */
const fixed = (): Hub[] => (base("vault-next-protect").answers.hubs as Hub[]).map((h) => (h.contracts ? { ...h, contracts: hubWithFixedVault.contracts } : h));

export const scenariosU14: Record<string, Scenario> = {
  // The hub's page in Settings: a vault of one price, its cap and its length, and how long its exit takes.
  "settings-hub-vaults-fixed": over("vault-next-protect", () => ({ hubs: fixed(), hub_says: fixed().find((h) => h.contracts) }), async (page) => {
    await toSettings(page);
    await click(page, "to-hubs");
    await page.getByTestId("hub").nth(1).click();
    await page.getByTestId("protection-cap").waitFor();
    if (await page.getByTestId("protection-reserve").count()) throw new Error("a hub that fixes its terms says a reserve");
  }),
  // Protect a hub that fixes its terms: listed by what it covers, opened of its fixed ones.
  "vault-protect-hub-fixed": over("vault-next-protect", () => ({ hubs: fixed() }), async (page) => {
    await click(page, "to-money");
    await click(page, "to-vaults");
    await click(page, "open-vault");
    await page.getByTestId("protect-hub").nth(1).waitFor();
  }),
  // What a hub's page says of its vaults: the bar, the notes (advanced), what is protected now, its vaults, one paid for with notes.
  "money-hub-vaults": over("vaults-page", () => ({ paid_contracts: [{ ticket: "t1", hub: HUB, value: 50_000 }] }), async (page) => {
    await advanced(page);
    await click(page, "to-money");
    await page.getByTestId("holding").filter({ hasText: "hub.mutinynet" }).first().click();
    await page.getByTestId("hub-covered").waitFor();
    await page.getByTestId("opening-paid").waitFor();
  }),
  // A vault unfolded in advanced mode: its blocks as about when and in how long.
  "vault-advanced-blocks": over("vaults-page", () => ({}), async (page) => {
    await advanced(page);
    await toVaults(page);
    await click(page, "contract-toggle");
    await page.getByText("about").first().waitFor();
  }),
  // A forced close in advanced mode: what the hub answered, when it must prove, its next step.
  "vault-recovery-advanced": over(
    "vault-recovery",
    () => ({
      recoveries: [
        { ...(base("vault-recovery").answers.recoveries as Recovery[])[0]!, stage: "answered", corrected: 70_000, deadline: 899_000 + 120, next_at: 899_000 + 120, payout: "ee".repeat(32), error: null },
      ],
    }),
    async (page) => {
      await advanced(page);
      await toVaults(page);
      await click(page, "contract-toggle");
      await page.getByTestId("recovery-corrected").waitFor();
    },
  ),
  // The notes imported of a bridge's operator, and one more to import.
  "bridges-imported": over("settings-connected-apps", () => ({ imported_notes: importSources, import_notes: importedNotes }), async (page) => {
    await toSettings(page);
    await click(page, "to-bridges");
    await page.getByTestId("imported").waitFor();
  }),
  "bridges-imported-done": over("settings-connected-apps", () => ({ imported_notes: importSources, import_notes: importedNotes }), async (page) => {
    await toSettings(page);
    await click(page, "to-bridges");
    await page.getByTestId("import-text").fill("notes…");
    await click(page, "import-notes");
    await page.getByTestId("imported-said").waitFor();
  }),
  "bridges-imported-discard": over("settings-connected-apps", () => ({ imported_notes: importSources, discard_imported: 3 }), async (page) => {
    await toSettings(page);
    await click(page, "to-bridges");
    await click(page, "imported");
    await click(page, "confirm");
    await page.getByTestId("confirmed").waitFor();
  }),
};

Object.assign(scenariosU14, scenariosU15);
