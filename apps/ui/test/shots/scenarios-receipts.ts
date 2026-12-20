// Shot scenarios of the signed receipts screens (Receive's Invoice, Send's
// receipt review and Require signed receipt, Incoming review, Activity's
// lines and Verify receipt). The mock core answers `receipt_action` by the
// action its JSON request names. Registered in scenarios.ts by one spread.

import type { Page } from "playwright";
import { balance, code, found, history, payQuote, state } from "../fixtures";
import type { Activity, HostState } from "../../src/types";
import type { Scenario } from "./scenarios";

const HUB = "https://hub.mutinynet.example.org";
const OTHER_HUB = "https://hub2.mutinynet.example.org";
const LICASH = "licash1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx7wl9pslzf3u4ehjtmm7c3sh9fqm8v2q4xtq9hw3kxm6uqvfk7mw8";
const TOP = 20;
const text = (prefix: string, seed: string) => `${prefix}${seed.repeat(60)}`;
const INVOICE_TEXT = text("licash:licashreceipt1", "inv1q9x");
const OFFER_TEXT = text("licash:licashreceipt1", "off1q7m");
const PROOF_TEXT = text("licash:licashproof1", "prf1q4k");
const RECIPIENT = "029f3c1ab47d5e8206cc41b7e9a05d3f68217e4b90ca63d8f15e2a7b04c9d6e3f8";
const ids = { invoice: "7d1e4a09b3c25f86", offer: "a40c9e1d72b6385f", lock: "c9b2e07f41a8d653" };
const at = (secondsAgo: number) => Math.floor(Date.now() / 1000) - secondsAgo;

const DAY = 2_880;

const hubs = (many: boolean, signatures: boolean) => [
  { url: HUB, invoices: true, signatures, height: TOP },
  ...(many ? [{ url: OTHER_HUB, invoices: true, signatures, height: TOP }] : []),
];

const line = (l: Record<string, unknown>) => ({
  text: OFFER_TEXT,
  id: ids.offer,
  incoming: true,
  amount_msat: 21_000_000,
  description: "Order 1042",
  expiry: TOP + DAY,
  state: "pending",
  attribution: "offer",
  url: HUB,
  fee_msat: 0,
  at: at(1800),
  stale: false,
  delivered: true,
  ...l,
});

const lines = [
  line({}),
  line({ id: "e5a1", incoming: false, amount_msat: 8_500_000, description: "Invoice 2024-12, web hosting", state: "pending", text: INVOICE_TEXT, at: at(7200), fee_msat: 8_500, attribution: "invoice", delivered: false }),
  line({ id: "3", incoming: false, amount_msat: 12_345_000, description: "Order 1039", state: "paid", receipt: PROOF_TEXT, at: at(90_000), fee_msat: 12_000, attribution: "invoice" }),
  line({ id: "f7c3", incoming: true, amount_msat: 150_000_000, description: "Order 1037", state: "paid", receipt: PROOF_TEXT, at: at(300_000), attribution: "offer" }),
  line({ id: "b2d8", incoming: true, amount_msat: 21_000_000, description: "Order 1042", state: "duplicate", at: at(400_000), attribution: "invoice", text: INVOICE_TEXT }),
];

const inspected = {
  invoice: { kind: "invoice", amount_msat: 21_000_000, description: "Order 1042", expiry: TOP + DAY, url: HUB, id: null, attribution: "invoice" },
  offer: {
    kind: "offer",
    amount_msat: 21_000_000,
    description: "Order 1042",
    expiry: TOP + DAY,
    url: HUB,
    id: ids.offer,
    attribution: "offer",
    state: "pending",
    protection: "You have no contract at this hub. If it fails before you are paid out, the funds are not covered.",
  },
  proof: { kind: "proof", amount_msat: 12_345_000, description: "Order 1039", expiry: TOP + DAY, url: HUB, id: ids.lock, attribution: "invoice", recipient: RECIPIENT },
};

const issuedInvoice = (i: Record<string, unknown>) => ({
  id: "inv-1",
  text: INVOICE_TEXT,
  amount_msat: 21_000_000,
  description: "Order 1042",
  expiry: TOP + DAY - 60,
  url: HUB,
  state: "open",
  paid: null,
  one_time: false,
  ...i,
});

const invoices = [
  issuedInvoice({}),
  issuedInvoice({ id: "inv-2", amount_msat: 4_200_000, description: "", expiry: TOP + 270, one_time: true }),
  issuedInvoice({ id: "inv-3", amount_msat: 12_345_000, description: "Order 1039", state: "paid", paid: ids.lock }),
  issuedInvoice({ id: "inv-4", amount_msat: 9_000_000, description: "Lunch", state: "expired", expiry: TOP - 10 }),
];

