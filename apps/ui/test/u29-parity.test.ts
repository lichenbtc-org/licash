// U29: a vault being opened is the host's own work, step by step: the page asks again while it
// goes on, and closing the app then asks first, in its own words.

import { describe, expect, test } from "bun:test";
import { BACKUP_AUTO, BACKUP_BOTH, BACKUP_WORDS } from "../src/backup-says";
import { CLOSE_ASKS, OPENING_ASKS, closeAsks } from "../src/keep-open-logic";
import { OPENING_POLL_MS } from "../src/opening-watch";
import type { Contract } from "../src/types";
import { FUND_SEND, NOTHING_TO_SEND, isOpening } from "../src/vault-logic";

const contract = (type: string): Contract => ({ state: { type } }) as unknown as Contract;

describe("a vault being opened", () => {
  test("is any in the state opening, and no other", () => {
    expect(isOpening([])).toBe(false);
    expect(isOpening([contract("opening")])).toBe(true);
    expect(isOpening([contract("protecting"), contract("opening")])).toBe(true);
    for (const type of ["confirming", "protecting", "failed", "closed", "closing"]) expect(isOpening([contract(type)])).toBe(false);
  });
  test("is asked again every few seconds, not every frame", () => {
    expect(OPENING_POLL_MS).toBeGreaterThanOrEqual(2000);
    expect(OPENING_POLL_MS).toBeLessThanOrEqual(10_000);
  });
});

describe("what closing the app would interrupt", () => {
  const forced = { until: 1_300, count: 1 };
  test("a vault being opened is paused, and goes on when the app is opened again", () => {
    expect(closeAsks(null, true)).toBe(OPENING_ASKS);
    expect(OPENING_ASKS).toBe("A contract is being opened. Closing Licash pauses it; it carries on when you open Licash again.");
  });
  test("a forced close is the greater risk, and its words come first", () => {
    expect(closeAsks(forced, false)).toBe(CLOSE_ASKS);
    expect(closeAsks(forced, true)).toBe(CLOSE_ASKS);
    expect(CLOSE_ASKS).toContain("money can be lost");
  });
  test("nothing under way, nothing asked", () => {
    expect(closeAsks(null, false)).toBeNull();
  });
});

describe("the page after a wallet is made (Setup.kt BackupFirst)", () => {
  test("says what the words bring back, what they do not, and that restoring takes both", () => {
    expect(BACKUP_WORDS).toContain("24 recovery words bring back your keys and bitcoin you hold onchain");
    expect(BACKUP_AUTO(true, "computer")).toContain("The automatic backup does");
    expect(BACKUP_AUTO(true, "computer")).toContain("copies off this computer");
    expect(BACKUP_BOTH).toBe("Restoring needs both: the backup, and the words to open it.");
  });
  test("without a folder to back up to, names the backup file and not the automatic backup", () => {
    const says = BACKUP_AUTO(false, "device");
    expect(says).toContain("the words alone do not bring it back");
    expect(says).toContain("A backup file does");
    expect(says).not.toContain("automatic backup");
  });
});

describe("Send with nothing to send (Funding.kt NOTHING_TO_SEND)", () => {
  test("is said as Android says it, on the funding guide's own route", () => {
    expect(NOTHING_TO_SEND).toBe("Nothing to send yet. Fund your contract first.");
    expect(FUND_SEND).toBe("fund-send");
  });
});
