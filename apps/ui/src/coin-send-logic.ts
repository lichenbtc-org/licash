// What sending one coin onchain, whole, says (CoinSend.kt): a coin's row,
// the sheet's words, the quote's rows and how it ended. Nothing here draws
// or asks. Also when the Send page points to it instead of failing.

import { feeOf, sat } from "./format";
import { noNotesHeld, noPayout, shortAddress } from "./send-logic";
import type { CoinSendQuote, CoinSent, Failure, SendableCoin } from "./types";

export const COIN_SEND_TITLE = "Send this coin onchain";
export const COIN_SEND_SAYS = "The whole coin goes to one address, the fee taken from it. Nothing is left over.";
export const COIN_SEND_FINAL = "Onchain payments cannot be undone.";
/** Said of a spend the network has not taken yet: the wallet broadcasts it again by itself. */
export const COIN_SENDING_SAYS = "Bitcoin did not take it yet. The app tries again on its own.";

/** Said before a coin held back for a forced close's fees is sent: not only by color, it is a line of its own. */
export const COIN_FEE_COIN_SAYS = "This coin pays the fees if a contract has to be closed without the hub. Without it, a forced close may have to wait for another coin.";

/** The same where a contract holds no reserve of hers (`noReserve`): her coins alone pay for forcing it closed. */
export const COIN_FEE_COIN_NO_RESERVE_SAYS =
  "This coin pays the fees if a contract has to be closed without the hub, and a contract of yours has no reserve to pay them. Without onchain coins you can't force it closed at all, and if the hub fails to close it you would have to add coins by its deadline.";

/** The warning to show before sending `c`, if it is the coin held back for fees. */
export const coinWarning = (c: SendableCoin, noReserve = false): string | null => (c.fee_coin ? (noReserve ? COIN_FEE_COIN_NO_RESERVE_SAYS : COIN_FEE_COIN_SAYS) : null);

/** The group of the coins that can be sent, on the onchain page. */
export const COINS_GROUP = "Coins";

/** A coin's row: its amount, and under it "Arriving" while it is in no block (none is shown then, as the core lists only coins found in one). */
export const coinRow = (c: SendableCoin): { title: string; sub: string | null } => ({ title: sat(c.value), sub: c.height > 0 ? null : "Arriving" });

/** What the quote shows, in order: what they get, the fee with its share of the coin, and where to. */
export function coinQuoteRows(q: CoinSendQuote): { label: string; value: string; tag: string }[] {
  return [
    { label: "They get", value: sat(q.pays), tag: "coin-pays" },
    { label: "Fee", value: feeOf(q.fee * 1000, (q.pays + q.fee) * 1000), tag: "coin-fee" },
    { label: "To", value: shortAddress(q.to), tag: "coin-to" },
  ];
}

/** How sending ended: done with the amount, or under way (not a failure) while the network has not taken it. */
export function coinSentOutcome(sent: CoinSent, q: CoinSendQuote): { mark: "done" | "waiting"; title: string; line: string } {
  return sent.sent ? { mark: "done", title: "Sent", line: sat(q.pays) } : { mark: "waiting", title: "Sending", line: COIN_SENDING_SAYS };
}

// ---- Send: when no provider pays out ----

export const COINS_INSTEAD_TITLE = "Can't send onchain from Licash now";
export const COINS_INSTEAD_SAYS = "No one can pay out onchain right now. Try later, or send a coin you hold onchain from the Onchain page.";
export const COINS_INSTEAD_ACTION = "See coins";

/** What a coin held onchain can do in Licash, said on its sheet (CoinSend.kt `COIN_USE_SAYS`). */
export const COIN_USE_SAYS = "Open a contract with it to use it in Licash.";

/** The button, on a page about a payment to an address that Licash cannot make now, to the coins that can be sent whole instead. */
export const SEE_COINS = "Send a coin onchain instead";

/** Whether a payout that failed is told to look at the coins instead: no swap provider pays it out, or no hub holds notes to pay it from, and a coin can be sent whole. */
export const coinsInstead = (f: Failure, coins: number): boolean => (noPayout(f) || noNotesHeld(f)) && coins > 0;
