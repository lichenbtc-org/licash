// Restoring from the automatic backup's folder (Backup.kt `Find backup`): the
// person picks the folder a sync tool carries the backups in, and the files
// of the wallet's own folder, `Licash-<id>`, in it or the one picked, are read
// whole, as if chosen one by one. In a browser with the File System Access
// API (Chromium's); the desktop app has no way to read a folder from the view,
// and needs a host call for it (docs/desktop.md).

import { toBase64 } from "./bytes";
import type { Staged } from "./types";

/** The most files read (Folder.kt `MOST_BACKUP_FILES`): a folder with more is not one of backups. */
export const MOST_FILES = 4096;

/** A folder or file as far as reading backups needs. */
export interface Entry {
  kind: "file" | "directory";
  name: string;
  getFile?(): Promise<{ size: number; arrayBuffer(): Promise<ArrayBuffer> }>;
  values?(): AsyncIterable<Entry>;
}

/** Whether `name` is a file of a backup: a snapshot or a state kept beside it. */
export const isBackupFile = (name: string): boolean => /^[sb]-[0-9a-zA-Z_-]+\.lcb$/.test(name);

/** Whether `name` is a wallet's backup folder. */
export const isBackupFolder = (name: string): boolean => /^Licash-[0-9a-f]+$/.test(name);

/**
 * The backup files in `root` and in its folders named as a backup's, each at
 * most `most` bytes (a larger one is not a backup's, as the host would refuse
 * it) read whole as base64. Fails if the folder holds more than `MOST_FILES`.
 */
export async function readBackupFolder(root: Entry, most: number): Promise<Staged[]> {
  const out: Staged[] = [];
  let seen = 0;
  const visit = async (dir: Entry, folders: boolean): Promise<void> => {
    for await (const entry of dir.values?.() ?? []) {
      if (++seen > MOST_FILES) throw { kind: "failed", message: `The folder holds more than ${MOST_FILES} files: choose the one the backups are in.` };
      if (entry.kind === "directory") {
        if (folders && isBackupFolder(entry.name)) await visit(entry, false);
      } else if (isBackupFile(entry.name) && entry.getFile) {
        const file = await entry.getFile();
        if (file.size > most) continue;
        out.push({ name: entry.name, base64: toBase64(new Uint8Array(await file.arrayBuffer())) });
      }
    }
  };
  await visit(root, true);
  return out;
}

/** The folder the person picks to read from; null if none. */
export async function pickBackupFolder(): Promise<Entry | null> {
  try {
    const picker = (globalThis as unknown as { showDirectoryPicker(options: { mode: "read" }): Promise<Entry> }).showDirectoryPicker;
    return await picker.call(globalThis, { mode: "read" });
  } catch (e) {
    if ((e as { name?: string }).name === "AbortError") return null;
    throw { kind: "failed", message: `The folder could not be opened: ${(e as Error).message}` };
  }
}
