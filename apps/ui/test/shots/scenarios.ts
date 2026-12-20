// The screens of the shot harness: for each scenario the state a mock core
// tells, its answers to the view's calls (host answers from fixtures.ts,
// made longer where a screen must be shown with long text), and the clicks
// that bring Playwright to the screen. Read by src/mock.tsx (the data) and
// shots.ts (the script).

import { pricing } from "./pricing-stand-in";
import type { Page } from "playwright";
import {
  appTerms,
  balance,
  balancePoints,
  balanceSamples,
  holdings,
  stats,
  bridgeAccount,
  bridges,
  code,
  cold,
  contract,
  contractQuote,
  exitConsent,
  exits,
  forceFees,
  paidQuote,
  safety,
  feesRaised,
  found,
  hubWays,
  noWays,
  history,
  invoice,
  invoiceQuote,
  notes,
  paid,
  payQuote,
  recovery,
  state,
  torStatus,
  upgrade,
} from "../fixtures";
import type { Activity, Connection, Details, HostState } from "../../src/types";
import { scenariosU5 } from "./scenarios-u5";
import { scenariosReceipts } from "./scenarios-receipts";

const vaultTerms = { cap: 10_000, price: 1_500, blocks: 144, mock: false, range: contractQuote.range!, funds: 500_000, full: false, exit_blocks: 2_016 };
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

const tor: Connection = { kind: "tor", name: "Tor", state: "ok", detail: "Connected", ms: null, url: null };
const bitcoinUp: Connection = { kind: "bitcoin", name: "Bitcoin", state: "ok", detail: "Up to date", ms: null, url: null };
const hubUp: Connection = { kind: "hub", name: "hub.mutinynet.example.org", state: "ok", detail: "Reached", ms: 241, url: "https://hub.mutinynet.example.org" };
const relaysUp: Connection = { kind: "relays", name: "Mailbox relays", state: "ok", detail: "Reached", ms: 100, url: null };

const open: HostState = { ...state, open: true, network: "mutinynet", problem: null, incoming: [], tor: false, connections: [], checking: false };

export interface Scenario {
  state: HostState;
  /** An answer that is a function gets the call's arguments and, as the core's does, what to tell of the stage the call is in. */
  answers: Record<string, unknown | ((args: Record<string, unknown>, progress?: (label: string) => void) => unknown)>;
  /** Caps the page is shown with, unless the URL says. */
  caps?: "desktop" | "web" | "web-vaults" | "android";
  /** What the browser says of keeping the data (the web's): a Safari tab not installed, another browser that has not promised, or one that has. None, as the desktop app's. */
  storage?: "safari" | "other" | "kept";
  /** The browser's say on notifications, as a stand-in: undecided (default), granted or denied. */
  notification?: "default" | "granted" | "denied" | "none";
  /** A link the page was opened with (the web's protocol handler), kept until the wallet is open. */
  link?: string;
  /** Shown as inside the desktop app: a `__TAURI__` that records what the view invokes (`window.__invoked`) and keeps what it listens for (`window.__fire(event)`). */
  tauri?: boolean;
  /** Inside the desktop app (`tauri`) with a tray icon: it watches closed. Absent, none, as on a Linux without the library. */
  tray?: boolean;
  /** The signed receipts section is on (the capability the web and desktop hosts set); absent, off. */
  receipts?: boolean;
  script?: (page: Page) => Promise<void>;
}

/** Open a top-level page: by Home's gear on a phone, by the rail on a desktop. */
export async function nav(page: Page, to: "settings") {
  const phone = page.getByTestId("to-settings");
  if (await phone.count()) await phone.click();
  else await page.getByTestId(`rail-${to}`).click();
}

