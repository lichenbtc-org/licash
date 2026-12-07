// A browser that may delete the wallet's data says so (storage-risk.ts): a
// notice on Home and Settings while a Safari tab holds anything, stronger with
// a vault, and a sheet before a vault is opened where storage is not kept.

import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { pokeAnswers, useAnswer, useCore } from "./app";
import type { Core } from "./core";
import { Button, Say, Sheet } from "./parts";
import { useRouter } from "./router";
import { SAFARI_DELETES, SAFARI_INSTALL, STORAGE_NOT_KEPT, isStorageNotKept, type StorageRisk } from "./storage-risk";
import type { Balance, Contract } from "./types";
import { hasVault } from "./vault-logic";

/** What the browser says of keeping the data, asked now and whenever the page is looked at again; none where nothing says. */
export function useStorageRisk(): StorageRisk | null {
  const core = useCore();
  const [risk, setRisk] = useState<StorageRisk | null>(null);
  useEffect(() => {
    if (!core.storageRisk) return;
    let live = true;
    const ask = () => void core.storageRisk!().then((r) => live && setRisk(r), () => {});
    ask();
    document.addEventListener("visibilitychange", ask);
    return () => {
      live = false;
      document.removeEventListener("visibilitychange", ask);
    };
  }, [core]);
  return risk;
}

/** Whether a wallet holds anything the browser could take with it: notes, bitcoin onchain, or a vault. */
export const holdsAnything = (balance: Balance | null, contracts: Contract[] | null): boolean =>
  !!balance && (balance.notes_msat > 0 || balance.onchain > 0 || (contracts ?? []).length > 0);

/** The notice's words: Safari's 7 days, the install hint, the backup; a vault's own data said too. */
export function storageSays(vault: boolean): string {
  return vault
    ? `${SAFARI_DELETES} This wallet has a contract, and what watches it is part of that data. ${SAFARI_INSTALL}`
    : `${SAFARI_DELETES} ${SAFARI_INSTALL}`;
}

/** Never dismissed: shown while a Safari tab holds anything, with the way to a backup. */
export function StorageBanner() {
  const risk = useStorageRisk();
  const router = useRouter();
  const balance = useAnswer<Balance>("balance");
  const contracts = useAnswer<Contract[]>("contracts");
  if (!risk?.safariTab || !holdsAnything(balance, contracts)) return null;
  const vault = hasVault(contracts ?? []);
  return (
    <div class={`notice warn storage-risk${vault ? " strong" : ""}`} role="status" data-testid="storage-risk">
      <p>{storageSays(vault)}</p>
      <Button label="Back up" kind="quiet" small onClick={() => router.push({ page: "settings", sub: "backup" })} testid="storage-backup" />
    </div>
  );
}

/**
 * Open a vault, or ask first where the browser has not promised to keep its
 * data: the core refuses (`STORAGE_NOT_KEPT`) unless told `storage_risk_accepted`,
 * which is said once the person has read the sheet and opens it anyway.
 */
export async function openVault<T>(core: Core, ask: () => Promise<boolean>, call: string, args: Record<string, unknown>): Promise<T> {
  const opened = await (async () => {
    try {
      return await core.call<T>(call, args);
    } catch (e) {
      if (!isStorageNotKept(e)) throw e;
      if (!(await ask())) throw { kind: STORAGE_NOT_KEPT, message: "Not opened: this browser hasn't promised to keep Licash's data." };
      return core.call<T>(call, { ...args, storage_risk_accepted: true });
    }
  })();
  // Answered once the opening is stored, and the host goes on with it unasked: what the page shows is asked again now, and while it goes on (opening-watch.tsx).
  pokeAnswers();
  return opened;
}

/** The sheet asking, and how to ask it: resolves to whether she opens anyway. */
export function useStorageAsk(): [() => Promise<boolean>, ComponentChildren] {
  const risk = useStorageRisk();
  const [answer, setAnswer] = useState<((open: boolean) => void) | null>(null);
  const ask = () => new Promise<boolean>((resolve) => setAnswer(() => resolve));
  const settle = (open: boolean) => {
    answer?.(open);
    setAnswer(null);
  };
  const sheet = answer ? (
    <Sheet title="Open a contract in this browser?" close={() => settle(false)}>
      <Say text={risk?.safariTab ? SAFARI_DELETES : "This browser hasn't promised to keep Licash's data."} />
      <Say text="A contract is watched from this data. If it is deleted, Licash cannot watch the contract: its reserve still comes back through the hub's default close, but a forced close that is under way needs this data." />
      {risk?.safariTab ? <Say text={SAFARI_INSTALL} /> : null}
      <div class="stack">
        <Button label="Not now" onClick={() => settle(false)} testid="storage-cancel" />
        <Button label="Open anyway" kind="quiet" onClick={() => settle(true)} testid="storage-open-anyway" />
      </div>
    </Sheet>
  ) : null;
  return [ask, sheet];
}
