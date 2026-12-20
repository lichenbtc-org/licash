import { createContext } from "preact";
import { useContext, useEffect, useRef, useState } from "preact/hooks";
import { useCore } from "./app";
import { failureOf } from "./core";
import { receipts, syncDue, SYNC_EVERY_MS, type ReceiptLine } from "./receipts-logic";
import type { Failure } from "./types";

export interface ReceiptLines {
  /** Null until the first answer, and always null where the wallet has no receipts. */
  lines: ReceiptLine[] | null;
  failure: Failure | null;
  syncing: boolean;
  refresh: () => void;
  snoozed: Set<string>;
}

export const ReceiptContext = createContext<ReceiptLines | null>(null);

export const useReceiptLines = () => useContext(ReceiptContext)!;

export function useWalletReceipts(): ReceiptLines {
  const core = useCore();
  const [lines, setLines] = useState<ReceiptLine[] | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [syncing, setSyncing] = useState(false);
  const [round, setRound] = useState(0);
  const snoozed = useRef(new Set<string>());
  useEffect(() => {
    if (!core.caps.receipts) return;
    let live = true;
    let running = false;
    let lastSync: number | null = null;
    const sync = async () => {
      const now = Date.now();
      if (!live || running || document.hidden || !syncDue(lastSync, now)) return;
      running = true;
      lastSync = now;
      setSyncing(true);
      try {
        const found = await receipts.sync(core);
        if (live) {
          setLines(found);
          setFailure(null);
        }
      } catch (e) {
        if (live) setFailure(failureOf(e));
      } finally {
        running = false;
        if (live) setSyncing(false);
      }
    };
    void receipts.local(core).then(
      (found) => live && setLines(found),
      (e) => live && setFailure(failureOf(e)),
    ).then(sync);
    const timer = setInterval(sync, SYNC_EVERY_MS);
    document.addEventListener("visibilitychange", sync);
    window.addEventListener("online", sync);
    return () => {
      live = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", sync);
      window.removeEventListener("online", sync);
    };
  }, [core, round]);
  return {
    lines,
    failure,
    syncing,
    refresh: () => setRound((n) => n + 1),
    snoozed: snoozed.current,
  };
}
