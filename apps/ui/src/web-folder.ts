// Automatic backups to a folder, in a browser that has the File System Access
// API (Chromium's), as the desktop host's (apps/desktop/host/src/folder_backup.rs):
// the same sealed snapshot the web core already exports (`prepare_backup`),
// written to a folder the person picks, for a sync tool to carry away.
//
// - The folder is `Licash-<id>` inside the one picked (or the one picked, if it
//   is named so), the id the core's: `s-<generation>-<writer>.lcb`, one file
//   to a snapshot (this core detaches no contract state, so no `b-<name>.lcb`).
// - Each is written whole (a writable stream commits on close: nothing in part),
//   and the newest three this install wrote are kept, older ones deleted.
//   Which are this install's is kept beside the folder in IndexedDB: the core
//   gives a new writer to each, so a name does not say.
// - The folder's handle is kept in IndexedDB. The browser may lapse the
//   permission to write there; asking again needs a click, so a lapsed one is
//   said, with the click that mends it (Back up now), never asked unprompted.
// - Written when the wallet changed and rested 30 seconds, or 5 minutes after
//   the first change; never within 5 minutes of the last, and after a failure
//   not before 5 minutes. Only while the page is open: a tab watches nothing closed.
//
// Absent (no handle kept) is off: nothing is written anywhere until a folder is picked.

import type { FolderBackup } from "./types";

/** The newest snapshots of this install kept in the folder. */
export const KEEP = 3;
/** A change is written once the wallet rests this long, or this long after the first change at the latest. */
export const REST_MS = 30_000;
export const MOST_MS = 5 * 60_000;
/** Between two automatic writes, and after a failure. */
export const MIN_BETWEEN_MS = 5 * 60_000;
export const RETRY_MS = 5 * 60_000;

/** What the page keeps between visits (IndexedDB), so a test gives its own. */
export interface Kv {
  get<T>(key: string): Promise<T | undefined>;
  set(key: string, value: unknown): Promise<void>;
  del(key: string): Promise<void>;
}

export type Permission = "granted" | "prompt" | "denied";

/** A folder, as far as a backup needs one. */
export interface Dir {
  name: string;
  /** What is kept of it (the handle itself). */
  raw: unknown;
  /** Whether writing there is allowed; asked of the person (a click) if `ask`. */
  permission(ask: boolean): Promise<Permission>;
  /** The folder `name` inside it, made if not there. */
  subdir(name: string): Promise<Dir>;
  /** `bytes` written to `name`, whole or not at all; the length it has after. */
  write(name: string, bytes: Uint8Array): Promise<number>;
  remove(name: string): Promise<void>;
}

/** What the backup is told of the wallet: the snapshot to write (the core's `prepare_backup`). */
export interface Prepared {
  step: { type: string; run?: { folder: string; generation: number } };
  files: { name: string; base64: string }[];
}

export interface Deps {
  kv: Kv;
  /** The system's folder picker (a click's work); none picked is null. */
  pick(): Promise<Dir | null>;
  /** The folder a handle kept is, again. */
  restore(raw: unknown): Dir;
  prepare(): Promise<Prepared>;
  published(generation: number): Promise<void>;
  now(): number;
  /** Told whenever what is said of the backup changes. */
  told(backup: FolderBackup | null): void;
}

const bytesOf = (base64: string): Uint8Array => Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));

/** The names of snapshots, oldest first by generation (the names carry it, zero-padded): those past the newest `keep`. */
export function snapshotsToDelete(written: string[], keep = KEEP): string[] {
  const snapshots = [...new Set(written)].filter((n) => /^s-\d+-[0-9a-f]+\.lcb$/.test(n)).sort();
  return snapshots.slice(0, Math.max(0, snapshots.length - keep));
}

export interface Clock {
  /** The state's revision as last seen, and as it was when last backed up. */
  seen: number | null;
  backed: number | null;
  changedFirst: number | null;
  changedLast: number | null;
  /** The last write, and none tried again before `retry` after a failure. */
  lastWrite: number | null;
  retry: number | null;
}

export const newClock = (): Clock => ({ seen: null, backed: null, changedFirst: null, changedLast: null, lastWrite: null, retry: null });

/** Note that the state now has `revision`, at `now`: a change starts the resting. */
export function changed(clock: Clock, revision: number, now: number): void {
  if (clock.seen === revision) return;
  if (clock.seen === clock.backed || clock.changedFirst === null) clock.changedFirst = now;
  clock.seen = revision;
  clock.changedLast = now;
}

