// U29: a vault being opened is the host's own work, step by step: the page asks again while it
// goes on, and closing the app then asks first, in its own words.

import { describe, expect, test } from "bun:test";
import { BACKUP_BOTH, BACKUP_SYNC } from "../src/backup-says";
import { CLOSE_ASKS, OPENING_ASKS, closeAsks } from "../src/keep-open-logic";
import { OPENING_POLL_MS } from "../src/opening-watch";
import type { Contract } from "../src/types";
import { FUND_SEND, NOTHING_TO_SEND, isOpening, isSettingUp } from "../src/vault-logic";

const ANDROID = "../mobile/android/app/src/main/kotlin/org/licash/wallet/ui";

const contract = (type: string): Contract => ({ state: { type } }) as unknown as Contract;

describe("a vault being opened", () => {
  test("is any in the state opening, and no other", () => {
    expect(isOpening([])).toBe(false);
    expect(isOpening([contract("opening")])).toBe(true);
    expect(isOpening([contract("protecting"), contract("opening")])).toBe(true);
    for (const type of ["confirming", "protecting", "failed", "closed", "closing"]) expect(isOpening([contract(type)])).toBe(false);
  });
  test("is watched while it is opening or its F confirms, as it turns protecting with no revision to say so", () => {
    expect(isSettingUp([])).toBe(false);
    expect(isSettingUp([contract("opening")])).toBe(true);
    expect(isSettingUp([contract("protecting"), contract("confirming")])).toBe(true);
    for (const type of ["protecting", "ending", "failed", "closed", "closing"]) expect(isSettingUp([contract(type)])).toBe(false);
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
  test("the folder says two short facts: sync it off the device, and restoring takes it and the words", async () => {
    // Android's, in Setup.kt, with its "phone".
    expect(BACKUP_SYNC("phone")).toBe("Save a backup to a folder that syncs off your phone (a cloud or another device).");
    expect(BACKUP_BOTH(true)).toBe("To restore you need the backup and your recovery words.");
    const kotlin = await Bun.file(`${ANDROID}/Setup.kt`).text();
    expect(kotlin).toContain('BACKUP_SYNC = "Save a backup to a folder that syncs off your phone (a cloud or another device)."');
    expect(kotlin).toContain('BACKUP_BOTH = "To restore you need the backup and your recovery words."');
  });
  test("without a folder to back up to, names the backup file", () => {
    expect(BACKUP_BOTH(false)).toBe("To restore you need the backup file and your recovery words.");
  });
  test("leads with the words, then the hub backups with their switch, and a folder that is optional", async () => {
    const page = (await Bun.file("src/setup.tsx").text()).split("function BackupFirst")[1]!.split("function WordsFirst")[0]!;
    const kotlin = (await Bun.file(`${ANDROID}/Setup.kt`).text()).split("fun ColumnScope.BackupFirst")[1]!;
    for (const [source, order] of [
      [page, ["BACKUP_FIRST", '"Recovery words"', "hubBackups.view", '"Backup folder"']],
      [kotlin, ["BACKUP_FIRST", '"Recovery words"', "SealedBackups(", '"Backup folder"']],
    ] as const) {
      const at = order.map((it) => source.indexOf(it));
      expect(at).not.toContain(-1);
      expect(at).toEqual([...at].sort((a, b) => a - b));
    }
  });
  test("the folder's sheet opened from that page says what it saves and where to keep it, and has no Back up now", async () => {
    const view = await Bun.file("src/auto-backup.tsx").text();
    expect(view).toContain("props.first ? null : <Button");
    expect(view).toContain("<Say text={BACKUP_SAVES} />");
    expect(view).toContain("<Say text={BACKUP_SYNC(");
    const kotlin = await Bun.file(`${ANDROID}/Backup.kt`).text();
    expect(kotlin).toContain("Say(BACKUP_SAVES)\n        Say(BACKUP_SYNC)");
    expect(kotlin).toContain("if (!first) {\n            BigButton(if (busy)");
    expect(await Bun.file(`${ANDROID}/Setup.kt`).text()).toContain("AutoBackupSheet(engine, ui, first = true)");
  });
});

describe("Send with nothing to send (Funding.kt NOTHING_TO_SEND)", () => {
  test("is said as Android says it, on the funding guide's own route", () => {
    expect(NOTHING_TO_SEND).toBe("Nothing to send yet. Fund your contract first.");
    expect(FUND_SEND).toBe("fund-send");
  });
});
