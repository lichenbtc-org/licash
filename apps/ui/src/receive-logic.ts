// What Receive offers beyond its tabs, and says of it, apart from how it
// draws it (Receive.kt `Way`, `closedWays`, `donationWords`, `buyNameLabel`).

import { msat, percent } from "./format";
import type { DonationAddress, Scanned } from "./types";

/** The ways under Other: each its label, who pays it and a testid (Receive.kt `Way`). */
export type MoreWay = "silent" | "donations" | "address";

export const MORE: Record<MoreWay, { label: string; says: string }> = {
  silent: { label: "Silent payment address", says: "Wallets paying silent payments, onchain" },
  donations: { label: "Donation address", says: "Any Lightning wallet, again and again, even while you're offline" },
  address: { label: "Lightning Address", says: "Any Lightning wallet, again and again, into your bridge account" },
};

/** The tabs of Receive, in order: the last lists the other ways (Receive.kt `TAB_NAMES`). */
export type Tab = "licash" | "lightning" | "onchain" | "other";

/**
 * The tab standing out: Other while its list is `listing`, or while one of its
 * ways is shown; else the tab of `way` (Receive.kt `tabIndex`).
 */
export const tabOf = (way: string, listing: boolean): Tab => (!listing && (way === "licash" || way === "lightning" || way === "onchain") ? way : "other");

/**
 * Whether the wallet's Licash code can be paid: only with a hub added. `hubs` is
 * null while the list is still loading, and none is open then either.
 */
export const licashCodeOpen = (hubs: readonly unknown[] | null): boolean => hubs !== null && hubs.length > 0;

/** Said in place of the Licash code while no hub is added: nobody can pay it. */
export const NO_HUB = "Add a hub to get a Licash address.";

/** Whether Receive's Onchain tab warns that silent payments need a hub: the hubs are loaded and none is added. */
export const silentNeedsHub = (hubs: readonly unknown[] | null): boolean => hubs !== null && hubs.length === 0;

/** Said on the Onchain tab while no hub is added (the same words as Android's). */
export const SILENT_NEEDS_HUB = "Silent payments are found once you add a hub. Payments to this address arrive without one.";

/** Said in place of the Licash code while the hubs are still loading. */
export const LOADING_HUBS = "Loading your hubs…";

/** Where Add a hub leads: Settings, Hubs. */
export const ADD_HUB_ROUTE = { page: "settings", sub: "hubs" } as const;

/**
 * What identifies the hubs of the wallet, so a Licash code made for others is
 * not shown for these: the codes of a hub list that changed are let go of.
 */
export const hubsKey = (hubs: readonly { url: string }[] | null): string => (hubs ?? []).map((h) => h.url).join(",");

/** The sub-page of Receive's route that opens it on Onchain. */
export const ONCHAIN_SUB = "onchain";

/**
 * The way Receive opens on: Onchain if its route says so (a hub page asking for
 * an address on Bitcoin) and the wallet has one, else the wallet's code (Receive.kt `shownWay`).
 */
export const initialWay = (sub: string | undefined, onchain: boolean): "licash" | "onchain" => (sub === ONCHAIN_SUB && onchain ? "onchain" : "licash");

export interface Offer {
  /** A hub of the wallet indexes silent payments. */
  silent: boolean;
  /** A swap provider takes donations to the wallet. */
  donations: boolean;
  /** An account at a bridge has a Lightning Address. */
  address: boolean;
}

/** The ways to be paid under Other, in Android's order. */
export const openWays = (offer: Offer): MoreWay[] => [...(offer.silent ? (["silent"] as const) : []), ...(offer.donations ? (["donations"] as const) : []), ...(offer.address ? (["address"] as const) : [])];

/**
 * The ways not open now, each with why: said grayed out under the others,
 * so none is a mystery. `looking` while providers are still asked for
 * donations. (A bridge's address is offered only if there is one.)
 */
export function closedWays(offer: Offer, looking: boolean): { way: MoreWay; why: string }[] {
  const closed: { way: MoreWay; why: string }[] = [];
  if (!offer.silent) closed.push({ way: "silent", why: "Your hubs don't index silent payments" });
  if (!offer.donations) closed.push({ way: "donations", why: looking ? "Looking for a provider…" : "No provider takes donations now" });
  return closed;
}

/**
 * Whether Lightning is offered, `found` saying whether a provider takes it: while
 * still unknown (null) it is, so that a tap on it asks the amount at once rather
 * than waiting on providers; closed once none is found (Receive.kt `lightningOpen`).
 */
export const lightningOpen = (found: boolean | null): boolean => found !== false;

