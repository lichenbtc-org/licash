// Shot scenarios of U12: opening a vault as Android does (Choose.kt): the
// sheet choosing its terms from a coin held or bought with notes, what is
// refused and why, the protection offered for bitcoin that arrived, Money's
// Onchain page, and (asserting, as the shot is taken) the calls made to the
// host, with their arguments. Built on the answers of "vault-next-protect" and
// "vault-next-confirm" of scenarios.ts, read when asked (a getter), not at
// load: that file loads this one through scenarios-u11.

import type { Page } from "playwright";
import type { ContractQuote, ContractRange } from "../../src/types";
import { NO_RANGE } from "../../src/choose-logic";
import { contractQuote, paidQuote } from "../fixtures";
import { fit, price, pricing } from "./pricing-stand-in";
import { scenariosU13 } from "./scenarios-u13";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";

/** A Mutinynet hub's range: blocks of 30 seconds, 4,032 to 100,000 of them, no bound on a cap by its coin. */
const range: ContractRange = {
  min_cap: 131_071,
  max_cap: 2_147_483_647,
  min_blocks: 4_032,
  max_blocks: 100_000,
  per_coin: 4_294_967_295,
  reserve: 2_000,
  fee: 3_000,
  ppm_year: 20_000,
  ppm_year_funded: 10_000,
  year_blocks: 1_051_200,
};
const POWERS = Array.from({ length: 32 }, (_, i) => 2 ** i);
/** The hub the wallet holds notes at in the vault scenarios of scenarios.ts. */
const HUB = "https://hub.mutinynet.example.org";
const COIN = { outpoint: "ab".repeat(32) + ":0", value: 300_000 };

const quoteOf = (over: Partial<ContractQuote> = {}): ContractQuote => ({
  ...contractQuote,
  hub: HUB,
  price: 5_200,
  cap: 131_071,
  coin: 300_000,
  blocks: 52_560,
  protects_for: 52_416,
  after_assert: 144,
  range,
  coins: [COIN],
  denominations: POWERS,
  funded_notes: 32,
  dust: 330,
  suggested_blocks: 52_560,
  suggested_cap: 131_071,
  exit_blocks: 2_016,
  ...over,
});

/** The coin the offers are quoted for, as `sendable_coins` lists it. */
const coinsHeld = [{ coin: COIN.outpoint, value: COIN.value, height: 100, fee_coin: false }];

const base = (name: string) => scenarios[name]!;
const over = (from: string, answers: Record<string, unknown>, script?: (page: Page) => Promise<void>): Scenario => ({
  get state() {
    return base(from).state;
  },
  get answers() {
    return { ...base(from).answers, ...answers };
  },
  script,
});

const click = async (page: Page, id: string) => {
  await page.getByTestId(id).first().click();
  await page.waitForTimeout(60);
};
/** Home's step to protect what a hub holds: its page, which asks its protection at once, the sheet choosing it. */
const toChoose = async (page: Page) => {
  await click(page, "next-step-go");
  await page.getByTestId("quote-cap").waitFor();
};
const more = async (page: Page) => {
  await page.getByTestId("contract-more").locator("summary").click();
  await page.waitForTimeout(60);
};

/** What the host was called with, kept by the answers below. */
type Call = { name: string; args: Record<string, unknown> };
const record = (name: string, result: unknown) => (args: Record<string, unknown>) => {
  const g = globalThis as unknown as { __calls?: Call[] };
  (g.__calls ??= []).push({ name, args });
  return result;
};
const lastCall = (page: Page) => page.evaluate(() => (globalThis as unknown as { __calls?: Call[] }).__calls?.at(-1) ?? null);
const expectCall = async (page: Page, name: string, args: Record<string, unknown>) => {
  const call = await lastCall(page);
  if (JSON.stringify(call) !== JSON.stringify({ name, args })) throw new Error(`the host was called with ${JSON.stringify(call)}, not ${JSON.stringify({ name, args })}`);
};

const opened = { id: "c-new", hub: "https://hub.mutinynet.example.org" };

/** The call a coin of the quote makes at the quote's suggested blocks, her intent Pay: of her part, at the price the sheet shows. */
function chosenCall(q: ContractQuote, hub: string) {
  const blocks = q.suggested_blocks;
  const coin = q.coins[0]!;
  const own = fit(range, blocks, coin.value, 0)!;
  return { name: "open_chosen_contract", args: { hub, cap: own.cap, blocks, max_price: price(range, own.cap, blocks, own.funded), coin: coin.outpoint } };
}


