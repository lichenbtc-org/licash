// Shot scenarios of U8: Home's pill of what is going on and its protection
// gauge, and Receive's more ways (silent payment address, donation address,
// a bridge's Lightning Address). Built on the answers of scenarios of
// scenarios.ts, read when asked (a getter), not at load: that file loads this one.

import type { Page } from "playwright";
import { balance, contract, donation } from "../fixtures";
import type { Activity, HostState } from "../../src/types";
import type { Scenario } from "./scenarios";
import { scenarios } from "./scenarios";
import { scenariosU10 } from "./scenarios-u10";

const at = (secondsAgo: number) => Math.floor(Date.now() / 1000) - secondsAgo;
const line = (a: Partial<Activity> & Pick<Activity, "id" | "kind" | "amount_msat">): Activity => ({
  ...(scenarios["home-funded"]!.answers.history as Activity[])[0]!,
  state: "pending",
  memo: null,
  at: at(600),
  ...a,
});

/** A scenario of `from`'s state and answers, `answers` over them (`state` over its state). */
function over(from: string, answers: () => Record<string, unknown>, script?: (page: Page) => Promise<void>, state?: () => Partial<HostState>): Scenario {
  return {
    get state() {
      return { ...scenarios[from]!.state, ...state?.() };
    },
    get answers() {
      return { ...scenarios[from]!.answers, ...answers() };
    },
    script,
  };
}

/** The history with nothing under way. */
const calm = () => (scenarios["home-funded"]!.answers.history as Activity[]).map((a) => ({ ...a, state: "done" as const }));
const HUB = "https://hub.mutinynet.example.org";
const notes = (b: Record<string, number>) => () => ({ balance: { ...balance, notes_msat: 1_234_567_000, onchain: 0, ...b } });
const opening = { ...contract, id: "c2", hub: HUB, state: { type: "opening" }, step: { type: "uploading" } };
const protecting = { ...contract, hub: HUB, state: { type: "protecting" }, covers_msat: 600_000_000, protects_until: 900_000, renew_by: 899_800 };
const toReceive = (page: Page) => page.getByTestId("to-receive").click();
const more = async (page: Page) => {
  await toReceive(page);
  await page.getByTestId("other-ways").click();
  await page.getByTestId("way-silent").waitFor();
};
/** More ways, one of them picked. */
const picked = (way: string, wait: string) => async (page: Page) => {
  await more(page);
  await page.getByTestId(`way-${way}`).click();
  await page.getByTestId(wait).waitFor();
};

const SILENT = "sp1qqgste7k9hx0qftg6qmwlkqtwuy6cycyavzmzj85c6qdfhjdpdjtdgqjuexzk6murw56suy3e0rd2cgqvycxttddwsvgxe2usfpxumr70xc9pkqwv";
const kept = { donation_address: { ...donation, address: null, lnurl: "LNURL1DP68GURN8GHJ7MRWW4EXCTNXD9SHG6NPVCHXXMMD9AKXUATJDSKHQCTE8AEK2UMND9HKU0FJVSMRVV3EXQ6RVVR9VESXXD3S8Q6NYV3JXGENVC3E8QCNGCE5V5CRWDFH8QMNJVTYXCERJVNXV43NZVP4VGCRGDFSVYUKYVMXVYMNGV3HXVCQYMTM2P" } };
const named = { donation_address: donation, keep_donation_address: "me@example.com" };

