// Shot scenarios of U29: a vault being opened. The host answers the open call
// once the opening is stored: the sheet closes at once, on the vaults page,
// where the opening's steps move as the page asks again; closing the app then
// asks first. Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const from = (name: string, change: { tauri?: boolean; caps?: Scenario["caps"]; state?: Partial<HostState>; answers?: () => Record<string, unknown>; script?: (page: Page) => Promise<void> }): Scenario => ({
  get state() {
    return { ...scenarios[name]!.state, ...change.state } as HostState;
  },
  caps: change.caps,
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  tauri: change.tauri,
  get script() {
    return change.script ?? scenarios[name]!.script;
  },
});

type Counted = { __asks?: number; __opened?: boolean };
const STEPS = [{ type: "preparing", seconds: 5 }, { type: "choosing" }, { type: "uploading" }, { type: "signatures" }, { type: "signing" }];

/** The vault of "vault-opening", at the step the `n`th ask finds it at. */
const opening = (n: number) => {
  const base = (scenarios["vault-opening"]!.answers.contracts as Record<string, unknown>[])[0]!;
  return { ...base, state: { type: "opening" }, step: STEPS[Math.min(n, STEPS.length - 1)], transfer: null };
};

/** No vault until the open call was answered, then one opening, a step further each time it is asked. */
const contractsOpening = () => {
  const g = globalThis as unknown as Counted;
  return g.__opened ? [opening((g.__asks = (g.__asks ?? -1) + 1))] : [];
};

const opened = { id: "c-new", hub: "https://hub.mutinynet.example.org" };
const text = (page: Page) => page.getByTestId("contract-step").first().innerText();

