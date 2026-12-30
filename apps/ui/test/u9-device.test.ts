import { describe, expect, test } from "bun:test";
import { bytesWord, DELETE_WORD } from "../src/settings-device";
import { deleteHolds } from "../src/home-logic";
import { balance, contract, logLines, storage } from "./fixtures";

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

describe("what deleting the wallet says it holds (Settings.kt `deleteHolds`)", () => {
  const empty = { ...balance, notes_msat: 0, notes_pending_msat: 0, onchain: 0, moving: 0, opening: 0, reserved: 0, returning: 0 };
  const of = (...types: ("opening" | "confirming" | "protecting" | "ending" | "closed")[]) => types.map((type) => ({ ...contract, state: { type } }));
  test("its balance and the contracts not over, nothing of an empty one", () => {
    expect(deleteHolds(empty, of("closed"))).toBeNull();
    expect(deleteHolds({ ...empty, onchain: 100 }, of("closed"))).toBe("This wallet holds 100 sat.");
    expect(deleteHolds({ ...empty, onchain: 100 }, of("closed", "protecting"))).toBe("This wallet holds 100 sat and 1 contract.");
    expect(deleteHolds(null, of("opening", "confirming", "protecting", "ending"))).toBe("This wallet holds 4 contracts.");
  });
});
