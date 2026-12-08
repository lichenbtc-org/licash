// Shot scenarios of U6: Send's chooser of providers, payouts to an address,
// cashing out a hub, asks; fee sheets; View onchain. Built on the answers of
// scenarios of scenarios.ts, read when asked (a getter), not at load: that
// file loads this one.

import type { Page } from "playwright";
import { payout } from "../fixtures";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";
import { scenariosU7 } from "./scenarios-u7";
import { scenariosU9 } from "./scenarios-u9";

const ADDRESS = "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh";
const OWN = "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4";
const HUB = "https://hub.mutinynet.example.org";
const LICASH = "licash1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx7wl9pslzf3u4ehjtmm7c3sh9fqm8v2q4xtq9hw3kxm6uqvfk7mw8";
const INVOICE = "lnbc200u1pjk3x5ypp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzjccqpjrzjq0ql5yr2kd3tx0nd4";

/** A scenario of `from`'s state and answers, `answers` over them. */
function over(from: string, answers: () => Record<string, unknown>, script?: (page: Page) => Promise<void>, caps?: "web"): Scenario {
  return {
    get state() {
      return scenarios[from]!.state;
    },
    get answers() {
      return { ...scenarios[from]!.answers, ...answers() };
    },
    caps,
    script,
  };
}

const quote = { type: "bitcoin", address: ADDRESS, amount: null };
const payoutQuote = { ...payout, address: ADDRESS, amount: 80_000, hub: HUB, fee_msat: 251_000, provider_fee_msat: 100_000, lock_fee_msat: 1_000, claim_fee: 150, provider: "https://swaps.mutinynet.example.org", provider_name: "Swaps" };
const offers = [
  payoutQuote,
  { ...payoutQuote, fee_msat: 410_000, provider_fee_msat: 259_000, provider: "https://cheap.example.org", provider_name: null },
];
const invoice = { hub: HUB, amount_msat: 20_000_000, fee_msat: 3_500_000, description: "Two coffees and a very long description of what the invoice is for, to see it wrap", provider: { url: "https://swaps.mutinynet.example.org", name: "Swaps", fee_msat: 2_500_000, lock_fee_msat: 1_000_000, refund_blocks: 144 } };
const swapQuote = { hub: HUB, amount_msat: 10_000_000, fee_msat: 20_000, swap_from: "http://qydin6isfw7h6h53pawobstqyag3y2yt4dr4e3mmsliarjku4pnrtid.onion", swapped_msat: 10_020_000, swap_fee_msat: 400_000, trusted: false };

const advancedOn = async (page: Page) => {
  await page.evaluate(() => localStorage.setItem("licash.advanced", "1"));
  await page.reload();
  await page.locator("#app > *").first().waitFor();
};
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
const cashOut = async (page: Page) => {
  await page.getByTestId("to-money").click();
  await page.getByTestId("to-vaults").click();
  await page.getByTestId("contract-toggle").first().click();
  await page.getByTestId("close-contract").click();
  await page.getByTestId("end-cash-out").click();
  await page.getByTestId("to-own").waitFor();
};
const unfold = async (page: Page) => {
  await page.getByTestId("to-money").click();
  await page.getByTestId("to-vaults").click();
  await page.getByTestId("contract-toggle").first().click();
  await page.waitForTimeout(100);
};

const bearer = { type: "bearer", id: "b1", amount_msat: 50_000_000, hub: HUB, trusted: true, fee_msat: 1_000, made_here: false, state: null, text: "LICASH-BEARER-TEXT" };
const waiting = { id: "b2", made: true, hub: HUB, amount_msat: 25_000_000, state: "waiting", text: "LICASH-BEARER-TEXT", created_at: Math.floor(Date.now() / 1000) - 7200, checked_at: null, settled_at: null, reason: null };

