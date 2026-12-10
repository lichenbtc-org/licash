// U34: restoring from the backup's folder (Backup.kt "Find backup"), the secrets copied (Backup.kt,
// Bridges.kt), and the words of Send and Money.

import { describe, expect, test } from "bun:test";
import type { Core } from "../src/core";
import { MOST_FILES, canReadFolder, chooseBackupFolder, isBackupFile, isBackupFolder, readBackupFolder, type Entry } from "../src/folder-read";
import { parsePhrase, phraseCopy } from "../src/backup-says";
import { SECRET_KEPT_MS, URI_COPIED, WORDS_COPIED, copySecret, type Board } from "../src/secret-copy";

const file = (name: string, text: string): Entry => ({ kind: "file", name, getFile: async () => ({ size: text.length, arrayBuffer: async () => new TextEncoder().encode(text).buffer as ArrayBuffer }) });
const dir = (name: string, ...entries: Entry[]): Entry => ({ kind: "directory", name, values: async function* () { yield* entries; } });

describe("which files are a backup's", () => {
  test("snapshots and the states kept beside them, by name", () => {
    expect(isBackupFile("s-00000000000000000002-ab12cd34.lcb")).toBe(true);
    expect(isBackupFile("b-9f3a1c.lcb")).toBe(true);
    for (const not of ["notes.txt", "s-1.lcb.part", "licash-backup.licash", "../s-1.lcb", "x-1.lcb", ".lcb"]) expect(isBackupFile(not)).toBe(false);
  });
  test("the wallet's own folder, named by its id", () => {
    expect(isBackupFolder("Licash-0123456789abcdef")).toBe(true);
    for (const not of ["Licash", "Photos", "Licash-xyz", "licash-0123"]) expect(isBackupFolder(not)).toBe(false);
  });
});

describe("reading the folder the backups are kept in", () => {
  test("its files and those of the wallet's own folder in it, nothing else read", async () => {
    const root = dir("Sync", dir("Licash-0123456789abcdef", file("s-2-ab12.lcb", "two"), file("s-1-ab12.lcb", "one"), file("notes.txt", "x")), dir("Photos", file("s-9-ab12.lcb", "hidden")), file("b-ff.lcb", "blob"), file("readme.txt", "x"));
    const read = await readBackupFolder(root, 1000);
    expect(read.map((f) => f.name).sort()).toEqual(["b-ff.lcb", "s-1-ab12.lcb", "s-2-ab12.lcb"]);
    expect(atob(read.find((f) => f.name === "s-2-ab12.lcb")!.base64)).toBe("two");
  });
  test("the wallet's own folder picked itself", async () => {
    const own = dir("Licash-0123456789abcdef", file("s-1-ab12.lcb", "one"));
    expect((await readBackupFolder(own, 1000)).map((f) => f.name)).toEqual(["s-1-ab12.lcb"]);
  });
  test("a wallet's own folder chosen holds no other's", async () => {
    const own = dir("Licash-0123456789abcdef", file("s-1-ab12.lcb", "one"), dir("Licash-ffff", file("s-8-ab12.lcb", "deeper")));
    expect((await readBackupFolder(own, 1000)).map((f) => f.name)).toEqual(["s-1-ab12.lcb"]);
  });
  test("a file larger than the host takes is left", async () => {
    const root = dir("Sync", file("s-1-ab12.lcb", "x".repeat(50)), file("s-2-ab12.lcb", "x"));
    expect((await readBackupFolder(root, 10)).map((f) => f.name)).toEqual(["s-2-ab12.lcb"]);
  });
  test("a folder of more files than backups are is not one of them", async () => {
    const many = dir("Sync", ...Array.from({ length: MOST_FILES + 1 }, (_, i) => file(`f${i}.txt`, "")));
    await expect(readBackupFolder(many, 10)).rejects.toMatchObject({ message: expect.stringContaining("more than 4096") });
  });
  test("an empty folder reads none", async () => {
    expect(await readBackupFolder(dir("Sync"), 10)).toEqual([]);
  });
});

describe("a secret copied", () => {
  const board = (held: { text: string }, mayRead: boolean): Board => ({
    writeText: async (t) => void (held.text = t),
    readText: async () => held.text,
    mayRead: async () => mayRead,
  });
  const run = async (b: Board, change?: () => void) => {
    let after: (() => void) | undefined;
    await copySecret("secret words", b, 60_000, (f) => void (after = f));
    change?.();
    await (after as unknown as () => Promise<void>)();
  };
  test("is cleared after its minute if the clipboard still holds it and may be read", async () => {
    const held = { text: "" };
    await run(board(held, true));
    expect(held.text).toBe("");
  });
  test("what was copied since is left alone", async () => {
    const held = { text: "" };
    await run(board(held, true), () => (held.text = "something else"));
    expect(held.text).toBe("something else");
  });
  test("where the clipboard may not be read, nothing is touched", async () => {
    const held = { text: "" };
    await run(board(held, false));
    expect(held.text).toBe("secret words");
  });
  test("says why, in Android's words, and for how long", () => {
    expect(SECRET_KEPT_MS).toBe(60_000);
    expect(WORDS_COPIED).toContain("clear the clipboard by copying any other text");
    expect(URI_COPIED).toContain("Copied for a minute");
  });
});

