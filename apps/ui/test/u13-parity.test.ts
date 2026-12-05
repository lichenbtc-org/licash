// U13: what the desktop took from Android's Move.kt, Sync.kt, NextStep.kt and
// Hubs.kt: the sheet moving notes, the first catching up, the backup step,
// and what a hub's vaults say of themselves.

import { describe, expect, test } from "bun:test";
import { catchSaid, catchStages, firstCatchingUp, fractionOf, type CatchStage } from "../src/home-logic";
import { amountOf, feeRose, moveFee, msatOf, tried } from "../src/move-logic";
import { interestOf } from "../src/settings-hubs";
import { stepWords } from "../src/vaults";
import { vaultStep } from "../src/vault-logic";
import type { Balance, Connection, MoveQuote, Scan, TorStatus } from "../src/types";
import { balance, contract } from "./fixtures";

const offer = (over: Partial<MoveQuote> = {}): MoveQuote => ({ from: "https://a", to: "https://b", amount_msat: 5_000_000, fee_msat: 30_000, lock_fee_msat: 10_000, margin: 6, provider: "https://p", provider_name: null, ...over });

describe("moving notes (Move.kt)", () => {
  test("an amount typed as sat, to three decimals, in msat; anything else none", () => {
    expect(msatOf("12.5")).toBe(12_500);
    expect(msatOf("12,345")).toBe(12_345_000);
    expect(msatOf(".5")).toBe(500);
    expect(msatOf("1.2345")).toBeNull();
    expect(msatOf("1.2.3")).toBeNull();
    expect(msatOf("abc")).toBeNull();
    expect(msatOf("")).toBeNull();
    expect(msatOf(" 7 ")).toBe(7_000);
  });
  test("nothing typed, or nothing of it, is all of them", () => {
    expect(amountOf("")).toBeNull();
    expect(amountOf("0")).toBeNull();
    expect(amountOf("5")).toBe(5_000);
  });
  test("the offer chosen is tried first, then the rest as preferred", () => {
    const [a, b, c] = [offer({ provider: "a" }), offer({ provider: "b" }), offer({ provider: "c" })];
    expect(tried([a, b, c], 1).map((o) => o.provider)).toEqual(["b", "a", "c"]);
    expect(tried([a, b, c], 0)).toEqual([a, b, c]);
  });
  test("its fee: the hub's lock fee and the provider's, if the lock fee is within it", () => {
    expect(moveFee(offer()).components).toEqual([["Hub lock fee", 10_000], ["Swap provider", 20_000]]);
    expect(moveFee(offer({ lock_fee_msat: 40_000 })).components).toEqual([]);
    expect(moveFee(offer()).amount).toBe(5_000_000);
  });
  test("a fee that rose says so, and that nothing was paid", () => {
    expect(feeRose(20_000, 90_000)).toBe("The fee went up from 20 sat to 90 sat since it was quoted. Nothing was paid: see the new price to accept it.");
  });
});

