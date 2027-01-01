// Backups at the hubs: how each hub's standing and a look's outcome are worded, which hubs are asked, and the host's calls.

import { describe, expect, test } from "bun:test";
import { CONTRACTS_HELD_SAYS, HUB_BACKUPS_DUE, HUB_BACKUPS_SAYS, HUB_BACKUPS_UNSAVED, candidateHubs, hubBackupLine, hubRestoreContractLines, hubRestoreSays } from "../src/backup-says";
import type { Core } from "../src/core";
import { NO_HUBS_TO_ASK, hubBackupsAsk, hubBackupsShown, lookForHubBackups, setHubBackups } from "../src/hub-backups-logic";
import { hubBackupsState } from "../src/hub-backups";
import type { HubBackupStatus, HubRestore } from "../src/types";

const at = (seconds: number) => `at ${seconds}`;
const status: HubBackupStatus = { hub: "https://hub.example.org", price_sat: 2, kept_for_days: 90, last_written_at: null, kept_until: null, parts: 0, last_audit_at: null, audit_ok: null, audit_reason: null, last_reason: null, record_reason: null };
const found: HubRestore = { made_at: 1_760_000_000, from: "https://hub.example.org", hubs: 2, notes: 3, balance_msat: 2_800_000, unreachable: [], problems: [], contracts: 0, recoveries: 0, contract_problems: [] };

describe("what a hub's backups say", () => {
  test("none yet, or why none was kept", () => {
    expect(hubBackupLine(status, at)).toBe("Not saved yet");
    expect(hubBackupLine({ ...status, last_reason: "it asks 5 sat" }, at)).toBe("Not saved: it asks 5 sat");
  });
  test("when last saved, and how the last check went", () => {
    const saved = { ...status, last_written_at: 100 };
    expect(hubBackupLine(saved, at)).toBe("Saved at 100");
    expect(hubBackupLine({ ...saved, audit_ok: true }, at)).toBe("Saved at 100, last check ok");
    expect(hubBackupLine({ ...saved, audit_ok: false, audit_reason: "object gone" }, at)).toBe("Saved at 100, last check failed: object gone");
    expect(hubBackupLine({ ...saved, audit_ok: false }, at)).toBe("Saved at 100, last check failed");
  });
  test("a later write not saved, after one that was", () => {
    const saved = { ...status, last_written_at: 100 };
    expect(hubBackupLine({ ...saved, last_reason: "it asks 5 sat" }, at)).toBe("Saved at 100. Not saved since: it asks 5 sat");
    expect(hubBackupLine({ ...saved, audit_ok: true, last_reason: "it asks 5 sat" }, at)).toBe("Saved at 100, last check ok. Not saved since: it asks 5 sat");
  });
  test("a contract's record not saved, saved or not", () => {
    const saved = { ...status, last_written_at: 100 };
    expect(hubBackupLine({ ...saved, record_reason: "refused" }, at)).toBe("Saved at 100. Contract record not saved: refused");
    expect(hubBackupLine({ ...status, record_reason: "refused" }, at)).toBe("Not saved yet. Contract record not saved: refused");
  });
  test("a check and both reasons, or none saved and both", () => {
    const both = { ...status, last_written_at: 100, audit_ok: true, last_reason: "it asks 5 sat", record_reason: "refused" };
    expect(hubBackupLine(both, at)).toBe("Saved at 100, last check ok. Not saved since: it asks 5 sat. Contract record not saved: refused");
    expect(hubBackupLine({ ...status, last_reason: "too little", record_reason: "refused" }, at)).toBe("Not saved: too little. Contract record not saved: refused");
  });
  test("nothing is added where neither reason is set", () => {
    expect(hubBackupLine({ ...status, last_written_at: 100, audit_ok: true }, at)).toBe("Saved at 100, last check ok");
  });
  test("the switch says what it does", () => {
    expect(HUB_BACKUPS_SAYS).toContain("sealed copy of your notes at your hubs");
    expect(HUB_BACKUPS_SAYS).toContain("your recovery words");
  });
});

