// Moving notes from one hub to another through a swap provider, what the
// sheet works out (after Android's Move.kt, Format.kt `msatOf`, Words.kt
// `feeRose`). Nothing here draws or asks.

import { breakdown, type FeeBreakdown } from "./fees";
import { msat, msatOf } from "./format";
import type { MoveQuote } from "./types";

/** The amount to move, in msat: what was typed if it is more than nothing, else all (none). */
export const amountOf = (typed: string): number | null => {
  const amount = msatOf(typed);
  return amount !== null && amount > 0 ? amount : null;
};

/** Said when a provider's fee rose since its quote: nothing was paid, the new price is the owner's to accept (Words.kt `feeRose`). */
export const feeRose = (agreed: number, asked: number): string =>
  `The fee went up from ${msat(agreed)} to ${msat(asked)} since it was quoted. Nothing was paid: see the new price to accept it.`;

/** The offers in the order they are tried: the chosen first, then the rest as preferred. */
export const tried = (offers: MoveQuote[], chosen: number): MoveQuote[] => (offers[chosen] ? [offers[chosen]!, ...offers.filter((_, i) => i !== chosen)] : offers);

/** What a move's fee is made of: the hub's lock fee and the provider's, if the lock fee is within the quoted fee (Move.kt). */
export function moveFee(quote: MoveQuote): FeeBreakdown {
  const split: [string, number][] =
    quote.lock_fee_msat <= quote.fee_msat
      ? [
          ["Hub lock fee", quote.lock_fee_msat],
          ["Swap provider", quote.fee_msat - quote.lock_fee_msat],
        ]
      : [];
  return breakdown(quote.amount_msat, quote.fee_msat, {
    components: split,
    explanation: "The hub lock fee is separate from the provider's quoted cost. No separate miner fee or base/rate terms were supplied.",
  });
}
