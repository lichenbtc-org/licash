// Dust a hub or a bridge holds for the wallet that is too small to pay out at
// all, which can only be donated to the hub or to the bridge's operator: what
// is said of it, in one place, for the Balance page, a bridge's page and the
// Activity lines of a donation.

import { msat, msatDigits, shortHost } from "./format";
import type { Bridge, BridgeLine, Dust } from "./types";

export const DUST_MEANS = "Too little to send or withdraw. You can donate it to the hub, or to the bridge's operator, to empty your wallet.";
export const DUST_FINAL = "This can't be undone.";
export const DUST_CHANGED = "The balance changed, so nothing was donated. The list is reloaded.";

const trimmed = (url: string) => url.replace(/\/+$/, "");

/** The hub by its host as hubs are named everywhere, the bridge by its name. */
export const dustName = (d: Dust): string => (d.place === "hub" ? shortHost(d.url) : d.name);

export const dustRole = (d: Pick<Dust, "place">): string => (d.place === "hub" ? "hub" : "bridge operator");

/** What the confirmation shows, row by row: to whom, how much, what it costs and what stays. */
export function dustRows(d: Dust): [label: string, value: string, testid: string][] {
  return [
    ["To", `${dustName(d)}, ${dustRole(d)}`, "dust-to"],
    ["Amount", msat(d.amount_msat), "dust-amount"],
    ["Fee", msat(0), "dust-fee"],
    ["Left there", msat(0), "dust-left"],
  ];
}

export const DUST_UNANSWERED = "The bridge didn't answer. The donation is pending in Activity and is asked again later.";

/** Whether the core refused the donation because the balance is no longer that amount. */
export const staleDust = (message: string): boolean => message.includes("not the dust");

/** Whether a donation to a bridge was asked but not answered: it stays pending, asked again each round. */
export const unansweredDust = (d: Pick<Dust, "place">, failure: { kind: string }): boolean => d.place === "bridge" && failure.kind === "unavailable";

/** Who a donation went to: a bridge by its name, else any URL by its host. */
export function doneeName(url: string, bridges: Pick<Bridge, "url" | "name">[]): string {
  const bridge = bridges.find((b) => trimmed(b.url) === trimmed(url));
  return bridge?.name ?? shortHost(url);
}

/** What a line of a bridge account's activity is called. */
export const bridgeLineTitle = (l: Pick<BridgeLine, "incoming" | "dust_donation">): string => (l.dust_donation ? "Dust donation" : l.incoming ? "Received" : "Sent");

/** An amount of msat as typed into a sat field, exact and without grouping. */
export const satsText = (amount: number): string => msatDigits(amount).replace(/,/g, "");
