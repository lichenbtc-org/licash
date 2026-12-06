// A forced close's timeline: the words of each step (the same table as Android's),
// from the steps the core lists, as it lists them.

import { describe, expect, test } from "bun:test";
import type { RecoveryStep, RecoveryStepKind, StepMark } from "../src/types";
import { stepDetail, stepTitle } from "../src/vault-logic";
import { recovery } from "./fixtures";

const NOW = new Date(2026, 11, 5, 12, 0).getTime() / 1000;
const step = (kind: RecoveryStepKind, mark: StepMark, over: Partial<RecoveryStep> = {}): RecoveryStep => ({ kind, mark, txid: null, height: null, by: null, amount: null, ...over });
const detail = (s: RecoveryStep, proved = false, tip = 0) => stepDetail(s, tip, 600, NOW, proved);

describe("the title of each step", () => {
  const TITLES: Record<RecoveryStepKind, string> = {
    claimed: "Claimed",
    request: "Request",
    publication: "Claim filed",
    answer_window: "Hub's time to answer",
    answer: "Hub's answer",
    contest: "Your contest",
    proof: "Hub's proof",
    bad_proof: "Hub's proof does not check",
    challenge: "Your challenge",
    payback: "Payback",
    payout: "Payout",
    sweep: "Back onchain",
    fold: "Closed with the hub",
    lost: "Lost",
  };
  for (const [kind, title] of Object.entries(TITLES)) {
    test(kind, () => expect(stepTitle(kind as RecoveryStepKind)).toBe(title));
  }
});

describe("what a step says under its title", () => {
  const kinds = Object.keys({ claimed: 0, request: 0, publication: 0, answer_window: 0, answer: 0, contest: 0, proof: 0, bad_proof: 0, challenge: 0, payback: 0, payout: 0, sweep: 0, fold: 0, lost: 0 }) as RecoveryStepKind[];

  test("nothing more for a step with nothing to add, in every mark", () => {
    for (const kind of kinds.filter((k) => k !== "lost")) {
      for (const mark of ["done", "now", "next"] as const) expect(detail(step(kind, mark))).toBe("");
    }
  });
  test("the amounts, said by kind", () => {
    expect(detail(step("claimed", "done", { amount: 5_000 }))).toBe("5,000 sat out of your balance");
    expect(detail(step("answer", "done", { amount: 5_400 }))).toBe("Says 5,400 sat is owed");
    expect(detail(step("sweep", "next", { amount: 4_900 }))).toBe("4,900 sat");
    expect(detail(step("fold", "done", { amount: 3_000 }))).toBe("3,000 sat");
  });
  test("a proof that checks, once done and proved", () => {
    expect(detail(step("proof", "done"), true)).toBe("Checks");
    expect(detail(step("proof", "done"), false)).toBe("");
    expect(detail(step("proof", "now"), true)).toBe("");
    expect(detail(step("answer", "done"), true)).toBe("");
  });
  test("lost says where its bitcoin went", () => {
    expect(detail(step("lost", "done"))).toBe("Its bitcoin went elsewhere");
    expect(detail(step("lost", "done", { height: 1_234 }))).toBe("Its bitcoin went elsewhere · In block 1,234");
  });
  test("a step done says its block, not the one it was expected by", () => {
    expect(detail(step("request", "done", { height: 912_345, by: 912_000 }))).toBe("In block 912,345");
    expect(detail(step("request", "done", { by: 912_000 }))).toBe("");
  });
  test("a step not done says the block it is expected by, as the vault's blocks are", () => {
    for (const mark of ["now", "next"] as const) {
      expect(detail(step("payout", mark, { by: 912_864 }), false, 912_000)).toBe("Block 912,864 · about Dec 11, 12:00 PM · in 6 days");
      expect(detail(step("payout", mark, { by: 912_864 }))).toBe("Block 912,864");
      expect(detail(step("payout", mark, { by: 912_000 }), false, 912_345)).toBe("Block 912,000 · passed");
    }
  });
  test("a step not done does not say a block it is in", () => {
    expect(detail(step("payout", "next", { height: 7 }))).toBe("");
  });
  test("the parts in order: amount, proof, block", () => {
    expect(detail(step("sweep", "done", { amount: 4_900, height: 172 }))).toBe("4,900 sat · In block 172");
    expect(detail(step("sweep", "now", { amount: 4_900, by: 912_000 }))).toBe("4,900 sat · Block 912,000");
  });
});

describe("the recovery fixture", () => {
  test("lists its steps, said in order as the core lists them", () => {
    expect(recovery.steps.map((s) => stepTitle(s.kind))).toEqual(["Claimed", "Request", "Claim filed", "Back onchain"]);
    expect(recovery.steps.map((s) => s.mark)).toEqual(["done", "now", "next", "next"]);
  });
  test("a step each says what it has to", () => {
    expect(recovery.steps.map((s) => stepDetail(s, 0, 600, NOW))).toEqual(["5,000 sat out of your balance", "Block 100", "", ""]);
    expect(stepDetail(recovery.steps[1]!, 90, 30, NOW)).toMatch(/^Block 100 · about .* · in 5 min$/);
  });
});