describe("where the Backup page says hub backups stand", () => {
  const saved = { ...status, last_written_at: 100 };
  test("unknown is the loading line, never on or off", () => {
    expect(hubBackupsState(null, false, null)).toBe("Sealed copy of your notes, at your hubs");
    expect(hubBackupsState(null, false, [saved])).toBe("Sealed copy of your notes, at your hubs");
    expect(hubBackupsState(true, false, null)).toBe("Sealed copy of your notes, at your hubs");
  });
  test("due: not on yet, whatever else is known", () => {
    expect(hubBackupsState(false, true, [])).toBe("Not on yet");
    expect(hubBackupsState(null, true, null)).toBe("Not on yet");
  });
  test("off is off", () => {
    expect(hubBackupsState(false, false, [saved])).toBe("Off");
  });
  test("on says whether a hub keeps anything", () => {
    expect(hubBackupsState(true, false, [])).toBe("On, not saved yet");
    expect(hubBackupsState(true, false, [status, { ...status, last_reason: "it asks 5 sat" }])).toBe("On, not saved yet");
    expect(hubBackupsState(true, false, [status, saved])).toBe("On, at your hubs");
  });
});

describe("the ask on Home", () => {
  test("shown only while a wallet is open and its owner has yet to choose", () => {
    expect(hubBackupsAsk({ open: true, hub_backups_due: true })).toBe(true);
    expect(hubBackupsAsk({ open: true, hub_backups_due: false })).toBe(false);
    expect(hubBackupsAsk({ open: true })).toBe(false);
    expect(hubBackupsAsk({ open: false, hub_backups_due: true })).toBe(false);
    expect(hubBackupsAsk(null)).toBe(false);
  });
  test("its two answers are the one call, with true and with false", async () => {
    const calls: [string, unknown][] = [];
    const core = { call: async (name: string, args?: unknown) => void calls.push([name, args]) } as unknown as Pick<Core, "call">;
    await setHubBackups(core, true);
    await setHubBackups(core, false);
    expect(calls).toEqual([
      ["set_hub_backups", { on: true }],
      ["set_hub_backups", { on: false }],
    ]);
  });
  test("it says what is not on, what it does, and the two answers", () => {
    expect(HUB_BACKUPS_DUE).toBe("Hub backups are not on for this wallet.");
    expect(HUB_BACKUPS_UNSAVED).toContain("Nothing is saved");
  });
});

describe("the switch in the sheet", () => {
  test("is never on before the answer is in", () => {
    expect(hubBackupsShown(null, null)).toBe(false);
    expect(hubBackupsShown(null, true)).toBe(true);
    expect(hubBackupsShown(null, false)).toBe(false);
  });
  test("shows the choice being made until it is answered", () => {
    expect(hubBackupsShown(true, false)).toBe(true);
    expect(hubBackupsShown(false, true)).toBe(false);
    expect(hubBackupsShown(true, null)).toBe(true);
  });
});

describe("which hubs are asked", () => {
  test("each once, however written, in the order given", () => {
    expect(candidateHubs(["https://a.example/", " https://b.example "], ["https://a.example", ""], ["https://c.example"])).toEqual(["https://a.example", "https://b.example", "https://c.example"]);
    expect(candidateHubs([], [])).toEqual([]);
  });
});

describe("what a look found", () => {
  test("the backup read, the notes taken and what spends", () => {
    expect(hubRestoreSays(found, at)).toBe("The backup of at 1760000000 was read: 3 notes taken, 2,800 sat to spend at your hubs.");
    expect(hubRestoreSays({ ...found, notes: 1 }, at)).toContain("1 note taken");
    expect(hubRestoreSays({ ...found, notes: 0 }, at)).toContain("No notes to add");
  });
  test("the hubs of it that did not answer, to look again for", () => {
    expect(hubRestoreSays({ ...found, unreachable: ["https://x"] }, at)).toContain("A hub of it did not answer: look again later");
    expect(hubRestoreSays({ ...found, unreachable: ["a", "b"] }, at)).toContain("2 hubs of it did not answer");
  });
  test("none found, and the hubs that could not be asked", () => {
    const none = { ...found, made_at: null, from: null, hubs: 0, notes: 0, balance_msat: 0 };
    expect(hubRestoreSays(none, at)).toBe("No backup of these words was found at the hubs asked.");
    expect(hubRestoreSays({ ...none, problems: ["x"] }, at)).toContain("A hub could not be asked.");
    expect(hubRestoreSays({ ...none, problems: ["x", "y"] }, at)).toContain("2 hubs could not be asked.");
  });
});

