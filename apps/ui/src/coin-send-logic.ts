// What sending one coin onchain, whole, says (CoinSend.kt): a coin's row,
// the sheet's words, the quote's rows and how it ended. Nothing here draws
// or asks. Also when the Send page points to it instead of failing.

import { feeOf, sat } from "./format";
import { noNotesHeld, noPayout, shortAddress } from "./send-logic";
import type { CoinSendQuote, CoinSent, ContractOffer, ContractQuote, DepositCoin, Failure, NoOffer, SendableCoin } from "./types";

export const COIN_SEND_TITLE = "Send this coin onchain";
export const COIN_SEND_SAYS = "The whole coin goes to one address, the fee taken from it. Nothing is left over.";
export const COIN_SEND_FINAL = "Onchain payments cannot be undone.";
/** Said of a spend the network has not taken yet: the wallet broadcasts it again by itself. */
export const COIN_SENDING_SAYS = "Bitcoin did not take it yet. The app tries again on its own.";

/** Said before a coin held back for a forced close's fees is sent: not only by color, it is a line of its own. */
export const COIN_FEE_COIN_SAYS = "This coin pays the fees if a contract has to be closed without the hub. Without it, a forced close may have to wait for another coin.";

/** The warning to show before sending `c`, if it is the coin held back for fees. */
export const coinWarning = (c: SendableCoin): string | null => (c.fee_coin ? COIN_FEE_COIN_SAYS : null);

/** The group of the coins that can be sent, on the onchain page. */
export const COINS_GROUP = "Coins";

// ---- One coin's sheet: what can be done with it ----

export const MOVE_COIN_TITLE = "Move without protection";
/** Said before a coin moves to the hub with no contract to recover it: the risk, in words. */
export const MOVE_COIN_SAYS =
  "In your balance, it is held at your hub: if the hub fails or refuses to pay, it is lost. A contract recovers it onchain instead. The coin moves in whole, never joined with another.";
export const MOVE_COIN_CHOOSE = "Coin";
export const moveCoinLabel = (c: SendableCoin): string => `Move ${sat(c.value)}`;

/** The coin moved when none is chosen: the largest (the first of equals). */
export const largestCoin = (coins: SendableCoin[]): SendableCoin | null => coins.reduce<SendableCoin | null>((best, c) => (!best || c.value > best.value ? c : best), null);

/**
 * What a coin's sheet says of a contract for it: `open` it (the offer is
 * quoted and a contract takes this coin whole), `no-fit` (offered, but none
 * takes this coin whole), `not-offered` with the reason, or nothing: no
 * contracts here, or the fit still being worked out.
 */
export type CoinContract = { kind: "open"; quote: ContractQuote } | { kind: "no-fit" } | { kind: "not-offered"; why: NoOffer | null } | null;

export function coinContract(vaults: boolean, offer: ContractOffer | null, fits: DepositCoin[] | null, coin: SendableCoin): CoinContract {
  if (!vaults) return null;
  if (offer?.type === "quoted") {
    if (!fits) return null;
    return fits.some((f) => f.outpoint === coin.coin) ? { kind: "open", quote: offer.quote } : { kind: "no-fit" };
  }
  return { kind: "not-offered", why: offer?.why ?? null };
}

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

export const COINS_INSTEAD_TITLE = "Can't send onchain from Licash right now";
export const COINS_INSTEAD_SAYS = "Your bitcoin onchain can be sent from Money, one coin at a time.";
export const COINS_INSTEAD_ACTION = "See coins";

/** The button, on a page about a payment to an address that Licash cannot make now, to the coins that can be sent whole instead. */
export const SEE_COINS = "Send a coin onchain instead";

/** Whether a payout that failed is told to look at the coins instead: no swap provider pays it out, or no hub holds notes to pay it from, and a coin can be sent whole. */
export const coinsInstead = (f: Failure, coins: number): boolean => (noPayout(f) || noNotesHeld(f)) && coins > 0;
