// Shot scenarios of U31: a payment link opens the wallet, on Send, read as if
// pasted, as Android's `bitcoin:` / `lightning:` / `licash:` VIEW intents do:
// the web page opened by its browser's handler, the desktop app opened with
// one or handed one while it runs, a locked wallet unlocked first, and the
// Settings entry that asks the browser (or the system) to open them here.
// Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const INVOICE = "lightning:lnbc100n1pjexample0qqpp5qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqsdqq";

const from = (name: string, change: { link?: string; tauri?: boolean; caps?: Scenario["caps"]; state?: Partial<HostState>; answers?: () => Record<string, unknown>; script?: (page: Page) => Promise<void> }): Scenario => ({
  get state() {
    return { ...scenarios[name]!.state, ...change.state } as HostState;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  link: change.link,
  tauri: change.tauri,
  caps: change.caps,
  get script() {
    return change.script ?? scenarios[name]!.script;
  },
});

/** What reading a link asks of the host: kept, to see it was the link that was read. */
const reads = () => ({
  scanned: (args: Record<string, unknown>) => {
    (globalThis as unknown as { __read?: unknown[] }).__read = [...((globalThis as unknown as { __read?: unknown[] }).__read ?? []), args.text];
    return { type: "invoice", amount_msat: 10_000_000, description: null };
  },
  ...({ invoice_offers: scenarios["send-review"]!.answers.invoice_offers } as Record<string, unknown>),
});
const readOnce = (page: Page, link: string) =>
  page.waitForFunction((l) => ((globalThis as unknown as { __read?: unknown[] }).__read ?? []).includes(l), link, { timeout: 5000 });

export const scenariosU31: Record<string, Scenario> = {
  // The web page opened by a link: Send, with the link read, no click.
  "link-opens-send": from("home-funded", {
    link: INVOICE,
    answers: reads,
    script: async (page) => {
      await page.getByTestId("send-review").waitFor();
      await readOnce(page, INVOICE);
    },
  }),
  // A locked wallet: unlock first, and then the link.
  "link-after-unlock": from("unlock", {
    link: INVOICE,
    answers: reads,
    script: async (page) => {
      await page.getByTestId("unlock-button").waitFor();
      if (await page.getByTestId("pay-to").count()) throw new Error("Send is shown before the wallet is unlocked");
    },
  }),
  // The desktop app running, a second launch handing it a link: the window goes to Send, as a paste would.
  "link-desktop-second-launch": from("home-funded", {
    tauri: true,
    answers: reads,
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await page.evaluate((l) => (window as unknown as { __open: (l: string) => void }).__open(l), INVOICE);
      await page.getByTestId("send-review").waitFor();
      await readOnce(page, INVOICE);
    },
  }),
  // Already on Send, another link arrives: it replaces what was being read.
  "link-while-on-send": from("home-funded", {
    tauri: true,
    answers: reads,
    script: async (page) => {
      await page.getByTestId("to-send").or(page.getByTestId("rail-send")).first().click();
      await page.getByTestId("pay-to").waitFor();
      await page.evaluate((l) => (window as unknown as { __open: (l: string) => void }).__open(l), INVOICE);
      await page.getByTestId("send-review").waitFor();
    },
  }),
  // A link that is not ours (another scheme) opens nothing.
  "link-not-ours": from("home-funded", {
    link: "javascript:alert(1)",
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await page.waitForTimeout(300);
      if (await page.getByTestId("pay-to").count()) throw new Error("a link that is not ours opened Send");
    },
  }),
  // Settings, the web's: the entry that asks the browser, and nothing before it is asked.
  "settings-links-web": from("settings", {
    caps: "web",
    script: async (page) => {
      await page.evaluate(() => {
        (navigator as unknown as { registerProtocolHandler: (s: string, u: string) => void }).registerProtocolHandler = (s, u) =>
          void ((globalThis as unknown as { __handlers: string[][] }).__handlers = [...((globalThis as unknown as { __handlers?: string[][] }).__handlers ?? []), [s, u]]);
      });
      await scenarios["settings"]!.script!(page);
      await page.getByTestId("register-links").waitFor();
      if ((await page.evaluate(() => (globalThis as unknown as { __handlers?: unknown[] }).__handlers?.length ?? 0)) !== 0) throw new Error("the browser was asked before the person asked");
      await page.getByTestId("register-links").click();
      const asked = await page.evaluate(() => (globalThis as unknown as { __handlers: string[][] }).__handlers.map(([s]) => s));
      if (asked.join() !== "bitcoin,web+lightning,web+licash") throw new Error(`asked for ${asked.join()}`);
    },
  }),
  // Settings, the desktop's (Linux or Windows): the entry, not asked until tapped.
  "settings-links-desktop": from("settings", {
    tauri: true,
    script: async (page) => {
      await scenarios["settings"]!.script!(page);
      await page.getByTestId("register-links").waitFor();
      if (await page.evaluate(() => (window as unknown as { __invoked: { command: string }[] }).__invoked.some((i) => i.command === "register_links"))) throw new Error("registered before asked");
      await page.getByTestId("register-links").click();
      await page.waitForFunction(() => (window as unknown as { __invoked: { command: string }[] }).__invoked.some((i) => i.command === "register_links"));
    },
  }),
};