/** Whether a backup is due at `now`: the wallet changed and rested, or changed long since, and it is not too soon after the last, or a failure. */
export function due(clock: Clock, now: number): boolean {
  if (clock.seen === null || clock.seen === clock.backed) return false;
  if (clock.retry !== null && now < clock.retry) return false;
  if (clock.lastWrite !== null && now - clock.lastWrite < MIN_BETWEEN_MS) return false;
  return (clock.changedLast !== null && now - clock.changedLast >= REST_MS) || (clock.changedFirst !== null && now - clock.changedFirst >= MOST_MS);
}

/** How long until `due` can first be true, for a timer: null if nothing is waiting. */
export function dueIn(clock: Clock, now: number): number | null {
  if (clock.seen === null || clock.seen === clock.backed) return null;
  const rested = clock.changedLast === null ? Infinity : clock.changedLast + REST_MS;
  const long = clock.changedFirst === null ? Infinity : clock.changedFirst + MOST_MS;
  const spaced = clock.lastWrite === null ? 0 : clock.lastWrite + MIN_BETWEEN_MS;
  const at = Math.max(Math.min(rested, long), spaced, clock.retry ?? 0);
  return Math.max(0, at - now);
}

export const NEEDS_PERMISSION = (folder: string) => `Licash may not write to ${folder} now: the browser asks again. Choose Back up now, and allow it.`;

export class FolderBackups {
  private dir: Dir | null = null;
  private at: number | null = null;
  private problem: string | null = null;
  private busy = false;
  readonly clock = newClock();

  constructor(private deps: Deps) {}

  /** What is said of the backup now: none while off. */
  say(): FolderBackup | null {
    return this.dir ? { folder: this.dir.name, at: this.at, problem: this.problem } : null;
  }

  private told(): void {
    this.deps.told(this.say());
  }

  /** The folder kept from a visit before, if one: said at once, written to only on its own time. */
  async load(): Promise<void> {
    const raw = await this.deps.kv.get<unknown>("handle");
    if (raw === undefined) return;
    this.dir = this.deps.restore(raw);
    this.at = (await this.deps.kv.get<number>("at")) ?? null;
    this.told();
  }

  /** A folder picked (a click), kept first, then the first backup written now. Cancelled, nothing changes. */
  async start(): Promise<void> {
    const dir = await this.deps.pick();
    if (!dir) return;
    // Kept before anything is written: a first backup that fails is shown failing, not forgotten.
    await this.deps.kv.set("handle", dir.raw);
    await this.deps.kv.del("at");
    await this.deps.kv.set("written", []);
    this.dir = dir;
    this.at = null;
    this.problem = null;
    this.told();
    await this.write(true);
  }

  /** A backup written now, on a click: the permission asked again if it lapsed. */
  async again(): Promise<void> {
    if (!this.dir) throw { kind: "failed", message: "no backup folder is chosen" };
    await this.write(true);
  }

  /** No more backups: those in the folder stay, and the folder is forgotten. */
  async stop(): Promise<void> {
    await this.deps.kv.del("handle");
    await this.deps.kv.del("at");
    await this.deps.kv.del("written");
    this.dir = null;
    this.at = null;
    this.problem = null;
    this.told();
  }

  /** The wallet's state is at `revision`: noted, and written if it is time (without a click: only where permission is kept). */
  async seen(revision: number): Promise<void> {
    changed(this.clock, revision, this.deps.now());
  }

  /** Whether an automatic backup is due now, and written if so. */
  async tick(): Promise<void> {
    if (!this.dir || this.busy || !due(this.clock, this.deps.now())) return;
    await this.write(false);
  }