describe("what a look did with contracts", () => {
  test("nothing said where none came back", () => {
    expect(hubRestoreContractLines(found)).toEqual([]);
  });
  test("how many came back, and that they are held without their recovery", () => {
    expect(hubRestoreContractLines({ ...found, contracts: 1 })).toEqual(["1 contract brought back", CONTRACTS_HELD_SAYS]);
    expect(hubRestoreContractLines({ ...found, contracts: 3, recoveries: 2 })).toEqual(["3 contracts brought back", CONTRACTS_HELD_SAYS]);
  });
  test("not held where every one came with its recovery", () => {
    expect(hubRestoreContractLines({ ...found, contracts: 2, recoveries: 2 })).toEqual(["2 contracts brought back"]);
  });
  test("each problem is listed, with or without contracts", () => {
    const lines = hubRestoreContractLines({ ...found, contracts: 1, recoveries: 1, contract_problems: ["contract record ab: refused", "contract record cd: no hub holds its body"] });
    expect(lines).toEqual(["1 contract brought back", "contract record ab: refused", "contract record cd: no hub holds its body"]);
    expect(hubRestoreContractLines({ ...found, contract_problems: ["x"] })).toEqual(["x"]);
  });
});

/** A core answering by `answers`, the calls kept. */
function core(answers: Record<string, unknown>) {
  const calls: [string, unknown][] = [];
  return {
    calls,
    call: async <T>(method: string, args?: Record<string, unknown>): Promise<T> => {
      calls.push([method, args]);
      const answer = answers[method];
      if (answer instanceof Error) throw answer;
      if (answer === undefined) throw { kind: "unavailable", message: `no ${method}` };
      return answer as T;
    },
  };
}

describe("looking for the backups at the hubs", () => {
  test("asks the hubs the wallet has and those announced, once each, and says each step", async () => {
    const stages: string[] = [];
    const c = core({
      hubs: [{ url: "https://a.example" }],
      find_hubs: { hubs: [{ name: null, hub: { url: "https://a.example/" } }, { name: null, hub: { url: "https://b.example" } }], silent: 0, silent_onion: 0 },
      restore_from_hubs: found,
    });
    expect(await lookForHubBackups(c, "mutinynet", (s) => stages.push(s))).toEqual(found);
    expect(c.calls.at(-1)).toEqual(["restore_from_hubs", { urls: ["https://a.example", "https://b.example"] }]);
    expect(stages).toEqual(["Finding hubs", "Looking for a backup at 2 hubs"]);
  });
  test("goes on with the hubs it has when none could be found, and with none asks nothing", async () => {
    const some = core({ hubs: [{ url: "https://a.example" }], restore_from_hubs: found });
    await lookForHubBackups(some, null, () => {});
    expect(some.calls.at(-1)).toEqual(["restore_from_hubs", { urls: ["https://a.example"] }]);
    const none = core({ hubs: [] });
    expect(await lookForHubBackups(none, null, () => {})).toEqual(NO_HUBS_TO_ASK);
    expect(none.calls.map(([m]) => m)).toEqual(["hubs", "find_hubs"]);
  });
  test("a failure of the restore itself is the caller's to say", async () => {
    const c = core({ hubs: [{ url: "https://a.example" }], restore_from_hubs: new Error("boom") });
    await expect(lookForHubBackups(c, null, () => {})).rejects.toThrow("boom");
  });
});

describe("where the view looks for backups at the hubs", () => {
  test("a wallet made of its words alone looks at the hubs before Setup goes on; any other restore does not", async () => {
    const restore = await Bun.file("src/restore.tsx").text();
    expect(restore).toMatch(/core\.call\("restore"[\s\S]*?\),\s*true,\s*\)/);
    expect(restore).toContain("props.onRestored(keysOnly)");
    const setup = await Bun.file("src/setup.tsx").text();
    expect(setup).toContain('setPage(keysOnly ? "find" : "hub")');
    expect(setup).toContain("<FindHubBackups");
  });
  test("Settings, Backup has the switch and the look again", async () => {
    const backup = await Bun.file("src/settings-backup.tsx").text();
    expect(backup).toContain('testid="backup-hubs"');
    const sheet = await Bun.file("src/hub-backups.tsx").text();
    for (const id of ["hub-backups", "hub-backup", "hub-backups-look", "find-hub-backups-skip", "find-hub-backups-again"]) expect(sheet).toContain(`testid="${id}"`);
    expect(sheet).toContain('"Look for hub backups again"');
  });
});