const wallet = {
  balance: { ...balance, notes_msat: 1_234_567_000, onchain: 0 },
  history: funded,
  hubs: [
    { ...found[0]!.hub, url: ONION, mailbox: false, fee_base_msat: 0, fee_ppm: 0 },
    { ...found[0]!.hub, url: "https://hub.mutinynet.example.org", mailbox: true, contracts: vaultTerms },
  ],
  // A provider takes Lightning: Receive offers it (closed once none does, Receive.kt).
  provider_takes_lightning: true,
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

// A switch is shown by its label, the input under it hidden: clicked as the page itself does (a synthetic click), not by where it was a moment ago. A forced click lands at the coordinates read when it was found, and Settings' rows come in a frame later (an answer's), moving the switch down: the click then misses and advanced mode stays off.
/** The path to `ids` with advanced mode on. */
const advanced = (...ids: string[]) => async (page: Page) => {
  await nav(page, "settings");
  await page.getByTestId("advanced-mode").dispatchEvent("click");
  await page.waitForTimeout(100);
  await go(...ids)(page);
};

/** A path from Settings, as `go` after opening it. */
const settings = (...ids: string[]) => async (page: Page) => {
  await nav(page, "settings");
  await go(...ids)(page);
};

const FOUND = [
  { name: "Example hub", hub: { ...found[0]!.hub, url: "https://hub2.mutinynet.example.org", mailbox: true, contracts: vaultTerms }, ways: hubWays },
  { name: null, hub: { ...found[0]!.hub, url: ONION + ":8080", mailbox: false, contracts: null }, ways: noWays },
];

const hubAnswers = {
  find_hubs: { hubs: FOUND, silent: 2, silent_onion: 1 },
  hub_says: (args: Record<string, unknown>) => wallet.hubs.find((h) => h.url === args.url) ?? wallet.hubs[0],
  hub_ways: (args: Record<string, unknown>) => (args.url === wallet.hubs[0]?.url ? hubWays : null),
  hub_resting_ms: 3_600_000,
  hub_answers_ms: 850,
  fees_raised: [],
  exported_hubs: [],
};

const more = {
  ...hubAnswers,
  birthday: 2_500_123,
  notes,
  cold,
  tor_status: { ...torStatus, ready: false, percent: 45, summary: "Building circuits: 45%" },
  pairing_code: "licashpair1" + "q".repeat(120),
  recoveries: [{ ...recovery, stage: "claimed", id: "c0ffee".repeat(10) }],
  bridges: bridges.map((b) => ({ ...b, url: ONION + ":8080/nwc", name: "Alby Hub bridge" })),
  bridge_account: { ...bridgeAccount, apps: [{ ...bridgeAccount.apps[0]!, name: "Damus" }, { ...bridgeAccount.apps[0]!, name: "Zeus", key: "k2", revoked: true }] },
  export_state_bundle: { name: "licash-state-mutinynet.bundle", base64: "AAAA" },
  prepare_backup: { step: { type: "unchanged" }, files: [] },
  hub_backups: true,
  hub_backup_status: [
    {
      hub: wallet.hubs[0]!.url,
      price_sat: 2,
      kept_for_days: 90,
      last_written_at: 1_760_000_000,
      kept_until: 1_767_776_000,
      parts: 1,
      last_audit_at: 1_760_050_000,
      audit_ok: true,
      audit_reason: null,
      last_reason: null,
      record_reason: null,
    },
  ],
  restore_from_hubs: { made_at: 1_760_000_000, from: wallet.hubs[0]!.url, hubs: 1, notes: 3, balance_msat: 2_800_000, unreachable: [], problems: [], contracts: 1, recoveries: 0, contract_problems: [] },
};

export const scenarios: Record<string, Scenario> = {
  welcome: { state: { ...open, open: false, stored: "none", network: null } as HostState, answers: {} },
  "create-password": {
    state: { ...open, open: false, stored: "none", network: null } as HostState,
    caps: "web",
    answers: {},
    script: async (page) => {
      // The tour first (Android's): to its last page, where a wallet is made.
      await page.getByTestId("tour-skip").click();
      await page.getByTestId("password").fill("correct horse battery");
      await page.getByTestId("password-repeat").fill("correct horse");
    },
  },
  unlock: { state: { ...open, open: false, stored: "locked", network: "mutinynet" } as HostState, caps: "web", answers: {} },
  "upgrade-wallet": {
    state: {
      ...open,
      open: false,
      network: null,
      problem: "wallet schema 7, this build reads 8",
      upgrade: {
        ...upgrade,
        notes: [{ hub: ONION, count: 27, msat: 27_201_711_550 }],
        contracts: { count: 8, total: 10_224_746 },
        deposits: 8,
        owed_locks: 7,
        coins: { count: 18, total: 5_772_990 },
      },
    } as HostState,
    answers: {},
  },
  "upgrade-wallet-nothing": {
    state: { ...open, open: false, network: null, problem: "wallet schema 7, this build reads 8", upgrade: { ...upgrade, notes: [], contracts: { count: 0, total: 0 }, payouts: 0, pending: false } } as HostState,
    answers: {},
  },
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
      await page.getByTestId("done").click();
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
  "settings-backup-hubs": { state: open, answers: { ...wallet, ...more }, script: settings("to-backup", "backup-hubs") },
  "home-hub-backups-ask": { state: { ...open, hub_backups_due: true }, caps: "web", answers: { ...wallet, ...more, hub_backups: false, hub_backup_status: [] } },
  "settings-backup-hubs-due": {
    state: { ...open, hub_backups_due: true },
    caps: "web",
    answers: { ...wallet, ...more, hub_backups: false, hub_backup_status: [] },
    script: settings("to-backup", "backup-hubs"),
  },
  "settings-backup-due": { state: { ...open, hub_backups_due: true }, caps: "web", answers: { ...wallet, ...more, hub_backups: false, hub_backup_status: [] }, script: settings("to-backup") },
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
  // Restore, after Android's: the backup folder, the backup file or the words to choose, then each.
  "restore": {
    state: { ...open, open: false, stored: "none", network: null } as HostState,
    answers: {},
    script: go("tour-skip", "to-restore"),
  },
  "restore-words": {
    state: { ...open, open: false, stored: "none", network: null } as HostState,
    answers: {},
    script: go("tour-skip", "to-restore", "restore-words"),
  },
  "restore-file": {
    state: { ...open, open: false, stored: "none", network: null } as HostState,
    answers: {},
    script: go("tour-skip", "to-restore", "restore-file"),
  },
  "restore-files": {
    state: { ...open, open: false, stored: "none", network: null } as HostState,
    answers: {},
    script: go("tour-skip", "to-restore", "restore-folder"),
  },
  "not-saved": {
    state: open,
    caps: "web",
    answers: wallet,
  },
};

// ---- Activity, Details, Stats, Money, Contacts, Home's next step (U3) ----

const LONG_MEMO =
  "Rent for the flat, December, with the deposit and everything the landlord asked to be written in this long line of a memo that goes on and on";
const days = 86_400;
const many: Activity[] = [
  activity({ id: "a1", kind: "received", amount_msat: 250_000_000, at: at(120), memo: LONG_MEMO, from: LICASH }),
  activity({ id: "a2", kind: "lightning", amount_msat: 42_000_000, fee_msat: 840_000, at: at(7200), state: "pending", memo: "Coffee" }),
  activity({ id: "a3", kind: "sent", amount_msat: 12_345_500, fee_msat: 123_000, at: at(5 * 3600), memo: LONG_MEMO }),
  activity({ id: "a4", kind: "invoice", amount_msat: 1_500_000, at: at(days + 3600) }),
  activity({ id: "a5", kind: "moved", amount_msat: 50_000_000, fee_msat: 250_000, at: at(3 * days) }),
  activity({ id: "a6", kind: "payout", amount_msat: 80_000_000, fee_msat: 1_200_000, state: "failed", detail: "The provider could not pay it out", at: at(4 * days) }),
  activity({ id: "a7", kind: "refreshed", amount_msat: 0, fee_msat: 0, at: at(9 * days) }),
  activity({ id: "a8", kind: "swap", amount_msat: 30_000_000, fee_msat: 90_000, at: at(40 * days) }),
  activity({ id: "a9", kind: "sent", amount_msat: 5_000_000, at: at(400 * days) }),
];
const detailsOf = (a: Activity): Details => {
  const hub = ONION + ":8080";
  switch (a.kind) {
    case "lightning":
      return { type: "lightning", hub, invoice: INVOICE, preimage: null, failure: null, provider: ONION + ":8080", expiry: 2_500_100, refund_blocks: 12 };
    case "payout":
      return {
        type: "payout",
        hub,
        provider: ONION + ":8080",
        address: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh",
        coin: null,
        claim: null,
        failure: null,
        provider_fee_msat: 1_000_000,
        claim_fee: 100,
        lock_fee_msat: 100_000,
        progress: { lock: "locked", lock_expiry: 2_500_300, timeout: null, claim_by: 2_500_100, coin: "ab".repeat(32), coin_height: null, claim: null, claim_height: null, depth: 1, tip: 2_500_000 },
      };
    case "invoice":
      return { type: "invoice", hub, invoice: INVOICE, asks_msat: 1_520_000, failure: null };
    case "moved":
      return { type: "moved", hub, hash: "cd".repeat(32), provider: ONION + ":8080", pays: 50_300, address: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", payment: { txid: "ef".repeat(32), fee: 150, height: 100, confirmations: 1 }, depth: 3, fund_by: null, timeout: null, refund: null, came_back: null, refund_blocks: null, waiting: false };
    case "swap":
      return { type: "swap", from: hub, to: "https://hub.mutinynet.example.org", provider: ONION + ":8080", lock: null, theirs: null, failure: null, provider_fee_msat: 60_000, lock_fee_msat: 30_000, expiry: null };
    default:
      return { type: "notes", hub };
  }
};
const everyday = {
  ...wallet,
  history: many,
  contacts_of: (args: Record<string, unknown>) => (args.lines as Activity[]).map((l) => (l.id === "a3" ? "Alice" : l.id === "a1" ? "Bob" : null)),
  contacts: [
    { name: "Alice", code: LICASH },
    { name: "Bob, who has a very long name that must not run off the screen at all", code: LICASH.replace("licash1q", "licash1p") },
  ],
  contact_of: (args: Record<string, unknown>) => (args.code === LICASH ? { name: "Alice", code: LICASH } : null),
  details: (args: Record<string, unknown>) => detailsOf(many.find((a) => a.id === args.id) ?? many[0]!),
  notes_of: { spent: [], made: [], paid: [] },
  handover: "licashpay1" + "q".repeat(180),
  stats,
  balance_over: (args: Record<string, unknown>) =>
    (args.instants as number[]).map((t, i) => ({ ...balancePoints[0]!, at: t, licash_msat: 1_000_000_000 + ((i * 37) % 11) * 40_000_000 - i * 9_000_000, bitcoin_msat: 0, hubs: [{ hub: ONION, amount_msat: 900_000_000 }] })),
  balance_samples: balanceSamples,
  holdings: [{ ...holdings[0]!, hub: ONION, available_msat: 1_000_000_000, pending_msat: 0 }, { ...holdings[0]!, hub: "https://hub.mutinynet.example.org", available_msat: 234_567_000, pending_msat: 0 }],
  visited: [{ ...holdings[0]!, hub: "https://visited.example.org", available_msat: 3_000, pending_msat: 0 }],
  notes,
};
/** Activity: by Home's handle on a phone, by the rail on a desktop. */
export const toActivity = async (page: Page) => {
  const rail = page.getByTestId("rail-activity");
  if (await rail.count()) await rail.click();
  else await page.getByTestId("to-activity").first().click();
};
const openRow = (index: number) => async (page: Page) => {
  await toActivity(page);
  await page.getByTestId("activity").nth(index).click();
  await page.getByTestId("details").waitFor();
};

Object.assign(scenarios, {
  "activity-empty": { state: open, answers: { ...wallet, history: [] }, script: toActivity },
  "activity-many": {
    state: { ...open, incoming: [{ ...many[1]!, id: "c1", kind: "onchain", memo: null, state: "pending" }] },
    answers: everyday,
    script: toActivity,
  },
  "details-sent": { state: open, answers: everyday, script: openRow(2) },
  // A coin sent onchain that no block has taken: Speed up shows its cost before anything is asked of the wallet.
  "details-speed-up": {
    state: open,
    answers: {
      ...everyday,
      history: [activity({ id: "ab".repeat(32), kind: "sent_onchain", state: "pending", amount_msat: 120_000_000, fee_msat: 1_200_000, detail: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", at: null })],
      details: { type: "sent_onchain", to: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", tx: { txid: "ab".repeat(32), fee: 1_200, height: null, confirmations: 0 } },
      speed_up_quote: { amount: 118_800, fee: 2_400, paid_fee: 1_200, fee_rate: 12.5 },
      speed_up: { txid: "cd".repeat(32), sent: true },
    },
    script: async (page: Page) => {
      await openRow(0)(page);
      await page.getByTestId("speed-up").click();
      await page.getByTestId("speed-up-fee").waitFor();
    },
  },
  "details-received-pending": {
    state: { ...open, incoming: [{ ...many[0]!, id: "c2", kind: "onchain", amount_msat: 75_000_000, memo: null, state: "pending", from: null }] },
    answers: { ...everyday, details: { type: "coin", tx: { txid: "ef".repeat(32), fee: 150, height: null, confirmations: 0 }, vout: 0, change: false, moving: null } },
    script: async (page: Page) => {
      await toActivity(page);
      await page.getByTestId("activity").first().click();
      await page.getByTestId("details").waitFor();
    },
  },
  "details-undelivered-handover": {
    state: open,
    answers: everyday,
    script: async (page: Page) => {
      await openRow(2)(page);
      await page.getByTestId("hand-over").click();
      await page.getByTestId("handover").waitFor({ state: "attached" });
    },
  },
  "details-payout-failed": { state: open, answers: everyday, script: openRow(5) },
  "details-advanced": {
    state: open,
    answers: everyday,
    script: async (page: Page) => {
      await nav(page, "settings");
      await page.getByTestId("advanced-mode").dispatchEvent("click");
      await page.waitForTimeout(100);
      await page.getByTestId("back").first().click();
      await openRow(2)(page);
    },
  },
  stats: {
    state: open,
    answers: everyday,
    script: async (page: Page) => {
      await toActivity(page);
      await page.getByTestId("stats-open").click();
      await page.getByTestId("stats").waitFor();
      await page.getByTestId("period-all").dispatchEvent("click");
      await page.waitForTimeout(150);
    },
  },
  money: {
    state: { ...open, incoming: [] },
    answers: { ...everyday, balance: { ...balance, notes_msat: 1_234_567_000, covered_msat: 800_000_000, onchain: 50_000, reserved: 10_000 } },
    script: async (page: Page) => {
      await page.getByTestId("to-money").click();
      await page.getByTestId("money").waitFor();
    },
  },
  "money-onchain": {
    state: open,
    answers: { ...everyday, balance: { ...balance, notes_msat: 0, onchain: 50_000, fees: 5_000, kept: 0 } },
    script: async (page: Page) => {
      await page.getByTestId("to-money").click();
      await page.getByTestId("onchain").click();
    },
  },
  contacts: {
    state: open,
    answers: everyday,
    script: async (page: Page) => {
      await nav(page, "settings");
      await page.getByTestId("to-contacts").click();
      await page.getByTestId("contacts-page").waitFor();
    },
  },
  "home-next-step": {
    state: { ...open, problem: "The hub at hub.mutinynet.example.org did not answer: timed out" },
    answers: { ...everyday, balance: { ...balance, notes_msat: 1_234_567_000, onchain: 50_000 } },
  },
  "home-connections-sheet": {
    state: { ...open, tor: true, connections: [tor, bitcoinUp, hubUp, relaysUp] },
    answers: everyday,
    script: (page: Page) => page.getByTestId("connections").first().click(),
  },
  // One of two hubs not answering: amber, the sheet tells which.
  "connections-partial": {
    state: { ...open, connections: [bitcoinUp, hubUp, { ...hubUp, name: "hub2.mutinynet.example.org", url: "https://hub2.mutinynet.example.org", state: "down", detail: "Not answering", ms: null }, relaysUp] },
    answers: everyday,
    script: (page: Page) => page.getByTestId("connections").first().click(),
  },
  // Bitcoin not read and no relay answering: red.
  "connections-down": {
    state: { ...open, tor: true, connections: [{ ...tor, state: "down", detail: "Stuck: no route to the Tor network" }, { ...bitcoinUp, state: "down", detail: "Not reached: timed out" }, { ...hubUp, state: "down", detail: "Not answering", ms: null }, { ...relaysUp, state: "down", detail: "None reached: payments to you wait there until one is", ms: null }] },
    answers: everyday,
    script: (page: Page) => page.getByTestId("connections").first().click(),
  },
  // A refresh asked, its round not over.
  "connections-checking": {
    state: { ...open, checking: true, connections: [bitcoinUp, hubUp, relaysUp] },
    answers: everyday,
    script: (page: Page) => page.getByTestId("connections").first().click(),
  },
} satisfies Record<string, Scenario>);

// ---- Vaults ----

const HEIGHT = 899_000;
const scanned = { ...open, scan: { from: 0, next: HEIGHT, height: HEIGHT, tweaks: false, found: 0, found_value: 0 } } as HostState;
const HUB = "https://hub.mutinynet.example.org";
const vault = (over: Record<string, unknown> = {}) => ({ ...contract, hub: HUB, state: { type: "protecting" }, step: null, transfer: null, mock: false, reserve: 1000, price: 1900, funded: 20_000, funded_received: true, covers_msat: 100_000_000, protects_until: HEIGHT + 20_000, renew_by: HEIGHT + 19_000, closes_at: HEIGHT + 22_000, ...over });
const inspection = { address: "bcrt1q" + "x".repeat(60), locked: 250_000, payout_pool: 100_000, holder_reserve: 1000, hub_reserve: 149_000, claim_limit: 90_000, note_limit: 64, keyset: "00" + "ab".repeat(30), graph_version: 2, program: "cd".repeat(40), payout_unit: 1, smallest_output: 512, extra_output: 2_048 };
const bitcoinCode = { ...code, text: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", qr: "bitcoin:bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", address: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh" };
const vaulted = {
  ...wallet,
  ...more,
  hubs: wallet.hubs.map((h, i) => (i === 1 ? { ...h, contracts: vaultTerms } : h)),
  holdings: [{ hub: HUB, available_msat: 80_000_000, pending_msat: 0 }],
  visited: [],
  contracts: [vault()],
  recoveries: [],
  contract_safety: safety,
  contract_inspection: inspection,
  contract_offer: { type: "not_offered", why: { type: "no_coin" } },
  contract_quote: contractQuote,
  ...pricing,
  paid_contract_quote: paidQuote,
  force_close_fees: forceFees,
  close_preview: { claimed: 131_071, reserve: 1000, notes: 3, consolidation_fee_msat: 1200, kept_msat: 65_534_800, pinned: false },
  exit_consent: null,
  bitcoin_code: bitcoinCode,
};
const empty = { ...vaulted, balance: { ...balance, notes_msat: 0, onchain: 0 }, history: [], contracts: [], holdings: [] };
const toVaults = async (page: Page) => {
  await page.getByTestId("to-money").click();
  await page.getByTestId("to-vaults").click();
  await page.getByTestId("vaults").waitFor();
};
const unfold = (...then: string[]) => async (page: Page) => {
  await toVaults(page);
  await page.getByTestId("contract-toggle").first().click();
  await page.waitForTimeout(100);
  await go(...then)(page);
};
const chooseHub = async (page: Page) => {
  // Home's step opens the hub's page, which asks its protection at once (Android's protectNow): the sheet choosing it.
  await go("next-step-go")(page);
  await page.getByTestId("quote-cap").waitFor();
};
const protecting = (over: Record<string, unknown>) => ({ ...vaulted, contracts: [vault(over)] });
const forced = (over: Record<string, unknown>) => ({ ...vaulted, recoveries: [{ ...recovery, id: "c1", claimed: 80_000, notes: 6, ...over }] });
const noVault = { ...vaulted, contracts: [] };
// A hub choosing terms, whose keyset makes any part of a coin (the fixture's three notes do not): the sheet choosing them.
const ranged = { ...contractQuote, coins: [{ outpoint: "ab".repeat(32) + ":0", value: 300_000 }], suggested_blocks: 4320 };

Object.assign(scenarios, {
  "vault-next-fund": { state: open, answers: empty },
  "vault-fund-page": { state: open, answers: empty, script: go("next-step-go") },
  "vault-fund-seen": { state: { ...open, incoming: [activity({ id: "i1", kind: "onchain", amount_msat: 120_000_000, state: "pending" })] }, answers: empty, script: go("next-step-go") },
  "vault-next-confirm": { state: open, answers: { ...vaulted, balance: { ...balance, notes_msat: 0, onchain: 120_000, kept: 0 }, contract_offer: { type: "quoted", quote: contractQuote } } },
  "vault-next-onchain-busy": { state: open, answers: { ...vaulted, balance: { ...balance, notes_msat: 0, onchain: 20_000, kept: 0 }, contract_offer: { type: "not_offered", why: { type: "busy", hub: ONION, closing: false } } } },
  "vault-next-renew": { state: scanned, answers: protecting({ renew_by: HEIGHT + 1_000, protects_until: HEIGHT + 21_000 }) },
  "vault-next-protect": { state: scanned, answers: noVault },
  "vault-choose-hub": { state: scanned, answers: noVault, script: go("next-step-go") },
  "vault-quote": { state: scanned, answers: { ...noVault, contract_quote: ranged }, script: chooseHub },
  "vault-quote-notes": { state: scanned, answers: { ...noVault, contract_quote: { ...ranged, coin: null, coins: [] } }, script: chooseHub },
  "vault-pay-with-notes": { state: scanned, answers: { ...noVault, contract_quote: { ...ranged, coin: null, coins: [] } }, script: async (page: Page) => {
    await chooseHub(page);
    await go("pay-with-notes")(page);
  } },
  "vault-opening": { state: scanned, answers: protecting({ state: { type: "opening" }, step: { type: "preparing", seconds: 95 }, transfer: { bytes: 12_000_000, expected: 100_000_000, expected_known: true, seconds: 8 } }), script: toVaults },
  "vault-confirming": { state: scanned, answers: protecting({ state: { type: "confirming" }, step: { type: "confirming", confirmations: 0 } }), script: toVaults },
  "vaults-page": { state: scanned, answers: vaulted, script: toVaults },
  "vault-protected": { state: scanned, answers: vaulted, script: unfold() },
  "vault-close": { state: scanned, answers: vaulted, script: unfold("close-contract") },
  // The technical details: what a dispute pays out in.
  "vault-technical": {
    state: scanned,
    answers: vaulted,
    script: async (page) => {
      await unfold("contract-technical")(page);
      for (const [id, want] of [["contract-unit", "1 sat"], ["contract-smallest-output", "512 sat"], ["contract-extra-output", "2,048 sat"]] as const) {
        if (!(await page.getByTestId(id).innerText()).includes(want)) throw new Error(`${id} is not ${want}`);
      }
      await page.getByTestId("contract-extra-output").scrollIntoViewIfNeeded();
    },
  },
  "vault-failed": { state: scanned, answers: protecting({ created_at: Math.floor(Date.now() / 1000), state: { type: "failed", reason: "The hub did not sign the funding transaction within the time it asked for." } }), script: unfold() },
  "money-vaults": { state: scanned, answers: { ...vaulted, balance: { ...balance, notes_msat: 1_234_567_000, covered_msat: 800_000_000, onchain: 0, reserved: 1000 } }, script: (page: Page) => page.getByTestId("to-money").click() },
  "vault-force-close": { state: scanned, answers: vaulted, script: async (page: Page) => {
    await nav(page, "settings");
    await page.getByTestId("advanced-mode").dispatchEvent("click");
    await page.waitForTimeout(100);
    await (await page.getByTestId("back").count() ? page.getByTestId("back").first() : page.getByTestId("rail-home")).click();
    await unfold("force-close")(page);
  } },
  "vault-exits": { state: { ...scanned, exits: [{ ...exits[0]!, hub: ONION, id: "c9", step: "needs_consent", uncovered: 42_000 }, { ...exits[0]!, id: "c1", step: "waiting", cash_at: HEIGHT + 500 }] }, answers: vaulted, script: toVaults },
  // Her consent to exit is Settings' (Advanced, Recovery safety), as Android's: the vaults page only says where each exit stands.
  "vault-consent": { state: { ...scanned, exits: [{ ...exits[0]!, step: "needs_consent" }] }, answers: vaulted, script: toVaults },
  "vault-consent-given": { state: scanned, answers: { ...vaulted, exit_consent: exitConsent }, script: toVaults },
  "vault-recovery": { state: scanned, answers: forced({ stage: "requested", next_at: HEIGHT + 300, request: "ab".repeat(32) }), script: unfold() },
  "vault-recovery-fee": { state: scanned, answers: forced({ stage: "claimed", fee_capped: true, publish_by: HEIGHT + 5, error: "fee rate too low for the reserve" }), script: unfold("allow-publication-fee") },
  "vault-recovery-fee-unknown": { state: scanned, answers: forced({ stage: "claimed", fee_capped: true, publish_by: null, error: "fee rate too low for the reserve" }), script: unfold("allow-publication-fee") },
  "vault-recovery-fee-passed": { state: scanned, answers: forced({ stage: "claimed", fee_capped: true, publish_by: HEIGHT - 2, error: "fee rate too low for the reserve" }), script: unfold("allow-publication-fee") },
  "vault-recovery-fee-passed-card": { state: scanned, answers: forced({ stage: "claimed", fee_capped: true, publish_by: HEIGHT - 2, error: "fee rate too low for the reserve" }), script: unfold() },
  "vault-recovery-giveup": { state: scanned, answers: forced({ stage: "claimed", next_at: HEIGHT + 20 }), script: unfold("give-up-recovery") },
  "vault-recovery-done": { state: scanned, answers: forced({ stage: "done", received: 78_500 }), script: unfold() },
} satisfies Record<string, Scenario>);
Object.assign(scenarios, scenariosU5);
Object.assign(scenarios, scenariosReceipts);
