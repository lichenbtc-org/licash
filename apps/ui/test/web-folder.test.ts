// Automatic backups to a folder in the browser (web-folder.ts), as the desktop host's.

import { describe, expect, test } from "bun:test";
import { FolderBackups, KEEP, MIN_BETWEEN_MS, MOST_MS, NEEDS_PERMISSION, REST_MS, changed, due, dueIn, newClock, snapshotsToDelete, type Dir, type Kv, type Permission, type Prepared } from "../src/web-folder";

const name = (generation: number, writer = "ab12cd34") => `s-${String(generation).padStart(20, "0")}-${writer}.lcb`;

describe("which snapshots are deleted", () => {
  test("those past the newest three, oldest first, by generation", () => {
    const written = [4, 1, 3, 2, 5].map((g) => name(g));
    expect(snapshotsToDelete(written)).toEqual([name(1), name(2)]);
    expect(KEEP).toBe(3);
  });
  test("none while three or fewer, and only snapshots are named", () => {
    expect(snapshotsToDelete([name(1), name(2), name(3)])).toEqual([]);
    expect(snapshotsToDelete([name(1), "notes.txt", "b-ab.lcb", name(2), name(3), name(4)])).toEqual([name(1)]);
  });
});

describe("when a backup is due", () => {
  test("not until the wallet changed, and then rested, or changed long since", () => {
    const clock = newClock();
    expect(due(clock, 0)).toBe(false);
    changed(clock, 1, 1_000);
    expect(due(clock, 1_000 + REST_MS - 1)).toBe(false);
    expect(due(clock, 1_000 + REST_MS)).toBe(true);
    // Changing on: resting starts again, until the first change is long past.
    changed(clock, 2, 1_000 + REST_MS - 1);
    expect(due(clock, 1_000 + REST_MS)).toBe(false);
    expect(due(clock, 1_000 + MOST_MS)).toBe(true);
  });
  test("not what was backed up already, not within five minutes of the last, nor after a failure", () => {
    const clock = newClock();
    changed(clock, 1, 0);
    clock.backed = 1;
    expect(due(clock, REST_MS * 10)).toBe(false);
    changed(clock, 2, 0);
    clock.lastWrite = 1_000;
    expect(due(clock, REST_MS + 1)).toBe(false);
    expect(due(clock, 1_000 + MIN_BETWEEN_MS)).toBe(true);
    clock.retry = 2_000_000;
    expect(due(clock, 1_000_000)).toBe(false);
  });
  test("how long until it can be, for a timer; none if nothing waits", () => {
    const clock = newClock();
    expect(dueIn(clock, 0)).toBeNull();
    changed(clock, 1, 0);
    expect(dueIn(clock, 0)).toBe(REST_MS);
    clock.lastWrite = 0;
    expect(dueIn(clock, 0)).toBe(MIN_BETWEEN_MS);
  });
});

/** A folder in memory: files by name, a permission, and subfolders. */
class Fake implements Dir {
  files = new Map<string, Uint8Array>();
  subs = new Map<string, Fake>();
  permissionNow: Permission = "granted";
  asked = 0;
  partial = false;
  constructor(public name: string) {}
  get raw() {
    return this;
  }
  async permission(ask: boolean) {
    if (ask) this.asked++;
    if (ask && this.permissionNow === "prompt") this.permissionNow = this.allow ? "granted" : "denied";
    return this.permissionNow;
  }
  allow = true;
  async subdir(name: string) {
    if (!this.subs.has(name)) this.subs.set(name, new Fake(name));
    return this.subs.get(name)!;
  }
  async write(name: string, bytes: Uint8Array) {
    this.files.set(name, bytes);
    return this.partial ? bytes.length - 1 : bytes.length;
  }
  async remove(name: string) {
    this.files.delete(name);
  }
}

function setup(picked: Fake | null = new Fake("Sync")) {
  const store = new Map<string, unknown>();
  const kv: Kv = {
    get: async <T,>(k: string) => store.get(k) as T | undefined,
    set: async (k, v) => void store.set(k, v),
    del: async (k) => void store.delete(k),
  };
  let generation = 0;
  let clock = 1_000_000;
  const told: unknown[] = [];
  const published: number[] = [];
  const folderId = "Licash-0123456789abcdef";
  const prepare = async (): Promise<Prepared> => {
    generation += 1;
    return { step: { type: "write", run: { folder: folderId, generation } }, files: [{ name: name(generation), base64: btoa(`snapshot ${generation}`) }] };
  };
  const backups = new FolderBackups({
    kv,
    pick: async () => picked,
    restore: (raw) => raw as Dir,
    prepare,
    published: async (g) => void published.push(g),
    now: () => clock,
    told: (b) => void told.push(b),
  });
  return { backups, store, picked, published, told, folderId, tick: (ms: number) => (clock += ms) };
}

