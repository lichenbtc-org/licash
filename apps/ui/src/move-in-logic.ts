// Moving one coin on Bitcoin to Licash, in one chooser (MoveIn.kt): the hub
// it goes to, then adding it to the balance there or opening a contract. One
// is recommended, from what the live contracts at that hub have room for.
// Nothing here draws or asks.

import { sat } from "./format";
import type { ContractQuote, DepositCoin, Hub, SendableCoin } from "./types";
import { notOffered } from "./vault-logic";

export const MOVE_COIN_TITLE = "Move to Licash";
/** Said on the coin's own sheet, over its two actions. */
export const MOVE_COIN_SAYS = "Move it to Licash to use it there.";
/** Said on the coin's sheet when there is no hub to move it to (MoveIn.kt `MOVE_COIN_NO_HUB`). */
export const MOVE_COIN_NO_HUB = "No hub to move it to.";
export const MOVE_COIN_TOO_SMALL = "This coin is too small to bring in here.";
export const MOVE_HUB_TAKES_NONE = "This hub takes no coins now.";
export const MOVE_COIN_CHOOSE = "Coin";
export const MOVE_HUB_CHOOSE = "Hub";
export const moveCoinLabel = (c: SendableCoin): string => `Move ${sat(c.value)}`;

/** What a move waits on, as the core's call comes to it: said while it lasts (Engine.kt `MOVE_SETTING_UP`). */
export const MOVE_SETTING_UP = "Setting it up with the hub";

/** The two ways a coin moves: into the balance at a hub, or paying for a contract there. */
export type MoveWay = "add" | "open";
export const MOVE_WAYS: { way: MoveWay; title: string; says: string }[] = [
  { way: "add", title: "Add to balance", says: "Faster and cheaper" },
  { way: "open", title: "Open a contract", says: "Protects it as well" },
];

/** The coin moved when none is chosen: the largest (the first of equals). */
export const largestCoin = (coins: SendableCoin[]): SendableCoin | null => coins.reduce<SendableCoin | null>((best, c) => (!best || c.value > best.value ? c : best), null);

/**
 * The hubs a coin can move to: those that open contracts, as they were added. Of none that do,
 * all: a swap provider may take the deposit for a hub that does not, and the core says if none does.
 */
export const moveHubs = (hubs: Hub[]): Hub[] => {
  const says = hubs.filter((h) => h.contracts !== null);
  return says.length ? says : hubs;
};

/**
 * The hub a move is to start at, of `hubs` ({@link moveHubs}): the first whose live
 * contracts have room for the coin (`rooms`, by URL, of `HubCover.room`), else the first.
 */
export const defaultMoveHub = (hubs: Hub[], rooms: Record<string, number>, coin: number): Hub | null =>
  hubs.find((h) => (rooms[h.url] ?? 0) >= coin) ?? hubs[0] ?? null;

/** The way recommended, and why in a line, if there are two to choose from. */
export interface MoveAdvice {
  way: MoveWay;
  why: string | null;
}

/**
 * What to recommend for a coin at a hub: adding it when the live contracts there have room for
 * it (`roomy`), else a contract of its own when the hub opens one for it (`canOpen`) and it is
 * not `costly` (more than half the coin, as Home says); with only adding left, nothing to say.
 * `live`: the contracts there are more than none.
 */
export function moveAdvice(roomy: boolean, canOpen: boolean, live: boolean, costly: boolean): MoveAdvice {
  if (roomy) return { way: "add", why: "Your contract covers it" };
  if (canOpen && costly) return { way: "add", why: notOffered({ type: "costly" }, () => "") };
  if (canOpen) return { way: "open", why: live ? "Your contracts would not cover it" : "No contract covers it yet" };
  return { way: "add", why: null };
}

/** Whether a contract at `hub` can be opened with `coin`: the hub has room (`room` open) and its quote takes this coin whole (`fits`). Not before the quote is read. */
export const canOpenWith = (hub: Hub, room: "open" | "full" | "unfunded" | null, quote: ContractQuote | null, fits: DepositCoin[] | null, coin: SendableCoin): boolean =>
  hub.contracts !== null && room === "open" && quote !== null && !!fits && fits.some((f) => f.outpoint === coin.coin);

/** What a coin at a hub can be offered: both ways, either one, none, or not known yet. */
export type MoveOffer = "both" | "add" | "open" | "none" | "reading";

/**
 * What to offer: adding it (`addable`, as the quote of its cost says before the tap) and opening a
 * contract (`canOpen`). With neither, none once the contract's quote is read (`settled`), else not
 * known yet.
 */
export function moveOffer(addable: boolean, canOpen: boolean, settled: boolean): MoveOffer {
  if (addable && canOpen) return "both";
  if (addable) return "add";
  if (canOpen) return "open";
  return settled ? "none" : "reading";
}
