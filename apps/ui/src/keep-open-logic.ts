// What a vault asks of an app that cannot watch while closed (the desktop
// app and the web page; Android's Watch.kt does it in the background): when
// to open it, and when to keep it open. Nothing here draws or asks.
//
// A vault nobody opens before its deadline ends on its own: the hub's
// default close pays her reserve back (none from graph 18, which has none) and
// the rest to the hub, so her notes stay at the hub unprotected (protection lost, no money). A forced close
// she started is different: its windows pass whether she is there or not,
// and money is lost if a false proof is not challenged in them.

import { sat } from "./format";
import { blocksSpan, publishWindow } from "./vault-logic";
import type { ContractExit, ContractSafety, Recovery, RecoveryStage } from "./types";

/**
 * The stages of a forced close in which an app that is closed can lose money:
 * her request is on chain (or being sent), the hub's answer to it, and the
 * proof it gives, to be checked and challenged within a window (Watch.kt
 * `DISPUTED`, with the request and the wait for the hub's answer before it).
 * Later ones pay by timelock, and the claim's own steps need no watching.
 */
const WATCHED: RecoveryStage[] = ["requesting", "requested", "answered", "asserted", "challenging", "challenged"];

export interface KeepOpen {
  /** The block the window now running ends at, if every forced close says; none if one does not. */
  until: number | null;
  /** How many forced closes ask it. */
  count: number;
}

/** What `recoveries` ask of the app now: to be kept open, or null where none is in a stage that needs it. */
export function keepOpen(recoveries: Recovery[]): KeepOpen | null {
  const on = recoveries.filter((r) => WATCHED.includes(r.stage));
  if (!on.length) return null;
  const ends = on.map((r) => (r.stage === "answered" ? r.deadline : r.next_at));
  const known = ends.filter((e): e is number => e !== null);
  return { until: known.length === on.length ? Math.max(...known) : null, count: on.length };
}

/** The banner's words: where the window ends, as far as the wallet and the chain's `height` say. */
export function keepOpenSays(k: KeepOpen, height: number, blockSecs: number): string {
  if (k.until === null || (height > 0 && k.until <= height)) return "Keep Licash open until the forced close is done";
  const block = `block ${k.until.toLocaleString("en-US")}`;
  return height > 0 ? `Keep Licash open until ${block} (about ${blocksSpan(k.until - height, blockSecs)} from now)` : `Keep Licash open until ${block}`;
}

/** The line shown when someone asks to close the app while a vault is being opened: what is paused, and that it goes on. */
export const OPENING_ASKS = "A contract is being opened. Closing Licash pauses it; it carries on when you open Licash again.";

/** What closing the app would interrupt now: a forced close (money can be lost), else a vault being opened (paused, not lost), else nothing. */
export function closeAsks(forced: KeepOpen | null, opening: boolean): string | null {
  if (forced) return CLOSE_ASKS;
  return opening ? OPENING_ASKS : null;
}

/** The line shown when someone asks to close the app while a forced close needs it open. */
export const CLOSE_ASKS = "A forced close is under way. If Licash is closed, a hub's false proof may go unchallenged in time, and money can be lost.";

function dateOf(seconds: number, now: number): string {
  const at = new Date(seconds * 1000);
  const sameYear = at.getFullYear() === new Date(now * 1000).getFullYear();
  const date = at.toLocaleDateString("en-US", { month: "short", day: "numeric", ...(sameYear ? {} : { year: "numeric" }) });
  return `${date}, ${at.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" })}`;
}

/** A notice's words: its title, its line, and what more is said behind its (i). */
export interface Said {
  title: string;
  text: string;
  more?: string;
}

/** What she closes to stop Licash looking after a contract: the tab, on the web; the app, elsewhere. */
const closed = (tab: boolean, what = "it"): string => (tab ? `A closed tab can't look after ${what}.` : `Closed, Licash can't look after ${what}.`);

/** The chain as the app knows it when it tells of something: its tip (0: not known), the seconds a block takes and the time now in seconds. */
export interface ChainNow {
  height: number;
  blockSecs: number;
  now: number;
}

/**
 * What a forced close held back by its fee says, by the reserve of its
 * contract (0: none, her own coins pay it; not known is as with one) and the
 * time its claim has (`publish_by`). Told long before it is read, so it names
 * a time of day, never a span (Watch.kt `feeCappedSays`).
 */