const legacyInvoices = [issuedInvoice({ id: "inv-0", text: null, description: null, url: null, amount_msat: 5_000_000, expiry: TOP + 270 })];

const previewed = { fee_msat: 21_000, locked_msat: 21_042_000, expiry: TOP + DAY, amount_msat: 21_000_000, url: HUB };

interface Setup {
  /** How long `hubs` takes to answer, in ms. */
  hubsDelay?: number;
  previewDelay?: number;
  many?: boolean;
  /** No hub holds payments for a signature. */
  noSignatures?: boolean;
  lines?: unknown[];
  invoices?: unknown[];
}

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

const UNKNOWN_TEXT = text("licash:licashreceipt1", "unk1q3w");
const WAITING = "Waiting for your wallet to check the chain.";

function receiptAction(setup: Setup) {
  let held = (setup.lines ?? []) as Record<string, unknown>[];
  return async (args: Record<string, unknown>) => {
    const request = JSON.parse(args.request as string) as { action: string; text?: string; accept?: boolean };
    switch (request.action) {
      case "hubs":
        await sleep(setup.hubsDelay ?? 1500);
        return JSON.stringify(hubs(setup.many === true, setup.noSignatures !== true));
      case "inspect":
        return JSON.stringify({
          height: TOP,
          ...(request.text?.startsWith("licash:licashproof1")
            ? inspected.proof
            : request.text === OFFER_TEXT
              ? inspected.offer
              : request.text === UNKNOWN_TEXT
                ? { ...inspected.offer, state: "unknown", protection: WAITING }
                : inspected.invoice),
        });
      case "invoice":
        return JSON.stringify({ text: text("licash:licashreceipt1", "new1q2z"), expiry: TOP + DAY, height: TOP });
      case "invoices":
        return JSON.stringify(setup.invoices ?? []);
      case "preview":
        await sleep(setup.previewDelay ?? 0);
        return JSON.stringify({ ...previewed, height: TOP });
      case "pay":
      case "send":
        return JSON.stringify({ text: OFFER_TEXT, id: ids.lock, expiry: TOP + DAY, delivered: request.action === "send" });
      case "accept":
        return JSON.stringify({ id: ids.offer });
      case "sync":
        // Asked to accept: the payments of invoices this wallet issued become paid.
        if (request.accept) held = held.map((l) => (l.incoming === true && l.state === "pending" && l.attribution === "invoice" ? { ...l, state: "paid", receipt: PROOF_TEXT } : l));
        return JSON.stringify(held);
      case "list":
      case "local":
        return JSON.stringify(held);
      default:
        throw { kind: "unavailable", message: `the mock has no receipt action ${request.action}` };
    }
  };
}

const open: HostState = { ...state, open: true, network: "mutinynet", problem: null, incoming: [], tor: false };

const activity = (a: Partial<Activity> & Pick<Activity, "id" | "kind" | "amount_msat">): Activity => ({ ...history[0]!, state: "done", memo: null, at: at(3600), ...a });

const wallet = {
  balance: { ...balance, notes_msat: 1_234_567_000, onchain: 0 },
  history: [
    activity({ id: "3", kind: "sent", amount_msat: 12_345_000, at: at(90_000), memo: "Order 1039" }),
    activity({ id: "9", kind: "received", amount_msat: 250_000_000, at: at(200_000), memo: "Rent" }),
    activity({ id: "10", kind: "lightning", amount_msat: 42_000_000, at: at(500_000), memo: "Coffee" }),
  ],
  hubs: [{ ...found[0]!.hub, url: HUB, mailbox: false, fee_base_msat: 0, fee_ppm: 0 }],
  provider_takes_lightning: true,
  payment_code: { ...code, text: LICASH, qr: LICASH.toUpperCase() },
  contacts: [],
  contact_of: null,
  contacts_of: [],
  scanned: { type: "code", amount_msat: 21_000_000, notes: true },
  pay_quote: { ...payQuote, hub: HUB, amount_msat: 21_000_000, fee_msat: 21_000 },
  pay: { id: "p1", amount_msat: 21_000_000, hub: HUB, kept: false, delivered: false, handover: null, undelivered: null },
};

const make = (setup: Setup = {}): Record<string, unknown> => ({ ...wallet, receipt_action: receiptAction(setup) });

