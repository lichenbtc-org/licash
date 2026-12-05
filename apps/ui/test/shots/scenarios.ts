// The screens of the shot harness: for each scenario the state a mock core
// tells, its answers to the view's calls (host answers from fixtures.ts,
// made longer where a screen must be shown with long text), and the clicks
// that bring Playwright to the screen. Read by src/mock.tsx (the data) and
// shots.ts (the script).

import type { Page } from "playwright";
import {
  appTerms,
  balance,
  bridgeAccount,
  bridges,
  code,
  cold,
  feesRaised,
  found,
  history,
  invoice,
  invoiceQuote,
  notes,
  paid,
  payQuote,
  recovery,
  state,
  torStatus,
} from "../fixtures";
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
    { ...found[0]!.hub, url: ONION, mailbox: false, fee_base_msat: 0, fee_ppm: 0 },
    { ...found[0]!.hub, url: "https://hub.mutinynet.example.org", mailbox: true, contracts: {} },
  ],
  providers: [ONION + ":8080", "https://swaps.mutinynet.example.org"],
  payment_code: { ...code, text: LICASH, qr: LICASH.toUpperCase() },
  bitcoin_code: { ...code, text: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", qr: "bitcoin:bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh" },
  words: Array.from({ length: 24 }, (_, i) => ["abandon", "ability", "able", "about", "above", "absent"][i % 6]).join(" "),
};

/** Click each of `ids` in turn (a path through Settings). */
const go = (...ids: string[]) => async (page: Page) => {
  for (const id of ids) {
    await page.getByTestId(id).first().click();
    await page.waitForTimeout(60);
  }
};

/** The path to `ids` with advanced mode on. */
const advanced = (...ids: string[]) => async (page: Page) => {
  await nav(page, "settings");
  await page.getByTestId("advanced-mode").click({ force: true });
  await page.waitForTimeout(100);
  await go(...ids)(page);
};

/** A path from Settings, as `go` after opening it. */
const settings = (...ids: string[]) => async (page: Page) => {
  await nav(page, "settings");
  await go(...ids)(page);
};

const FOUND = [
  { name: "Example hub", hub: { ...found[0]!.hub, url: "https://hub.mutinynet.example.org", mailbox: true, contracts: {} } },
  { name: null, hub: { ...found[0]!.hub, url: ONION + ":8080", mailbox: false, contracts: null } },
];

const hubAnswers = {
  find_hubs: { hubs: FOUND, silent: 2, silent_onion: 1 },
  hub_says: (args: Record<string, unknown>) => wallet.hubs.find((h) => h.url === args.url) ?? wallet.hubs[0],
  hub_resting_ms: 3_600_000,
  hub_answers_ms: 850,
  fees_raised: [],
  exported_hubs: [],
};