export const scenariosU12: Record<string, Scenario> = {
  // A coin held: the smallest that fits, her part only, at the suggested length.
  "choose-coin": over("vault-next-protect", { contract_quote: quoteOf() }, toChoose),
  "choose-coin-more": over("vault-next-protect", { contract_quote: quoteOf() }, async (page) => {
    await toChoose(page);
    await more(page);
  }),
  // What it is for: Receive asks the hub for room, the cap rises with it.
  "choose-intent-receive": over("vault-next-protect", { contract_quote: quoteOf({ coins: [{ ...COIN, value: 2_000_000 }] }) }, async (page) => {
    await toChoose(page);
    await page.getByTestId("intent-receive").dispatchEvent("click");
    await page.waitForTimeout(100);
  }),
  "choose-coins": over("vault-next-protect", { contract_quote: quoteOf({ coins: [COIN, { outpoint: "cd".repeat(32) + ":1", value: 500_000 }, { outpoint: "ef".repeat(32) + ":0", value: 1_200_000 }] }) },
    async (page) => {
      await toChoose(page);
      await more(page);
    },
  ),
  // No coin: one bought with her balance at the hub.
  "choose-notes": over("vault-next-protect", { contract_quote: quoteOf({ coins: [], coin: null }) }, async (page) => {
    await toChoose(page);
    await more(page);
  }),
  "choose-notes-refused": over("vault-next-protect", {
      contract_quote: quoteOf({ coins: [], coin: null }),
      paid_contract_quote: () => {
        throw { kind: "unavailable", message: "no swap provider pays out so much now" };
      },
    },
    async (page) => {
      await toChoose(page);
      await click(page, "pay-with-notes");
      await page.getByTestId("contract-problem").waitFor();
    },
  ),
  "choose-notes-asked": over("vault-next-protect", { contract_quote: quoteOf({ coins: [], coin: null }) }, async (page) => {
    await toChoose(page);
    await click(page, "pay-with-notes");
    await page.getByTestId("paid-cap").waitFor();
  }),
  // Nothing missing at the hub to buy a coin with, and no coin that fits: why, and what else.
  "choose-no-fit": over("vaults-page", { contract_quote: quoteOf({ coins: [{ ...COIN, value: 2_000 }] }) }, async (page) => {
    await click(page, "to-money");
    await click(page, "to-vaults");
    await click(page, "open-vault");
    await page.getByTestId("protect-hub").nth(1).click();
    await page.getByTestId("contract-problem").waitFor();
  }),
  "choose-exit-long": over("vault-next-protect", { contract_quote: quoteOf({ exit_blocks: 60_000 }) }, toChoose),
  // The hub catching up: asked now all the same.
  "choose-mock": over("vault-next-protect", { contract_quote: quoteOf({ mock: true }) }, toChoose),
  // The calls: a hub with a range is opened of the terms shown; a quote with none opens no sheet of terms.
  "choose-opens-chosen": over("vault-next-protect", { contract_quote: quoteOf(), open_chosen_contract: record("open_chosen_contract", opened) }, async (page) => {
    await toChoose(page);
    await click(page, "protect");
    await page.getByTestId("vaults").waitFor();
    const want = chosenCall(quoteOf(), HUB);
    await expectCall(page, want.name, want.args);
  }),
  "choose-no-range": over("vault-next-protect", { contract_quote: quoteOf({ range: null, price: 900, cap: 100_000, coin: 120_000 }) }, async (page) => {
    await click(page, "next-step-go");
    await page.getByText(NO_RANGE).waitFor();
    if ((await page.getByTestId("protect").count()) > 0) throw new Error("a quote with no range opens a sheet of terms");
  }),
  "choose-notes-quote-call": over("vault-next-protect", { contract_quote: quoteOf({ coins: [], coin: null }), paid_contract_quote: record("paid_contract_quote", paidQuote) },
    async (page) => {
      await toChoose(page);
      await click(page, "pay-with-notes");
      await page.getByTestId("paid-cap").waitFor();
      const call = await lastCall(page);
      const args = call?.args ?? {};
      if (call?.name !== "paid_contract_quote" || args.hub !== HUB || args.from !== HUB || typeof args.cap !== "number" || args.blocks !== 52_560 || typeof args.worth !== "number") {
        throw new Error(`paid_contract_quote was called with ${JSON.stringify(call)}`);
      }
    },
  ),
  "choose-cash-out": over("vault-next-protect", { contract_quote: quoteOf({ coins: [], coin: null }), bitcoin_address: "bcrt1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh" }, async (page) => {
    await toChoose(page);
    await more(page);
    await click(page, "cash-out-first");
    await page.getByTestId("send-amount").or(page.getByTestId("send")).first().waitFor();
  }),
  // The protection offered for bitcoin that arrived: Home's step opens it in a sheet.
  "choose-offer": over("vault-next-confirm", { contract_offer: { type: "quoted", quote: quoteOf() } }, async (page) => {
    await click(page, "next-step-go");
    await page.getByTestId("quote-cap").waitFor();
  }),
  "choose-offer-opens": over("vault-next-confirm", { contract_offer: { type: "quoted", quote: quoteOf() }, open_chosen_contract: record("open_chosen_contract", opened) },
    async (page) => {
      await click(page, "next-step-go");
      await click(page, "protect");
      await page.getByTestId("vaults").waitFor();
      const call = await lastCall(page);
      if (call?.name !== "open_chosen_contract" || (call.args as { blocks?: number }).blocks !== 52_560) throw new Error(`the host was called with ${JSON.stringify(call)}`);
    },
  ),
  // The offer asked again (the wallet changed, or the page asked it on a timer) answers an equal quote that is a new object: the sheet stays as it is, not shut and opened again (it blinked).
  "choose-offer-asked-again": over("vault-next-confirm", { contract_offer: () => ({ type: "quoted", quote: quoteOf() }) }, async (page) => {
    await click(page, "next-step-go");
    await page.getByTestId("quote-cap").waitFor();
    await page.evaluate(() => {
      const cap = document.querySelector('[data-testid="quote-cap"]')!;
      (window as unknown as { __cap: Element }).__cap = cap;
      // Whatever shows "Working out the terms" while the sheet is open is a blink.
      (window as unknown as { __working: number }).__working = 0;
      new MutationObserver(() => {
        if (document.querySelector('[data-testid="choose-working"]')) (window as unknown as { __working: number }).__working++;
      }).observe(document.body, { childList: true, subtree: true });
    });
    for (let i = 0; i < 3; i++) {
      await page.evaluate(() => (window as unknown as { __revise: () => void }).__revise());
      await page.waitForTimeout(150);
    }
    const kept = await page.evaluate(() => {
      const w = window as unknown as { __cap: Element; __working: number };
      return { connected: w.__cap.isConnected, same: document.querySelector('[data-testid="quote-cap"]') === w.__cap, working: w.__working };
    });
    if (!kept.connected || !kept.same) throw new Error("the offer sheet was shut and opened again when its offer was asked again");
    if (kept.working) throw new Error("the offer sheet showed that it was working out its terms when its offer was asked again");
  }),
  // Declined: not offered again unasked, Home says what is onchain instead.
  "choose-offer-declined": over("vault-next-confirm", { contract_offer: { type: "quoted", quote: quoteOf() } }, async (page) => {
    await click(page, "next-step-go");
    await click(page, "decline-offer");
    await page.waitForTimeout(100);
  }),
  // Send with too little in notes but bitcoin held: the protection offered, in the same sheet.
  "choose-send-offer": over("send-add-first-protect", { ...pricing, contract_offer: { type: "quoted", quote: quoteOf() }, holdings: [], contracts: [] }, async (page) => {
    await base("send-add-first-protect").script!(page);
    await click(page, "protect-it");
    await page.getByTestId("quote-cap").waitFor();
  }),
  // Money's Onchain page: its coins; a coin's sheet sends it or moves it, and the move's chooser has the offer.
  "choose-onchain-offer": over("vault-next-confirm", { contract_offer: { type: "quoted", quote: quoteOf() }, sendable_coins: coinsHeld }, async (page) => {
    await toOnchain(page);
  }),
  "choose-onchain-offer-sheet": over("vault-next-confirm", { contract_offer: { type: "quoted", quote: quoteOf() }, contract_quote: quoteOf(), contract_room: "open", sendable_coins: coinsHeld }, async (page) => {
    await toOnchain(page);
    await click(page, "coin-row");
    await click(page, "move-in");
    await page.getByTestId("move-way-open").waitFor();
    await click(page, "move-in-anyway");
    await page.getByTestId("quote-cap").waitFor();
  }),
  "choose-onchain-none": over("vault-next-onchain-busy", { sendable_coins: coinsHeld }, async (page) => {
    await toOnchain(page);
    await click(page, "coin-row");
    await page.getByTestId("coin-sheet").waitFor();
  }),
  // A coin no contract takes whole: its sheet still sends or moves it.
  "choose-onchain-no-fit": over("vault-next-confirm", { contract_offer: { type: "quoted", quote: quoteOf() }, sendable_coins: [...coinsHeld, { coin: "cd".repeat(32) + ":1", value: 1_000, height: 100, fee_coin: false }] }, async (page) => {
    await toOnchain(page);
    await page.getByTestId("coin-row").last().click();
    await page.getByTestId("coin-sheet").waitFor();
  }),
  // Moving a coin to Licash: the coin named on the button, the fee coin warned about.
  "choose-onchain-move": over("vault-next-confirm", { contract_offer: { type: "quoted", quote: quoteOf() }, sendable_coins: [{ ...coinsHeld[0]!, fee_coin: true }] }, async (page) => {
    await toOnchain(page);
    await click(page, "coin-row");
    await click(page, "move-in");
    await page.getByTestId("move-coin-fee-coin").waitFor();
  }),
};

async function toOnchain(page: Page) {
  await click(page, "to-money");
  await click(page, "onchain");
  await page.getByTestId("money-onchain").waitFor();
}

Object.assign(scenariosU12, scenariosU13);