export const scenariosU8: Record<string, Scenario> = {
  // Home's pill: one payment under way, several, a vault being opened, a look that fell short.
  "home-going-one": over("home-funded", () => ({ history: [...calm(), line({ id: "p1", kind: "lightning", amount_msat: 42_000_000 })] }), undefined, () => ({ incoming: [] })),
  "home-going-coming": over("home-funded", () => ({ history: calm() }), undefined, () => ({ incoming: [line({ id: "i1", kind: "onchain", amount_msat: 150_000_000 })] })),
  "home-going-many": over("home-funded", () => ({ history: [...calm(), line({ id: "p1", kind: "lightning", amount_msat: 42_000_000 }), line({ id: "p2", kind: "sent", amount_msat: 5_000_000 })] })),
  "home-going-opening": over("home-funded", () => ({ contracts: [opening], history: [...calm(), line({ id: "c2", kind: "contract", amount_msat: 0 })] }), undefined, () => ({ incoming: [] })),
  "home-going-behind": over("home-funded", () => ({ history: calm() }), undefined, () => ({ incoming: [], problem: "Bitcoin did not answer: the last look for payments stopped short." })),
  "home-going-behind-why": over("home-funded", () => ({ history: calm() }), (p) => p.getByTestId("going").click(), () => ({ incoming: [], problem: "Bitcoin did not answer: the last look for payments stopped short." })),
  // The total and its gauge.
  "home-protected-all": over("home-funded", () => ({ history: calm(), ...notes({ covered_msat: 1_234_567_000 })(), contracts: [protecting] }), undefined, () => ({ incoming: [] })),
  "home-protected-some": over("home-funded", () => ({ history: calm(), ...notes({ covered_msat: 600_000_000 })(), contracts: [protecting] }), undefined, () => ({ incoming: [] })),
  "home-protected-none": over("home-funded", () => ({ history: calm(), ...notes({ covered_msat: 0 })(), contracts: [] }), undefined, () => ({ incoming: [] })),
  "home-total-long": over("home-funded", () => ({ history: calm(), ...notes({ notes_msat: 123_456_789_012_000, onchain: 5_000_000 })() }), undefined, () => ({ incoming: [] })),
  // Receive: the more ways.
  "receive-more-sheet": over("receive-licash", () => ({ ...named, contracts: [protecting], bridges: [{ addresses: true, url: "https://bridge.example", name: "Bridge" }], bridge_account: { lightning_address: "me@bridge.example" } }), more),
  "receive-more-closed": over("receive-licash", () => ({ hubs: [(scenarios["receive-licash"]!.answers.hubs as { silent: boolean }[])[0]!].map((h) => ({ ...h, silent: false })) }), async (page) => {
    await toReceive(page);
    await page.getByTestId("other-ways").click();
    await page.getByTestId("way-silent-closed").waitFor();
  }),
  "receive-silent": over("receive-licash", () => ({ silent_address: SILENT }), picked("silent", "silent")),
  "receive-silent-failed": over("receive-licash", () => ({
    silent_address: () => {
      throw { kind: "failed", message: "the wallet has no silent keys yet" };
    },
  }), async (page) => {
    await more(page);
    await page.getByTestId("way-silent").click();
    await page.getByTestId("problem").waitFor();
  }),
  "receive-donation": over("receive-licash", () => ({ ...named, contracts: [protecting] }), picked("donations", "donation-address")),
  "receive-donation-unprotected": over("receive-licash", () => ({ ...named, contracts: [] }), picked("donations", "receive-unprotected")),
  "receive-donation-buy": over("receive-licash", () => ({ ...kept, donation_address: { ...kept.donation_address, name_fee_msat: 2_000_000 }, keep_donation_address: null, contracts: [protecting] }), picked("donations", "buy-donation-address")),
  "receive-donation-unreachable": over("receive-licash", () => ({ ...named, donation_address: { ...donation, reachable: false, stocked: false }, contracts: [protecting] }), picked("donations", "donation-address")),
  "receive-address": over("receive-licash", () => ({ bridges: [{ addresses: true, url: "https://bridge.example", name: "Bridge" }], bridge_account: { lightning_address: "me@bridge.example" } }), picked("address", "lightning-address")),
  "receive-licash-unprotected": over("receive-licash", () => ({ contracts: [] }), async (page) => {
    await toReceive(page);
    await page.getByTestId("receive-unprotected").waitFor();
  }),
};
Object.assign(scenariosU8, scenariosU10);