describe("a new wallet's first catching up (Sync.kt)", () => {
  const bitcoin = (over: Partial<Connection> = {}): Connection => ({ kind: "bitcoin", name: "Bitcoin", state: "trying", detail: "Catching up: block 21 of 20", ms: null, url: null, ...over });
  const scan = (over: Partial<Scan> = {}): Scan => ({ from: 1, next: 501, height: 1_000, tweaks: true, found: 0, found_value: 0, ...over });
  const tor = (over: Partial<TorStatus> = {}): TorStatus => ({ percent: 40, ready: false, summary: "Building circuits", blocked: null, ...over });
  const input = { tor: false, torStatus: null, connections: [bitcoin()], hubs: 1, scan: scan() };
  const at = (stages: CatchStage[], name: string) => stages.find((s) => s.name === name)!;

  test("a step waits for the one before it", () => {
    const s = catchStages(input);
    expect(s.map((x) => [x.name, x.state])).toEqual([["Bitcoin", "doing"], ["Your payments", "waiting"]]);
    expect(at(s, "Bitcoin").detail).toBe("Catching up: block 21 of 20");
    expect(at(s, "Your payments").detail).toBe("Waiting");
  });
  test("Tor first while on, as Tor says", () => {
    expect(catchStages({ ...input, tor: true })[0]).toMatchObject({ name: "Tor", state: "doing", detail: "Starting" });
    expect(catchStages({ ...input, tor: true, torStatus: tor() })[0]).toMatchObject({ detail: "Building circuits", fraction: 0.4 });
    expect(catchStages({ ...input, tor: true, torStatus: tor({ blocked: "no route" }) })[0]!.detail).toBe("Stuck: no route");
    expect(catchStages({ ...input, tor: true, torStatus: tor({ ready: true, percent: 100 }) })[0]).toMatchObject({ state: "done", detail: "Connected" });
  });
  test("payments are looked for block by block, how far told once Bitcoin is up", () => {
    const s = catchStages({ ...input, connections: [bitcoin({ state: "ok", detail: "Reached" })] });
    expect(at(s, "Your payments")).toMatchObject({ state: "doing", detail: "Block 501 of 1,000, 500 to go (50%)", fraction: 0.5 });
    expect(at(s, "Bitcoin")).toMatchObject({ state: "done", detail: "Up to date" });
  });
  test("up to date once looked in past the last block, its fallback addresses said if no tweaks", () => {
    const ok = [bitcoin({ state: "ok" })];
    expect(at(catchStages({ ...input, connections: ok, scan: scan({ next: 1_001 }) }), "Your payments")).toMatchObject({ state: "done", detail: "Up to date" });
    expect(at(catchStages({ ...input, connections: ok, scan: scan({ next: 1_001, tweaks: false }) }), "Your payments").detail).toBe("Up to date, fallback addresses only");
  });
  test("no hub yet: choose one first; no look yet: starting; no connection told of: nothing to wait on", () => {
    expect(at(catchStages({ ...input, hubs: 0 }), "Your payments")).toMatchObject({ state: "waiting", detail: "Choose a hub first" });
    expect(at(catchStages({ ...input, connections: [], scan: null }), "Your payments")).toMatchObject({ state: "doing", detail: "Starting" });
    expect(catchStages({ ...input, connections: [] })[0]).toMatchObject({ name: "Bitcoin", state: "done" });
  });
  test("shown on Home only for a new wallet's first: not once caught up, nor with a history", () => {
    const s = catchStages(input);
    expect(firstCatchingUp(s, false, true)).toBe(true);
    expect(firstCatchingUp(s, true, true)).toBe(false);
    expect(firstCatchingUp(s, false, false)).toBe(false);
    expect(firstCatchingUp(catchStages({ ...input, connections: [bitcoin({ state: "ok" })], scan: scan({ next: 1_001 }) }), false, true)).toBe(false);
  });
  test("said in plain words, or by name and detail in advanced mode", () => {
    const s = catchStages({ ...input, connections: [bitcoin({ state: "ok" })] });
    expect(catchSaid(at(s, "Your payments"), false)).toBe("Looking for your payments (50%)");
    expect(catchSaid(at(catchStages(input), "Bitcoin"), false)).toBe("Catching up with Bitcoin");
    expect(catchSaid(at(catchStages(input), "Your payments"), false)).toBe("Waiting for Tor");
    expect(catchSaid(at(s, "Your payments"), true)).toBe("Your payments: Block 501 of 1,000, 500 to go (50%)");
    expect(catchSaid(at(catchStages({ ...input, tor: true, torStatus: tor() }), "Tor"), false)).toBe("Building circuits");
  });
  test("how far of the way, if the way is known and it is on it", () => {
    expect(fractionOf(0, 50, 100)).toBe(0.5);
    expect(fractionOf(100, 50, 100)).toBeNull();
    expect(fractionOf(5, 5, 5)).toBeNull();
  });
});

describe("the backup step (NextStep.kt)", () => {
  const bal = (over: Partial<Balance> = {}): Balance => ({ ...balance, onchain: 0, ...over });
  const base = { contracts: [], offered: false, why: null, height: 0, protect: null };
  const protect = { type: "protect", hub: "https://h", missing: 5_000, first: false } as const;
  test("before a vault is renewed or what a hub holds is protected", () => {
    expect(vaultStep({ ...base, balance: bal(), protect, backup: true })).toEqual({ type: "backup" });
    expect(vaultStep({ ...base, balance: bal(), protect, backup: false })).toEqual(protect);
    expect(vaultStep({ ...base, balance: bal(), protect })).toEqual(protect);
    const ending = { ...contract, state: { type: "protecting" as const }, protects_until: 1_500 };
    expect(vaultStep({ ...base, contracts: [ending], height: 1_000, balance: bal(), backup: true })).toEqual({ type: "backup" });
  });
  test("after bitcoin that arrived", () => {
    expect(vaultStep({ ...base, balance: bal({ onchain: 5_000 }), backup: true })).toMatchObject({ type: "onchain" });
    expect(vaultStep({ ...base, balance: bal({ onchain: 5_000 }), offered: true, backup: true })).toEqual({ type: "confirm" });
  });
  test("in Android's words", () => {
    expect(stepWords({ type: "backup" })).toEqual({ title: "Back up your wallet", line: "Save your 24 recovery words. Without them, a lost phone is lost money.", action: "Back up" });
  });
});

describe("what a hub says of its vaults (Hubs.kt)", () => {
  test("its interest by the year, on hers too if it charges any", () => {
    expect(interestOf({ ppm_year: 20_000, ppm_year_funded: 0 })).toBe("2% a year");
    expect(interestOf({ ppm_year: 20_000, ppm_year_funded: 10_000 })).toBe("2% a year, 1% on yours");
  });
});
