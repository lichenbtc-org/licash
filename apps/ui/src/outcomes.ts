// What a call that came to something feels like and says, in one place
// (Feel.kt's `confirm`/`reject` after the actions Android feels, and
// Engine.kt's notices of a vault closed or forced closed): the core given to
// the app is wrapped, so no screen repeats it.

import type { Core } from "./core";
import { feelConfirm, feelReject } from "./feel";
import { sat, shortHost } from "./format";
import { tell } from "./toast";
import type { Contract, Recovery } from "./types";

/** The calls Android feels the end of: a hub or bridge added, notes moved, a wallet made, a vault closed, a setting applied. */
export const FELT: ReadonlySet<string> = new Set([
  "create",
  "restore",
  "add_hub",
  "add_bridge",
  "adopt_bridge",
  "connect_app",
  "top_up_bridge",
  "withdraw_bridge",
  "revoke_app",
  "optimize_notes",
  "unfreeze_hub",
  "export_hub",
  "move_notes",
  "move_largest_to_licash",
  "move_coin_to_licash",
  "close_contract",
  "force_close_contract",
  "open_paid_contract",
  "approve_fees",
  "set_renew_limit",
  "reset_tor",
  "set_cold",
  "clear_cold",
  "consent_to_exit",
  "revoke_exit_consent",
]);

/** What a call that succeeded says over the screen, Android's words (Engine.kt), or none. */
export function saysOf(method: string, args: Record<string, unknown>, answer: unknown, reserve: number | null = null): string | null {
  switch (method) {
    case "close_contract":
      // `reserve` is the contract's own: none of hers (0) comes back with it; not known is said as with one.
      return reserve === 0 ? "Closed with the hub: your notes come back onchain once its transaction confirms" : "Closed with the hub: your notes and reserve come back onchain once its transaction confirms";
    case "force_close_contract": {
      const forced = answer as Partial<Recovery> | null;
      const claimed = forced?.claimed;
      if (typeof claimed !== "number") return "Forcing closed";
      // What the core says of its request's time, if it did (Engine.kt, the same words): a warning, no refusal.
      const by = forced?.request_deadline;
      const left = forced?.request_blocks_left;
      const time = typeof by === "number" && typeof left === "number" ? `. Its request must confirm by block ${by} (${left} ${left === 1 ? "block" : "blocks"} left).` : "";
      const late = time && forced?.past_safe_margin ? " Past the safe margin: it may not confirm in time; raise the fee if asked." : "";
      return `Forcing closed: ${sat(claimed)} claimed onchain${time}${late}`;
    }
    case "open_paid_contract": {
      const hub = (args.quote as { hub?: unknown } | undefined)?.hub;
      return typeof hub === "string" ? `Paying for a contract at ${shortHost(hub)}: it opens once its coin is onchain` : null;
    }
    default:
      return null;
  }
}

/** The reserve of contract `id` in the wallet's contracts, in sat: null where it cannot be told, which is not none. */
async function reserveOf(core: Core, id: unknown): Promise<number | null> {
  try {
    const all = await core.call<Contract[]>("contracts");
    return (Array.isArray(all) ? all.find((c) => c.id === id)?.reserve : null) ?? null;
  } catch {
    return null;
  }
}

/** `core` with the end of its actions felt and said. */
export function withOutcomes(core: Core): Core {
  return {
    ...core,
    async call<T>(method: string, args: Record<string, unknown> = {}): Promise<T> {
      const felt = FELT.has(method);
      try {
        const answer = await core.call<T>(method, args);
        if (felt) feelConfirm();
        const said = saysOf(method, args, answer, method === "close_contract" ? await reserveOf(core, args.id) : null);
        if (said) tell(said);
        return answer;
      } catch (e) {
        if (felt) feelReject();
        throw e;
      }
    },
  };
}
