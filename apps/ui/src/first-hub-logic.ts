// Choosing a first hub (Hubs.kt `recommendedHubs`, `noRoom`, `pick`): the hubs
// a build recommends for a network, and why one is no place to start at.

import { configured, type Known, type Recommended } from "./recommended-hubs";
import type { Network } from "./types";

export type { Known };

/**
 * The hubs recommended on `network` by this build (`recommended-hubs.ts`), to
 * start with in a tap, the most recommended first: the first with room for a
 * vault that answers is used. None where the build names none; then hubs are
 * looked for instead.
 */
export const recommendedHubs = (network: Network | null, config: Recommended = configured()): Known[] => (network ? (config[network] ?? []) : []);

/** Whether a hub has room for a new vault, as it says (the core's `contract_room`). */
export type Room = "open" | "full" | "unfunded";

/** Why not to start at a hub that opens vaults or not (`opens`) with `room`: none if it has room, or says nothing of it (Hubs.kt `noRoom`). */
export function noRoomWhy(opens: boolean, room: Room | null): string | null {
  if (!opens) return "It opens no contracts.";
  if (room === "full") return "No room for new contracts right now.";
  if (room === "unfunded") return "It can't fund new contracts right now.";
  return null;
}

/** The hub to start at of `hubs`, in the order recommended: the first not known to have no room (`full`, by URL, why not). None if all are. */
export const pick = (hubs: Known[], full: Record<string, string>): Known | null => hubs.find((h) => !(h.url in full)) ?? null;

/** Said under a recommended hub's name. */
export const HUB_SAYS = "Holds your balance and moves it for you.";