function feeCappedSays(reserve: number | null | undefined, publishBy: number | null | undefined, chain: ChainNow): string {
  const lead = reserve === 0 ? "A forced close needs a higher fee than the one set for it to get its claim onchain, paid from your coins." : "A forced close needs a higher fee than its reserve pays to get its claim onchain.";
  const window = publishWindow(publishBy, chain.height, chain.blockSecs);
  switch (window.kind) {
    case "left":
      return `${lead} Open Licash and allow it now: it has until about ${dateOf(chain.now + window.blocks * chain.blockSecs, chain.now)}.`;
    case "unknown":
      return `${lead} Open Licash and allow it now: how long it has left is not known.`;
    case "passed":
      return `${lead} Open Licash and allow it now: its time has run out, and the close fails if the hub takes back what it claimed first.`;
  }
}

/** What happens to a contract nobody came back to in time (the hub's default close). */
const ENDS_ON_ITS_OWN = "If you don't come back in time, it ends on its own: your balance stays at the hub, not protected, and the reserve comes back to you.";
/** The same where the contract holds no reserve of hers (`reserve` 0): nothing comes back with it. */
const ENDS_ON_ITS_OWN_NO_RESERVE = "If you don't come back in time, it ends on its own: your balance stays at the hub, not protected.";
const endsOnItsOwn = (reserve: number | null): string => (reserve === 0 ? ENDS_ON_ITS_OWN_NO_RESERVE : ENDS_ON_ITS_OWN);

/**
 * The sheet's notice before a contract is opened where nothing looks after
 * it while closed (`caps.watchesClosed` false): kept open while it is set
 * up, then come back to. No date: the contract's card says it once open.
 */
export function unwatchedSays(tab: boolean, reserve: number | null = null): Said {
  const it = tab ? "this tab" : "Licash";
  return {
    title: `Needs ${it} open`,
    text: `Keep ${it} open until the contract is ready, then come back now and then. ${closed(tab)}`,
    more: `Closing ${tab ? "the tab" : "Licash"} pauses the setup; it carries on when you come back. Once ready, the contract shows the date to come back by. ${endsOnItsOwn(reserve)} To have your balance paid out onchain instead, allow exits in Settings, Advanced, Recovery safety, and come back before that date.`,
  };
}

/**
 * A contract's own notice, from its `plan`: the date and time its request
 * should confirm by (`request_by`), its block only in advanced mode, at the
 * chain's `height` (0 if unknown) and `now` in seconds, `reserve` hers in the
 * contract (0: none, so none comes back). Generic where the
 * plan or the chain does not say.
 */
export function unwatchedDetail(plan: ContractSafety | null, height: number, blockSecs: number, now: number, tab: boolean, advanced: boolean, reserve: number | null = null): Said {
  const text = `${closed(tab, "this contract")} ${endsOnItsOwn(reserve)}`;
  if (!plan || plan.request_by === null) return { title: "Come back now and then", text };
  const block = `block ${plan.request_by.toLocaleString("en-US")}`;
  if (height > 0 && plan.request_by <= height) {
    return { title: "Its date to come back by has passed", text: `It may end on its own: your balance stays at the hub, not protected${reserve === 0 ? "." : ", and the reserve comes back to you."}` };
  }
  if (height <= 0) return { title: advanced ? `Come back before ${block}` : "Come back now and then", text };
  const date = dateOf(now + (plan.request_by - height) * blockSecs, now);
  return { title: `Come back before ${date}${advanced ? ` (${block})` : ""}`, text };
}

/** While a contract is being set up where nothing goes on with it closed: what closing does. */
export function settingUpSays(tab: boolean): Said {
  return { title: `Keep ${tab ? "this tab" : "Licash"} open until it is ready`, text: "Closing it pauses the setup; it carries on when you come back." };
}

/**
 * The vault card's "Open Licash before ...": when a vault's request should
 * confirm (`plan.request_by`) is within its exit margin and no consent to exit
 * is given, so nothing is done for her then. Null when it is far, or not known.
 */
export function openBefore(plan: ContractSafety | null, height: number, blockSecs: number, now: number, consented: boolean): string | null {
  if (!plan || plan.request_by === null || height <= 0 || consented) return null;
  const left = plan.request_by - height;
  if (left > plan.exit_margin) return null;
  if (left <= 0) return "Open Licash now: this contract may end on its own, its notes unprotected";
  return `Open Licash before ${dateOf(now + left * blockSecs, now)} (block ${plan.request_by.toLocaleString("en-US")})`;
}

export interface Notice {
  /** Told once. */
  key: string;
  text: string;
}

/** The notices of `all` not in `told`, which they are then added to: each told once (Watch.kt, Engine.kt's `exitsTold`). */
export function unseen(all: Notice[], told: Set<string>): Notice[] {
  const fresh: Notice[] = [];
  for (const notice of all) {
    if (told.has(notice.key)) continue;
    told.add(notice.key);
    fresh.push(notice);
  }
  return fresh;
}

