import { createContext } from "preact";
import { useContext, useEffect, useRef, useState } from "preact/hooks";
import { useCore, useHostState } from "./app";
import { failureOf } from "./core";
import { knownHeight, leftWords, onHeight, receipts, syncDue, SYNC_EVERY_MS, untilWords, type IssuedInvoice, type ReceiptLine } from "./receipts-logic";
import type { Failure } from "./types";
import { blockSeconds } from "./vault-logic";

export interface ReceiptLines {
  /** Null until the first answer, and always null where the wallet has no receipts. */
  lines: ReceiptLine[] | null;
  /** The invoices this wallet issued, newest first; none until the core answers, and where it has none to give. */
  invoices: IssuedInvoice[];
  failure: Failure | null;
  syncing: boolean;
  refresh: () => void;
  snoozed: Set<string>;
}

export const ReceiptContext = createContext<ReceiptLines | null>(null);

export const useReceiptLines = () => useContext(ReceiptContext)!;

/** The chain's height as known now: the scan's, or the highest a receipt answer has said, whichever is more; 0 while neither is known. */
const heightNow = (scan: number | undefined): number => Math.max(scan ?? 0, knownHeight());

/** When blocks `expiry` comes, in time and not in blocks, by the chain's height now. */
export function useExpiry(): { until: (expiry: number) => string; left: (expiry: number) => string | null } {
  const state = useHostState();
  const [, learned] = useState(0);
  useEffect(() => onHeight(() => learned((n) => n + 1)), []);
  const height = heightNow(state?.scan?.height);
  const secs = blockSeconds(state?.network ?? null);
  return { until: (expiry) => untilWords(expiry, height, secs), left: (expiry) => leftWords(expiry, height, secs) };
}

export function useWalletReceipts(): ReceiptLines {
  const core = useCore();
  const scanHeight = useRef<number | undefined>(undefined);
  scanHeight.current = useHostState()?.scan?.height;
  const [lines, setLines] = useState<ReceiptLine[] | null>(null);
  const [invoices, setInvoices] = useState<IssuedInvoice[]>([]);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [syncing, setSyncing] = useState(false);
  const [round, setRound] = useState(0);
  const snoozed = useRef(new Set<string>());
  useEffect(() => {
    if (!core.caps.receipts) return;
    let live = true;
    let running = false;
    let lastSync: number | null = null;
    // The invoices come with the lines, and a core that cannot list them leaves the lines as they are.
    const invoicesOf = () => receipts.invoices(core).catch(() => null);
    const sync = async () => {
      const now = Date.now();
      if (!live || running || document.hidden || !syncDue(lastSync, now)) return;
      running = true;
      lastSync = now;
      setSyncing(true);
      try {
        const found = await receipts.sync(core, true);
        const mine = await invoicesOf();
        // Time is said by the chain's height: while none is known, the hubs say it.
        if (heightNow(scanHeight.current) === 0) await receipts.hubs(core).catch(() => []);
        if (live) {
          setLines(found);
          if (mine) setInvoices(mine);
          setFailure(null);
        }
      } catch (e) {
        if (live) setFailure(failureOf(e));
      } finally {
        running = false;
        if (live) setSyncing(false);
      }
    };
    void Promise.all([receipts.local(core), invoicesOf()]).then(
      ([found, mine]) => {
        if (!live) return;
        setLines(found);
        if (mine) setInvoices(mine);
      },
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
    invoices,
    failure,
    syncing,
    refresh: () => setRound((n) => n + 1),
    snoozed: snoozed.current,
  };
}
