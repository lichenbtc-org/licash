// A coin moving to Licash (MoveIn.kt, Details.kt, Waited.kt): its steps, and what a wait says.

import { describe, expect, test } from "bun:test";
import { moveSteps, statusOf } from "../src/details";
import { signOf } from "../src/everyday";
import { explain, MOVE_UNPROTECTED } from "../src/send-logic";
import type { Activity } from "../src/types";
import { LEAVE_SCREEN, waitLines } from "../src/waited-logic";
import type { Details, Onchain } from "../src/types";

type Moved = Extract<Details, { type: "moved" }>;
const tx = (confirmations: number): Onchain => ({ txid: "t", fee: null, height: null, confirmations });
const deposit = (confirmations: number | null, over: Partial<Moved> = {}): Moved =>
  ({ type: "moved", hub: "https://hub.example", hash: "h", provider: null, pays: null, address: "bc1q", payment: confirmations === null ? null : tx(confirmations), depth: 2, fund_by: null, timeout: null, refund: null, came_back: null, refund_blocks: null, waiting: false, ...over }) as Moved;
const marks = (state: "pending" | "done" | "failed", move: Moved) => moveSteps(state, move).map((s) => s.mark);

describe("a coin moving to Licash shows its steps", () => {
  test("from the coin not seen yet to added", () => {
    expect(marks("pending", deposit(null))).toEqual(["now", "next", "next"]);
    expect(moveSteps("pending", deposit(null))[0]!.detail).toBe("Waiting for its transaction");
    const confirming = moveSteps("pending", deposit(1));
    expect(confirming.map((s) => s.mark)).toEqual(["done", "now", "next"]);
    expect(confirming[1]!.detail).toBe("1 of 2");
    expect(marks("pending", deposit(2))).toEqual(["done", "done", "now"]);
    expect(moveSteps("pending", deposit(2))[2]!.title).toBe("Adding to your balance");
    expect(marks("done", deposit(2))).toEqual(["done", "done", "done"]);
    expect(moveSteps("done", deposit(2))[2]!.title).toBe("Added to your balance");
  });
  test("a coin that did not move says so, and that it is given back if it was", () => {
    const failed = moveSteps("failed", deposit(1));
    expect(failed.map((s) => s.mark)).toEqual(["done", "next", "failed"]);
    expect(failed[2]!.title).toBe("Not added");
    expect(moveSteps("failed", deposit(1, { refund: "r0" }))[2]!.title).toBe("Given back onchain");
    expect(marks("failed", deposit(null))).toEqual(["failed", "next", "failed"]);
  });
});

describe("a move that failed says where its money is", () => {
  const failed = { id: "h", kind: "moved", state: "failed", amount_msat: 34_160_000, fee_msat: 0, detail: "too late to claim", at: 0, memo: null, code: null, from: null } as Activity;
  test("nothing was paid, or its coin comes back by itself in about the time left", () => {
    expect(statusOf(failed, false, deposit(null))).toBe("Not added. Nothing was taken.");
    expect(statusOf(failed, false, deposit(1))).toBe("Not added. Your money comes back by itself.");
    expect(statusOf(failed, false, deposit(1, { refund_blocks: 12 }), 600)).toBe("Not added. Your money comes back by itself in about 2 hours.");
  });
  test("once back, what came back and what the network took", () => {
    const back = deposit(1, { pays: 34_600, payment: { txid: "t", fee: 400, height: null, confirmations: 1 }, refund: "r0", came_back: 34_502 });
    expect(statusOf(failed, false, back)).toBe("Came back: 34,502 sat (498 sat in network fees)");
    expect(statusOf(failed, false, deposit(1, { pays: 34_502, refund: "r0", came_back: 34_502 }))).toBe("Came back: 34,502 sat");
  });
  test("its amount shows no plus sign", () => {
    expect(signOf("moved", "failed")).toBe("");
    expect(signOf("moved", "pending")).toBe("+");
    expect(signOf("moved")).toBe("+");
  });
});

describe("a move whose coin is confirmed", () => {
  const pending = { id: "h", kind: "moved", state: "pending", amount_msat: 34_160_000, fee_msat: 0, detail: "", at: 0, memo: null, code: null, from: null } as Activity;
  test("says it waits on the hub while its claim is refused, else that it is almost there", () => {
    expect(statusOf(pending, false, deposit(2))).toBe("Almost there");
    expect(statusOf(pending, false, deposit(2, { waiting: true }))).toBe("Waiting on the hub");
    expect(statusOf(pending, false, deposit(1, { waiting: true }), 600)).toBe("Confirming, about 10 min");
  });
});

describe("a move its contracts would not protect", () => {
  test("is refused in a sentence", () => {
    expect(explain({ kind: "unprotected", message: "your contracts would not protect this move right now" })).toBe(MOVE_UNPROTECTED);
  });
});

describe("a wait says what it knows", () => {
  test("its stage, then the seconds, then that the screen may be left", () => {
    expect(waitLines("Setting it up", "12 s", false)).toEqual(["Setting it up", "12 s"]);
    expect(waitLines(null, "12 s", true)).toEqual(["12 s", LEAVE_SCREEN]);
    expect(waitLines("Setting it up", "3 s", true)).toEqual(["Setting it up", "3 s", "You can leave this screen"]);
  });
});
