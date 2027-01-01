// Shot scenarios of U34: what Android has that the view had not: restoring from
// the backup's folder, the payout's technical lines, the secrets copied, the
// log and storage on the web, and the small words (Protect.kt, Send.kt,
// Money.kt). Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { tauri?: boolean; caps?: Scenario["caps"]; state?: Partial<HostState>; answers?: () => Record<string, unknown>; script?: (page: Page) => Promise<void> }): Scenario => ({
  caps: change.caps,
  tauri: change.tauri,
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

/** A folder picker that answers with a folder of two backups in the wallet's own folder, one stray file, and a folder that is not one of backups. */
const fakeFolder = async (page: Page) => {
  await page.evaluate(() => {
    const file = (name: string, text: string) => ({ kind: "file", name, getFile: async () => ({ size: text.length, arrayBuffer: async () => new TextEncoder().encode(text).buffer }) });
    const own = { kind: "directory", name: "Licash-0123456789abcdef", async *values() { yield file("s-00000000000000000002-ab12cd34.lcb", "snapshot 2"); yield file("s-00000000000000000001-ab12cd34.lcb", "snapshot 1"); yield file("notes.txt", "not a backup"); } };
    const other = { kind: "directory", name: "Photos", async *values() { yield file("s-00000000000000000009-ab12cd34.lcb", "hidden"); } };
    const root = { kind: "directory", name: "Sync", async *values() { yield own; yield other; yield file("readme.txt", "x"); } };
    (window as unknown as { showDirectoryPicker: () => Promise<unknown> }).showDirectoryPicker = async () => root;
  });
};

export const scenariosU34: Record<string, Scenario> = {
  // Restore: the folder the backups are kept in, chosen, its files found by the wallet's own folder.
  "restore-folder": from("restore-files", {
    caps: "web-vaults",
    script: async (page) => {
      await scenarios["restore-files"]!.script!(page);
      await fakeFolder(page);
      await page.getByTestId("restore-folder-pick").waitFor();
      await page.getByTestId("restore-folder-pick").click();
      await page.getByText("2 files chosen").waitFor();
      await page.getByText("Your recovery words open the backups in the folder.").waitFor();
    },
  }),
  // The desktop app: the system's dialog names the folder, the host reads it (the view makes no read of its own).
  "restore-folder-desktop": from("restore-files", {
    tauri: true,
    answers: () => ({
      read_backup_folder: [
        { name: "s-00000000000000000002-ab12cd34.lcb", base64: btoa("snapshot 2") },
        { name: "s-00000000000000000001-ab12cd34.lcb", base64: btoa("snapshot 1") },
      ],
    }),
    script: async (page) => {
      await scenarios["restore-files"]!.script!(page);
      await page.getByTestId("restore-folder-pick").click();
      await page.getByText("2 files chosen").waitFor();
      const asked = await page.evaluate(() => JSON.stringify((window as unknown as { __invoked: unknown[] }).__invoked));
      if (!asked.includes("choose_folder")) throw new Error("the dialog was not asked");
    },
  }),
  // A browser that cannot read a folder is not offered one.
  "restore-no-folder": from("restore-files", {
    caps: "web-vaults",
    script: async (page) => {
      await page.evaluate(() => void delete (window as unknown as { showDirectoryPicker?: unknown }).showDirectoryPicker);
      await scenarios["restore-files"]!.script!(page);
      await page.getByTestId("restore-files-pick").waitFor();
      if (await page.getByTestId("restore-folder-pick").count()) throw new Error("a folder is offered where none can be read");
    },
  }),
  // A payout's technical lines: its timelocks as blocks with when, its coin's and claim's blocks, its lock.
  "details-payout-advanced": from("details-payout-failed", {
    script: async (page) => {
      await page.evaluate(() => localStorage.setItem("licash.advanced", "1"));
      await page.reload();
      await page.getByTestId("balance").waitFor();
      await scenarios["details-payout-failed"]!.script!(page);
      await page.getByText("Advanced", { exact: true }).click();
      await page.getByText("Lock refunded from block").waitFor();
      await page.getByText("Claimed by block").waitFor();
    },
  }),
  // The words copied: said why they should not stay on the clipboard.
  "words-copied": from("settings-backup-words-shown", {
    script: async (page) => {
      await page.evaluate(() => {
        Object.defineProperty(navigator, "clipboard", {
          configurable: true,
          value: { writeText: async (t: string) => void ((globalThis as unknown as { __clip: string }).__clip = t), readText: async () => "" },
        });
      });
      await scenarios["settings-backup-words-shown"]!.script!(page);
      await page.getByTestId("copy-words").click();
      await page.getByTestId("copy-warning").waitFor();
      await page.getByTestId("copy-words-confirm").click();
      await page.getByText("The words are now on your clipboard").waitFor();
      if (!(await page.getByTestId("copy-words").isDisabled())) throw new Error("Copied is not tapped again");
      const copied = await page.evaluate(() => (globalThis as unknown as { __clip: string }).__clip);
      // The recovery words, then the birthday on a line of its own.
      if (!/^(\S+ ){23}\S+\nbirthday \d+$/.test(copied)) throw new Error(`copied: ${copied}`);
    },
  }),
  // Advanced's way to the balance and its notes.
  "settings-advanced-balance": from("settings-advanced", {
    script: async (page) => {
      await scenarios["settings-advanced"]!.script!(page);
      await page.getByTestId("to-balance").click();
      await page.getByTestId("money").waitFor();
    },
  }),
  // A code of a hub not one of those used, with no onchain address beside it.
  "send-cant-pay-this": from("send-paste", {
    answers: () => ({ scanned: { type: "code", amount_msat: null, notes: false } }),
    script: async (page) => {
      await page.getByTestId("to-send").or(page.getByTestId("rail-send")).first().click();
      await page.getByTestId("pay-to").fill("licash1qq");
      await page.getByTestId("continue").click();
      await page.getByText("Can't pay this").waitFor();
      await page.getByText("This address names no hub you use, and no onchain address to pay.").waitFor();
    },
  }),
  // A forced close whose claim no longer waits for a fee.
  "vault-fee-no-longer": from("vault-recovery-fee", {
    answers: () => ({}),
    script: async (page) => {
      await scenarios["vault-recovery-fee"]!.script!(page);
    },
  }),
};
