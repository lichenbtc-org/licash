// A coin moving to Licash (MoveIn.kt, Details.kt, Waited.kt): its steps, and what a wait says.

import { describe, expect, test } from "bun:test";
import { moveSteps } from "../src/details";
import { LEAVE_SCREEN, waitLines } from "../src/waited-logic";
import type { Details, Onchain } from "../src/types";

type Moved = Extract<Details, { type: "moved" }>;
const tx = (confirmations: number): Onchain => ({ txid: "t", fee: null, height: null, confirmations });
const deposit = (confirmations: number | null, over: Partial<Moved> = {}): Moved =>
  ({ type: "moved", hub: "https://hub.example", hash: "h", provider: null, pays: null, address: "bc1q", payment: confirmations === null ? null : tx(confirmations), depth: 2, fund_by: null, timeout: null, refund: null, ...over }) as Moved;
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

describe("a wait says what it knows", () => {
  test("its stage, then the seconds, then that the screen may be left", () => {
    expect(waitLines("Setting it up", "12 s", false)).toEqual(["Setting it up", "12 s"]);
    expect(waitLines(null, "12 s", true)).toEqual(["12 s", LEAVE_SCREEN]);
    expect(waitLines("Setting it up", "3 s", true)).toEqual(["Setting it up", "3 s", "You can leave this screen"]);
  });
});