/** Said in place of Lightning's tab once no provider takes it (Receive.kt `closedWays`). */
export const NO_LIGHTNING = "No provider takes Lightning now";

/** The most characters of an invoice's memo, as the hub takes it (Receive.kt `MAX_MEMO`). */
export const MAX_MEMO = 100;

/** What is typed as a memo: its words, one space apart, none if blank (Receive.kt `memoOf`). */
export const memoOf = (typed: string): string | null => typed.split(/\s+/).filter(Boolean).join(" ").slice(0, MAX_MEMO).trim() || null;

/**
 * What the payer of an invoice asked for an amount pays, and what the wallet
 * gets of it, all in msat: in words, those differing from the amount only (Receive.kt `invoiceWords`).
 */
export function invoiceWords(amount: number, asks: number, gets: number): string | null {
  const lines = [asks !== amount ? `The payer pays ${msat(asks)}` : null, gets !== asks ? `You get ${msat(gets)}, the provider's fee taken` : null].filter(Boolean);
  return lines.length ? lines.join("\n") : null;
}

/**
 * What an invoice shown (`request`) asks of the wallet: its payment waits on the
 * wallet's claim, minutes at most, then goes back to its payer (Receive.kt `invoiceOnlineWords`).
 */
export const invoiceOnlineWords = (way: string, request: string | null | undefined): string | null =>
  way === "lightning" && request ? "Keep Licash open and online until it's paid, or the payment goes back to the payer." : null;

/** Receive's entry to a bearer note pasted or scanned: its own screen, Take a bearer note, which reads nothing else (Receive.kt `takeBearer`). `sub` is `sendSub({ bearerOnly: true })`. */
export const TAKE_BEARER = { label: "Take a bearer note", route: { page: "send", sub: "send:take=bearer" } as const };

/** What a payment file chosen says when it holds no payment (Handover.kt `NOT_LICASH`). */
export const NOT_LICASH = "Not a Licash file: it holds no payment.";

/** What a payment file chosen in Receive is, by what `scanned` read it as: a payment is taken here, a bearer note is shown by Send, anything else is not ours. */
export const fileWay = (read: Scanned["type"]): "payment" | "bearer" | "other" => (read === "payment" ? "payment" : read === "bearer" ? "bearer" : "other");

/**
 * Whether what is received `way` is held on a hub's word alone: paid into a
 * hub, as notes, with no vault protecting or being set up. Not what is paid
 * onchain, hers, nor into a bridge account (Receive.kt `unprotectedWay`).
 */
export const unprotectedWay = (way: string, vault: boolean): boolean => (way === "licash" || way === "lightning" || way === "donations") && !vault;

/** Said under the address of a way that is held on a hub's word (Funding.kt `RECEIVED_UNPROTECTED`). */
export const RECEIVED_UNPROTECTED = "No contract yet: what you receive is held by your hub, not protected.";

/** What a donation address takes and costs, and who pays it on, in words. */
export function donationWords(a: DonationAddress): string {
  const by = a.name ?? a.provider.replace(/^[a-z]+:\/\//, "").replace(/\/+$/, "");
  const fee = [a.fee_base_msat > 0 ? msat(a.fee_base_msat) : null, a.fee_ppm > 0 ? percent(a.fee_ppm) : null].filter(Boolean).join(" + ");
  const paid = fee ? `Paid to you by ${by}, less its fee of ${fee}.` : `Paid to you by ${by}, with no fee.`;
  if (!a.reachable) return `${paid} It isn't answering right now: payers may be refused until it does.`;
  return a.stocked ? paid : `${paid} It can't take donations right now: payers are refused until it can.`;
}

/** A name registered for an LNURL: shown only for the address it was registered for. */
export type Registered = { lnurl: string; name: string | null };

/** The Lightning Address of `a` to show and copy: as registered when shown, else as kept. The QR keeps the LNURL. */
export const donationName = (a: DonationAddress, registered: Registered | null): string | null => (registered?.lnurl === a.lnurl ? registered.name : null) ?? a.address;

/** What buying the Lightning Address of `a` is offered as, if it is: a new one costs something, none is registered, the provider answers. */
export const buyNameLabel = (a: DonationAddress, registered: Registered | null): string | null =>
  a.name_fee_msat > 0 && a.reachable && donationName(a, registered) === null ? `Get a Lightning Address (${msat(a.name_fee_msat)})` : null;

/** What a donation address takes at once, as a range. */
export const donationRange = (a: DonationAddress): string => `${msat(a.min_msat)} to ${msat(a.max_msat)}`;
