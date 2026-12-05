import { describe, expect, test } from "bun:test";
import { ADVANCED_KEY, readAdvanced, writeAdvanced, type Store } from "../src/prefs";

const memory = (start: Record<string, string> = {}): Store & { data: Record<string, string> } => {
  const data = { ...start };
  return { data, getItem: (k) => data[k] ?? null, setItem: (k, v) => void (data[k] = v) };
};

describe("advanced mode", () => {
  test("is off unless it was switched on", () => {
    expect(readAdvanced(memory())).toBe(false);
    expect(readAdvanced(memory({ [ADVANCED_KEY]: "0" }))).toBe(false);
    expect(readAdvanced(memory({ [ADVANCED_KEY]: "yes" }))).toBe(false);
    expect(readAdvanced(null)).toBe(false);
  });

  test("is kept as 1 and 0", () => {
    const store = memory();
    writeAdvanced(store, true);
    expect(store.data[ADVANCED_KEY]).toBe("1");
    expect(readAdvanced(store)).toBe(true);
    writeAdvanced(store, false);
    expect(readAdvanced(store)).toBe(false);
  });

  test("survives a storage that throws", () => {
    const broken: Store = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
    };
    expect(readAdvanced(broken)).toBe(false);
    expect(() => writeAdvanced(broken, true)).not.toThrow();
  });
});