const toReceive = (page: Page) => page.getByTestId("to-receive").click();
const toOtherTab = async (page: Page) => {
  await toReceive(page);
  await page.getByTestId("other-ways").click();
};
const toInvoiceTab = async (page: Page) => {
  await toOtherTab(page);
  await page.getByTestId("way-invoice").click();
  await page.getByTestId("invoice-form").waitFor();
};
const toActivity = async (page: Page) => {
  const rail = page.getByTestId("rail-activity");
  if (await rail.count()) await rail.click();
  else await page.getByTestId("to-activity").first().click();
};

async function pasteInSend(page: Page, pasted: string) {
  await page.getByTestId("to-send").click();
  await page.getByTestId("pay-to").fill(pasted);
  await page.getByTestId("continue").click();
}

async function toRequireReview(page: Page) {
  await page.getByTestId("to-send").click();
  await page.getByTestId("pay-to").fill(LICASH);
  await page.getByTestId("continue").click();
  await page.getByTestId("send-review").waitFor();
  await page.getByTestId("require-receipt").dispatchEvent("click");
  await page.getByTestId("receipt-description").fill("Order 1042");
}

const withLines = { lines, invoices };
const incomingInvoicePayment = line({ id: "d4e6", amount_msat: 2_100_000, description: "Two coffees", attribution: "invoice", text: INVOICE_TEXT, at: at(120) });
const unknownLine = line({ id: "u9k1", state: "unknown", stale: true, text: UNKNOWN_TEXT, description: "Order 1050" });
const openRow = (index: number) => async (page: Page) => {
  await toActivity(page);
  await page.getByTestId("activity").nth(index).click();
  await page.getByTestId("receipt-sheet").waitFor();
};

