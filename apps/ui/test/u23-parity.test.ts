// U23: Android's "Use another hub" after a hub had no room (Format.kt `openFailure`,
// Setup.kt) and Settings' Automatic backup (Backup.kt `autoBackupState`).

import { describe, expect, test } from "bun:test";
import { autoBackupState } from "../src/auto-backup";
import { HUB_NO_ROOM, openFailure } from "../src/vault-logic";

describe("a vault a hub had no room for", () => {
  test("each of the hub's refusals for want of room is said as that", () => {
    for (const why of [
      "the hub's wallet funds 5,000 sat of a contract at most now",
      "The hub has 120 contracts live, its most",
      "too many openings under way",
      "too many openings signed and not funded",
    ]) {
      expect(openFailure(why)).toBe(HUB_NO_ROOM);
    }
  });
  test("any other reason is left as it is", () => {
    expect(openFailure("the hub did not answer")).toBe("the hub did not answer");
    expect(openFailure("")).toBe("");
  });
  test("what is said tells what to do", () => {
    expect(HUB_NO_ROOM).toContain("use another hub");
  });
});

describe("how automatic backups stand, in a line", () => {
  test("off until a folder is chosen", () => {
    expect(autoBackupState(null)).toBe("Off: everything, to a folder you sync");
    expect(autoBackupState(undefined)).toBe("Off: everything, to a folder you sync");
  });
  test("on, with none written yet or when the last was", () => {
    expect(autoBackupState({ folder: "/a", at: null, problem: null })).toBe("On, none written yet");
    expect(autoBackupState({ folder: "/a", at: 1_700_000_000_000, problem: null })).toStartWith("On, last ");
  });
  test("failing says why, whatever the last time was", () => {
    expect(autoBackupState({ folder: "/a", at: 1_700_000_000_000, problem: "the backup folder /a is not there" })).toBe("Failing: the backup folder /a is not there");
  });
});

describe("the capability", () => {
  test("is on in the desktop app's view, and in the web's where the browser can write to a folder (Chromium's), in every literal", async () => {
    expect(await Bun.file("src/desktop.tsx").text()).toContain("backupFolder: true");
    expect(await Bun.file("src/web.tsx").text()).toContain("backupFolder: folder !== null");
    const mock = await Bun.file("src/mock.tsx").text();
    expect(mock).toContain("backupFolder: false");
    expect(mock).toContain("backupFolder: true");
    expect(mock).toContain('backupFolder: kind !== "android"');
  });
});
