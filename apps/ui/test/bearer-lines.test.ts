import { describe, expect, test } from "bun:test";
import { titleOf } from "../src/activity";

describe("a bearer note in the history", () => {
  test("is named, and says so while it waits", () => {
    expect(titleOf({ kind: "bearer", state: "pending" })).toBe("Bearer note, waiting");
    expect(titleOf({ kind: "bearer", state: "done" })).toBe("Bearer note");
    expect(titleOf({ kind: "bearer", state: "failed" })).toBe("Bearer note");
    expect(titleOf({ kind: "sent" })).toBe("Sent");
  });
});
