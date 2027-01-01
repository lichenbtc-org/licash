// Shot scenarios of U26 and U27: a browser that may delete the data (a
// notice, and a sheet before a vault is opened), and what a vault in a tab
// must say (a closed tab cannot look after it; the words do not restore a vault;
// a Bitcoin row that is trouble, said whole). Built on scenarios of
// scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (
  name: string,
  change: { storage?: Scenario["storage"]; caps?: Scenario["caps"]; state?: Partial<HostState>; answers?: () => Record<string, unknown>; script?: (page: Page) => Promise<void> },
): Scenario => ({
  get state() {
    return { ...scenarios[name]!.state, ...change.state } as HostState;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  storage: change.storage,
  caps: change.caps,
  get script() {
    return change.script ?? scenarios[name]!.script;
  },
});

const lastAsked = (page: Page) => page.evaluate(() => (globalThis as unknown as { __asked?: { name: string; args: Record<string, unknown> }[] }).__asked?.at(-1) ?? null);

/** The core's refusal while storage is not kept, unless told it may be: as the web core says it. */
const refusing = (opened: unknown, name = "open_chosen_contract") => (args: Record<string, unknown>) => {
  const g = globalThis as unknown as { __asked?: { name: string; args: Record<string, unknown> }[] };
  (g.__asked ??= []).push({ name, args });
  if (args.storage_risk_accepted === true) return opened;
  throw { kind: "storage_not_kept", message: "storage_not_kept" };
};
const OPENED = { id: "c-new", hub: "https://hub.mutinynet.example.org" };
const toProtect = async (page: Page) => {
  await page.getByTestId("next-step-go").first().click();
  await page.getByTestId("protect").click();
};
const toPay = async (page: Page) => {
  await scenarios["choose-notes-asked"]!.script!(page);
  await page.getByTestId("pay-paid").click();
};
const withVault = () => ({ contracts: scenarios["vaults-page"]!.answers.contracts });
const bitcoinDown = (detail: string): Partial<HostState> => ({
  connections: [{ kind: "bitcoin", name: "Bitcoin", state: "down", detail, ms: null, url: null }],
});

export const scenariosU26: Record<string, Scenario> = {
  // A Safari tab holding something: the notice, with the way to a backup.
  "storage-banner-safari": from("home-funded", {
    storage: "safari",
    script: async (page) => void (await page.getByTestId("storage-risk").waitFor()),
  }),
  // And a vault in it: stronger.
  "storage-banner-safari-vault": from("vault-protected", {
    storage: "safari",
    script: async (page) => {
      await page.getByTestId("storage-risk").waitFor();
      if (!(await page.getByTestId("storage-risk").getAttribute("class"))?.includes("strong")) throw new Error("the notice is not the stronger one with a vault");
    },
  }),
  "storage-banner-settings": from("settings", {
    storage: "safari",
    answers: withVault,
    script: async (page) => {
      await scenarios["settings"]!.script!(page);
      await page.getByTestId("storage-risk").waitFor();
    },
  }),
  // Not a Safari tab (installed or another browser), or nothing held: no notice.
  "storage-no-banner": from("home-funded", {
    storage: "other",
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(300);
      if (await page.getByTestId("storage-risk").count()) throw new Error("a notice where it is not a Safari tab");
    },
  }),
  // Opening a vault where storage is not kept: the sheet, Safari's words and the install hint.
  "storage-sheet-safari": from("choose-offer-opens", {
    storage: "safari",
    answers: () => ({ open_chosen_contract: refusing(OPENED) }),
    script: async (page) => {
      await toProtect(page);
      await page.getByTestId("storage-open-anyway").waitFor();
    },
  }),
  "storage-sheet-other": from("choose-offer-opens", {
    storage: "other",
    answers: () => ({ open_chosen_contract: refusing(OPENED) }),
    script: async (page) => {
      await toProtect(page);
      await page.getByTestId("storage-open-anyway").waitFor();
    },
  }),
  // "Open anyway" asks again, saying so; "Not now" opens nothing.
  "storage-open-anyway": from("choose-offer-opens", {
    storage: "safari",
    answers: () => ({ open_chosen_contract: refusing(OPENED) }),
    script: async (page) => {
      await toProtect(page);
      await page.getByTestId("storage-open-anyway").click();
      await page.getByTestId("vaults").waitFor();
      const last = await lastAsked(page);
      if (last?.args.storage_risk_accepted !== true) throw new Error(`the retry did not say it was accepted: ${JSON.stringify(last)}`);
    },
  }),
  "storage-not-now": from("choose-offer-opens", {
    storage: "safari",
    answers: () => ({ open_chosen_contract: refusing(OPENED) }),
    script: async (page) => {
      await toProtect(page);
      await page.getByTestId("storage-cancel").click();
      await page.getByTestId("storage-cancel").waitFor({ state: "detached" });
      await page.waitForTimeout(150);
      if ((await page.evaluate(() => (globalThis as unknown as { __asked?: unknown[] }).__asked?.length ?? 0)) !== 1) throw new Error("it was asked again after Not now");
      if (await page.getByTestId("vaults").count()) throw new Error("a vault page after Not now");
    },
  }),
  // Paying for one from the balance asks the same.
  "storage-paid-open-anyway": from("choose-notes-asked", {
    storage: "other",
    answers: () => ({ open_paid_contract: refusing(OPENED, "open_paid_contract") }),
    script: async (page) => {
      await toPay(page);
      await page.getByTestId("storage-open-anyway").click();
      await page.getByTestId("vaults").waitFor();
      const last = await lastAsked(page);
      if (last?.name !== "open_paid_contract" || !last.args.quote || last.args.storage_risk_accepted !== true) throw new Error(`the retry was ${JSON.stringify(last)}`);
    },
  }),
  "storage-paid-not-now": from("choose-notes-asked", {
    storage: "other",
    answers: () => ({ open_paid_contract: refusing(OPENED, "open_paid_contract") }),
    script: async (page) => {
      await toPay(page);
      await page.getByTestId("storage-cancel").click();
      await page.getByTestId("storage-cancel").waitFor({ state: "detached" });
      await page.getByText("Couldn't pay for it").waitFor();
      if ((await page.evaluate(() => (globalThis as unknown as { __asked?: unknown[] }).__asked?.length ?? 0)) !== 1) throw new Error("it was asked again after Not now");
    },
  }),
  // A vault in a tab: the sheet before opening one says to keep the tab open, then come back; no date.
  "web-vault-sheet-unwatched": from("vault-quote", { caps: "web-vaults" }),
  // Each vault's own: the date to come back by, and the way to the backup page.
  "web-vault-detail-unwatched": from("vault-protected", {
    caps: "web-vaults",
    script: async (page) => {
      await scenarios["vault-protected"]!.script!(page);
      await page.getByTestId("vault-unwatched").waitFor();
    },
  }),
  // A contract being set up in a tab: keep the tab open until it is ready; not where the app looks after it closed.
  "web-vault-setting-up": from("vault-opening", {
    caps: "web-vaults",
    script: async (page) => {
      await scenarios["vault-opening"]!.script!(page);
      const says = await page.getByTestId("setting-up-open").innerText();
      if (!says.includes("Keep this tab open until it is ready")) throw new Error(`the setup notice says: ${says}`);
    },
  }),
  "vault-setting-up-android": from("vault-opening", {
    caps: "android",
    script: async (page) => {
      await scenarios["vault-opening"]!.script!(page);
      await page.getByTestId("contract-step").waitFor();
      if (await page.getByTestId("setting-up-open").count()) throw new Error("Android is asked to keep the app open while it sets up");
    },
  }),
  // The recovery words do not restore a vault: the backup page says it while the wallet holds one.
  "web-backup-vault": from("settings-backup", {
    caps: "web-vaults",
    answers: withVault,
    script: async (page) => {
      await scenarios["settings-backup"]!.script!(page);
      await page.getByTestId("backup-vault").waitFor();
    },
  }),
  "web-backup-no-vault": from("settings-backup", {
    caps: "web-vaults",
    answers: () => ({ contracts: [] }),
    script: async (page) => {
      await scenarios["settings-backup"]!.script!(page);
      await page.getByTestId("backup-words").waitFor();
      await page.waitForTimeout(200);
      if (await page.getByTestId("backup-vault").count()) throw new Error("the vault note is shown with no vault");
    },
  }),
  // The core's trouble on the Bitcoin row, said whole in Settings and in the connections sheet.
  "bitcoin-trouble": from("settings-network", {
    state: bitcoinDown("Contracts aren't watched: no chain source. Name one in the settings, or Bitcoin is not read."),
    script: async (page) => {
      await scenarios["settings-network"]!.script!(page);
      await page.getByTestId("to-bitcoin").waitFor();
      const cut = await page.evaluate(() => {
        const sub = document.querySelector('[data-testid="to-bitcoin"] .entry-sub') as HTMLElement | null;
        return sub ? sub.scrollWidth > sub.clientWidth + 1 || sub.scrollHeight > sub.clientHeight + 1 : true;
      });
      if (cut) throw new Error("the Bitcoin row's trouble is cut");
      if (!(await page.getByTestId("to-bitcoin").innerText()).includes("no chain source")) throw new Error("the trouble is not said");
    },
  }),
  "bitcoin-trouble-page": from("settings-network", {
    state: bitcoinDown("Contracts aren't watched: no chain source"),
    script: async (page) => {
      await scenarios["settings-network"]!.script!(page);
      await page.getByTestId("to-bitcoin").click();
      await page.getByTestId("bitcoin-trouble").waitFor();
    },
  }),
};
