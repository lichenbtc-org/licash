// The wallet behind the view: the desktop host over Tauri's IPC, or the
// web worker running the wallet compiled to WebAssembly. One shape for
// both, what one cannot do said by its capabilities.

import type { StorageRisk } from "./storage-risk";
import type { Failure, HostState } from "./types";

export interface Capabilities {
  /** Hubs, relays and the chain reached through Tor, at the user's choice. */
  tor: boolean;
  /** A chain source of the user's choosing, and coins onchain. */
  onchain: boolean;
  /** The wallet kept between visits: false for a web page's session. */
  persistent: boolean;
  /** This host supports password protection, locking and erasing. */
  lock: boolean;
  /** The user can manage swap provider URLs. */
  /** Vaults and the recovery device that claims for them. */
  vaults: boolean;
  /** Connected apps: bridges, and the notes imported through them. */
  bridges: boolean;
  /** Cold storage: coins swept to a key of the person's own. */
  cold: boolean;
  /** Backup files and state bundles, saved and restored as files. */
  backupFiles: boolean;
  /** The full, unencrypted backup file of the wallet's state (`export_state_bundle`, `from_state_bundle`): with `backupFiles`, the encrypted files alone are not it. */
  stateBundle: boolean;
  /** The recovery device's protected side: a pairing code, a hub's notes exported to another wallet and that hub frozen (`pairing_code`, `export_hub`, `exported_hubs`, `unfreeze_hub`). */
  recoveryDevice: boolean;
  /** Advanced mode's extras: rescanning, the notes. */
  advanced: boolean;
  /** A payment's details and notes (`details`, `notes_of`, `handover`). */
  details: boolean;
  /** Stats and the balance's past (`stats`, `balance_over`, `balance_samples`). */
  stats: boolean;
  /** Contacts, kept by name (`contacts` and its calls). */
  contacts: boolean;
  /** What each hub holds (`holdings`, `visited`): Money's pages. */
  holdings: boolean;
  /** Receive's more ways (`silent_address`, `donation_address` and its calls). */
  receiveWays: boolean;
  /** Signed receipts, an optional section of Receive and Send (`receipt_action`). */
  receipts: boolean;
  /**
   * Whether vaults are watched while the app is closed (Android's background job).
   * False where they are seen to only while it is open: the view then says so,
   * and asks to be kept open during a forced close.
   */
  watchesClosed: boolean;
  /** Automatic backups to a folder the person chooses (`start_backups`, `backup_again`, `stop_backups`; `HostState.backup`). */
  backupFolder: boolean;
  /** A contract being prepared can be started again (`restart_preparing`): the browser's, which can stall; the native wallets cannot. */
  restartPreparing: boolean;
}

export interface Core {
  readonly kind: "desktop" | "web";
  readonly caps: Capabilities;
  /** Answer the call `method`, rejected with a {@link Failure}. */
  call<T>(method: string, args?: Record<string, unknown>, progress?: (label: string) => void): Promise<T>;
  /** Be told the state as it changes, at once with the current one. */
  watch(listener: (state: HostState) => void): () => void;
  /** Whether the browser may delete this wallet's data (the web's only: none for the desktop app, which keeps its own files). */
  storageRisk?(): Promise<StorageRisk>;
}

/** What a rejected call carries, whatever threw it. */
export function failureOf(e: unknown): Failure {
  if (e && typeof e === "object" && "message" in e) {
    const failure = e as Partial<Failure>;
    return { ...failure, kind: failure.kind ?? "failed", message: String(failure.message) };
  }
  return { kind: "failed", message: String(e) };
}

/** A list of listeners and the last state, for a core to tell. */
export class Watchers {
  private listeners = new Set<(state: HostState) => void>();
  private last: HostState | null = null;

  /** Tell `state`, unless older than the last told (asked and pushed may cross). */
  tell(state: HostState): void {
    if (this.last && state.revision < this.last.revision) return;
    this.last = state;
    for (const listener of this.listeners) listener(state);
  }

  watch(listener: (state: HostState) => void): () => void {
    this.listeners.add(listener);
    if (this.last) listener(this.last);
    return () => this.listeners.delete(listener);
  }
}
