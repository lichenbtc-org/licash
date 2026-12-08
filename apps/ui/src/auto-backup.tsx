// Automatic backups to a folder (Backup.kt `AutoBackupSheet`, `autoBackupState`):
// everything the wallet holds, encrypted with the recovery words, written to
// a folder the person picks each time it changes, for a sync tool to carry
// away. The desktop app picks the folder in the system's dialog (`choose_folder`)
// and its host writes the files (docs/desktop.md): the view names no path of its own.
// The web page, in a browser that can write to a folder, picks and writes itself
// (web-folder.ts), answering the same calls.

import { useState } from "preact/hooks";
import { useAction } from "./action";
import { useHostState } from "./app";
import { Button, Line, Problem, Say, Sheet } from "./parts";
import type { FolderBackup } from "./types";
import { useCore } from "./app";
import { BACKUP_BOTH, BACKUP_SYNC } from "./backup-says";

/** A moment, in the person's own language and zone. */
const when = (seconds: number) => new Date(seconds * 1000).toLocaleString();

interface Tauri {
  core: { invoke(command: string, args?: Record<string, unknown>): Promise<unknown> };
}

/** A folder picked in the desktop app's dialog; none if cancelled, or where there is no dialog. */
async function pickFolder(): Promise<string | null> {
  const app = (globalThis as { __TAURI__?: Tauri }).__TAURI__;
  const path = await app?.core.invoke("choose_folder");
  return typeof path === "string" && path ? path : null;
}

/** How automatic backups stand, in a line (Backup.kt `autoBackupState`). */
export function autoBackupState(backup: FolderBackup | null | undefined): string {
  if (!backup) return "Off: everything, to a folder you sync";
  if (backup.problem) return `Failing: ${backup.problem}`;
  if (backup.at === null) return "On, none written yet";
  return `On, last ${when(backup.at / 1000)}`;
}

/**
 * Automatic backups: a folder chosen, written to whenever the wallet changes.
 * `first`, from the page a new wallet is backed up on (which says what a
 * backup needs): no words of its own, and no Back up now.
 */
export function AutoBackupSheet(props: { close: () => void; first?: boolean }) {
  const core = useCore();
  const backup = useHostState()?.backup ?? null;
  const action = useAction();
  const { failure } = action;
  const [working, setWorking] = useState(false);
  /** A call run with the sheet held until it ends. */
  const run = async (call: () => Promise<unknown>) => {
    setWorking(true);
    await action.run(call);
    setWorking(false);
  };
  // Choose, or choose another: the host keeps the folder and writes the first backup at once.
  const choose = async () => {
    // The web page picks, keeps and writes in one call (its own, a click's work); the desktop app picks in its dialog and its host writes.
    if (core.kind === "web") return run(() => core.call("choose_folder"));
    setWorking(true);
    const path = await pickFolder();
    setWorking(false);
    if (path) await run(() => core.call("start_backups", { path }));
  };
  return (
    <Sheet title="Automatic backup" close={props.close} busy={working}>
      {props.first ? null : (
        <>
          <Say text={BACKUP_SYNC(true, core.kind === "web" ? "device" : "computer")} />
          <Say text={BACKUP_BOTH(true)} />
        </>
      )}
      {core.kind === "web" && !props.first ? <Say text="Written while Licash is open in this tab, and the browser may ask you to allow the folder again: Back up now does." /> : null}
      {backup ? (
        <>
          <Line label="Folder" value={<span class="mono wrap">{backup.folder}</span>} testid="backup-folder" />
          <Line label="Last backup" value={backup.at === null ? "None yet" : when(backup.at / 1000)} testid="backup-at" />
          {backup.problem ? <p class="hint error" data-testid="backup-problem">{backup.problem}</p> : null}
        </>
      ) : null}
      {failure ? <Problem title="Couldn't back up" failure={failure} /> : null}
      <div class="stack">
        {backup ? (
          <>
            {props.first ? null : <Button label={working ? "Saving…" : "Back up now"} disabled={working} onClick={() => void run(() => core.call("backup_again"))} testid="backup-now" />}
            <Button label="Another folder" kind="quiet" disabled={working} onClick={() => void choose()} testid="backup-another" />
            <Button label="Turn off" kind="quiet" disabled={working} onClick={() => void run(() => core.call("stop_backups"))} testid="backup-off" />
          </>
        ) : (
          <Button label={working ? "Saving…" : "Choose folder"} disabled={working} onClick={() => void choose()} testid="backup-choose" />
        )}
      </div>
    </Sheet>
  );
}
