// Shot scenarios of U23: Settings' Automatic backup (a folder chosen in the
// desktop app, Android's Backup.kt) and the funding guide's "Use another hub"
// once a hub had no room for the vault (Setup.kt). Built on scenarios of
// scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (
  name: string,
  change: { state?: Partial<HostState>; answers?: () => Record<string, unknown>; tauri?: boolean; caps?: Scenario["caps"]; script: (page: Page) => Promise<void> },
): Scenario => ({
  get state() {
    return { ...scenarios[name]!.state, ...change.state } as HostState;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  tauri: change.tauri,
  caps: change.caps,
  script: change.script,
});

const FOLDER = "/home/you/Sync";
const sheet = async (page: Page) => {
  await scenarios["settings-backup"]!.script!(page);
  await page.getByTestId("backup-auto").click();
  await page.getByTestId("backup-choose").or(page.getByTestId("backup-now")).first().waitFor();
};

// No hub has room: what the wallet says of it, as it says it.
const NO_ROOM = { kind: "failed", message: "the hub's wallet funds 5,000 sat of a contract at most now" };

/** Settings' tour replay to its guide, onchain bitcoin in, a hub that cannot open the vault: Fund, the sheet's open refused, and the page behind it. */
const refused = async (page: Page) => {
  await scenarios["settings-how-licash-works"]!.script!(page);
  for (let i = 0; i < 2; i++) await page.getByTestId("tour-next").click();
  await page.getByTestId("guide-start").click();
  await page.getByTestId("open-vault-now").click();
  await page.getByTestId("protect").click();
  await page.getByTestId("contract-problem").or(page.getByText("Couldn't open it")).first().waitFor();
  await page.keyboard.press("Escape");
  await page.getByTestId("another-hub").waitFor();
};

const funding = () => ({
  contracts: [],
  balance: scenarios["vault-next-confirm"]!.answers.balance,
  contract_offer: scenarios["choose-offer"]!.answers.contract_offer,
  open_chosen_contract: () => {
    throw NO_ROOM;
  },
});

export const scenariosU23: Record<string, Scenario> = {
  // Off, as every desktop is until a folder is chosen.
  "backup-auto-off": from("settings-backup", { script: sheet }),
  "backup-auto-on": from("settings-backup", {
    state: { backup: { folder: FOLDER, at: Date.now() - 3_600_000, problem: null } },
    script: sheet,
  }),
  // A folder gone: said as the backup's problem, and the way to another.
  "backup-auto-failing": from("settings-backup", {
    state: { backup: { folder: FOLDER, at: Date.now() - 86_400_000, problem: `the backup folder ${FOLDER} is not there` } },
    script: sheet,
  }),
  // Choose folder: the system's dialog (a stand-in here) names a folder, which the host is asked to keep.
  "backup-auto-choose": from("settings-backup", {
    tauri: true,
    answers: () => ({
      start_backups: (args: Record<string, unknown>) => {
        (globalThis as unknown as { __started?: unknown }).__started = args;
        return {};
      },
    }),
    script: async (page) => {
      await sheet(page);
      await page.getByTestId("backup-choose").click();
      await page.waitForFunction(() => (globalThis as unknown as { __started?: { path: string } }).__started?.path === "/home/you/Sync");
    },
  }),
  // Android's own folder flow is its own: no such entry in a build that is not the desktop's.
  "backup-no-folder": from("settings-backup", {
    caps: "web",
    script: async (page) => {
      await scenarios["settings-backup"]!.script!(page);
      await page.getByTestId("backup-words").waitFor();
      if (await page.getByTestId("backup-auto").count()) throw new Error("a folder backup is offered where none can be written");
    },
  }),
  // A hub with no room: the page keeps what went wrong, and the way to another hub.
  "fund-use-another-hub": from("vault-next-confirm", { answers: funding, script: refused }),
  "fund-another-hub-page": from("vault-next-confirm", {
    answers: () => ({ ...scenarios["settings-hubs"]!.answers, ...funding() }),
    script: async (page) => {
      await refused(page);
      await page.getByTestId("another-hub").click();
      await page.getByTestId("add-hub").waitFor();
    },
  }),
};