describe("the words copied carry the birthday (Backup.kt phraseCopy, parsePhrase)", () => {
  const words = ["abandon", "ability", "zoo"];
  test("the words, then a line birthday BLOCK in plain digits", () => {
    expect(phraseCopy(words, 800_000)).toBe("abandon ability zoo\nbirthday 800000");
    expect(phraseCopy(words, null)).toBe("abandon ability zoo");
  });
  test("pasted back, the line is the birthday and not a word", () => {
    expect(parsePhrase(phraseCopy(words, 800_000))).toEqual({ words: "abandon ability zoo", birthday: "800000" });
    expect(parsePhrase(" Abandon ability\n zoo\n\n Birthday:  block 7 ")).toEqual({ words: "abandon ability\n zoo", birthday: "7" });
    expect(parsePhrase("birthday 800,000\nabandon ability zoo")).toEqual({ words: "abandon ability zoo", birthday: "800000" });
  });
  test("words alone read as before; a birthday that is no block number is dropped with its line", () => {
    expect(parsePhrase("abandon ability zoo")).toEqual({ words: "abandon ability zoo", birthday: null });
    expect(parsePhrase("abandon birthday")).toEqual({ words: "abandon", birthday: null });
    expect(parsePhrase("abandon birthday 99999999999")).toEqual({ words: "abandon", birthday: null });
    expect(parsePhrase("abandon birthday 0")).toEqual({ words: "abandon", birthday: null });
  });
});

describe("the folder chosen in the desktop app", () => {
  const app = globalThis as { __TAURI__?: unknown };
  const desktop = (calls: unknown[]): Core => ({ kind: "desktop", call: async (method: string, args: unknown) => (calls.push({ method, args }), [{ name: "s-1-ab12.lcb", base64: "b25l" }]) }) as unknown as Core;
  test("is read by the host, by the path the dialog gave", async () => {
    const asked: string[] = [];
    app.__TAURI__ = { core: { invoke: async (c: string) => (asked.push(c), "/home/you/Sync") } };
    const calls: unknown[] = [];
    try {
      expect(canReadFolder(desktop(calls))).toBe(true);
      expect(await chooseBackupFolder(desktop(calls), 10)).toEqual([{ name: "s-1-ab12.lcb", base64: "b25l" }]);
      expect(asked).toEqual(["choose_folder"]);
      expect(calls).toEqual([{ method: "read_backup_folder", args: { path: "/home/you/Sync" } }]);
    } finally {
      delete app.__TAURI__;
    }
  });
  test("a dialog cancelled reads nothing", async () => {
    app.__TAURI__ = { core: { invoke: async () => null } };
    const calls: unknown[] = [];
    try {
      expect(await chooseBackupFolder(desktop(calls), 10)).toBeNull();
      expect(calls).toEqual([]);
    } finally {
      delete app.__TAURI__;
    }
  });
  test("with no dialog (no app), none is offered", () => expect(canReadFolder(desktop([]))).toBe(false));
});

describe("one words view and one restore, as Android's (Backup.kt Phrase, Restore)", () => {
  const ANDROID = "../mobile/android/app/src/main/kotlin/org/licash/wallet/ui/Backup.kt";
  const defined = async (pattern: RegExp) => {
    const found: string[] = [];
    for await (const name of new Bun.Glob("*.tsx").scan("src")) if (pattern.test(await Bun.file(`src/${name}`).text())) found.push(name);
    return found;
  };
  test("each is defined once, in one file", async () => {
    expect(await defined(/^(export )?function Phrase\(/m)).toEqual(["settings-backup.tsx"]);
    expect(await defined(/^(export )?function Restore\(/m)).toEqual(["restore.tsx"]);
    expect(await defined(/RestoreFromFile|function Words\(/)).toEqual([]);
  });
  test("the entries and fields of Restore carry Android's tags", async () => {
    const kotlin = await Bun.file(ANDROID).text();
    const view = await Bun.file("src/restore.tsx").text();
    for (const tag of ["restore-folder", "restore-file", "restore-words", "phrase", "restore-birthday", "restore", "find-backup"]) {
      expect(kotlin).toContain(`"${tag}"`);
      expect(view).toContain(`testid="${tag}"`);
    }
  });
});