describe("a folder picked", () => {
  test("is kept first, then backed up into the folder of the core's name, named as the desktop's", async () => {
    const { backups, store, picked, folderId, published } = setup();
    await backups.start();
    expect(store.get("handle")).toBe(picked);
    const folder = picked!.subs.get(folderId)!;
    expect([...folder.files.keys()]).toEqual([name(1)]);
    expect(new TextDecoder().decode(folder.files.get(name(1)))).toBe("snapshot 1");
    expect(published).toEqual([1]);
    expect(backups.say()).toEqual({ folder: "Sync", at: 1_000_000, problem: null });
  });
  test("the folder picked being the core's own is written in, not under", async () => {
    const own = new Fake("Licash-0123456789abcdef");
    const { backups } = setup(own);
    await backups.start();
    expect([...own.files.keys()]).toEqual([name(1)]);
    expect(own.subs.size).toBe(0);
  });
  test("cancelled, nothing is kept and none is on", async () => {
    const { backups, store } = setup(null);
    await backups.start();
    expect(store.size).toBe(0);
    expect(backups.say()).toBeNull();
  });
});

describe("rotation", () => {
  test("the newest three this install wrote stay, older ones are deleted, others' files are not", async () => {
    const { backups, picked, folderId } = setup();
    await backups.start();
    const folder = picked!.subs.get(folderId)!;
    folder.files.set(name(0, "ffffffff"), new Uint8Array([1]));
    for (let i = 0; i < 4; i++) await backups.again();
    expect([...folder.files.keys()].sort()).toEqual([name(0, "ffffffff"), name(3), name(4), name(5)]);
  });
});

describe("a folder that does not take it, or whose permission lapsed", () => {
  test("a write in part is a problem, said, and tried again later, never crashing the rest", async () => {
    const { backups, picked, folderId } = setup();
    const inside = await picked!.subdir(folderId);
    inside.partial = true;
    await expect(backups.start()).rejects.toBeDefined();
    expect(backups.say()?.problem).toContain("written in part");
    expect(backups.say()?.folder).toBe("Sync");
    inside.partial = false;
    await backups.again();
    expect(backups.say()?.problem).toBeNull();
  });
  test("an automatic backup does not ask for the permission: it says so, and waits for the click", async () => {
    const { backups, picked, tick } = setup();
    await backups.start();
    picked!.permissionNow = "prompt";
    const askedBefore = picked!.asked;
    backups.clock.seen = 99;
    backups.clock.changedFirst = 0;
    backups.clock.changedLast = 0;
    backups.clock.lastWrite = null;
    tick(REST_MS * 2);
    await backups.tick();
    expect(picked!.asked).toBe(askedBefore);
    expect(backups.say()?.problem).toBe(NEEDS_PERMISSION("Sync"));
  });
  test("the click that asks again mends it when allowed, and says so when refused", async () => {
    const { backups, picked } = setup();
    await backups.start();
    picked!.permissionNow = "prompt";
    picked!.allow = false;
    await expect(backups.again()).rejects.toMatchObject({ message: NEEDS_PERMISSION("Sync") });
    expect(backups.say()?.problem).toBe(NEEDS_PERMISSION("Sync"));
    picked!.permissionNow = "prompt";
    picked!.allow = true;
    await backups.again();
    expect(backups.say()?.problem).toBeNull();
  });
});

describe("off, kept, and stopped", () => {
  test("nothing kept is off, and a backup asked for says no folder is chosen", async () => {
    const { backups } = setup();
    await backups.load();
    expect(backups.say()).toBeNull();
    await expect(backups.again()).rejects.toMatchObject({ message: "no backup folder is chosen" });
  });
  test("a folder kept from a visit before is said at once, with when it was last written, and nothing is written", async () => {
    const first = setup();
    await first.backups.start();
    const again = setup();
    for (const [k, v] of first.store) again.store.set(k, v);
    await again.backups.load();
    expect(again.backups.say()).toEqual({ folder: "Sync", at: 1_000_000, problem: null });
    expect(first.picked!.subs.get(first.folderId)!.files.size).toBe(1);
    expect(again.published).toEqual([]);
  });
  test("stopped, it forgets the folder and its record, and leaves the files", async () => {
    const { backups, store, picked, folderId } = setup();
    await backups.start();
    await backups.stop();
    expect(store.size).toBe(0);
    expect(backups.say()).toBeNull();
    expect(picked!.subs.get(folderId)!.files.size).toBe(1);
  });
});
