// Shot scenarios of U35: a file opened in the app (Handover.kt, MainActivity.kt):
// a payment opens Send and is taken, a wallet's backup is never restored by
// opening it, anything else is not ours, a payment delivered before says so.
// The desktop app is handed the file by its host (`take_file`). Built on scenarios of scenarios.ts, read when asked (a getter).

import type { Page } from "playwright";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

const PAYMENT = JSON.stringify({ hub: "https://hub.example", signed: "00", notes: [], unlock: "00" });

const from = (name: string, change: { tauri?: boolean; answers?: () => Record<string, unknown>; script: (page: Page) => Promise<void> }): Scenario => ({
  tauri: change.tauri,
  get state() {
    return scenarios[name]!.state;
  },
  get answers() {
    return { ...scenarios[name]!.answers, ...change.answers?.() };
  },
  script: change.script,
});

const opened = (page: Page, base64: string) => page.evaluate((b) => (window as unknown as { __openFile: (b: string) => void }).__openFile(b), base64);
const text = (s: string) => btoa(s);
/** A tar archive's start: "ustar" at byte 257. */
const tar = () => {
  const head = new Uint8Array(512);
  head.set(new TextEncoder().encode("ustar"), 257);
  return btoa(String.fromCharCode(...head));
};

const toSend = (page: Page) => page.getByTestId("to-send").or(page.getByTestId("rail-send")).first().click();

export const scenariosU35: Record<string, Scenario> = {
  // A payment file opened with the app: Send, the payment read as if pasted.
  "file-opens-send": from("home-funded", {
    tauri: true,
    answers: () => ({ scanned: { type: "payment" }, receive: { id: "r1", kind: "received", amount_msat: 21_000_000 } }),
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await opened(page, text(PAYMENT));
      await page.getByTestId("send-done").waitFor();
      await page.getByText("21,000 sat").waitFor();
    },
  }),
  // A wallet's backup: never restored by opening it, and said so.
  "file-backup-opened": from("home-funded", {
    tauri: true,
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await opened(page, tar());
      await page.getByText("That's a wallet backup: it is never restored by opening it.").waitFor();
    },
  }),
  // Anything else.
  "file-not-licash": from("home-funded", {
    tauri: true,
    script: async (page) => {
      await page.getByTestId("balance").waitFor();
      await opened(page, text("hello"));
      await page.getByText("Not a Licash file: it holds no payment.").waitFor();
    },
  }),
  // A payment taken before: nothing went wrong, nothing more to do.
  "payment-already-received": from("home-funded", {
    answers: () => ({
      scanned: { type: "payment" },
      receive: () => {
        throw { kind: "invalid", message: "this payment was received already" };
      },
    }),
    script: async (page) => {
      await toSend(page);
      await page.getByTestId("pay-to").fill(PAYMENT);
      await page.getByTestId("continue").click();
      await page.getByText("Already received").waitFor();
      await page.getByText("This payment is in your wallet already, as delivered before. Nothing more to do.").waitFor();
    },
  }),
};
