// Shot scenarios of U7: Send's typed amount with its fee, the too-little
// steps (bitcoin to add first, nothing yet, adding), an amount outside what is sent onchain, and
// cashing out from a hub's page. Built on the answers of scenarios of
// scenarios.ts, read when asked (a getter), not at load: that file loads this one.

import type { Page } from "playwright";
import { balance, contractQuote, payout } from "../fixtures";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";
import { scenariosU8 } from "./scenarios-u8";

const ADDRESS = "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh";
const OWN = "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4";
const HUB = "https://hub.mutinynet.example.org";
const LICASH = "licash1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx7wl9pslzf3u4ehjtmm7c3sh9fqm8v2q4xtq9hw3kxm6uqvfk7mw8";

/** A scenario of `from`'s state and answers, `answers` over them. */
function over(from: string, answers: () => Record<string, unknown>, script?: (page: Page) => Promise<void>): Scenario {
  return {
    get state() {
      return scenarios[from]!.state;
    },
    get answers() {
      return { ...scenarios[from]!.answers, ...answers() };
    },
    script,
  };
}

const insufficient = (needed: number, available: number) => () => {
  throw { kind: "insufficient", needed_msat: needed, available_msat: available, message: "not enough" };
};
const code = { type: "code", amount_msat: null, notes: true };
const noPayout = "no swap provider found pays 150000 sat out on Bitcoin now";
const payoutQuote = { ...payout, address: ADDRESS, amount: 60_000, hub: HUB, fee_msat: 251_000, provider_fee_msat: 100_000, lock_fee_msat: 1_000, claim_fee: 150, provider: "https://swaps.mutinynet.example.org", provider_name: "Swaps" };

const toSend = async (page: Page) => {
  await page.getByTestId("to-send").click();
  await page.getByTestId("send").waitFor();
};
const paste = (text: string, then?: (page: Page) => Promise<void>) => async (page: Page) => {
  await toSend(page);
  await page.getByTestId("pay-to").fill(text);
  await page.getByTestId("continue").click();
  await then?.(page);
};
/** A code that asks no amount, one typed in. */
const typed = (sats: string, then?: (page: Page) => Promise<void>) =>
  paste(LICASH, async (p) => {
    await p.getByTestId("send-amount").waitFor();
    await p.getByTestId("amount").fill(sats);
    await p.waitForTimeout(400);
    await then?.(p);
  });
/** The amount typed and asked to pay: the quote then says what it did. */
const quoted = (wait: string) =>
  typed("5000", async (p) => {
    await p.getByTestId("review").click();
    await p.getByTestId(wait).waitFor();
  });
const quoteFails = (balanceNow: Record<string, number>, extra: Record<string, unknown> = {}) =>
  over(
    "details-sent",
    () => ({ scanned: code, balance: { ...balance, ...balanceNow }, contract_offer: null, contracts: [], pay_quote: insufficient(5_000_000, 1_000_000), sendable_coins: [{ coin: "ab".repeat(32) + ":0", value: 50_000, height: 100, fee_coin: false }], ...extra }),
    quoted("outcome"),
  );
const toHub = async (page: Page) => {
  await page.getByTestId("to-money").click();
  await page.getByTestId("holding").nth(1).click();
  await page.getByTestId("money-hub").waitFor();
};

