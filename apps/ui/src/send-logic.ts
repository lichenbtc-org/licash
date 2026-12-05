// What Send decides without a screen: where it is opened to (cashing out a
// hub's notes, paying a link), what a payout takes, how a block explorer is
// linked. After Android's Send.kt; the words are Android's.

import { msat, sat, shortHost } from "./format";
import type { LnurlPay, Network, PayoutQuote } from "./types";

/** What opens Send: a hub to cash out of, a payment link, this wallet's own address it pays. */
export interface SendIntent {
  /** The hub whose notes are cashed out: only an onchain address is taken then. */
  cashOut?: string;
  /** Sat suggested to cash out, if fewer than all. */
  amount?: number;
  /** A payment to read at once, as if pasted. */
  link?: string;
  /** This wallet's own address `link` pays, said so. */
  own?: string;
}

const SEND = "send:";

/** The route's sub-page that opens Send as `intent` says: none, a plain Send. */
export function sendSub(intent: SendIntent): string | undefined {
  const params = new URLSearchParams();
  if (intent.cashOut) params.set("hub", intent.cashOut);
  if (intent.amount !== undefined) params.set("amount", String(intent.amount));
  if (intent.link) params.set("link", intent.link);
  if (intent.own) params.set("own", intent.own);
  return params.size ? SEND + params.toString() : undefined;
}

/** What a route's sub-page opens Send as: a plain Send for none or one unknown. */
export function sendIntent(sub: string | undefined): SendIntent {
  if (!sub?.startsWith(SEND)) return {};
  const params = new URLSearchParams(sub.slice(SEND.length));
  const amount = Number(params.get("amount"));
  return {
    cashOut: params.get("hub") ?? undefined,
    amount: params.has("amount") && Number.isInteger(amount) && amount > 0 ? amount : undefined,
    link: params.get("link") ?? undefined,
    own: params.get("own") ?? undefined,
  };
}

/** Bitcoin as a decimal amount of a link: whole sat as `0.00033000`. */
export const btc = (sats: number): string => (sats / 1e8).toFixed(8);

/** A link paying `address` the `sats` of what a vault asks of the coin that pays for it. */
export const bitcoinLink = (address: string, sats: number): string => `bitcoin:${address}?amount=${btc(sats)}`;

/**
 * What a hub of one vault asks of the coin that pays for it besides its
 * price, when the coin is cashed out to pay it: her part of the vault.
 */
export const FIXED_PART = 1_000;

/** A long address, its ends shown. */
export const shortAddress = (address: string): string => (address.length <= 20 ? address : `${address.slice(0, 10)}…${address.slice(-8)}`);

/** How long a payment on Bitcoin takes to count, `depth` blocks deep, of `blockSecs` each. */
export const arrives = (depth: number, blockSecs = 600): string => `about ${Math.max(1, Math.round(((depth + 1) * blockSecs) / 60))} min`;

/** Whether the service of `pay` takes `amount` msat. */
export const takes = (pay: LnurlPay, amount: number | null): boolean => amount !== null && amount > 0 && amount >= pay.min_msat && amount <= pay.max_msat;

/** What the service of `pay` takes, in words. */
export const takesWords = (pay: LnurlPay): string => `From ${msat(pay.min_msat)} to ${msat(pay.max_msat)}`;

/** What a payment handed over to finish by itself asks of the owner: nothing. */
export const FINISHES_BY_ITSELF = "It finishes by itself, even with the app closed. You're told once it's done.";

/** A provider's offer to choose from: what it is called, what it takes, whether it is the one chosen. */
export interface Offer {
  name: string;
  detail: string;
  current: boolean;
}

/** A payout offer in the list of providers. */
export function payoutOffer(o: PayoutQuote, current: string): Offer {
  const fee = o.fee_msat <= 0 ? "None" : msat(o.fee_msat);
  return { name: o.provider_name ?? shortHost(o.provider), detail: `Fees ${fee}, pays ${sat(o.amount)}`, current: o.provider === current };
}

/**
 * The base of the block explorer of `network`, as Android links it: none
 * for a network of tests of one's own.
 */
export function explorerBase(network: Network | null): string | null {
  switch (network) {
    case "bitcoin":
      return "https://mempool.space";
    case "signet":
      return "https://mempool.space/signet";
    case "mutinynet":
      return "https://mutinynet.com";
    default:
      return null;
  }
}

/** The page of the transaction `txid` at the explorer of `network`, if there is one. */
export function explorerLink(network: Network | null, txid: string): string | null {
  const base = explorerBase(network);
  return base ? `${base}/tx/${txid}` : null;
}

/** The page of the address `address` at the explorer of `network`, if there is one. */
export function explorerAddressLink(network: Network | null, address: string): string | null {
  const base = explorerBase(network);
  return base ? `${base}/address/${address}` : null;
}
