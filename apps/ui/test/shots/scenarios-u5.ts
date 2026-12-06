// Shot scenarios of U5: identities on Receive and Send, saving the payee as
// a contact, the cheer. Registered in scenarios.ts by one spread; kept apart
// to be read on their own.

import type { Page } from "playwright";
import { balance, code, extraCodes, found, history, invoice, paid, payQuote, state } from "../fixtures";
import type { HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenariosU6 } from "./scenarios-u6";

const ONION = "http://qydin6isfw7h6h53pawobstqyag3y2yt4dr4e3mmsliarjku4pnrtid.onion";
const LICASH = "licash1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx7wl9pslzf3u4ehjtmm7c3sh9fqm8v2q4xtq9hw3kxm6uqvfk7mw8";
const INVOICE =
  "lnbc200u1pjk3x5ypp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzjccqpjrzjq0ql5yr2kd3tx0nd4";

const open: HostState = { ...state, open: true, network: "mutinynet", problem: null, incoming: [], tor: false };
const codes = [
  { ...extraCodes[0]!, label: "Shop", payments: 2 },
  { ...extraCodes[0]!, index: 2, label: "A very long name for an anonymous identity of the shop on the corner", payments: 0 },
  { ...extraCodes[0]!, index: 3, label: "Rent", payments: 1 },
];
const wallet = {
  balance: { ...balance, notes_msat: 1_234_567_000, onchain: 0 },
  history: history.slice(0, 3),
  hubs: [{ ...found[0]!.hub, url: ONION, mailbox: false, fee_base_msat: 0, fee_ppm: 0 }],
  payment_code: { ...code, text: LICASH, qr: LICASH.toUpperCase() },
  extra_code: { ...code, text: LICASH.replace("licash1qw", "licash1qz"), qr: LICASH.toUpperCase() },
  codes,
  contacts: [],
  contact_of: null,
  contacts_of: [],
  // A provider takes Lightning: Receive offers it (closed once none does, Receive.kt).
  provider_takes_lightning: true,
};

const toReceive = (page: Page) => page.getByTestId("to-receive").click();

async function toReview(page: Page) {
  await page.getByTestId("to-send").click();
  await page.getByTestId("pay-to").fill(LICASH);
  await page.getByTestId("continue").click();
  await page.getByTestId("send-review").waitFor();
}

const sending = {
  ...wallet,
  scanned: { type: "code", amount_msat: 10_000_000, notes: true },
  pay_quote: { ...payQuote, hub: ONION, amount_msat: 10_000_000 },
  pay: { ...paid, hub: ONION, amount_msat: 10_000_000, kept: false, handover: null },
};

export const scenariosU5: Record<string, Scenario> = {
  "receive-identity-picker": {
    state: open,
    answers: wallet,
    script: async (page) => {
      await toReceive(page);
      await page.getByTestId("other-ways").click();
      await page.getByTestId("which-code").click();
      await page.getByTestId("new-code").waitFor();
    },
  },
  "receive-new-identity-sheet": {
    state: open,
    answers: wallet,
    script: async (page) => {
      await toReceive(page);
      await page.getByTestId("other-ways").click();
      await page.getByTestId("which-code").click();
      await page.getByTestId("new-code").click();
      await page.getByTestId("code-label").fill("A very long name for an anonymous identity of the shop on the corner");
    },
  },
  "receive-identity-chosen": {
    state: open,
    answers: wallet,
    script: async (page) => {
      await toReceive(page);
      await page.getByTestId("other-ways").click();
      await page.getByTestId("which-code").click();
      await page.getByTestId("code-3").click();
      await page.getByTestId("address").waitFor();
    },
  },
  "send-share-which-address": {
    state: open,
    answers: sending,
    script: async (page) => {
      await toReview(page);
      await page.getByTestId("share-address").dispatchEvent("click");
      await page.getByTestId("share-as").click();
      await page.getByTestId("share-as-0").waitFor();
    },
  },
  "send-review-share": {
    state: open,
    answers: sending,
    script: async (page) => {
      await toReview(page);
      await page.getByTestId("share-address").dispatchEvent("click");
    },
  },
  "send-done-save-contact": {
    state: open,
    answers: sending,
    script: async (page) => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await toReview(page);
      await page.getByTestId("pay").click();
      await page.getByTestId("save-contact").waitFor();
    },
  },
  "send-done-naming-contact": {
    state: open,
    answers: sending,
    script: async (page) => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await toReview(page);
      await page.getByTestId("pay").click();
      await page.getByTestId("save-contact").click();
      await page.getByTestId("contact-name").fill("Alice");
    },
  },
  cheer: {
    state: open,
    answers: {
      ...wallet,
      ask_invoice: { ...invoice, request: INVOICE, state: "done", amount_msat: 20_000_000, asks_msat: 20_020_000, hub: ONION },
      follow_invoice: { ...invoice, request: INVOICE, state: "done", amount_msat: 20_000_000, asks_msat: 20_020_000, hub: ONION },
    },
    script: async (page) => {
      // A still frame: the finished check.
      await page.emulateMedia({ reducedMotion: "reduce" });
      await toReceive(page);
      await page.getByTestId("way-lightning").click();
      await page.getByTestId("amount").fill("20000");
      await page.getByTestId("done").click();
      await page.getByTestId("cheer").waitFor();
    },
  },
};

// U6's scenarios, read from scenarios.ts when asked.
Object.assign(scenariosU5, scenariosU6);
