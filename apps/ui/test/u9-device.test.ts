import { describe, expect, test } from "bun:test";
import { bytesWord, DELETE_WORD } from "../src/settings-device";
import { logLines, storage } from "./fixtures";

describe("sizes kept on the computer", () => {
  test("are worded as Android's short file sizes", () => {
    expect(bytesWord(0)).toBe("0 B");
    expect(bytesWord(999)).toBe("999 B");
    expect(bytesWord(1000)).toBe("1.0 kB");
    expect(bytesWord(1_234)).toBe("1.2 kB");
    expect(bytesWord(34_567_000)).toBe("35 MB");
    expect(bytesWord(5_300_000)).toBe("5.3 MB");
    expect(bytesWord(2_500_000_000)).toBe("2.5 GB");
  });

  test("the host's answer adds up", () => {
    expect(storage.total).toBe(storage.wallet + storage.tor + storage.logs);
  });
});

describe("deleting the wallet", () => {
  test("asks for a word the host checks again", () => {
    expect(DELETE_WORD).toBe("delete");
  });

  test("the log's lines are text, one each", () => {
    expect(logLines.every((l) => !l.includes("\n"))).toBe(true);
  });
});