  /** Written to the folder: the snapshot the core makes, then the older ones this install wrote beyond the newest three deleted. */
  private async write(click: boolean): Promise<void> {
    const dir = this.dir;
    if (!dir || this.busy) return;
    this.busy = true;
    const revision = this.clock.seen;
    try {
      const permission = await dir.permission(click);
      if (permission !== "granted") {
        this.problem = NEEDS_PERMISSION(dir.name);
        // Not asked again on its own, only looked at every few minutes: it needs the click.
        this.clock.retry = this.deps.now() + RETRY_MS;
        this.told();
        if (click) throw { kind: "failed", message: this.problem };
        return;
      }
      const prepared = await this.deps.prepare();
      if (prepared.step.type !== "write" || !prepared.step.run) {
        this.clock.backed = revision;
        this.problem = null;
        this.told();
        return;
      }
      const folder = dir.name === prepared.step.run.folder ? dir : await dir.subdir(prepared.step.run.folder);
      for (const file of prepared.files) {
        const bytes = bytesOf(file.base64);
        const length = await folder.write(file.name, bytes);
        if (length !== bytes.length) throw new Error(`${file.name} written in part: ${length} of ${bytes.length} bytes`);
      }
      await this.deps.published(prepared.step.run.generation);
      const written = [...((await this.deps.kv.get<string[]>("written")) ?? []), ...prepared.files.map((f) => f.name)];
      const gone = snapshotsToDelete(written);
      for (const name of gone) await folder.remove(name).catch(() => {});
      await this.deps.kv.set("written", written.filter((n) => !gone.includes(n)));
      this.at = this.deps.now();
      await this.deps.kv.set("at", this.at);
      this.clock.backed = revision;
      this.clock.lastWrite = this.at;
      this.clock.retry = null;
      this.problem = null;
      this.told();
    } catch (e) {
      const message = (e as { message?: string }).message ?? String(e);
      this.problem = this.problem ?? message;
      this.clock.retry = this.deps.now() + RETRY_MS;
      this.told();
      throw e;
    } finally {
      this.busy = false;
    }
  }
}

// ---- The browser's side of it ----

interface FsHandle {
  kind: "file" | "directory";
  name: string;
  queryPermission?(descriptor: { mode: "readwrite" }): Promise<Permission>;
  requestPermission?(descriptor: { mode: "readwrite" }): Promise<Permission>;
}
interface FsFile extends FsHandle {
  createWritable(): Promise<{ write(data: BufferSource): Promise<void>; close(): Promise<void> }>;
  getFile(): Promise<{ size: number }>;
}
interface FsDir extends FsHandle {
  getDirectoryHandle(name: string, options?: { create: boolean }): Promise<FsDir>;
  getFileHandle(name: string, options?: { create: boolean }): Promise<FsFile>;
  removeEntry(name: string): Promise<void>;
}

/** Whether this browser can write to a folder the person picks (Chromium's File System Access API). */
export const supportsFolder = (): boolean => typeof (globalThis as { showDirectoryPicker?: unknown }).showDirectoryPicker === "function";

export function dirOf(handle: FsDir): Dir {
  return {
    name: handle.name,
    raw: handle,
    async permission(ask) {
      const mode = { mode: "readwrite" } as const;
      const now = (await handle.queryPermission?.(mode)) ?? "prompt";
      if (now === "granted" || !ask) return now;
      return (await handle.requestPermission?.(mode)) ?? "denied";
    },
    async subdir(name) {
      return dirOf(await handle.getDirectoryHandle(name, { create: true }));
    },
    async write(name, bytes) {
      const file = await handle.getFileHandle(name, { create: true });
      const out = await file.createWritable();
      await out.write(bytes as BufferSource);
      await out.close();
      return (await file.getFile()).size;
    },
    async remove(name) {
      await handle.removeEntry(name);
    },
  };
}

/** The folder picker, as a click's work: none picked is null. */
export async function pickDirectory(): Promise<Dir | null> {
  try {
    const picker = (globalThis as unknown as { showDirectoryPicker(options: { mode: "readwrite" }): Promise<FsDir> }).showDirectoryPicker;
    return dirOf(await picker.call(globalThis, { mode: "readwrite" }));
  } catch (e) {
    if ((e as { name?: string }).name === "AbortError") return null;
    throw { kind: "failed", message: `The folder could not be chosen: ${(e as Error).message}` };
  }
}

/** IndexedDB, one store of what is kept. */
export function idbKv(): Kv {
  const open = () =>
    new Promise<IDBDatabase>((resolve, reject) => {
      const request = indexedDB.open("licash-folder-backup", 1);
      request.onupgradeneeded = () => request.result.createObjectStore("kv");
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
  const run = async <T>(mode: IDBTransactionMode, work: (store: IDBObjectStore) => IDBRequest<T>): Promise<T> => {
    const db = await open();
    try {
      return await new Promise<T>((resolve, reject) => {
        const request = work(db.transaction("kv", mode).objectStore("kv"));
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
    } finally {
      db.close();
    }
  };
  return {
    get: <T>(key: string) => run("readonly", (s) => s.get(key)) as Promise<T | undefined>,
    set: async (key, value) => void (await run("readwrite", (s) => s.put(value, key))),
    del: async (key) => void (await run("readwrite", (s) => s.delete(key))),
  };
}