/**
 * What to tell, out of sight, of the vaults' `exits` and the forced closes
 * `recoveries`: those Android's Watch.kt `exitNotices` tells, in its words
 * where this app can differ only by being open instead of online. Amounts
 * only, never a hub's name. `chain` is what a claim's time is told from.
 */
export function closingNotices(exits: ContractExit[], recoveries: Recovery[], watching = false, chain: ChainNow = { height: 0, blockSecs: 600, now: 0 }): Notice[] {
  if (watching) return watchingNotices(exits, recoveries, chain);
  const told: Notice[] = [];
  for (const e of exits) {
    const key = `exit ${e.id} ${e.step}`;
    if (e.step === "needs_consent") {
      told.push({
        key,
        text:
          e.owed === 0
            ? `The contract protecting ${sat(e.uncovered)} ends soon. Open Licash and allow exits in Settings, Recovery safety, or pay that money out yourself.`
            : `The contract protecting ${sat(e.uncovered)}, and ${sat(e.owed)} of payments owed to you that only forcing it closed recovers, ends soon. Open Licash and allow exits in Settings, Recovery safety.`,
      });
    } else if (e.step === "never_fitted") {
      told.push({ key, text: "A contract ends sooner than your exit margin allows. Open Licash to pay its notes out or force close it yourself." });
    } else if (e.step === "force_closing") {
      told.push(
        e.error === null
          ? { key, text: "Not paid out in time: a contract forced closed. Keep Licash open until it is done." }
          : { key: `${key} failed`, text: "A contract ending could not be forced closed. Open Licash to try again." },
      );
    }
  }
  for (const r of recoveries) {
    if (["answered", "asserted", "challenging", "challenged"].includes(r.stage)) {
      told.push({ key: `dispute ${r.id}`, text: "A hub answered a forced close. Keep Licash open with a connection until it is done, so a false proof is challenged in time." });
    }
    if (r.fee_capped && r.stage !== "done" && r.stage !== "lost") {
      told.push({ key: `fee ${r.id}`, text: feeCappedSays(r.reserve, r.publish_by, chain) });
    }
  }
  return told;
}

/**
 * What to tell, out of sight, where the app watches closed (the desktop app
 * with its window hidden in the tray): Watch.kt's `exitNotices` word for word,
 * as there it is online, not open, that the app is kept.
 */
function watchingNotices(exits: ContractExit[], recoveries: Recovery[], chain: ChainNow): Notice[] {
  const told: Notice[] = [];
  for (const e of exits) {
    const key = `exit ${e.id} ${e.step}`;
    const done = e.error === null;
    if (e.step === "needs_consent") {
      told.push({
        key,
        text:
          e.owed === 0
            ? `The contract protecting ${sat(e.uncovered)} ends soon. Allow exits in Settings, Recovery safety, or pay that money out yourself.`
            : `The contract protecting ${sat(e.uncovered)}, and ${sat(e.owed)} of payments owed to you that only forcing it closed recovers, ends soon. Allow exits in Settings, Recovery safety.`,
      });
    } else if (e.step === "never_fitted") {
      told.push({ key, text: "A contract ends sooner than your exit margin allows. Pay its money out or force close it yourself." });
    } else if (e.step === "cashing_out" && done) {
      told.push({ key, text: `Paying out ${sat(e.uncovered)} to your address as their contract ends` });
    } else if (e.step === "folding" && done) {
      told.push({ key, text: e.reserve === 0 ? "Contract paid out and closed: what was left is on its way back onchain" : "Contract paid out and closed: what was left and its reserve are on their way back onchain" });
    } else if (e.step === "force_closing") {
      told.push(done ? { key, text: "Not paid out in time: a contract forced closed. Keep Licash online until it is done." } : { key: `${key} failed`, text: "A contract ending could not be forced closed. Open Licash to try again." });
    }
  }
  for (const r of recoveries) {
    if (["answered", "asserted", "challenging", "challenged"].includes(r.stage)) {
      told.push({ key: `dispute ${r.id}`, text: "A hub answered a forced close. Keep Licash online with a connection until it is done, so a false proof is challenged in time." });
    }
  }
  for (const r of recoveries) {
    if (r.fee_capped && r.stage !== "done" && r.stage !== "lost") {
      told.push({ key: `fee ${r.id}`, text: feeCappedSays(r.reserve, r.publish_by, chain) });
    }
  }
  return told;
}