export const scenariosU6: Record<string, Scenario> = {
  "send-bearer-take": over("details-sent", () => ({ scanned: bearer }), paste("LICASH-BEARER-TEXT", (p) => p.getByTestId("send-bearer").waitFor())),
  "bearer-list": over("details-sent", () => ({ bearers: [waiting, { ...waiting, id: "b3", made: false, state: "received", text: null, created_at: waiting.created_at - 86400 }], check_bearers: [], bearer_frames: ["LICASH-BEARER-TEXT"], bearer_frame_ms: 200 }), async (p) => {
    await toSend(p);
    await p.getByTestId("mode-bearer").click();
    await p.getByTestId("more-bearers").click();
    await p.getByTestId("bearers-page").waitFor();
  }),
  "send-paste-file": over("details-sent", () => ({}), toSend),
  "send-address-amount": over("details-sent", () => ({ scanned: quote }), paste(ADDRESS, (p) => p.getByTestId("send-address").waitFor())),
  "send-payout-review": over(
    "details-sent",
    () => ({ scanned: quote, payout_quote: payoutQuote, bitcoin_address: OWN }),
    paste(ADDRESS, async (p) => {
      await p.getByTestId("all").click();
      await p.getByTestId("send-review").waitFor();
    }),
  ),
  "send-payout-fee-sheet": over(
    "details-sent",
    () => ({ scanned: quote, payout_quote: payoutQuote }),
    paste(ADDRESS, async (p) => {
      await p.getByTestId("all").click();
      await p.getByTestId("fee").click();
      await p.getByTestId("fee-sheet").waitFor();
    }),
  ),
  "send-payout-providers": over(
    "details-sent",
    () => ({ scanned: quote, payout_quote: payoutQuote, payout_offers: offers }),
    async (page) => {
      await advancedOn(page);
      await paste(ADDRESS, async (p) => {
        await p.getByTestId("all").click();
        await p.getByTestId("providers").click();
        await p.getByTestId("provider").first().waitFor();
      })(page);
    },
  ),
  "send-payout-done": over(
    "details-sent",
    () => ({ scanned: quote, payout_quote: payoutQuote, pay_out: { id: "po1", kind: "payout", amount_msat: 80_000_000, fee_msat: 251_000, state: "pending", at: Math.floor(Date.now() / 1000), memo: null, detail: null, code: null, from: null } }),
    paste(ADDRESS, async (p) => {
      await p.emulateMedia({ reducedMotion: "reduce" });
      await p.getByTestId("all").click();
      await p.getByTestId("pay").click();
      await p.getByTestId("see-progress").waitFor();
    }),
  ),
  "send-invoice-review": over(
    "details-sent",
    () => ({ scanned: { type: "invoice", amount_msat: 20_000_000, description: null }, invoice_offers: [invoice] }),
    paste(INVOICE, (p) => p.getByTestId("send-review").waitFor()),
  ),
  "send-invoice-providers": over(
    "details-sent",
    () => ({ scanned: { type: "invoice", amount_msat: 20_000_000, description: null }, invoice_offers: [invoice, { ...invoice, fee_msat: 9_000_000, provider: { ...invoice.provider, url: "https://pricey.example.org", name: null, fee_msat: 8_000_000 } }] }),
    async (page) => {
      await advancedOn(page);
      await paste(INVOICE, async (p) => {
        await p.getByTestId("providers").click();
        await p.getByTestId("provider").first().waitFor();
      })(page);
    },
  ),
  "send-swap-review": over(
    "details-sent",
    () => ({ scanned: { type: "code", amount_msat: 10_000_000, notes: true }, pay_quote: swapQuote, pay_offers: [{ provider: "https://swaps.mutinynet.example.org", provider_name: "Swaps", known: true, quote: swapQuote }, { provider: "https://cheap.example.org", provider_name: null, known: false, quote: { ...swapQuote, swap_fee_msat: 200_000 } }] }),
    async (page) => {
      await advancedOn(page);
      await paste(LICASH, async (p) => {
        await p.getByTestId("providers").click();
        await p.getByTestId("provider").first().waitFor();
      })(page);
    },
  ),
  "send-ask-fee-rose": over(
    "details-sent",
    () => ({
      scanned: { type: "code", amount_msat: 10_000_000, notes: true },
      pay_quote: { ...swapQuote, swap_from: null, swapped_msat: 0, swap_fee_msat: 0, trusted: true },
      pay: () => {
        throw { kind: "fee_rose", who: HUB, agreed_msat: 20_000, asked_msat: 90_000, message: "fee rose" };
      },
    }),
    paste(LICASH, async (p) => {
      await p.getByTestId("pay").click();
      await p.getByTestId("send-ask").waitFor();
    }),
  ),
  "send-ask-approve-fees": over(
    "details-sent",
    () => ({
      scanned: { type: "code", amount_msat: 10_000_000, notes: true },
      pay_quote: { ...swapQuote, swap_from: null, swapped_msat: 0, swap_fee_msat: 0, trusted: true },
      pay: () => {
        throw { kind: "fees_raised", hub: HUB, message: "raised" };
      },
      fees_raised: [{ hub: HUB, agreed: { spend: { base_msat: 0, ppm: 1000 }, lock: { base_msat: 0, ppm: 1000 }, refund: { base_msat: 0, ppm: 1000 }, output_msat: 0 }, charged: { spend: { base_msat: 1000, ppm: 5000 }, lock: { base_msat: 0, ppm: 1000 }, refund: { base_msat: 0, ppm: 2000 }, output_msat: 100 } }],
    }),
    paste(LICASH, async (p) => {
      await p.getByTestId("pay").click();
      await p.getByTestId("send-ask").waitFor();
    }),
  ),
  "send-ask-visit": over(
    "details-sent",
    () => ({ scanned: { type: "visit", amount_msat: 10_000_000 } }),
    paste(LICASH, (p) => p.getByTestId("send-ask").waitFor()),
  ),
  "cash-out-hub": over("vault-protected", () => ({ bitcoin_address: OWN }), cashOut),
  "cash-out-address": over("vault-protected", () => ({ bitcoin_address: OWN }), async (page) => {
    await cashOut(page);
    await page.getByTestId("to-own").click();
    await page.getByTestId("send-address").waitFor();
  }),
  "cash-out-review": over(
    "vault-protected",
    () => ({ bitcoin_address: OWN, payout_quote: { ...payoutQuote, address: OWN, amount: 80_000 } }),
    async (page) => {
      await cashOut(page);
      await page.getByTestId("to-own").click();
      await page.getByTestId("all").click();
      await page.getByTestId("send-review").waitFor();
    },
  ),
  "vault-end-cash-out": over("vault-protected", () => ({}), async (page) => {
    await unfold(page);
    await page.getByTestId("close-contract").click();
    await page.getByTestId("end-cash-out").waitFor();
  }),
  "vault-cost-fee-sheet": over("vault-protected", () => ({}), async (page) => {
    await unfold(page);
    await page.getByTestId("contract-cost").click();
    await page.getByTestId("fee-sheet").waitFor();
  }),
  "vault-explorer-link": over("vault-protected", () => ({}), async (page) => {
    await unfold(page);
    const link = page.getByTestId("contract-explorer");
    await link.waitFor();
    if (!/^https:\/\//.test((await link.getAttribute("href")) ?? "")) throw new Error("the explorer link is not https");
  }),
  "vault-quote-notes-cash-out": over("vault-quote-notes", () => ({ bitcoin_address: OWN, scanned: { type: "bitcoin", address: OWN, amount: 2_900 }, payout_quote: { ...payoutQuote, address: OWN, amount: 2_900 } }), async (page) => {
    await scenarios["vault-quote-notes"]!.script!(page);
    await page.getByTestId("contract-more").locator("summary").click();
    await page.getByTestId("cash-out-first").waitFor();
  }),
  "details-view-onchain": over(
    "details-sent",
    () => ({ details: { type: "coin", tx: { txid: "ef".repeat(32), fee: 150, height: 120, confirmations: 3 }, vout: 0, change: false, moving: null } }),
    async (page) => {
      await scenarios["details-received-pending"]!.script!(page);
      await page.getByTestId("explorer").waitFor();
    },
  ),
  "details-fee-sheet": over("details-sent", () => ({}), async (page) => {
    await scenarios["details-sent"]!.script!(page);
    await page.getByTestId("fee").first().click();
    await page.getByTestId("fee-sheet").waitFor();
  }),
};

Object.assign(scenariosU6, scenariosU7, scenariosU9);