export const scenariosReceipts: Record<string, Scenario> = {
  "receipts-receive-other-list": {
    state: open,
    receipts: true,
    answers: make(),
    script: toOtherTab,
  },
  "receipts-receive-invoice-loading": {
    state: open,
    receipts: true,
    answers: make({ hubsDelay: 600_000 }),
    script: async (page) => {
      await toInvoiceTab(page);
      await page.getByTestId("invoice-amount").fill("21000");
      await page.getByTestId("invoice-description").fill("Order 1042");
    },
  },
  "receipts-receive-invoice-form": {
    state: open,
    receipts: true,
    answers: make({ hubsDelay: 0 }),
    script: toInvoiceTab,
  },
  "receipts-receive-invoice-filled": {
    state: open,
    receipts: true,
    answers: make({ many: true, hubsDelay: 0 }),
    script: async (page) => {
      await toInvoiceTab(page);
      await page.getByTestId("invoice-amount").fill("21000");
      await page.getByTestId("invoice-description").fill("Order 1042");
    },
  },
  "receipts-receive-invoice-onetime": {
    state: open,
    receipts: true,
    answers: make({ hubsDelay: 0 }),
    script: async (page) => {
      await toInvoiceTab(page);
      await page.getByTestId("invoice-amount").fill("21000");
      await page.getByTestId("invoice-description").fill("Order 1042");
      await page.getByTestId("invoice-one-time").dispatchEvent("click");
    },
  },
  "receipts-receive-invoice-made": {
    state: open,
    receipts: true,
    answers: make({ hubsDelay: 0 }),
    script: async (page) => {
      await toInvoiceTab(page);
      await page.getByTestId("invoice-amount").fill("21000");
      await page.getByTestId("invoice-description").fill("Order 1042");
      await page.getByTestId("invoice-make").click();
      await page.getByTestId("invoice-made").waitFor();
    },
  },
  "receipts-send-invoice-asking": {
    state: open,
    receipts: true,
    answers: make({ previewDelay: 600_000 }),
    script: async (page) => {
      await pasteInSend(page, INVOICE_TEXT);
      await page.getByTestId("receipt-review-invoice").waitFor();
    },
  },
  "receipts-send-invoice-review": {
    state: open,
    receipts: true,
    answers: make(),
    script: async (page) => {
      await pasteInSend(page, INVOICE_TEXT);
      await page.getByTestId("receipt-total").waitFor();
    },
  },
  "receipts-send-invoice-locked": {
    state: open,
    receipts: true,
    answers: make(),
    script: async (page) => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await pasteInSend(page, INVOICE_TEXT);
      await page.getByTestId("receipt-total").waitFor();
      await page.getByTestId("receipt-confirm").click();
      await page.getByTestId("handover").waitFor();
    },
  },
  "receipts-send-proof": {
    state: open,
    receipts: true,
    answers: make(),
    script: async (page) => {
      await pasteInSend(page, PROOF_TEXT);
      await page.getByTestId("receipt-proof").waitFor();
    },
  },
  "receipts-send-require-ineligible": {
    state: open,
    receipts: true,
    answers: make({ hubsDelay: 0, noSignatures: true }),
    script: async (page) => {
      await page.getByTestId("to-send").click();
      await page.getByTestId("pay-to").fill(LICASH);
      await page.getByTestId("continue").click();
      await page.getByTestId("send-review").waitFor();
      await page.getByText("Not offered by this hub").waitFor();
    },
  },
  "receipts-send-require-off": {
    state: open,
    receipts: true,
    answers: make({ hubsDelay: 0 }),
    script: async (page) => {
      await page.getByTestId("to-send").click();
      await page.getByTestId("pay-to").fill(LICASH);
      await page.getByTestId("continue").click();
      await page.getByTestId("send-review").waitFor();
      await page.getByTestId("require-receipt").waitFor({ state: "attached" });
    },
  },
  "receipts-send-require-review": {
    state: open,
    receipts: true,
    answers: make({ hubsDelay: 0 }),
    script: async (page) => {
      await toRequireReview(page);
      await page.getByTestId("held-says").waitFor();
    },
  },
  "receipts-send-require-locked": {
    state: open,
    receipts: true,
    answers: make({ hubsDelay: 0 }),
    script: async (page) => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await toRequireReview(page);
      await page.getByTestId("held-says").waitFor();
      await page.getByTestId("receipt-confirm").click();
      await page.getByTestId("handover").waitFor();
    },
  },
  "receipts-home-incoming": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: async (page) => {
      await page.getByTestId("incoming-review").waitFor();
    },
  },
  "receipts-incoming-offer": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: async (page) => {
      await page.getByTestId("incoming-review-line").first().click();
      await page.getByTestId("receipt-offer").waitFor();
    },
  },
  "receipts-incoming-accepted": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: async (page) => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await page.getByTestId("incoming-review-line").first().click();
      await page.getByTestId("receipt-accept").click();
      await page.getByTestId("receipt-accepted-done").waitFor();
    },
  },
  "receipts-receive-incoming": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: async (page) => {
      await toReceive(page);
      await page.getByTestId("incoming-review").waitFor();
    },
  },
  "receipts-activity": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: async (page) => {
      await toActivity(page);
      await page.getByTestId("activity-receipt-verify").waitFor();
      await page.getByTestId("row-receipt").first().waitFor();
    },
  },
  "receipts-activity-auto-accepted": {
    state: open,
    receipts: true,
    answers: make({ lines: [incomingInvoicePayment, ...lines.slice(1)], invoices }),
    script: async (page) => {
      await toActivity(page);
      await page.getByTestId("row-receipt").filter({ hasText: "Receipt" }).first().waitFor();
    },
  },
  "receipts-incoming-unknown-sheet": {
    state: open,
    receipts: true,
    answers: make({ lines: [unknownLine], invoices: [] }),
    script: async (page) => {
      await toActivity(page);
      await page.getByTestId("activity").first().click();
      await page.getByTestId("receipt-unavailable").waitFor();
    },
  },
  "receipts-activity-pending": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: async (page) => {
      await toActivity(page);
      await page.getByTestId("filter-pending").click();
      await page.getByTestId("activity-invoice").first().waitFor();
    },
  },
  "receipts-activity-pending-sheet": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: openRow(1),
  },
  "receipts-activity-paid-sheet": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: openRow(2),
  },
  "receipts-activity-duplicate-sheet": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: openRow(5),
  },
  "receipts-activity-verified": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: async (page) => {
      await openRow(2)(page);
      await page.getByTestId("receipt-verify").click();
      await page.getByTestId("receipt-proof").waitFor();
    },
  },
  "receipts-activity-invoice-sheet": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: async (page) => {
      await toActivity(page);
      await page.getByTestId("activity-invoice").first().click();
      await page.getByTestId("invoice-sheet").waitFor();
    },
  },
  "receipts-activity-invoice-legacy-sheet": {
    state: open,
    receipts: true,
    answers: make({ lines, invoices: legacyInvoices }),
    script: async (page) => {
      await toActivity(page);
      await page.getByTestId("activity-invoice").first().click();
      await page.getByTestId("invoice-sheet").waitFor();
    },
  },
  "receipts-verify-sheet": {
    state: open,
    receipts: true,
    answers: make({ ...withLines }),
    script: async (page) => {
      await toActivity(page);
      await page.getByTestId("activity-receipt-verify").click();
      await page.getByTestId("verify-text").fill(PROOF_TEXT);
    },
  },
};