export const scenariosU7: Record<string, Scenario> = {
  "send-paying-estimate": over("details-sent", () => ({ scanned: code, pay_fee: null }), typed("5000")),
  "send-paying-exact": over("details-sent", () => ({ scanned: code, pay_fee: 1_500 }), typed("5000")),
  // Send all: the quote of all the notes at the hub, its amount whole sat, reviewed as any.
  "send-paying-all": over(
    "details-sent",
    () => ({
      scanned: code,
      pay_fee: null,
      pay_all_quote: { hub: HUB, amount_msat: 4_998_000, fee_msat: 2_000, swap_from: null, swapped_msat: 0, swap_fee_msat: 0, trusted: true },
    }),
    typed("5000", async (p) => {
      await p.getByTestId("all").click();
      await p.getByTestId("send-review").waitFor();
    }),
  ),
  "send-paying-fee-sheet": over("details-sent", () => ({ scanned: code, pay_fee: null }), typed("5000", async (p) => {
    await p.getByTestId("fee").click();
    await p.getByTestId("fee-sheet").waitFor();
  })),
  "send-paying-visit": over("details-sent", () => ({ scanned: { type: "visit", amount_msat: null } }), paste(LICASH, async (p) => {
    await p.getByTestId("confirm").click();
    await p.getByTestId("send-amount").waitFor();
  })),
  "send-add-first": quoteFails({ notes_msat: 1_000_000, onchain: 50_000 }),
  "send-add-first-reserve": quoteFails({ notes_msat: 1_000_000, onchain: 50_000, reserved: 25_000 }),
  "send-add-first-protect": quoteFails({ notes_msat: 1_000_000, onchain: 50_000 }, { contract_offer: { type: "quoted", quote: contractQuote }, move_coin_to_licash: undefined }),
  "send-add-first-waiting": quoteFails({ notes_msat: 0, onchain: 50_000, moving: 50_000 }),
  "send-adding": over(
    "details-sent",
    () => ({
      scanned: code,
      balance: { ...balance, notes_msat: 1_000_000, onchain: 50_000 },
      contract_offer: null,
      contracts: [],
      pay_quote: insufficient(5_000_000, 1_000_000),
      sendable_coins: [{ coin: "ab".repeat(32) + ":0", value: 50_000, height: 100, fee_coin: false }],
      move_coin_to_licash: { id: "m1", kind: "moved", amount_msat: 50_000_000, fee_msat: 0, state: "pending", at: Math.floor(Date.now() / 1000), memo: null, detail: null, code: null, from: null },
    }),
    typed("5000", async (p) => {
      await p.emulateMedia({ reducedMotion: "reduce" });
      await p.getByTestId("review").click();
      await p.getByTestId("add-to-balance").click();
      await p.getByTestId("move-in-anyway").click();
      await p.getByTestId("send-done").waitFor();
    }),
  ),
  // Nothing in the balance, but a vault there (so Home's Send opens Send, not the funding guide, Funding.kt `canSend`): the hub's quote falls short.
  "send-nothing-yet": over(
    "details-sent",
    () => ({ scanned: code, balance: { ...balance, notes_msat: 0, onchain: 0 }, contract_offer: null, contracts: scenarios["vaults-page"]!.answers.contracts, pay_quote: insufficient(5_000_000, 1_000_000) }),
    quoted("outcome"),
  ),
  "send-out-of-range": over(
    "details-sent",
    () => ({
      scanned: { type: "bitcoin", address: ADDRESS, amount: 150_000 },
      payout_quote: () => {
        throw { kind: "invalid", reason: noPayout, message: noPayout };
      },
      payout_range: { least: 38_400, most: 60_000 },
    }),
    paste(ADDRESS, (p) => p.getByTestId("send-outside-range").waitFor()),
  ),
  // No payout_range to ask (the host lacks it): the failure is said as it is.
  "send-out-of-range-unasked": over(
    "details-sent",
    () => ({
      scanned: { type: "bitcoin", address: ADDRESS, amount: 150_000 },
      balance: { ...balance, notes_msat: 200_000_000, onchain: 0 },
      payout_quote: () => {
        throw { kind: "invalid", reason: noPayout, message: noPayout };
      },
    }),
    paste(ADDRESS, (p) => p.getByTestId("problem").waitFor()),
  ),
  "send-out-of-range-use": over(
    "details-sent",
    () => ({
      scanned: { type: "bitcoin", address: ADDRESS, amount: 150_000 },
      payout_quote: (args: Record<string, unknown>) => {
        if (args.amount === 150_000) throw { kind: "invalid", reason: noPayout, message: noPayout };
        return payoutQuote;
      },
      payout_range: { least: 38_400, most: 60_000 },
    }),
    paste(ADDRESS, async (p) => {
      await p.getByTestId("use-nearest").click();
      await p.getByTestId("send-review").waitFor();
    }),
  ),
  "money-hub": over("vault-protected", () => ({}), toHub),
  "money-hub-unprotected": over(
    "vault-protected",
    () => ({ contracts: [{ ...(scenarios["vault-protected"]!.answers.contracts as Record<string, unknown>[])[0], covers_msat: 20_000_000 }] }),
    async (page) => {
      await toHub(page);
      await page.getByTestId("unprotected").waitFor();
    },
  ),
  "money-hub-cash-out": over("vault-protected", () => ({ bitcoin_address: OWN }), async (page) => {
    await toHub(page);
    await page.getByTestId("cash-out").click();
    await page.getByTestId("to-own").waitFor();
  }),
  "money-hub-cash-out-part": over(
    "vault-protected",
    () => ({
      bitcoin_address: OWN,
      contracts: [{ ...(scenarios["vault-protected"]!.answers.contracts as Record<string, unknown>[])[0], covers_msat: 20_000_000 }],
    }),
    async (page) => {
      await toHub(page);
      await page.getByTestId("suggest-cash-out").click();
      await page.getByTestId("to-own").waitFor();
      await page.getByTestId("to-own").click();
      await page.getByTestId("send-address").waitFor();
    },
  ),
};
Object.assign(scenariosU7, scenariosU8);