export const scenariosU29: Record<string, Scenario> = {
  // Protect, at once answered: the sheet gone, the vaults page, the opening's step shown; and a step further a few seconds on, unasked.
  "vault-open-goes-to-progress": from("choose-offer-opens", {
    answers: () => ({
      open_chosen_contract: () => {
        (globalThis as unknown as Counted).__opened = true;
        return opened;
      },
      contracts: contractsOpening,
    }),
    script: async (page) => {
      await page.getByTestId("next-step-go").first().click();
      await page.getByTestId("protect").click();
      await page.getByTestId("vaults").waitFor();
      await page.getByTestId("contract-step").first().waitFor();
      if (await page.getByRole("dialog").count()) throw new Error("the sheet is still up after the open call answered");
      if (await page.locator(".spinner").count()) throw new Error("a spinner is still up");
      const first = await text(page);
      await page.waitForFunction((was) => document.querySelector('[data-testid="contract-step"]')?.textContent !== was, first, { timeout: 10_000 }).catch(() => {
        throw new Error(`the opening's step did not move on its own from "${first}"`);
      });
    },
  }),
  // Closing the desktop app while a vault is being opened: asked, in its own words.
  "keep-open-opening-asked": from("vault-opening", {
    tauri: true,
    script: async (page) => {
      await page.waitForFunction(() => (window as unknown as { __invoked: { command: string; args: { on: boolean } }[] }).__invoked.some((i) => i.command === "keep_open" && i.args.on));
      await page.evaluate(() => (window as unknown as { __fire: (e: string) => void }).__fire("close-asked"));
      await page.getByTestId("close-anyway").waitFor();
      const says = await page.getByRole("dialog").innerText();
      if (!says.includes("A contract is being opened. Closing Licash pauses it; it carries on when you open Licash again.")) throw new Error(`the sheet says: ${says}`);
      if (says.includes("forced close")) throw new Error("the forced close's words are on an opening's sheet");
    },
  }),
  // A forced close, with a vault opening beside it: the forced close's words.
  "keep-open-forced-first": from("vault-recovery", {
    tauri: true,
    answers: () => ({ contracts: [...(scenarios["vault-recovery"]!.answers.contracts as unknown[]), opening(0)] }),
    script: async (page) => {
      await page.waitForFunction(() => (window as unknown as { __invoked: { command: string; args: { on: boolean } }[] }).__invoked.some((i) => i.command === "keep_open" && i.args.on));
      await page.evaluate(() => (window as unknown as { __fire: (e: string) => void }).__fire("close-asked"));
      await page.getByTestId("close-anyway").waitFor();
      if (!(await page.getByRole("dialog").innerText()).includes("forced close")) throw new Error("the forced close's words are not first");
    },
  }),
  // No vault opening and no forced close: closing is not held.
  "keep-open-nothing-opening": from("vault-protected", {
    tauri: true,
    script: async (page) => {
      await page.waitForTimeout(400);
      const held = await page.evaluate(() => (window as unknown as { __invoked: { command: string; args: { on: boolean } }[] }).__invoked.some((i) => i.command === "keep_open" && i.args.on));
      if (held) throw new Error("closing is held with nothing to protect");
    },
  }),
  // Home's Send with nothing to send: the funding guide, saying what is missing (Home.kt `setup(NOTHING_TO_SEND)`).
  "home-send-nothing": from("vault-next-fund", {
    script: async (page) => {
      await page.getByTestId("to-send").click();
      await page.getByTestId("setup-hint").waitFor();
      if (!(await page.getByTestId("setup-hint").innerText()).includes("Nothing to send yet. Fund your contract first.")) throw new Error("the hint is not Android's");
      await page.getByTestId("vaults-fund").waitFor();
    },
  }),
  // With something to send: Send itself, no hint.
  "home-send-something": from("home-funded", {
    script: async (page) => {
      await page.getByTestId("to-send").click();
      await page.getByTestId("pay-to").waitFor();
      if (await page.getByTestId("setup-hint").count()) throw new Error("the guide's hint is on Send");
    },
  }),
  // Where the page has a share sheet (a phone's): the hand-over is shared as the file and as text, beside Save as a file.
  "share-handover": from("send-done-handover", {
    script: async (page) => {
      await page.evaluate(() => {
        const nav = navigator as unknown as { share: (d: ShareData) => Promise<void>; canShare: () => boolean };
        nav.share = async (data) => void ((globalThis as unknown as { __shared: ShareData[] }).__shared = [...((globalThis as unknown as { __shared?: ShareData[] }).__shared ?? []), data]);
        nav.canShare = () => true;
      });
      await scenarios["send-done-handover"]!.script!(page);
      await page.getByTestId("share-file").waitFor();
      await page.getByTestId("share-text").waitFor();
      await page.getByTestId("share-file").click();
      await page.getByTestId("share-text").click();
      await page.waitForFunction(() => ((globalThis as unknown as { __shared?: ShareData[] }).__shared?.length ?? 0) === 2);
      const shared = await page.evaluate(() => (globalThis as unknown as { __shared: ShareData[] }).__shared.map((d) => ({ file: d.files?.[0]?.name ?? null, text: d.text ?? null })));
      if (!shared[0]?.file?.startsWith("licash-payment-")) throw new Error(`the file shared is ${JSON.stringify(shared[0])}`);
      if (!shared[1]?.text?.startsWith("licashpay1")) throw new Error(`the text shared is ${JSON.stringify(shared[1])}`);
    },
  }),
  // With no share sheet (a computer's): the hand-over is saved, or copied; nothing to share.
  "share-none": from("send-done-handover", {
    script: async (page) => {
      await scenarios["send-done-handover"]!.script!(page);
      await page.getByTestId("handover-file").waitFor();
      if (await page.getByTestId("share-file").count()) throw new Error("a share button where there is no share sheet");
    },
  }),
  // The web page's folder backup (Chromium's File System Access): the sheet says it is written while the tab is open; Choose folder asks the page to pick, keep and write in one call.
  "web-folder-backup-choose": from("settings-backup", {
    caps: "web-vaults",
    answers: () => ({
      choose_folder: () => {
        (globalThis as unknown as { __picked?: boolean }).__picked = true;
        return "Sync";
      },
    }),
    script: async (page) => {
      await scenarios["settings-backup"]!.script!(page);
      await page.getByTestId("backup-auto").click();
      await page.getByText("Written while Licash is open in this tab").waitFor();
      await page.getByTestId("backup-choose").click();
      await page.waitForFunction(() => (globalThis as unknown as { __picked?: boolean }).__picked === true);
    },
  }),
  // The folder's permission lapsed: said, with the click that mends it (Back up now).
  "web-folder-backup-lapsed": from("settings-backup", {
    caps: "web-vaults",
    state: { backup: { folder: "Sync", at: Date.now() - 7_200_000, problem: "Licash may not write to Sync now: the browser asks again. Choose Back up now, and allow it." } },
    script: async (page) => {
      await scenarios["settings-backup"]!.script!(page);
      await page.getByTestId("backup-auto").click();
      await page.getByTestId("backup-problem").waitFor();
      await page.getByTestId("backup-now").waitFor();
    },
  }),
  // Receive, where there is a share sheet: the address shared as text.
  "share-address": from("receive-licash", {
    script: async (page) => {
      await page.evaluate(() => {
        const nav = navigator as unknown as { share: (d: ShareData) => Promise<void> };
        nav.share = async (data) => void ((globalThis as unknown as { __shared?: ShareData }).__shared = data);
      });
      await scenarios["receive-licash"]!.script!(page);
      await page.getByTestId("share-address").click();
      await page.waitForFunction(() => (globalThis as unknown as { __shared?: ShareData }).__shared?.text?.startsWith("licash1"));
    },
  }),
  // A vault funded with notes the wallet has not received yet (a restored wallet, or one just funded): Close waits, and says so, up front.
  "vault-close-waits": from("vault-protected", {
    answers: () => ({ contracts: [{ ...(scenarios["vault-protected"]!.answers.contracts as Record<string, unknown>[])[0], funded: 20_000, funded_received: false }] }),
    script: async (page) => {
      await scenarios["vault-protected"]!.script!(page);
      await page.getByTestId("close-waits").waitFor();
      if (await page.getByTestId("close-contract").isEnabled()) throw new Error("Close is on while the funded notes are not received");
      if (!(await page.getByTestId("close-waits").innerText()).includes("This contract's notes are still being received. Try closing it again in a moment.")) throw new Error("the line is not the one");
    },
  }),
  // Received: Close is on, and no line.
  "vault-close-ready": from("vault-protected", {
    script: async (page) => {
      await scenarios["vault-protected"]!.script!(page);
      await page.getByTestId("close-contract").waitFor();
      if (!(await page.getByTestId("close-contract").isEnabled())) throw new Error("Close is off with the notes received");
      if (await page.getByTestId("close-waits").count()) throw new Error("a waiting line with the notes received");
    },
  }),
  // The record says received but the core still refuses (it checks the wallet itself): its words as plain ones, not the raw refusal.
  "vault-close-refused": from("vault-protected", {
    answers: () => ({
      close_contract: () => {
        throw { kind: "failed", message: "the notes she funded it with are not received yet: closed early, they would be lost" };
      },
    }),
    script: async (page) => {
      await scenarios["vault-protected"]!.script!(page);
      await page.getByTestId("close-contract").click();
      await page.getByTestId("end-close").click();
      await page.getByTestId("problem").waitFor();
      const says = await page.getByTestId("problem").innerText();
      if (!says.includes("This contract's notes are still being received. Try closing it again in a moment.")) throw new Error(`it says: ${says}`);
      if (says.includes("closed early, they would be lost")) throw new Error("the raw refusal is shown");
    },
  }),
};
