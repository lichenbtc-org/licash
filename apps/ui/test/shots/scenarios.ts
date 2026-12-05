// The screens of the shot harness: for each scenario the state a mock core
// tells, its answers to the view's calls (host answers from fixtures.ts,
// made longer where a screen must be shown with long text), and the clicks
// that bring Playwright to the screen. Read by src/mock.tsx (the data) and
// shots.ts (the script).

import type { Page } from "playwright";
import { balance, code, history, invoice, invoiceQuote, paid, payQuote, state } from "../fixtures";
import type { Activity, HostState } from "../../src/types";

const ONION = "http://qydin6isfw7h6h53pawobstqyag3y2yt4dr4e3mmsliarjku4pnrtid.onion";
const LICASH = "licash1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx7wl9pslzf3u4ehjtmm7c3sh9fqm8v2q4xtq9hw3kxm6uqvfk7mw8";
const INVOICE =
  "lnbc200u1pjk3x5ypp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzjccqpjrzjq0ql5yr2kd3tx0nd4";

const at = (secondsAgo: number) => Math.floor(Date.now() / 1000) - secondsAgo;
const activity = (a: Partial<Activity> & Pick<Activity, "id" | "kind" | "amount_msat">): Activity => ({
  ...history[0]!,
  state: "done",
  memo: null,
  at: at(3600),
  ...a,
});

const funded: Activity[] = [
  activity({ id: "1", kind: "received", amount_msat: 250_000_000, at: at(120), memo: "Rent for the flat, December, with the deposit and everything the landlord asked to be written in this long line" }),
  activity({ id: "2", kind: "lightning", amount_msat: 42_000_000, at: at(7200), state: "pending", memo: "Coffee" }),
  activity({ id: "3", kind: "sent", amount_msat: 12_345_000, at: at(90_000) }),
  activity({ id: "4", kind: "invoice", amount_msat: 1_500_000, at: at(400_000) }),
  activity({ id: "5", kind: "moved", amount_msat: 50_000_000, at: at(800_000) }),
];

const open: HostState = { ...state, open: true, network: "mutinynet", problem: null, incoming: [], tor: false };

export interface Scenario {
  state: HostState;
  answers: Record<string, unknown | ((args: Record<string, unknown>) => unknown)>;
  /** Caps the page is shown with, unless the URL says. */
  caps?: "desktop" | "web";
  script?: (page: Page) => Promise<void>;
}

/** Open a top-level page: by Home's gear on a phone, by the rail on a desktop. */
async function nav(page: Page, to: "settings") {
  const phone = page.getByTestId("to-settings");
  if (await phone.count()) await phone.click();
  else await page.getByTestId(`rail-${to}`).click();
}

const wallet = {
  balance: { ...balance, notes_msat: 1_234_567_000, onchain: 0 },
  history: funded,
  hubs: [
    { ...invoiceQuote.provider, url: ONION, mailbox: false, fee_base_msat: 0, fee_ppm: 0 },
    { ...invoiceQuote.provider, url: "https://hub.mutinynet.example.org", mailbox: true },
  ],
  providers: [ONION + ":8080", "https://swaps.mutinynet.example.org"],
  payment_code: { ...code, text: LICASH, qr: LICASH.toUpperCase() },
  bitcoin_code: { ...code, text: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", qr: "bitcoin:bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh" },
  words: Array.from({ length: 24 }, (_, i) => ["abandon", "ability", "able", "about", "above", "absent"][i % 6]).join(" "),
};

export const scenarios: Record<string, Scenario> = {
  welcome: { state: { ...open, open: false, stored: "none", network: null } as HostState, answers: {} },
  "create-password": {
    state: { ...open, open: false, stored: "none", network: null } as HostState,
    caps: "web",
    answers: {},
    script: async (page) => {
      await page.getByTestId("password").fill("correct horse battery");
      await page.getByTestId("password-repeat").fill("correct horse");
    },
  },
  unlock: { state: { ...open, open: false, stored: "locked", network: "mutinynet" } as HostState, caps: "web", answers: {} },
  "home-empty": { state: open, answers: { ...wallet, balance: { ...balance, notes_msat: 0, onchain: 0 }, history: [] } },
  "home-funded": {
    state: { ...open, incoming: [funded[1]!] },
    answers: { ...wallet, balance: { ...balance, notes_msat: 1_234_567_000, onchain: 50_000 } },
  },
  "receive-licash": { state: open, answers: wallet, script: (page) => page.getByTestId("to-receive").click() },
  "receive-lightning-invoice": {
    state: open,
    answers: {
      ...wallet,
      ask_invoice: { ...invoice, request: INVOICE, state: "pending", amount_msat: 20_000_000, asks_msat: 20_020_000, hub: ONION },
      follow_invoice: { ...invoice, request: INVOICE, state: "pending", amount_msat: 20_000_000, asks_msat: 20_020_000, hub: ONION },
    },
    script: async (page) => {
      await page.getByTestId("to-receive").click();
      await page.getByTestId("way-lightning").click();
      await page.getByTestId("amount").fill("20000");
      await page.getByTestId("ask-invoice").click();
      await page.getByTestId("invoice").waitFor();
    },
  },
  "send-paste": {
    state: open,
    answers: wallet,
    script: async (page) => {
      await page.getByTestId("to-send").click();
      await page.getByTestId("pay-to").fill(INVOICE);
    },
  },
  "send-review": {
    state: open,
    answers: {
      ...wallet,
      scanned: { type: "invoice", amount_msat: 10_000_000, description: null },
      invoice_offers: [{ ...invoiceQuote, hub: ONION, amount_msat: 10_000_000, fee_msat: 2_000_000, description: "Coffee and a very long description of what this is for, to see it wrap" }],
    },
    script: async (page) => {
      await page.getByTestId("to-send").click();
      await page.getByTestId("pay-to").fill(INVOICE);
      await page.getByTestId("continue").click();
      await page.getByTestId("send-review").waitFor();
    },
  },
  "send-done-handover": {
    state: open,
    answers: {
      ...wallet,
      scanned: { type: "code", amount_msat: 10_000_000, notes: true },
      pay_quote: { ...payQuote, hub: ONION, amount_msat: 10_000_000 },
      pay: { ...paid, hub: ONION, amount_msat: 10_000_000, kept: true, handover: "licashpay1" + "q".repeat(180) },
    },
    script: async (page) => {
      await page.getByTestId("to-send").click();
      await page.getByTestId("pay-to").fill(LICASH);
      await page.getByTestId("continue").click();
      await page.getByTestId("pay").click();
      await page.getByTestId("send-done").waitFor();
    },
  },
  settings: {
    state: open,
    answers: wallet,
    script: (page) => nav(page, "settings"),
  },
  "settings-hubs": {
    state: open,
    answers: wallet,
    script: async (page) => {
      await nav(page, "settings");
      await page.getByTestId("to-hubs").click();
    },
  },
  "not-saved": {
    state: open,
    caps: "web",
    answers: wallet,
  },
};
