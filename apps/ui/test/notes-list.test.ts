import { describe, expect, test } from "bun:test";
import { noteSteps, noteWidth } from "../src/notes";

describe("the notes picture (NoteList.kt)", () => {
  test("a doubling is one step wider, whatever the size", () => {
    expect(noteSteps(2_000) - noteSteps(1_000)).toBeCloseTo(1, 9);
    expect(noteSteps(2_097_152_000) - noteSteps(1_048_576_000)).toBeCloseTo(1, 9);
    expect(noteSteps(1_024_000) - noteSteps(1_000)).toBeCloseTo(10, 9);
    expect(noteSteps(0)).toBe(0);
  });
  test("its width grows by a fixed step per doubling, up to the room", () => {
    expect(noteWidth(2_000) - noteWidth(1_000)).toBeCloseTo(4, 9);
    expect(noteWidth(1e30)).toBe(140);
  });
});
