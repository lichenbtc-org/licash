// What Send decides without a screen: where it is opened to (cashing out a
// hub's notes, paying a link), what a payout takes, how a block explorer is
// linked. After Android's Send.kt; the words are Android's.

import { digits, feeOf, msat, sat, shortHost } from "./format";
import { explorerChoice, explorerProblem, pageStore } from "./prefs";
import type { Balance, Failure, Hub, LnurlPay, Network, PayoutQuote, PayoutRange } from "./types";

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
  /** Only a bearer note to take, scanned or pasted: no paying, no making. */
  bearerOnly?: boolean;
}

const SEND = "send:";

/** The route's sub-page that opens Send as `intent` says: none, a plain Send. */
export function sendSub(intent: SendIntent): string | undefined {
  const params = new URLSearchParams();
  if (intent.cashOut) params.set("hub", intent.cashOut);
  if (intent.amount !== undefined) params.set("amount", String(intent.amount));
  if (intent.link) params.set("link", intent.link);
  if (intent.own) params.set("own", intent.own);
  if (intent.bearerOnly) params.set("take", "bearer");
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
    bearerOnly: params.get("take") === "bearer" || undefined,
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

/** The modes of Send's first step: an address or invoice, scanned, pasted, typed or picked from the contacts, and a bearer note made (Send.kt `ADDRESS_OR_INVOICE`, `BEARER_NOTE`). */
export const ADDRESS_OR_INVOICE = "Address or invoice";
export const BEARER_NOTE = "Bearer note";

/**
 * How a Licash code starts in every wallet of a network, after its prefix
 * (`licash1`, `tlicash1`): the version (`q`), the network's byte, and the
 * first byte of the address, a compressed key's 2 or 3, bar its last bit.
 * Four characters of 5 bits, the same in all, so not shown.
 */
const SAME_CHARS = 4;
/** How many characters of the wallet's own address a shortened code shows, and of its checksum's end. */
const OWN_CHARS = 6;
const END_CHARS = 6;

const LICASH_PREFIX = /^t?licash1/;

/** The text of the code `code` alone: no scheme or amount, in lower case. */
const licashBody = (code: string): string => code.trim().replace(/^[^:]*:/, "").replace(/\?.*$/, "").toLowerCase();

/** Whether `text` is a Licash code, with or without its scheme. */
export const isLicashCode = (text: string): boolean => LICASH_PREFIX.test(licashBody(text));

/**
 * A payment code shortened to what tells wallets apart: its text without
 * scheme or amount, as a QR code's in upper case too. A Licash code shows
 * its prefix, the first characters of the wallet's address (past those all
 * share) and the end of its checksum; any other, a Bitcoin address, its two
 * ends. As Android's `shortCode`.
 */
export const shortCode = (code: string): string => {
  const text = licashBody(code);
  const prefix = LICASH_PREFIX.exec(text)?.[0];
  if (prefix === undefined || text.length <= prefix.length + SAME_CHARS + OWN_CHARS + END_CHARS) return shortAddress(text);
  const data = text.slice(prefix.length);
  return `${prefix}…${data.slice(SAME_CHARS, SAME_CHARS + OWN_CHARS)}…${data.slice(-END_CHARS)}`;
};

/** How long a payment on Bitcoin takes to count, `depth` blocks deep, of `blockSecs` each. */
export const arrives = (depth: number, blockSecs = 600): string => `about ${Math.max(1, Math.round(((depth + 1) * blockSecs) / 60))} min`;

/** Whether the service of `pay` takes `amount` msat. */
export const takes = (pay: LnurlPay, amount: number | null): boolean => amount !== null && amount > 0 && amount >= pay.min_msat && amount <= pay.max_msat;

/** What the service of `pay` takes, in words. */
export const takesWords = (pay: LnurlPay): string => `From ${msat(pay.min_msat)} to ${msat(pay.max_msat)}`;

/** What a payment handed over to finish by itself asks of the owner: nothing. */
export const FINISHES_BY_ITSELF = "It finishes by itself, even with the app closed. You're told once it's done.";

/** A provider's offer to choose from: what it costs (its fee and share, the main figure), what it is called, a word more, whether it is the one chosen. */
export interface Offer {
  name: string;
  cost: string;
  detail: string | null;
  current: boolean;
}

/** A payout offer in the list of providers. */
export function payoutOffer(o: PayoutQuote, current: string): Offer {
  return { name: o.provider_name ?? shortHost(o.provider), cost: feeOf(o.fee_msat, o.amount * 1000), detail: null, current: o.provider === current };
}

/**
 * The base of the block explorer of `network`, as Android links it: the one
 * chosen in Settings (an address, or none), else the network's own, none for
 * a network of tests of one's own.
 */
export function explorerBase(network: Network | null, choice: string = explorerChoice(pageStore())): string | null {
  const chosen = choice.trim();
  if (chosen === "") return null;
  if (chosen !== "default") return explorerProblem(chosen) === null ? chosen.replace(/\/+$/, "") : null;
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

// ---- U7: a payment that finds too little to pay with (Send.kt, Words.kt, Format.kt) ----

/** An amount as the core says it, in sat with up to three decimals: `1500`, `0.5`. */
const SAID = "\\d+(?:\\.\\d{1,3})?";
const NO_PAYOUT = new RegExp(`^no swap provider found pays (${SAID}) sat out on Bitcoin now$`);
const NO_MOVE = new RegExp(`^no swap provider found moves (${SAID}) sat from \\S+ to \\S+ now$`);
/** The core's reason when no hub a code names holds the amount and its fee, with where to pay on Bitcoin instead, if the code says. */
const NO_HUB = new RegExp(`^no hub it names is one trusted holding (${SAID}) sat and the fee(?:: pay \\S+ on Bitcoin)?$`);
const NO_SWAP = new RegExp(`^no hub it names is one trusted holding ${SAID} sat and the fee(?:: pay \\S+ on Bitcoin)?, and no swap provider found brings ${SAID} sat to \\S+ now$`);
const AMOUNT = /\b(\d{4,}(?:\.\d{1,3})?) sat\b/g;

/** An amount as the core says it (sat, up to three decimals), as the app says it. */
function said(sats: string): string {
  const n = Number(sats);
  return Number.isFinite(n) ? msat(Math.round(n * 1000)) : `${sats} sat`;
}

/** The core's "on Bitcoin", said as the app says the rail (Format.kt `onchain`). */
const onchain = (reason: string): string => reason.replace(/\b(an? )?address on Bitcoin\b/g, "$1onchain address").replace(/\bon Bitcoin\b/g, "onchain");

/** A reason the core gives, in the app's words (Format.kt `plain`). */
export function plain(reason: string): string {
  const no = (re: RegExp) => re.exec(reason);
  let m = no(NO_PAYOUT);
  if (NO_PAYOUT.test(reason)) return NO_PAYOUT_SAID;
  m = no(NO_MOVE);
  if (m) return `No one can move ${said(m[1]!)} between your hubs right now. Try less, or later.`;
  if (NO_SWAP.test(reason)) return "Your money is at another hub than the payee's, and no one can move it there right now. Try later.";
  m = no(NO_HUB);
  if (m) return `Your balance can't pay ${said(m[1]!)} and its fee here.`;
  const trouble = hubTrouble(reason);
  if (trouble) return trouble;
  const out = onchain(reason.replace(AMOUNT, (_, n: string) => said(n)));
  return out.charAt(0).toUpperCase() + out.slice(1);
}

/** Said of a hub that cannot be reached (Format.kt `HUB_UNREACHABLE`). */
export const HUB_UNREACHABLE = "Couldn't reach the hub. Try again.";
/** Said of an address that is no hub (Format.kt `NO_HUB_THERE`). */
export const NO_HUB_THERE = "No hub at that address. Check it.";
/** Said of a hub that speaks another version of the protocol (Format.kt `HUB_OTHER_VERSION`). */
export const HUB_OTHER_VERSION = "This hub runs a different version.";

const BAD_ADDRESS = /hostname lookup|failed to lookup|\bdns\b|name or service not known|no such host|invalid (url|uri|host|port)|relative url without a base|empty host|unsupported scheme/i;
const OTHER_VERSION = /keyset framing|unsupported .*version|protocol version/i;
const UNREACHABLE = /timed out|timeout|hidden service circuit|over Tor:|connection (refused|reset|closed|failed)|unreachable|error sending request|is unavailable|no route to host|could not connect/i;

/** What a failure to reach a hub says, said plainly, or null if `reason` is no such failure (Format.kt `hubTrouble`). */
export function hubTrouble(reason: string): string | null {
  if (BAD_ADDRESS.test(reason)) return NO_HUB_THERE;
  if (OTHER_VERSION.test(reason)) return HUB_OTHER_VERSION;
  if (UNREACHABLE.test(reason)) return HUB_UNREACHABLE;
  return null;
}

/** What went wrong, for the user (Format.kt `explain`). */
export function explain(f: Failure): string {
  if (f.kind === "outside_range") return payoutRangeSaid({ least: Number(f.least), most: Number(f.most) }, null);
  if (f.kind === "contract_ends_soon") return contractEndsSoonSaid(String(f.hub));
  if (f.kind === "unprotected") return MOVE_UNPROTECTED;
  if (f.kind === "insufficient") return `Not enough: ${msat(Number(f.needed_msat))} needed, ${msat(Number(f.available_msat))} available.`;
  if (f.kind === "invalid" || f.kind === "unavailable" || f.kind === "failed") return plain(typeof f.reason === "string" ? f.reason : f.message);
  return plain(f.message);
}

const reasonOf = (f: Failure): string => (typeof f.reason === "string" ? f.reason : f.message);

/** Whether `f` says no swap provider pays the amount out on Bitcoin now. */
export const noPayout = (f: Failure): boolean => f.kind === "invalid" && NO_PAYOUT.test(reasonOf(f));

/** Whether `f` says the wallet has no hub it trusts that holds notes: nothing in Licash to pay an address from. */
export const noNotesHeld = (f: Failure): boolean => f.kind === "invalid" && reasonOf(f) === "no hub trusted holds notes";

/** Whether `f` says the notes at the hub pay nothing once its fee is taken, none held included: too little, as Android's `coinFallback` reads it. */
export const nothingAfterFees = (f: Failure): boolean =>
  f.kind === "invalid" && reasonOf(f).startsWith("Can't send from the ") && reasonOf(f).endsWith(" at this hub after fees.");

/** Whether `f` says no hub the code names holds the amount and its fee: the payer holds too little there. */
export const noHub = (f: Failure): boolean => f.kind === "invalid" && NO_HUB.test(reasonOf(f));

/** Said when a move to notes would not be protected by the contracts there (Format.kt `MOVE_UNPROTECTED`). */
export const MOVE_UNPROTECTED = "Your contracts would not protect this move right now.";

/** Said when no one pays out, and the range they would is not known (Format.kt `NO_PAYOUT_SAID`). */
export const NO_PAYOUT_SAID = "No one can send onchain right now. Try later.";

/** What may be sent onchain now, said once `asked` is outside it: the least it takes, or the most, whichever it passes; both if not known (Format.kt `payoutRangeSaid`). */
export function payoutRangeSaid(range: PayoutRange, asked: number | null): string {
  if (asked !== null && asked < range.least) return `The smallest onchain payment is ${sat(range.least)}.`;
  if (asked !== null && asked > range.most) return `The largest onchain payment is ${sat(range.most)}.`;
  return `Onchain payments here are ${digits(range.least)} to ${sat(range.most)}.`;
}

/** What the amount step says of what providers pay out, once it is known (Format.kt `payoutLeastSaid`). */
export const payoutLeastSaid = (range: PayoutRange): string => `The smallest onchain payment is ${sat(range.least)}`;

/** Said of a contract that ends before a lock a payout needs could be protected (Format.kt `contractEndsSoonSaid`). */
export const contractEndsSoonSaid = (hub: string): string => `Your contract at ${shortHost(hub)} ends too soon for this. Renew it first.`;

/** Said of a payout that failed: the sentence, its core reason kept for Advanced (Format.kt `payoutFailedSaid`, which has no `no_chain_source`: the app always reads a chain). */
export function payoutFailedSaid(f: Failure): string {
  if (f.kind === "unavailable") return "Couldn't reach the provider. Try again in a moment.";
  if (f.kind === "no_chain_source") return "No chain source is set. Add one in Settings.";
  return "The payment didn't go through.";
}

/** The amount nearest `asked` that `range` allows, if `asked` is outside it: raised to the least, or lowered to the most (Format.kt `nearestAllowed`). */
export function nearestAllowed(asked: number | null, range: PayoutRange | null): number | null {
  if (asked === null || range === null) return null;
  if (asked < range.least) return range.least;
  return asked > range.most ? range.most : null;
}

/** What a payment that finds too little to pay with is told to do about it. */
export type Lack = "offer" | "bitcoin" | "nothing" | "other";

/**
 * Where a payment that failed sends its payer (Words.kt `lack`). A vault
 * offered comes first, for `insufficient` or an empty balance, whatever else
 * went wrong. Then a balance too small with `bitcoin` held or coming: adding
 * it mends that. Otherwise only `noHub` with no notes at all is told to look
 * at bitcoin, or to receive: any other failure is said as it is.
 */
export function lack(insufficient: boolean, noHubs: boolean, notes: number, bitcoin: number, offered: boolean): Lack {
  if (offered && (insufficient || notes === 0)) return "offer";
  if (insufficient && bitcoin > 0) return "bitcoin";
  if (notes !== 0 || !(insufficient || noHubs)) return "other";
  return bitcoin > 0 ? "bitcoin" : "nothing";
}

/** Said after a payment found too little while `reserved` sat of the balance are reserves in vaults. */
export const heldBack = (insufficient: boolean, reserved: number): string | null =>
  insufficient && reserved > 0 ? `Your balance counts ${sat(reserved)} in reserve, which can't be spent until its contract ends.` : null;

/** Whether bitcoin held can be added to the balance now: a coin onchain, none being added, none paying for a protection being set up. */
export const addable = (b: Balance, opening: boolean): boolean => b.onchain > 0 && b.moving === 0 && !opening;

/** Why bitcoin held is not paid with yet, and what can be done: added now if `addable`, else only waited for; protected first if `offered`. */
export function addFirst(canAdd: boolean, offered: boolean): string {
  if (!canAdd) return "You pay from your balance, and your bitcoin is still on its way to it. Try again once it has arrived.";
  if (offered) {
    return "You pay from your balance. Open a contract with your bitcoin: it joins your balance, covered by a contract at your hub, for a fee.";
  }
  return "You pay from your balance. Open a contract with a coin of yours to use it here.";
}

/** A coin being added to the balance, before it can be paid with. */
export const ADDING = "It joins your balance once confirmed onchain, in about an hour. Pay then.";

/** What to do when nothing is held at all. */
export const RECEIVE_FIRST = "You pay from your balance, and it is empty. Receive some first.";

/** The title of the page of a payment that finds too little in the balance. */
export const notEnough = (notes: number): string => (notes > 0 ? "Not enough in your balance" : "Your bitcoin isn't in Licash yet");

/**
 * The most a hub charges on paying `amount` msat: its flat fee, and its fee
 * on the two notes a payment makes, the payee's and the change (Words.kt
 * `payingUpTo`).
 */
export function payingUpTo(hub: Pick<Hub, "fee_base_msat" | "fee_output_msat">): number {
  return hub.fee_base_msat + hub.fee_output_msat * 2;
}