const more = {
  ...hubAnswers,
  birthday: 2_500_123,
  renew_limit: 1000,
  notes,
  cold,
  tor_status: { ...torStatus, ready: false, percent: 45, summary: "Building circuits: 45%" },
  pairing_code: "licashpair1" + "q".repeat(120),
  recoveries: [{ ...recovery, stage: "claimed", id: "c0ffee".repeat(10) }],
  bridges: bridges.map((b) => ({ ...b, url: ONION + ":8080/nwc", name: "Alby Hub bridge" })),
  bridge_account: { ...bridgeAccount, apps: [{ ...bridgeAccount.apps[0]!, name: "Damus" }, { ...bridgeAccount.apps[0]!, name: "Zeus", key: "k2", revoked: true }] },
  find_bridges: [],
  export_state_bundle: { name: "licash-state-mutinynet.bundle", base64: "AAAA" },
  prepare_backup: { step: { type: "unchanged" }, files: [] },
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
  "settings-hubs": { state: open, answers: { ...wallet, ...more }, script: settings("to-hubs") },
  "settings-advanced-on": { state: open, answers: { ...wallet, ...more }, script: advanced() },
  "settings-advanced-info": {
    state: open,
    answers: { ...wallet, ...more },
    script: async (page) => {
      await nav(page, "settings");
      await page.getByRole("button", { name: "About Advanced mode" }).click();
    },
  },
  "settings-advanced": { state: open, answers: { ...wallet, ...more }, script: advanced("to-advanced") },
  "settings-backup": { state: open, answers: { ...wallet, ...more }, script: settings("to-backup") },
  "settings-backup-words": { state: open, answers: { ...wallet, ...more }, script: settings("to-backup", "backup-words") },
  "settings-backup-words-shown": { state: open, answers: { ...wallet, ...more }, script: settings("to-backup", "backup-words", "show-words") },
  "settings-backup-file": { state: open, answers: { ...wallet, ...more }, script: settings("to-backup", "backup-file") },
  "settings-hubs-advanced": { state: open, answers: { ...wallet, ...more }, script: advanced("to-hubs") },
  "hub-page": { state: open, answers: { ...wallet, ...more }, script: settings("to-hubs", "hub") },
  "hub-page-raised": {
    state: open,
    answers: { ...wallet, ...more, fees_raised: [{ ...feesRaised[0]!, hub: ONION }] },
    script: settings("to-hubs", "hub"),
  },
  "hub-page-advanced": { state: open, answers: { ...wallet, ...more }, script: advanced("to-hubs", "hub") },
  "hubs-find-list": { state: open, answers: { ...wallet, ...more }, script: settings("to-hubs", "find-hubs") },
  "hubs-found-hub-sheet": { state: open, answers: { ...wallet, ...more }, script: settings("to-hubs", "find-hubs", "add-found") },
  "hubs-found-onion-sheet": {
    state: open,
    answers: { ...wallet, ...more },
    script: async (page) => {
      await settings("to-hubs", "find-hubs")(page);
      await page.getByTestId("add-found").nth(1).click();
    },
  },
  "settings-network": { state: { ...open, tor: true }, answers: { ...wallet, ...more }, script: settings("to-network") },
  "settings-bitcoin": { state: open, answers: { ...wallet, ...more }, script: settings("to-network", "to-bitcoin") },
  "settings-bitcoin-advanced": { state: open, answers: { ...wallet, ...more }, script: advanced("to-network", "to-bitcoin") },
  "settings-tor": { state: { ...open, tor: true }, answers: { ...wallet, ...more }, script: settings("to-network", "to-tor") },
  "settings-connected-apps": { state: open, answers: { ...wallet, ...more }, script: settings("to-bridges") },
  "bridge-page": { state: open, answers: { ...wallet, ...more }, script: settings("to-bridges", "bridge") },
  "bridge-connect-app": {
    state: open,
    answers: { ...wallet, ...more, connect_app: { uri: "nostr+walletconnect://" + "ab".repeat(32) + "?relay=wss%3A%2F%2Frelay.example&secret=" + "cd".repeat(32), app: { ...appTerms, key: "k", pay: true, receive: false, revoked: false, spent_msat: 0, created_at: 0 } } },
    script: async (page) => {
      await settings("to-bridges", "bridge", "connect-app")(page);
      await page.getByTestId("app-name").fill("Damus");
      await page.getByTestId("connect").click();
      await page.getByTestId("connection-uri").waitFor({ state: "attached" });
    },
  },
  "settings-recovery-device": { state: open, answers: { ...wallet, ...more }, script: settings("to-recovery") },
  "settings-cold-storage": { state: open, answers: { ...wallet, ...more }, script: advanced("to-cold") },
  "settings-cold-setup": { state: open, answers: { ...wallet, ...more, cold: null }, script: advanced("to-cold") },
  "settings-how-licash-works": { state: open, answers: wallet, script: settings("to-tour", "tour-next", "tour-next") },
  "settings-about": { state: open, answers: wallet, script: settings("to-about") },
  "settings-about-advanced": { state: open, answers: wallet, script: advanced("to-about") },
  "restore-file": {
    state: { ...open, open: false, stored: "none", network: null } as HostState,
    answers: {},
    script: go("to-restore", "to-restore-file"),
  },
  "not-saved": {
    state: open,
    caps: "web",
    answers: wallet,
  },
};
