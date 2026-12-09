// What a fee is made of, as Android's Fees.kt tells it: its parts by who
// gets them, as quoted or recorded, never inferred from current terms. All
// in msat as notes count, but a contract's setup cost, which comes in sat.
// Pure: the sheet that shows it is in fees.tsx.

import { msat, percent, share } from "./format";
import type { InvoiceQuote, Rate } from "./types";

export interface FeeBreakdown {
  amount: number;
  fee: number;
  components: [string, number][];
  rate: Rate | null;
  /** What the hub charges for each note a payment makes, in msat: with `rate`, the terms its fee was figured by. */
  noteMsat: number;
  explanation: string;
  title: string;
  totalLabel: string;
  amountLabel: string;
}

const NOT_SUPPLIED = "This total includes the quoted costs. Separate hub, provider and miner charges were not supplied.";

/** A fee `fee` on `amount` with what is known of it. */
export function breakdown(amount: number, fee: number, more: Partial<FeeBreakdown> = {}): FeeBreakdown {
  return {
    amount,
    fee,
    components: [],
    rate: null,
    noteMsat: 0,
    explanation: NOT_SUPPLIED,
    title: "Fee breakdown",
    totalLabel: "Total fee",
    amountLabel: "Amount",
    ...more,
  };
}

export const recordedFee = (amount: number, fee: number, components: [string, number][] = []): FeeBreakdown =>
  breakdown(amount, fee, {
    components,
    explanation: "Recorded cost only. Base/rate terms and any further recipient split were not saved. A pending or refunded cost may not be final.",
  });

/**
 * A fee's parts by who gets them: those of 0 left out, and none at all
 * unless they add up to the whole fee.
 */
export function feeParts(fee: number, parts: [string, number][]): [string, number][] {
  const shown = parts.filter(([, part]) => part > 0);
  const sum = shown.reduce((total, [, part]) => total + part, 0);
  return shown.length && sum === fee ? shown : [];
}

/**
 * A payout's fee: the hub's on the lock, the payout provider's (its coin's
 * miners in it) and the claim's miners; `quoted`, before it is made.
 */
export function payoutFee(amount: number, fee: number, hub: number, provider: number, network: number, quoted: boolean): FeeBreakdown {
  const parts = feeParts(fee, [
    ["Hub", hub],
    ["Payout provider", provider],
    ["Bitcoin network", network],
  ]);
  const provided = "The payout provider's fee includes the miners of its own coin.";
  if (!parts.length) return quoted ? breakdown(amount, fee) : recordedFee(amount, fee);
  return breakdown(amount, fee, { components: parts, explanation: quoted ? provided : `As recorded. ${provided} Base and rate terms were not saved.` });
}

/** A Lightning invoice's fee as quoted: the hub's on the lock and the swap provider's, Lightning routing in it. */
export function invoiceFee(quote: InvoiceQuote): FeeBreakdown {
  const p = quote.provider;
  const parts = feeParts(quote.fee_msat, [
    ["Hub", p.lock_fee_msat],
    ["Swap provider", p.fee_msat],
  ]);
  return parts.length
    ? breakdown(quote.amount_msat, quote.fee_msat, { components: parts, explanation: "The swap provider's fee includes Lightning routing." })
    : breakdown(quote.amount_msat, quote.fee_msat);
}

/** A move's fee as recorded: the hub's on the lock and the swap provider's. */
export function swapFee(amount: number, fee: number, hub: number, provider: number): FeeBreakdown {
  const parts = feeParts(fee, [
    ["Hub", hub],
    ["Swap provider", provider],
  ]);
  return parts.length ? breakdown(amount, fee, { components: parts, explanation: "As recorded. Base and rate terms were not saved." }) : recordedFee(amount, fee);
}

/**
 * What a swap usually costs on `amount`: 100 sat and 1%, rounded up to a
 * msat (the core's `SwapLimits::usual`, which the view has no call for).
 */
export const usualFeeMsat = (amount: number): number => 100_000 + Math.ceil(amount / 100);

/**
 * Said before paying a provider's `fee` on `amount` above the `usual` one:
 * paid if the person agrees, never refused for it. None at or below it.
 */
export function highFee(fee: number, amount: number, usual: number): string | null {
  if (fee <= usual) return null;
  return `High fee: ${share(fee, amount)} of the amount, more than the usual ${msat(usual)}. Pay only if that's fine with you.`;
}

/** The relative part of a fee: `ppm` of `amount`, rounded up to a msat. */
export const relativeFee = (amount: number, ppm: number): number => Math.ceil((amount * ppm) / 1_000_000);

/** What a hub's raised fees mean for paying there (Words.kt `RAISED_MEANS`). */
export const RAISED_MEANS = "This hub raised its fees since your contract there opened. Nothing is paid there until you approve them.";

/** What the reserve is, said behind its (i). */
export const RESERVE_MEANS =
  "The reserve is yours, not a fee, and counts in your balance. It stays in the contract until it ends, so it can't be spent before: it pays the Bitcoin fees if you ever recover your money without the hub. When the contract ends, it is yours to spend again.";

/**
 * What a fee's rate says of it, as lines that add up to its total: the base fee, the rate on the amount, the notes made at their fee each, and what is left, rounding. Null when it has no rate, or its terms are more than the fee: then nothing is said rather than lines that do not add up (Fees.kt `moreLines`).
 */
export function moreLines(fee: FeeBreakdown): [string, number][] | null {
  const rate = fee.rate;
  if (!rate) return null;
  const relative = relativeFee(fee.amount, rate.ppm);
  const terms = rate.base_msat + relative;
  if (terms > fee.fee) return null;
  const notes = fee.noteMsat === 0 ? 0 : Math.floor((fee.fee - terms) / fee.noteMsat);
  const made = notes * fee.noteMsat;
  const rounding = fee.fee - terms - made;
  const lines: [string, number][] = [];
  if (rate.base_msat > 0) lines.push(["Base fee", rate.base_msat]);
  if (relative > 0) lines.push([`${percent(rate.ppm)} × ${msat(fee.amount)}`, relative]);
  if (notes > 0) lines.push([`${notes === 1 ? "1 note" : `${notes} notes`} × ${msat(fee.noteMsat)}`, made]);
  if (rounding > 0) lines.push(["Rounding", rounding]);
  return lines.length ? lines : null;
}
